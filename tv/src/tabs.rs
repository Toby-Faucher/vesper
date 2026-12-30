//! The tabs of one Chromium, steered over its DevTools pipe (ADR 0024). Pure state: what Chromium says comes in, what it is
//! told goes to `out`, and `stage.rs` has the pipe. Every page target is a tab, whoever opened it: the address bar, a link or a
//! script. A window of its own is made as big as the screen, so it is a tab like any other. One is on the screen; the others are
//! frozen, and muted by Chromium itself: a page that is busy without end takes no word, not that it is frozen either.

use std::collections::HashMap;

use serde_json::{Value, json};
use vesper_protocol::{TV_TARGET_MAX, TV_TITLE_MAX, TvTab, TvTabTo};

/// Most tabs of one browser. The machine has 2 GB: `docs/tv.md` has what each number of them took.
pub const TABS: usize = 5;

struct Tab {
    id: u32,
    /// Chromium's name for it.
    target: String,
    /// The connection to it, once there is one.
    session: Option<String>,
    title: String,
    url: String,
    frozen: bool,
    crashed: bool,
    /// Ticks since it was asked whether it is on the screen (0: it answered), and how often in a row it said yes while another one should be.
    asking: u8,
    seen: u8,
    /// Told that it is frozen while its video was in a small window, which has no effect, nor has the same word again.
    thaw: bool,
}

/// The connection to [`WORKER`].
struct Worker {
    target: String,
    session: Option<String>,
    /// It muted what it was told to, at least once.
    works: bool,
    /// Asked this often since it last answered.
    asked: u8,
}

/// What an answer of Chromium's is for.
enum Asked {
    Session(String),
    Window,
    Shown,
    /// The way to [`WORKER`].
    Worker,
    Hushed,
    /// Whether a tab is seen, in two steps.
    World(String),
    Seen(String),
    Created,
    Names,
}

#[derive(Default)]
pub struct Tabs {
    tabs: Vec<Tab>,
    shown: Option<String>,
    /// How often in a row the shown tab said that it is not seen.
    unseen: u8,
    /// A small window was in front at the last tick.
    small: bool,
    worker: Option<Worker>,
    /// Ticks since the worker last muted what it should. None: it never did.
    quiet: Option<u8>,
    /// There were tabs to mute then.
    muted: bool,
    /// Where to go once the tab on the screen can be told.
    then: Option<String>,
    asked: HashMap<u64, Asked>,
    /// Commands counted, as each needs a number.
    sent: u64,
    ids: u32,
    /// Commands for Chromium, for the caller to take.
    pub out: Vec<Value>,
}

/// Whether a target is a page someone opened. Chromium's own parts are targets too, and break when one attaches to them.
/// None: it does not say yet.
fn is_page(info: &Value) -> Option<bool> {
    let url = info["url"].as_str().unwrap_or("");
    if info["type"] != "page" || url.starts_with("chrome") || url.starts_with("devtools") {
        return Some(false);
    }
    (!url.is_empty() || info["openerId"].is_string()).then_some(true)
}

/// A worker of an extension that is a part of Chromium and is always there. An extension may mute tabs, which nothing else can, and
/// the only other one that the policy lets in is the ad blocker (`tv/nix/adblock`), which is left alone. Only the DevTools pipe gets to it.
const WORKER: &str = "chrome-extension://nkeimhogjdpnpccoofpliimaahmaaome/";
/// Asked this often without an answer, it is taken for one that gives none.
const PATIENCE: u8 = 6;
const HUSH: &str = "(async () => {
    const front = await chrome.windows.getLastFocused();
    for (const t of await chrome.tabs.query({})) {
        const muted = !(t.active && t.windowId === front.id);
        if (t.mutedInfo.muted !== muted) await chrome.tabs.update(t.id, { muted });
    }
})()";

/// What Chromium tells of. A page can have any number of frames, and each would be told.
fn kinds() -> Value {
    json!([{ "type": "page" }, { "type": "service_worker" }])
}

/// Where a page is, as the call is told. A name before `@` goes: it makes one site look like another. A page can make its own address as
/// long as it likes (`history.replaceState`), and what goes to the server has a limit: of one that is too long only the site is left, or
/// nothing.
fn short(url: &str) -> String {
    let fits = |s: &String| s.len() <= TV_TARGET_MAX;
    let web = url
        .split_once("://")
        .filter(|(scheme, _)| matches!(*scheme, "http" | "https"));
    let Some((scheme, rest)) = web else {
        return Some(url.into()).filter(fits).unwrap_or_default();
    };
    let (site, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let host = site.rsplit('@').next().unwrap_or("");
    [
        format!("{scheme}://{host}{path}"),
        format!("{scheme}://{host}/"),
    ]
    .into_iter()
    .find(fits)
    .unwrap_or_default()
}

/// The tabs as the page's side said them, held to the limits again: something that broke out of the browser could have said them.
pub fn capped(mut tabs: Vec<TvTab>) -> Vec<TvTab> {
    tabs.truncate(TABS);
    for t in &mut tabs {
        t.title = t.title.chars().take(TV_TITLE_MAX).collect();
        t.url = short(&t.url);
    }
    tabs
}

impl Tabs {
    pub fn start() -> Tabs {
        let mut t = Tabs::default();
        t.tell(
            None,
            "Target.setDiscoverTargets",
            json!({ "discover": true, "filter": kinds() }),
        );
        t
    }

    /// What is due twice a second. Chromium says by itself when a page has another address, not another title. And it does not say
    /// when a page brings a tab back to the front by the window's name, which also ends that tab's freeze. So each is asked whether it
    /// is seen, and the hidden ones are frozen again, whatever is known of them. `small`: a small window is in front (`above.rs`).
    pub fn tick(&mut self, small: bool) {
        if self.small && !small {
            self.tabs.iter_mut().for_each(|t| t.thaw = true);
        }
        self.small = small;
        self.quiet = self.quiet.map(|q| q.saturating_add(1));
        self.ask(
            None,
            "Target.getTargets",
            json!({ "filter": kinds() }),
            Asked::Names,
        );
        self.hush();
        if self.tabs.len() < 2 {
            return;
        }
        for i in 0..self.tabs.len() {
            let t = &mut self.tabs[i];
            // An answer can get lost while the page goes to another, so one that is late is asked again.
            let due = t.asking == 0 || t.asking > PATIENCE;
            t.asking = if due { 1 } else { t.asking + 1 };
            if let (Some(s), true) = (t.session.clone(), due) {
                let target = t.target.clone();
                // A world of its own: the page cannot change what `document` says there. The frame of a page has the page's name.
                self.ask(
                    Some(&s),
                    "Page.createIsolatedWorld",
                    json!({ "frameId": target, "worldName": "tv" }),
                    Asked::World(target),
                );
            }
        }
    }

    fn find_worker(&mut self, info: &Value) {
        let ours = info["url"].as_str().is_some_and(|u| u.starts_with(WORKER));
        if let (true, None, Some(t)) = (ours, &self.worker, info["targetId"].as_str()) {
            self.worker = Some(Worker {
                target: t.into(),
                session: None,
                works: false,
                asked: 0,
            });
            let of = json!({ "targetId": t, "flatten": true });
            self.ask(None, "Target.attachToTarget", of, Asked::Worker);
        }
    }

    /// Has Chromium mute every tab but the one in front.
    fn hush(&mut self) {
        let Some(w) = &mut self.worker else { return };
        if let Some(s) = w.session.clone() {
            w.asked += 1;
            // One that was there before it was ready never answers. The next look at what there is finds it again.
            if w.asked > PATIENCE {
                self.worker = None;
                self.tell(None, "Target.detachFromTarget", json!({ "sessionId": s }));
                return;
            }
            self.ask(
                Some(&s),
                "Runtime.evaluate",
                json!({ "expression": HUSH, "awaitPromise": true }),
                Asked::Hushed,
            );
        }
    }

    /// Whether the worker is gone for good with tabs that it muted, or should: a hidden one can be heard then, and the shown one can be
    /// silent. Only a new Chromium helps. One whose worker never came has one tab, so it is not started again for that.
    pub fn lost(&self) -> bool {
        self.quiet.is_some_and(|q| q > PATIENCE) && (self.muted || self.tabs.len() > 1)
    }

    /// Most tabs there can be now. Without a way to mute them there is no tab behind another.
    fn most(&self) -> usize {
        match &self.worker {
            Some(w) if w.works => TABS,
            _ => 1,
        }
    }

    /// Whether `target` says it is seen. One that Chromium put in front by itself becomes the shown one, so the call is told the truth.
    /// Only the second time in a row: while tabs change, an answer can be from before.
    ///
    /// One that is busy does not answer. So when the shown one says no twice, its address is not told until it is known which one is seen.
    /// None: it could not say, as while it goes to another page.
    fn seen(&mut self, target: &str, visible: Option<bool>) {
        let shown = self.shown.as_deref() == Some(target);
        if shown {
            match visible {
                Some(true) => {
                    self.unseen = 0;
                    self.tabs.iter_mut().for_each(|t| t.seen = 0);
                }
                Some(false) => self.unseen = self.unseen.saturating_add(1),
                None => {}
            }
        }
        let Some(i) = self.at(target) else { return };
        self.tabs[i].asking = 0;
        if !shown {
            let visible = visible == Some(true);
            self.tabs[i].seen = if visible { self.tabs[i].seen + 1 } else { 0 };
            if self.tabs[i].seen > 1 {
                self.show(target.into());
            } else if !visible {
                // Whatever is known of it: Chromium may have woken it.
                self.tabs[i].frozen = true;
                if std::mem::take(&mut self.tabs[i].thaw) {
                    self.freeze(i, false);
                }
                self.tabs[i].frozen = false;
                self.freeze(i, true);
            }
        }
    }

    fn tell(&mut self, session: Option<&str>, method: &str, params: Value) -> u64 {
        self.sent += 1;
        let mut m = json!({ "id": self.sent, "method": method, "params": params });
        if let Some(s) = session {
            m["sessionId"] = s.into();
        }
        self.out.push(m);
        self.sent
    }

    fn ask(&mut self, session: Option<&str>, method: &str, params: Value, why: Asked) {
        let id = self.tell(session, method, params);
        self.asked.insert(id, why);
    }

    fn at(&self, target: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.target == target)
    }

    /// The tabs for the people in the call. `videos` is the folder's address, which its files are shown without.
    pub fn list(&self, videos: &str) -> Vec<TvTab> {
        let file = |url: &str| url.strip_prefix(videos).map(plain);
        let tabs = self.tabs.iter().map(|t| {
            let active = self.shown.as_deref() == Some(&t.target);
            let (title, url) = if active && self.unseen >= 2 {
                Default::default()
            } else {
                let url = file(&t.url).unwrap_or_else(|| t.url.clone());
                (t.title.clone(), url)
            };
            TvTab {
                id: t.id,
                title,
                url,
                active,
            }
        });
        capped(tabs.collect())
    }

    /// Go to `url`, which the caller has checked: in a tab of its own, or in the one on the screen.
    pub fn go(&mut self, url: String, new_tab: bool) {
        if new_tab && self.tabs.len() < self.most() {
            self.ask(
                None,
                "Target.createTarget",
                json!({ "url": url }),
                Asked::Created,
            );
            return;
        }
        self.then = Some(url);
        self.go_on();
    }

    fn go_on(&mut self) {
        let shown = self.shown.as_deref().and_then(|t| self.at(t));
        let session = shown.and_then(|i| self.tabs[i].session.clone());
        if let Some(s) = session
            && let Some(url) = self.then.take()
        {
            self.tell(Some(&s), "Page.navigate", json!({ "url": url }));
        }
    }

    pub fn tab(&mut self, id: u32, to: TvTabTo) {
        let Some(t) = self.tabs.iter().find(|t| t.id == id) else {
            return;
        };
        let target = t.target.clone();
        match to {
            TvTabTo::Show => self.show(target),
            // Chromium ends with its last tab, and the server closes the browser in place of that one.
            TvTabTo::Close if self.tabs.len() > 1 => {
                self.tell(None, "Target.closeTarget", json!({ "targetId": target }));
            }
            TvTabTo::Close => {}
        }
    }

    fn show(&mut self, target: String) {
        let Some(i) = self.at(&target) else { return };
        self.freeze(i, false);
        if std::mem::take(&mut self.tabs[i].crashed)
            && let Some(s) = self.tabs[i].session.clone()
        {
            self.tell(Some(&s), "Page.reload", json!({}));
        }
        self.tabs[i].asking = 0;
        self.unseen = 0;
        self.tabs.iter_mut().for_each(|t| t.seen = 0);
        self.shown = Some(target.clone());
        // The others are frozen once it is in front: a page that is seen cannot be.
        self.ask(
            None,
            "Target.activateTarget",
            json!({ "targetId": target }),
            Asked::Shown,
        );
    }

    fn freeze(&mut self, i: usize, frozen: bool) {
        let Some(s) = self.tabs[i].session.clone() else {
            return;
        };
        if self.tabs[i].frozen != frozen {
            self.tabs[i].frozen = frozen;
            let state = if frozen { "frozen" } else { "active" };
            self.tell(
                Some(&s),
                "Page.setWebLifecycleState",
                json!({ "state": state }),
            );
        }
    }

    fn freeze_others(&mut self) {
        for i in 0..self.tabs.len() {
            if self.shown.as_ref() != Some(&self.tabs[i].target) {
                self.freeze(i, true);
            }
        }
    }

    fn add(&mut self, info: &Value) {
        let Some(target) = info["targetId"].as_str().map(String::from) else {
            return;
        };
        if self.at(&target).is_some() {
            return self.name(info);
        }
        if self.tabs.len() >= self.most() {
            self.tell(None, "Target.closeTarget", json!({ "targetId": target }));
            // It came up in front.
            if let Some(shown) = self.shown.clone() {
                self.show(shown);
            }
            return;
        }
        self.ids += 1;
        self.tabs.push(Tab {
            id: self.ids,
            target: target.clone(),
            session: None,
            title: String::new(),
            url: String::new(),
            frozen: false,
            crashed: false,
            asking: 0,
            seen: 0,
            thaw: false,
        });
        self.name(info);
        let of = json!({ "targetId": target });
        self.ask(
            None,
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            Asked::Session(target.clone()),
        );
        self.ask(None, "Browser.getWindowForTarget", of, Asked::Window);
        self.show(target);
    }

    /// The title and address of a tab, as Chromium says them.
    fn name(&mut self, info: &Value) {
        let i = info["targetId"].as_str().and_then(|t| self.at(t));
        let Some(t) = i.map(|i| &mut self.tabs[i]) else {
            return;
        };
        let text = |k: &str| info[k].as_str().unwrap_or("").to_string();
        let url = text("url");
        // Until a page has a title, Chromium gives a part of its address as one.
        t.title = Some(text("title"))
            .filter(|title| !(title.contains('.') && url.contains(title.as_str())))
            .unwrap_or_default();
        t.url = url;
    }

    /// Takes one message of Chromium's.
    pub fn hear(&mut self, m: &Value) {
        if let Some(id) = m["id"].as_u64() {
            if let Some(why) = self.asked.remove(&id) {
                self.answered(why, &m["result"]);
            }
            return;
        }
        let p = &m["params"];
        let target = p["targetId"].as_str();
        match m["method"].as_str().unwrap_or("") {
            "Target.targetCreated" | "Target.targetInfoChanged" => {
                let info = &p["targetInfo"];
                if info["type"] == "service_worker" {
                    self.find_worker(info);
                } else if is_page(&p["targetInfo"]) == Some(true) {
                    self.add(&p["targetInfo"]);
                } else {
                    // One that was a page and is one of Chromium's own now keeps its place.
                    self.name(&p["targetInfo"]);
                }
            }
            "Target.targetCrashed" => {
                if let Some(i) = target.and_then(|t| self.at(t)) {
                    self.tabs[i].crashed = true;
                }
            }
            "Target.targetDestroyed" => {
                if self.worker.as_ref().map(|w| w.target.as_str()) == target {
                    self.worker = None;
                }
                let Some(i) = target.and_then(|t| self.at(t)) else {
                    return;
                };
                self.tabs.remove(i);
                if self.shown.as_deref() == target {
                    self.shown = None;
                    // The one that took its place in the row, or the last.
                    let next = self.tabs.get(i).or(self.tabs.last());
                    if let Some(t) = next.map(|t| t.target.clone()) {
                        self.show(t);
                    }
                }
            }
            _ => {}
        }
    }

    fn answered(&mut self, why: Asked, result: &Value) {
        match why {
            Asked::Session(target) => {
                let Some(i) = self.at(&target) else { return };
                self.tabs[i].session = result["sessionId"].as_str().map(String::from);
                if self.shown.as_ref() == Some(&target) {
                    self.go_on();
                } else {
                    self.freeze(i, true);
                }
            }
            Asked::Window => {
                if result["bounds"]["windowState"] != "fullscreen"
                    && let Some(w) = result["windowId"].as_i64()
                {
                    self.tell(
                        None,
                        "Browser.setWindowBounds",
                        json!({ "windowId": w, "bounds": { "windowState": "fullscreen" } }),
                    );
                }
            }
            Asked::Shown => {
                self.hush();
                self.freeze_others();
            }
            Asked::Worker => {
                if let Some(w) = &mut self.worker {
                    w.session = result["sessionId"].as_str().map(String::from);
                }
            }
            Asked::Hushed => {
                if let Some(w) = &mut self.worker {
                    w.asked = 0;
                    w.works = result["result"].is_object() && result["exceptionDetails"].is_null();
                    if w.works {
                        self.quiet = Some(0);
                        self.muted = self.tabs.len() > 1;
                    }
                }
            }
            Asked::World(target) => {
                let world = result["executionContextId"].as_i64();
                let session = self.at(&target).and_then(|i| self.tabs[i].session.clone());
                match (world, session) {
                    (Some(world), Some(s)) => self.ask(
                        Some(&s),
                        "Runtime.evaluate",
                        json!({ "contextId": world, "expression": "document.visibilityState" }),
                        Asked::Seen(target),
                    ),
                    _ => self.seen(&target, None),
                }
            }
            Asked::Seen(target) => {
                let said = result["result"]["value"].as_str();
                self.seen(&target, said.map(|s| s == "visible"));
            }
            Asked::Names => {
                for info in result["targetInfos"].as_array().into_iter().flatten() {
                    self.find_worker(info);
                    self.name(info);
                }
            }
            // It is known by its number before it has an address.
            Asked::Created => {
                if self.at(result["targetId"].as_str().unwrap_or("")).is_none() {
                    self.add(result);
                }
            }
        }
    }
}

/// A file's name out of its address.
fn plain(url: &str) -> String {
    let mut out = vec![];
    let mut b = url.bytes();
    while let Some(c) = b.next() {
        let code = |b: &mut std::str::Bytes| {
            let two = [b.next()?, b.next()?];
            u8::from_str_radix(std::str::from_utf8(&two).ok()?, 16).ok()
        };
        match c {
            b'%' => out.extend(code(&mut b)),
            b'?' | b'#' => break,
            c => out.push(c),
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Chromium with nothing in it: it answers what it is told, as the real one did (`web/e2e/tv-browser.mjs` has that one).
    #[derive(Default)]
    struct Fake {
        tabs: Tabs,
        /// What it was told, without the parts that do not matter here.
        told: Vec<(String, Value)>,
        /// Pages there are, and in front.
        pages: Vec<String>,
        front: String,
        frozen: Vec<String>,
        muted: Vec<String>,
        /// Pages that do not answer.
        busy: Vec<String>,
        made: usize,
        /// It has no worker that mutes tabs.
        bare: bool,
    }

    impl Fake {
        fn new() -> Fake {
            Fake::with(Tabs::start(), false)
        }

        fn with(tabs: Tabs, bare: bool) -> Fake {
            let mut f = Fake {
                tabs,
                bare,
                ..Fake::default()
            };
            f.run();
            f.tabs.tick(false);
            f.run();
            f.open("https://first.example/", None);
            f
        }

        fn say(&mut self, method: &str, params: Value) {
            self.tabs
                .hear(&json!({ "method": method, "params": params }));
            self.run();
        }

        /// A page comes up: by a link when `opener` is there.
        fn open(&mut self, url: &str, opener: Option<&str>) -> String {
            self.made += 1;
            let t = format!("T{}", self.made);
            self.pages.push(t.clone());
            self.front = t.clone();
            let info = json!({ "targetId": t, "type": "page", "url": url, "title": "", "openerId": opener });
            self.say("Target.targetCreated", json!({ "targetInfo": info }));
            t
        }

        fn close(&mut self, t: &str) {
            self.pages.retain(|p| p != t);
            self.frozen.retain(|p| p != t);
            self.muted.retain(|p| p != t);
            self.say("Target.targetDestroyed", json!({ "targetId": t }));
        }

        fn run(&mut self) {
            while !self.tabs.out.is_empty() {
                for m in std::mem::take(&mut self.tabs.out) {
                    let p = &m["params"];
                    let method = m["method"].as_str().unwrap().to_string();
                    let t = p["targetId"].as_str().unwrap_or("").to_string();
                    let of = m["sessionId"].as_str().unwrap_or("").replace("S-", "");
                    let mut answer = json!({});
                    match method.as_str() {
                        "Target.setDiscoverTargets" if !self.bare => {
                            let url = format!("{WORKER}thunk.js");
                            let info =
                                json!({ "targetId": "W", "type": "service_worker", "url": url });
                            let m = json!({ "targetInfo": info });
                            self.tabs
                                .hear(&json!({ "method": "Target.targetCreated", "params": m }));
                        }
                        "Page.createIsolatedWorld" => {
                            answer = json!({ "executionContextId": 7 });
                        }
                        "Runtime.evaluate" if of == "W" => {
                            self.muted = self.pages.clone();
                            self.muted.retain(|p| *p != self.front);
                            answer = json!({ "result": { "type": "undefined" } });
                        }
                        "Runtime.evaluate" => {
                            let seen = if of == self.front {
                                "visible"
                            } else {
                                "hidden"
                            };
                            answer = json!({ "result": { "value": seen } });
                        }
                        "Target.attachToTarget" => {
                            answer = json!({ "sessionId": format!("S-{t}") });
                        }
                        "Browser.getWindowForTarget" => {
                            answer =
                                json!({ "windowId": 1, "bounds": { "windowState": "fullscreen" } });
                        }
                        "Target.activateTarget" => self.front = t.clone(),
                        "Page.setWebLifecycleState" => {
                            self.frozen.retain(|f| *f != of);
                            // One that is seen does not freeze.
                            if p["state"] == "frozen" && of != self.front {
                                self.frozen.push(of.clone());
                            }
                        }
                        "Target.createTarget" => {
                            let url = p["url"].as_str().unwrap().to_string();
                            let t = self.open(&url, None);
                            answer = json!({ "targetId": t });
                        }
                        "Target.closeTarget" => self.close(&t),
                        _ => {}
                    }
                    self.told.push((method, p.clone()));
                    if self.busy.contains(&of) {
                        continue;
                    }
                    self.tabs.hear(&json!({ "id": m["id"], "result": answer }));
                }
            }
        }

        fn list(&self) -> Vec<(u32, String, bool)> {
            let l = self.tabs.list("file:///videos/");
            l.into_iter().map(|t| (t.id, t.url, t.active)).collect()
        }

        /// What must hold whatever happened: one tab in front, the right one, and the others frozen.
        fn sound(&self) {
            let l = self.tabs.list("");
            assert_eq!(l.iter().filter(|t| t.active).count(), 1);
            assert_eq!(self.tabs.shown.as_ref(), Some(&self.front));
            assert_eq!(l.len(), self.pages.len());
            assert_eq!(self.frozen.len() + 1, self.pages.len(), "{:?}", self.frozen);
            assert_eq!(self.muted.len() + 1, self.pages.len(), "{:?}", self.muted);
            assert!(!self.muted.contains(&self.front));
        }
    }

    #[test]
    fn a_link_becomes_a_tab_and_closing_it_goes_back() {
        let mut f = Fake::new();
        f.sound();
        let two = f.open("", Some("T1"));
        let info = json!({ "targetId": two, "type": "page", "url": "https://two.example/", "title": "two.example/" });
        f.say("Target.targetInfoChanged", json!({ "targetInfo": info }));
        f.sound();
        let first = "https://first.example/".to_string();
        assert_eq!(
            f.list(),
            [
                (1, first.clone(), false),
                (2, "https://two.example/".into(), true)
            ]
        );
        assert_eq!(f.tabs.list("")[1].title, "", "an address is no title");
        f.tabs.tick(false);
        let id = f.tabs.out[0]["id"].clone();
        f.tabs.out.clear();
        let info = json!({ "targetId": two, "url": "https://two.example/", "title": "Two" });
        f.tabs
            .hear(&json!({ "id": id, "result": { "targetInfos": [info] } }));
        assert_eq!(f.tabs.list("")[1].title, "Two");
        f.close(&two);
        f.sound();
        assert_eq!(f.list(), [(1, first, true)]);
    }

    #[test]
    fn the_cap_holds_for_links_scripts_and_the_address_bar() {
        let mut f = Fake::new();
        for i in 0..20 {
            if i % 2 == 0 {
                f.open("https://more.example/", Some("T1"));
            } else {
                f.tabs.go("https://more.example/".into(), true);
                f.run();
            }
            assert!(f.pages.len() <= TABS);
            f.sound();
        }
        assert_eq!(f.list().len(), TABS);
        // Full: a new address goes to the tab in front, and nothing that was over the cap is.
        assert_eq!(f.told.last().unwrap().0, "Page.navigate");
    }

    #[test]
    fn tabs_are_shown_and_closed_by_number() {
        let mut f = Fake::new();
        for url in ["https://b.example/", "file:///videos/big%20buck.webm"] {
            f.tabs.go(url.into(), true);
            f.run();
            f.sound();
        }
        assert_eq!(f.list()[2], (3, "big buck.webm".into(), true));
        f.tabs.tab(1, TvTabTo::Show);
        f.run();
        f.sound();
        assert_eq!(f.front, "T1");
        for id in [1, 99, 3] {
            f.tabs.tab(id, TvTabTo::Close);
            f.run();
            f.sound();
        }
        f.tabs.tab(2, TvTabTo::Close);
        f.run();
        assert_eq!(f.list().len(), 1, "the last one is the server's to close");
    }

    #[test]
    fn chromiums_own_parts_are_left_alone() {
        let mut f = Fake::new();
        let told = f.told.len();
        for (kind, url) in [
            ("page", "chrome://omnibox-popup.top-chrome/"),
            ("page", "devtools://devtools/x"),
            ("page", ""),
            ("service_worker", "https://first.example/w.js"),
            ("service_worker", "chrome-extension://other/w.js"),
            ("iframe", "https://ads.example/"),
        ] {
            let info = json!({ "targetId": "X", "type": kind, "url": url, "title": "" });
            f.say("Target.targetCreated", json!({ "targetInfo": info }));
        }
        assert_eq!((f.told.len(), f.list().len()), (told, 1));
    }

    #[test]
    fn an_address_waits_for_its_tab_and_a_crashed_one_loads_again() {
        let mut t = Tabs::start();
        t.go("https://a.example/".into(), false);
        assert_eq!(t.out.len(), 1, "there is no tab to tell");
        let mut f = Fake::with(t, false);
        let went = |f: &Fake, m: &str| f.told.iter().filter(|(t, _)| t == m).count();
        assert_eq!(went(&f, "Page.navigate"), 1);
        f.open("https://b.example/", None);
        f.say("Target.targetCrashed", json!({ "targetId": "T1" }));
        assert_eq!(went(&f, "Page.reload"), 0);
        f.tabs.tab(1, TvTabTo::Show);
        f.run();
        assert_eq!(went(&f, "Page.reload"), 1);
        f.sound();
    }

    /// `open(address, name)` a second time: Chromium wakes that tab and puts it in front, and tells nobody.
    #[test]
    fn a_tab_that_comes_to_the_front_by_itself_is_the_shown_one() {
        let mut f = Fake::new();
        let two = f.open("https://two.example/", Some("T1"));
        f.tabs.tab(1, TvTabTo::Show);
        f.run();
        f.front = two.clone();
        f.frozen.clear();
        f.muted.clear();
        f.tabs.tick(false);
        f.run();
        assert!(f.list()[0].2, "one answer can be from before");
        assert_eq!(f.muted, ["T1"], "but the sound is right at once");
        f.tabs.tick(false);
        f.run();
        assert!(f.list()[1].2);
        f.sound();
        // One that only woke up is frozen again.
        f.frozen.clear();
        f.tabs.tick(false);
        f.run();
        f.sound();
        assert_eq!(f.front, two);
        // Not put in front again for that: it would close a list that is open on the page.
        let shows = |f: &Fake| {
            f.told
                .iter()
                .filter(|(m, _)| m == "Target.activateTarget")
                .count()
        };
        let before = shows(&f);
        f.tabs.tick(false);
        f.run();
        assert_eq!(shows(&f), before);
    }

    #[test]
    fn without_a_way_to_mute_them_there_is_one_tab() {
        let mut f = Fake::with(Tabs::start(), true);
        f.open("https://two.example/", Some("T1"));
        f.tabs.go("https://three.example/".into(), true);
        f.run();
        assert_eq!((f.list().len(), f.pages.len()), (1, 1));
        assert_eq!(f.told.last().unwrap().0, "Page.navigate");
        // One that does not answer is let go of, and found again.
        let mut f = Fake::new();
        f.tabs.worker.as_mut().unwrap().works = false;
        for _ in 0..PATIENCE {
            f.tabs.hush();
        }
        f.tabs.out.clear();
        f.open("https://two.example/", Some("T1"));
        assert!(f.tabs.worker.is_none());
        assert_eq!(f.pages.len(), 1);
        let info = json!({ "targetId": "W", "type": "service_worker", "url": format!("{WORKER}thunk.js") });
        f.say("Target.targetInfoChanged", json!({ "targetInfo": info }));
        f.tabs.tick(false);
        f.run();
        f.open("https://two.example/", Some("T1"));
        assert_eq!(f.pages.len(), 2);
    }

    /// The server hangs up on a message over its limit, and the stage takes a longer line for a page that ended.
    #[test]
    fn a_page_cannot_say_more_than_the_server_takes() {
        let mut f = Fake::new();
        for _ in 1..TABS {
            f.open("https://more.example/", None);
        }
        let long = "\u{1}".repeat(300_000);
        for i in 1..=TABS {
            let url = format!("https://user:word@site.example/?{long}");
            let info =
                json!({ "targetId": format!("T{i}"), "type": "page", "url": url, "title": long });
            f.say("Target.targetInfoChanged", json!({ "targetInfo": info }));
        }
        let list = f.tabs.list("file:///videos/");
        assert_eq!(
            list[0].url, "https://site.example/",
            "where it is stays true"
        );
        let text = serde_json::to_string(&list).unwrap();
        assert!(
            text.len() < vesper_protocol::MAX_MSG_BYTES / 4,
            "{}",
            text.len()
        );
        for (url, is) in [
            (format!("https://{}/", "h".repeat(2000)), ""),
            (format!("data:text/html,{long}"), ""),
            (format!("file:///videos/{long}"), ""),
            (format!("https://a.example/{}", "x".repeat(900)), "="),
        ] {
            assert_eq!(short(&url), if is == "=" { &url } else { is });
        }
        // The same from something that is no Chromium any more.
        let bad = TvTab {
            id: 1,
            title: long.clone(),
            url: long,
            active: true,
        };
        let bad = capped(vec![bad; 1000]);
        assert_eq!(
            (bad.len(), bad[0].title.chars().count(), bad[0].url.len()),
            (TABS, TV_TITLE_MAX, 0)
        );
    }

    /// A page brings its other window to the front, keeps that one busy, and goes to a site that people trust.
    #[test]
    fn a_tab_that_is_not_seen_does_not_say_where_it_is() {
        let mut f = Fake::new();
        let two = f.open("https://two.example/", Some("T1"));
        f.tabs.tab(1, TvTabTo::Show);
        f.run();
        f.front = two.clone();
        f.busy = vec![two];
        let at = |f: &Fake| f.list()[0].1.clone();
        f.tabs.tick(false);
        f.run();
        assert_ne!(at(&f), "", "one answer can be from before");
        f.tabs.tick(false);
        f.run();
        assert_eq!(f.list()[0], (1, String::new(), true));
        assert_ne!(f.list()[1].1, "", "the others are where they are");
        // It answers again, not what it was asked while it was busy: it is the one on the screen.
        f.busy.clear();
        for _ in 0..PATIENCE + 2 {
            f.tabs.tick(false);
            f.run();
        }
        f.sound();
        assert_eq!(f.list()[1], (2, "https://two.example/".into(), true));
        assert_ne!(at(&f), "");
    }

    #[test]
    fn a_browser_that_stopped_muting_is_lost_unless_it_never_did() {
        let gone = |f: &mut Fake| {
            f.say("Target.targetDestroyed", json!({ "targetId": "W" }));
            for _ in 0..=PATIENCE {
                assert!(!f.tabs.lost());
                f.tabs.tick(false);
                f.run();
            }
            f.tabs.lost()
        };
        let mut f = Fake::new();
        assert!(!gone(&mut f), "one tab that was never muted plays on");
        let mut f = Fake::new();
        f.open("https://two.example/", Some("T1"));
        assert!(gone(&mut f));
        // Its last other tab goes before that is known: the one that is left may be muted.
        let mut f = Fake::new();
        let two = f.open("https://two.example/", Some("T1"));
        f.say("Target.targetDestroyed", json!({ "targetId": "W" }));
        f.close(&two);
        assert!(gone(&mut f));
        let mut f = Fake::with(Tabs::start(), true);
        assert!(!gone(&mut f), "it would be started again without end");
    }

    #[test]
    fn a_hidden_tab_is_woken_and_frozen_once_its_small_window_is_gone() {
        let mut f = Fake::new();
        f.open("https://two.example/", Some("T1"));
        let mut states = |small| {
            f.told.clear();
            f.tabs.tick(small);
            f.run();
            let of = f
                .told
                .iter()
                .filter(|(m, _)| m == "Page.setWebLifecycleState");
            of.map(|(_, p)| p["state"].as_str().unwrap().to_string())
                .collect::<Vec<_>>()
        };
        assert_eq!(states(true), ["frozen"]);
        assert_eq!(states(false), ["active", "frozen"]);
        assert_eq!(states(false), ["frozen"]);
    }

    #[test]
    fn a_name_before_the_site_is_not_told() {
        for (url, is) in [
            (
                "http://bank.test:x@evil.test/ui?a@b",
                "http://evil.test/ui?a@b",
            ),
            ("https://bank.test@evil.test", "https://evil.test"),
            ("https://a.test/@name", "https://a.test/@name"),
            ("https://a.test?x@y", "https://a.test?x@y"),
        ] {
            assert_eq!(short(url), is);
        }
    }

    #[test]
    fn a_files_name_comes_back_as_it_was() {
        assert_eq!(plain("a%3Fb%23c%25%C3%A9.webm#t=3"), "a?b#c%é.webm");
        assert_eq!(plain("bad%zz%"), "bad");
    }
}
