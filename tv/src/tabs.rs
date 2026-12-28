//! The tabs of one Chromium, steered over its DevTools pipe (ADR 0024). Pure state: what Chromium says comes in, what it is
//! told goes to `out`, and `stage.rs` has the pipe. Every page target is a tab, whoever opened it: the address bar, a link or a
//! script. A window of its own is made as big as the screen, so it is a tab like any other. One is on the screen; the others are
//! frozen, which also ends their sound.

use std::collections::HashMap;

use serde_json::{Value, json};
use vesper_protocol::{TvTab, TvTabTo};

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
}

/// What an answer of Chromium's is for.
enum Asked {
    Session(String),
    Window,
    Shown,
    Created,
    Names,
}

#[derive(Default)]
pub struct Tabs {
    tabs: Vec<Tab>,
    shown: Option<String>,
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

impl Tabs {
    pub fn start() -> Tabs {
        let mut t = Tabs::default();
        t.tell(
            None,
            "Target.setDiscoverTargets",
            json!({ "discover": true }),
        );
        t
    }

    /// Asks what the tabs are called. Chromium says by itself when a page has another address, not another title.
    pub fn ask_names(&mut self) {
        self.ask("Target.getTargets", json!({}), Asked::Names);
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

    fn ask(&mut self, method: &str, params: Value, why: Asked) {
        let id = self.tell(None, method, params);
        self.asked.insert(id, why);
    }

    fn at(&self, target: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.target == target)
    }

    /// The tabs for the people in the call. `videos` is the folder's address, which its files are shown without.
    pub fn list(&self, videos: &str) -> Vec<TvTab> {
        let file = |url: &str| url.strip_prefix(videos).map(plain);
        self.tabs
            .iter()
            .map(|t| TvTab {
                id: t.id,
                title: t.title.clone(),
                url: file(&t.url).unwrap_or_else(|| t.url.clone()),
                active: self.shown.as_deref() == Some(&t.target),
            })
            .collect()
    }

    /// Go to `url`, which the caller has checked: in a tab of its own, or in the one on the screen.
    pub fn go(&mut self, url: String, new_tab: bool) {
        if new_tab && self.tabs.len() < TABS {
            self.ask("Target.createTarget", json!({ "url": url }), Asked::Created);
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
        self.shown = Some(target.clone());
        // The others are frozen once it is in front: a page that is seen cannot be.
        self.ask(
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
        if self.tabs.len() >= TABS {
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
        });
        self.name(info);
        let of = json!({ "targetId": target });
        self.ask(
            "Target.attachToTarget",
            json!({ "targetId": target, "flatten": true }),
            Asked::Session(target.clone()),
        );
        self.ask("Browser.getWindowForTarget", of, Asked::Window);
        self.show(target);
    }

    /// The title and address of a tab, as Chromium says them.
    fn name(&mut self, info: &Value) {
        let i = info["targetId"].as_str().and_then(|t| self.at(t));
        let Some(t) = i.map(|i| &mut self.tabs[i]) else {
            return;
        };
        let text = |k: &str| info[k].as_str().unwrap_or("").to_string();
        t.url = text("url");
        // Until a page has a title, Chromium gives a part of its address as one.
        t.title = Some(text("title"))
            .filter(|title| !(title.contains('.') && t.url.contains(title.as_str())))
            .unwrap_or_default();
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
                if is_page(&p["targetInfo"]) == Some(true) {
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
            Asked::Shown => self.freeze_others(),
            Asked::Names => {
                for info in result["targetInfos"].as_array().into_iter().flatten() {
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
        made: usize,
    }

    impl Fake {
        fn new() -> Fake {
            let mut f = Fake {
                tabs: Tabs::start(),
                ..Fake::default()
            };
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
                            if p["state"] == "frozen" {
                                assert_ne!(of, self.front, "a page in front does not freeze");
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
        f.tabs.ask_names();
        let id = f.tabs.out.pop().unwrap()["id"].clone();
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
        let mut f = Fake {
            tabs: t,
            ..Fake::default()
        };
        f.open("https://first.example/", None);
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

    #[test]
    fn a_files_name_comes_back_as_it_was() {
        assert_eq!(plain("a%3Fb%23c%25%C3%A9.webm#t=3"), "a?b#c%é.webm");
        assert_eq!(plain("bad%zz%"), "bad");
    }
}
