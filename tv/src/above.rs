//! Windows that stay above the page: a video that a tab put in a small window of its own (picture-in-picture). Chromium goes on
//! playing it, with its sound, whatever tab is in front, and has no switch against it. So the page's program closes each one,
//! from outside: the page cannot refuse, as it could a script (ADR 0024).

use x11rb::connection::Connection;
use x11rb::protocol::xproto::{
    Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, Window,
};
use x11rb::rust_connection::RustConnection;

use crate::DISPLAY;

type Error = Box<dyn std::error::Error>;

pub struct Above {
    x: RustConnection,
    root: Window,
    state: Atom,
    above: Atom,
    protocols: Atom,
    delete: Atom,
}

impl Above {
    pub fn open() -> Result<Above, Error> {
        let (x, n) = x11rb::connect(Some(DISPLAY))?;
        let root = x.setup().roots[n].root;
        let atom = |name: &str| -> Result<Atom, Error> {
            Ok(x.intern_atom(false, name.as_bytes())?.reply()?.atom)
        };
        let (state, above) = (atom("_NET_WM_STATE")?, atom("_NET_WM_STATE_ABOVE")?);
        let (protocols, delete) = (atom("WM_PROTOCOLS")?, atom("WM_DELETE_WINDOW")?);
        Ok(Above {
            x,
            root,
            state,
            above,
            protocols,
            delete,
        })
    }

    /// Asks Chromium to close each of them, as a click on its own button would. Whether there was one.
    pub fn close(&self) -> Result<bool, Error> {
        let mut any = false;
        for w in self.x.query_tree(self.root)?.reply()?.children {
            // One that is gone already has no state.
            let state = self
                .x
                .get_property(false, w, self.state, AtomEnum::ATOM, 0, 32)?
                .reply();
            let stays = state.is_ok_and(|s| {
                s.value32()
                    .is_some_and(|mut atoms| atoms.any(|a| a == self.above))
            });
            if stays {
                any = true;
                let data = [self.delete, x11rb::CURRENT_TIME, 0, 0, 0];
                let bye = ClientMessageEvent::new(32, w, self.protocols, data);
                self.x.send_event(false, w, EventMask::NO_EVENT, bye)?;
            }
        }
        self.x.flush()?;
        Ok(any)
    }
}
