//! The mouse and keyboard of the person with the remote, given to X as if from real devices (XTEST). The server has
//! checked who sent it (`Voice::tv_input`); here it is only made safe for the browser: keys that would open the browser's own
//! windows and menus are dropped.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use vesper_protocol::{TvInput, TvNav};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    BUTTON_PRESS_EVENT, BUTTON_RELEASE_EVENT, ConnectionExt as _, KEY_PRESS_EVENT,
    KEY_RELEASE_EVENT, MOTION_NOTIFY_EVENT,
};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use crate::{DISPLAY, HEIGHT, WIDTH};

type Error = Box<dyn std::error::Error + Send + Sync>;

const SHIFT: u32 = 0xffe1;
const CONTROL: u32 = 0xffe3;
const ALT: u32 = 0xffe9;

/// Letters of western Europe that a US keyboard lacks: they get keys at the start. Others get one when they come.
const LETTERS: &str = "àáâãäåæçèéêëìíîïñòóôõöøùúûüýßœšž€£§°¿¡«»";
/// How long the browser takes to hear of a new key. A press sooner than that is lost.
const LEARN: Duration = Duration::from_millis(60);
/// The most X takes to have one. It is the browser's user's, so what broke out of the browser can stop it, and the agent must not wait
/// for that: it is what ends the browser.
const TAKES: Duration = Duration::from_secs(3);
/// Input that may wait. Someone who sends more than X takes loses what waits.
const WAITING: usize = 256;

/// The X keysym of a character.
fn sym(c: char) -> u32 {
    match u32::from(c) {
        c @ (0x20..=0x7e | 0xa0..=0xff) => c,
        c => 0x0100_0000 | c,
    }
}

/// The X keysym of a DOM `key`. None: not a key the TV takes (function keys, the Windows key, media keys).
fn keysym(key: &str) -> Option<u32> {
    let mut chars = key.chars();
    if let (Some(c), None) = (chars.next(), chars.next()) {
        return (!c.is_control()).then(|| sym(c));
    }
    Some(match key {
        "Backspace" => 0xff08,
        "Tab" => 0xff09,
        "Enter" => 0xff0d,
        "Escape" => 0xff1b,
        "Delete" => 0xffff,
        "Home" => 0xff50,
        "ArrowLeft" => 0xff51,
        "ArrowUp" => 0xff52,
        "ArrowRight" => 0xff53,
        "ArrowDown" => 0xff54,
        "PageUp" => 0xff55,
        "PageDown" => 0xff56,
        "End" => 0xff57,
        "Shift" => SHIFT,
        "Control" => CONTROL,
        "Alt" => ALT,
        _ => return None,
    })
}

/// Whether `sym` may go down while Control is held: editing, copying inside the page, and moving by words. The rest are the
/// browser's (a new window, print, save, the address of a page's source).
///
/// With Shift too only selecting, redo and a paste without its look: Control, Shift and C is the browser's own tools.
fn with_control(sym: u32, shift: bool) -> bool {
    let letters: &[u8] = if shift { b"vz" } else { b"acvxyz" };
    match sym {
        SHIFT | CONTROL => true,
        // Not page up and page down: they change the browser's tab.
        0xff50..=0xff54 | 0xff57 => true,
        0xff08 | 0xffff | 0xff0d => !shift,
        _ => u8::try_from(sym).is_ok_and(|c| letters.contains(&c.to_ascii_lowercase())),
    }
}

/// An X button for a DOM one.
fn button(b: u8) -> u8 {
    [1, 2, 3][usize::from(b.min(2))]
}

/// What the queue works for: X, or a stand-in in the tests.
trait Device {
    /// Makes ready for `input`. True: it needs [`LEARN`] before it is taken.
    fn learn(&mut self, input: &TvInput) -> Result<bool, Error>;
    fn take(&mut self, input: TvInput) -> Result<(), Error>;
    fn release(&mut self) -> Result<(), Error>;
}

/// The holder's input on its way to X, which has a thread of its own: a character that needs a new key takes a while, and
/// the server's next words must not wait for that. Letting go throws away what waits: it is a former holder's.
#[derive(Default)]
pub struct Queue {
    waiting: Mutex<Waiting>,
    changed: Condvar,
}

#[derive(Default)]
struct Waiting {
    inputs: VecDeque<TvInput>,
    release: bool,
    /// Counts the releases, so an input that was being made ready knows it is a former holder's.
    turn: u64,
    closed: bool,
    /// X has one now, or is opened.
    busy: bool,
}

impl Queue {
    /// Starts the thread, which opens X. It ends with [`Queue::close`], or by itself when X is gone.
    pub fn start() -> Arc<Queue> {
        Queue::with(Hands::open)
    }

    fn with<D: Device>(open: impl FnOnce() -> Result<D, Error> + Send + 'static) -> Arc<Queue> {
        let queue = Arc::new(Queue::default());
        queue.lock().busy = true;
        let q = queue.clone();
        std::thread::spawn(move || {
            let worked = open().and_then(|mut hands| q.work(&mut hands));
            if let Err(e) = worked {
                eprintln!("vesper-tv: the input ended: {e}");
            }
            q.close();
        });
        queue
    }

    fn lock(&self) -> MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn push(&self, inputs: Vec<TvInput>) {
        let mut w = self.lock();
        if w.inputs.len() + inputs.len() > WAITING {
            w.let_go();
        } else {
            w.inputs.extend(inputs);
        }
        self.changed.notify_all();
    }

    /// The person let go of everything, or lost the remote, or the page is another one. Nothing of before is given to X after this
    /// returns. False: X did not take the last one in time.
    pub fn release(&self) -> bool {
        let mut w = self.lock();
        w.let_go();
        self.changed.notify_all();
        let (w, _) = self
            .changed
            .wait_timeout_while(w, TAKES, |w| w.busy && !w.closed)
            .unwrap_or_else(PoisonError::into_inner);
        !w.busy
    }

    pub fn close(&self) {
        self.lock().closed = true;
        self.changed.notify_all();
    }

    pub fn closed(&self) -> bool {
        self.lock().closed
    }

    /// Has X do `f` without the lock, so nobody waits for X who does not want to.
    fn give<'a, T>(
        &'a self,
        mut w: MutexGuard<'a, Waiting>,
        f: impl FnOnce() -> Result<T, Error>,
    ) -> Result<(MutexGuard<'a, Waiting>, T), Error> {
        w.busy = true;
        drop(w);
        let done = f();
        let mut w = self.lock();
        w.busy = false;
        self.changed.notify_all();
        Ok((w, done?))
    }

    /// Takes input until it is closed.
    fn work(&self, hands: &mut impl Device) -> Result<(), Error> {
        let mut w = self.lock();
        w.busy = false;
        self.changed.notify_all();
        loop {
            if w.closed {
                drop(w);
                return hands.release();
            }
            if std::mem::take(&mut w.release) {
                (w, ()) = self.give(w, || hands.release())?;
                continue;
            }
            let Some(input) = w.inputs.pop_front() else {
                w = self.changed.wait(w).unwrap_or_else(PoisonError::into_inner);
                continue;
            };
            let turn = w.turn;
            let learnt;
            (w, learnt) = self.give(w, || hands.learn(&input))?;
            if learnt {
                (w, _) = self
                    .changed
                    .wait_timeout_while(w, LEARN, |w| w.turn == turn && !w.closed)
                    .unwrap_or_else(PoisonError::into_inner);
            }
            if w.turn == turn && !w.closed {
                (w, ()) = self.give(w, || hands.take(input))?;
            }
        }
    }
}

impl Waiting {
    fn let_go(&mut self) {
        self.inputs.clear();
        self.release = true;
        self.turn += 1;
    }
}

struct Hands {
    x: RustConnection,
    root: u32,
    /// Each keysym's key, and whether it needs Shift.
    keys: HashMap<u32, (u8, bool)>,
    /// Keys with nothing on them, lent to characters the layout does not have, in turn.
    spare: Vec<u8>,
    lent: usize,
    per_key: u8,
    /// What is down, by keysym: its key.
    down: HashMap<u32, u8>,
    buttons: Vec<u8>,
}

impl Hands {
    fn open() -> Result<Hands, Error> {
        let (x, n) = x11rb::connect(Some(DISPLAY))?;
        let root = x.setup().roots[n].root;
        let (min, max) = (x.setup().min_keycode, x.setup().max_keycode);
        let map = x.get_keyboard_mapping(min, max - min + 1)?.reply()?;
        let per_key = map.keysyms_per_keycode;
        let (mut keys, mut spare) = (HashMap::new(), vec![]);
        for (i, syms) in map.keysyms.chunks(usize::from(per_key)).enumerate() {
            let code = min + i as u8;
            // Not the first one: keycode 8 is no key at all to the browser (evdev's 0).
            if code > min && syms.iter().all(|s| *s == 0) {
                spare.push(code);
            }
            for (level, sym) in syms.iter().take(2).enumerate() {
                if *sym != 0 {
                    keys.entry(*sym).or_insert((code, level == 1));
                }
            }
        }
        let mut hands = Hands {
            x,
            root,
            keys,
            spare,
            lent: 0,
            per_key,
            down: HashMap::new(),
            buttons: vec![],
        };
        for c in LETTERS.chars() {
            let mut upper = c.to_uppercase();
            // "ß" has two letters as its capital: then the key has one level.
            let shifted = upper.next().filter(|_| upper.next().is_none());
            hands.lend(sym(c), sym(shifted.unwrap_or(c)))?;
        }
        hands.x.flush()?;
        Ok(hands)
    }

    /// Puts a character on a spare key, and what Shift makes of it.
    fn lend(&mut self, plain: u32, shifted: u32) -> Result<Option<u8>, Error> {
        if self.spare.is_empty() {
            return Ok(None);
        }
        let code = self.spare[self.lent % self.spare.len()];
        self.lent += 1;
        self.keys.retain(|_, (c, _)| *c != code);
        let syms: Vec<u32> = [plain, shifted]
            .into_iter()
            .cycle()
            .take(usize::from(self.per_key))
            .collect();
        self.x
            .change_keyboard_mapping(1, code, self.per_key, &syms)?;
        self.keys.insert(shifted, (code, true));
        self.keys.insert(plain, (code, false));
        Ok(Some(code))
    }

    fn fake(&self, kind: u8, detail: u8, at: (i16, i16)) -> Result<(), Error> {
        self.x
            .xtest_fake_input(kind, detail, 0, self.root, at.0, at.1, 0)?;
        Ok(())
    }

    fn tap(&self, code: u8) -> Result<(), Error> {
        self.fake(KEY_PRESS_EVENT, code, (0, 0))?;
        self.fake(KEY_RELEASE_EVENT, code, (0, 0))
    }

    /// Whether `sym` may not go down now.
    fn refused(&self, sym: u32) -> bool {
        // Alt is taken for `Nav` only: Alt+F4, Alt+D and the like are the browser's.
        sym == ALT || self.held(CONTROL) && !with_control(sym, self.held(SHIFT))
    }

    fn held(&self, sym: u32) -> bool {
        self.down.contains_key(&sym)
    }

    fn press(&mut self, sym: u32) -> Result<(), Error> {
        if self.refused(sym) {
            return Ok(());
        }
        // A key that is down goes on typing, so with Control or Shift added it could be a shortcut that is refused.
        if sym == CONTROL || sym == SHIFT {
            let control = sym == CONTROL || self.held(CONTROL);
            let shift = sym == SHIFT || self.held(SHIFT);
            let down: Vec<u32> = self.down.keys().copied().collect();
            for s in down {
                if control && !with_control(s, shift) {
                    self.lift(s)?;
                }
            }
        }
        // With Caps Lock on, Control and C comes as "C": it must not bring Shift with it.
        let sym = match u8::try_from(sym) {
            Ok(c) if self.held(CONTROL) && !self.held(SHIFT) => u32::from(c.to_ascii_lowercase()),
            _ => sym,
        };
        // None: no key left to lend it.
        let Some(&(code, wants_shift)) = self.keys.get(&sym) else {
            return Ok(());
        };
        // The person's own layout may put a character on another level than this one's: set Shift as this one needs it for
        // the press, then as the person holds it.
        let shift = self.keys.get(&SHIFT).map(|k| k.0).unwrap_or(0);
        let held = self.down.contains_key(&SHIFT);
        let letter = !(0xff00..=0xffff).contains(&sym) && shift != 0 && held != wants_shift;
        let kind = |down| {
            if down {
                KEY_PRESS_EVENT
            } else {
                KEY_RELEASE_EVENT
            }
        };
        if letter {
            self.fake(kind(wants_shift), shift, (0, 0))?;
        }
        self.fake(KEY_PRESS_EVENT, code, (0, 0))?;
        if letter {
            self.fake(kind(held), shift, (0, 0))?;
        }
        self.down.insert(sym, code);
        Ok(())
    }

    fn lift(&mut self, sym: u32) -> Result<(), Error> {
        // "A" goes down with Shift and may come up as "a", after Shift did.
        let other = u8::try_from(sym).ok().map(|c| {
            u32::from(if c.is_ascii_lowercase() {
                c.to_ascii_uppercase()
            } else {
                c.to_ascii_lowercase()
            })
        });
        for s in [Some(sym), other].into_iter().flatten() {
            if let Some(code) = self.down.remove(&s) {
                self.fake(KEY_RELEASE_EVENT, code, (0, 0))?;
            }
        }
        Ok(())
    }

    /// The browser's own shortcut for a button of the remote.
    fn nav(&mut self, to: TvNav) -> Result<(), Error> {
        self.release()?;
        let (hold, sym) = match to {
            TvNav::Back => (ALT, 0xff51),
            TvNav::Forward => (ALT, 0xff53),
            TvNav::Reload => (CONTROL, u32::from('r')),
            TvNav::ClosePage => (CONTROL, u32::from('w')),
        };
        if let (Some(hold), Some(key)) = (self.keys.get(&hold), self.keys.get(&sym)) {
            self.fake(KEY_PRESS_EVENT, hold.0, (0, 0))?;
            self.tap(key.0)?;
            self.fake(KEY_RELEASE_EVENT, hold.0, (0, 0))?;
        }
        Ok(())
    }
}

impl Device for Hands {
    /// A character the layout does not have gets a spare key.
    fn learn(&mut self, input: &TvInput) -> Result<bool, Error> {
        let TvInput::Key { key, down: true } = input else {
            return Ok(false);
        };
        let Some(sym) = keysym(key).filter(|_| input.valid()) else {
            return Ok(false);
        };
        if self.keys.contains_key(&sym) || self.refused(sym) || self.lend(sym, sym)?.is_none() {
            return Ok(false);
        }
        self.x.flush()?;
        Ok(true)
    }

    fn release(&mut self) -> Result<(), Error> {
        for (_, code) in std::mem::take(&mut self.down) {
            self.fake(KEY_RELEASE_EVENT, code, (0, 0))?;
        }
        for b in std::mem::take(&mut self.buttons) {
            self.fake(BUTTON_RELEASE_EVENT, b, (0, 0))?;
        }
        self.x.flush()?;
        Ok(())
    }

    fn take(&mut self, input: TvInput) -> Result<(), Error> {
        if !input.valid() {
            return Ok(());
        }
        match input {
            TvInput::Move { x, y } => {
                let at = |part: f32, size: u16| (part * f32::from(size - 1)).round() as i16;
                self.fake(MOTION_NOTIFY_EVENT, 0, (at(x, WIDTH), at(y, HEIGHT)))?;
            }
            TvInput::Button { button: b, down } => {
                let b = button(b);
                let held = self.buttons.contains(&b);
                if down && !held {
                    self.buttons.push(b);
                    self.fake(BUTTON_PRESS_EVENT, b, (0, 0))?;
                } else if !down && held {
                    self.buttons.retain(|h| *h != b);
                    self.fake(BUTTON_RELEASE_EVENT, b, (0, 0))?;
                }
            }
            TvInput::Wheel { dx, dy } => {
                // X's wheel is buttons: 4 up, 5 down, 6 left, 7 right.
                for (d, less, more) in [(dy, 4, 5), (dx, 6, 7)] {
                    for _ in 0..d.unsigned_abs() {
                        let b = if d < 0 { less } else { more };
                        self.fake(BUTTON_PRESS_EVENT, b, (0, 0))?;
                        self.fake(BUTTON_RELEASE_EVENT, b, (0, 0))?;
                    }
                }
            }
            TvInput::Key { key, down } => {
                if let Some(sym) = keysym(&key) {
                    if down {
                        self.press(sym)?;
                    } else {
                        self.lift(sym)?;
                    }
                }
            }
            TvInput::Nav { to } => self.nav(to)?,
        }
        self.x.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_have_keysyms() {
        assert_eq!(keysym("a"), Some(0x61));
        assert_eq!(keysym("é"), Some(0xe9));
        assert_eq!(keysym("€"), Some(0x0100_20ac));
        assert_eq!(keysym("Enter"), Some(0xff0d));
        for none in ["F12", "F5", "Meta", "ContextMenu", "BrowserHome", "", "\n"] {
            assert_eq!(keysym(none), None, "{none:?}");
        }
    }

    /// Every key is a new one, so each takes [`LEARN`]. Says what it was told.
    struct Slow(std::sync::mpsc::Sender<String>);

    impl Device for Slow {
        fn learn(&mut self, _: &TvInput) -> Result<bool, Error> {
            self.0.send("learn".into())?;
            Ok(true)
        }
        fn take(&mut self, input: TvInput) -> Result<(), Error> {
            if let TvInput::Key { key, .. } = input {
                self.0.send(key)?;
            }
            Ok(())
        }
        fn release(&mut self) -> Result<(), Error> {
            self.0.send("release".into())?;
            Ok(())
        }
    }

    fn key(key: &str) -> TvInput {
        TvInput::Key {
            key: key.into(),
            down: true,
        }
    }

    /// The remote is passed while a former holder's flood of rare characters waits, one of them half done: none of it gets
    /// through any more, and the new holder's first key comes right after.
    #[test]
    fn a_former_holders_input_is_thrown_away() {
        let q = Arc::new(Queue::default());
        let (tx, told) = std::sync::mpsc::channel();
        let queue = q.clone();
        let thread = std::thread::spawn(move || queue.work(&mut Slow(tx)).is_ok());
        let next = |n| told.iter().take(n).collect::<Vec<_>>();
        q.push(vec![key("old"); 200]);
        assert_eq!(next(3), ["learn", "old", "learn"]);
        q.release();
        q.push(vec![key("new")]);
        assert_eq!(next(3), ["release", "learn", "new"]);
        // Too much at once is let go of as well.
        q.push(vec![key("more"); WAITING + 1]);
        assert_eq!(next(1), ["release"]);
        q.close();
        assert_eq!(next(9), ["release"], "until it ended");
        assert!(thread.join().unwrap());
    }

    /// An X that was stopped: it never answers.
    struct Stopped;

    impl Device for Stopped {
        fn learn(&mut self, _: &TvInput) -> Result<bool, Error> {
            Ok(false)
        }
        fn take(&mut self, _: TvInput) -> Result<(), Error> {
            loop {
                std::thread::park();
            }
        }
        fn release(&mut self) -> Result<(), Error> {
            Ok(())
        }
    }

    /// What broke out of the browser can stop X. The agent, which ends all of it, is not held up: not while X is opened, and not with
    /// an input on its way.
    #[test]
    fn a_stopped_screen_does_not_stop_the_agent() {
        let (tx, done) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let opening = Queue::with(|| -> Result<Stopped, Error> {
                loop {
                    std::thread::park();
                }
            });
            opening.push(vec![key("a")]);
            let mut said = vec![opening.closed(), opening.release()];
            opening.close();
            let q = Queue::with(|| Ok(Stopped));
            assert!(q.release(), "one that works is let go of");
            q.push(vec![key("a")]);
            while !q.lock().busy {
                std::thread::yield_now();
            }
            q.push(vec![key("b")]);
            said.extend([q.closed(), q.release()]);
            q.close();
            tx.send(said).unwrap();
        });
        let said = done.recv_timeout(3 * TAKES).expect("the agent hangs");
        assert_eq!(said, [false; 4]);
    }

    #[test]
    fn control_keeps_to_editing() {
        for ok in ["c", "V", "ArrowLeft", "Backspace", "Shift"] {
            assert!(with_control(keysym(ok).unwrap(), false), "{ok}");
        }
        for ok in ["Z", "V", "ArrowLeft", "End", "Control"] {
            assert!(with_control(keysym(ok).unwrap(), true), "{ok}");
        }
        for no in [
            "n", "t", "w", "o", "s", "p", "u", "j", "h", "l", "r", "Tab", "+", "é",
        ] {
            assert!(!with_control(keysym(no).unwrap(), false), "{no}");
            assert!(!with_control(keysym(no).unwrap(), true), "{no}");
        }
        // The browser's tools and its other tabs, and "clear browsing data".
        for no in ["PageUp", "PageDown"] {
            assert!(!with_control(keysym(no).unwrap(), false), "{no}");
        }
        for no in ["C", "c", "A", "X", "Delete", "PageUp"] {
            assert!(!with_control(keysym(no).unwrap(), true), "{no}");
        }
    }
}
