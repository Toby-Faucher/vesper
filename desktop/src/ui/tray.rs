//! The tray icon: Show, Mute, Deafen, Quit, a dot for unread and a slash for muted. `tray-icon` (Tauri). On Windows it needs a message loop on the thread
//! that made it: GPUI's main thread runs one (`GetMessageW` for every window of the thread), so the icon is made
//! there. On macOS it must be made on the main thread once the app runs, which is where `Application::run` calls
//! us. On Linux it uses KSNI (StatusNotifierItem over D-Bus, on its own thread), so it needs no GTK; a desktop
//! without a tray host shows no icon.
//!
//! Menu clicks come on `tray-icon`'s own thread and are passed to the UI thread through a channel.

use std::cell::RefCell;

use gpui::{AnyWindowHandle, App, AppContext, AsyncApp, WeakEntity};
use tokio::sync::mpsc::unbounded_channel;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};
#[cfg(target_os = "linux")]
use tray_icon::{MouseButton, TrayIconEvent};

use super::Vesper;
use crate::model::Model;

/// The app icon (package/icons, made from the web's icon-512.png), a 64 pixel PNG.
pub const PNG: &[u8] = include_bytes!("../../package/icons/64.png");

/// The app icon's pixels: RGBA and its width.
fn pixels() -> Option<(Vec<u8>, u32)> {
    let img = image::load_from_memory(PNG).ok()?.into_rgba8();
    let w = img.width();
    Some((img.into_raw(), w))
}

/// The icon with a red dot at its top right, for unread mentions and DMs. The dot is drawn over `rgba`, a square
/// RGBA picture `n` pixels wide, with a dark ring so it reads on light and dark bars.
fn with_dot(rgba: Vec<u8>, n: u32) -> Vec<u8> {
    let r = n as f32 / 4.0;
    dot(rgba, n, r, (n as f32 - r - 0.5, r - 0.5))
}

/// The dot alone, filling a clear square `n` pixels wide: the taskbar's overlay on Windows.
pub fn badge(n: u32) -> Vec<u8> {
    let r = n as f32 / 2.0;
    dot(vec![0; (n * n * 4) as usize], n, r, (r - 0.5, r - 0.5))
}

/// Draws a dot of radius `r` centred on `(cx, cy)` over `rgba`, a square RGBA picture `n` pixels wide.
fn dot(mut rgba: Vec<u8>, n: u32, r: f32, (cx, cy): (f32, f32)) -> Vec<u8> {
    for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i as u32 % n) as f32 - cx, (i as u32 / n) as f32 - cy);
        let d = (x * x + y * y).sqrt();
        let cover = (r - d).clamp(0.0, 1.0);
        if cover == 0.0 {
            continue;
        }
        let red = (r - 2.0 - d).clamp(0.0, 1.0);
        let mix = |a: f32, b: f32| (b + (a - b) * red) as u8;
        px[..3].copy_from_slice(&[mix(239.0, 24.0), mix(68.0, 24.0), mix(68.0, 27.0)]);
        px[3] = px[3].max((cover * 255.0) as u8);
    }
    rgba
}

/// A red slash from the bottom left to the top right, with a dark edge, over `rgba` (as [`dot`]): the mic is muted.
fn with_slash(mut rgba: Vec<u8>, n: u32) -> Vec<u8> {
    let half = n as f32 / 12.0;
    for (i, px) in rgba.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let (x, y) = ((i as u32 % n) as f32, (i as u32 / n) as f32);
        let d = (x + y - (n - 1) as f32).abs() / std::f32::consts::SQRT_2;
        if d > half * 1.8 {
            continue;
        }
        let c = if d <= half {
            [239, 68, 68]
        } else {
            [24, 24, 27]
        };
        px[..3].copy_from_slice(&c);
        px[3] = 255;
    }
    rgba
}

/// What the tray shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Look {
    pub unread: bool,
    /// In a call: only then do mute and deafen do anything.
    pub call: bool,
    pub muted: bool,
    pub deafened: bool,
    /// Who rings.
    pub caller: Option<String>,
}

impl Look {
    fn tooltip(&self) -> String {
        match (&self.caller, self.call, self.deafened, self.muted) {
            (Some(who), ..) => format!("Vesper: {who} is calling"),
            (None, true, true, _) => "Vesper: in a call, deafened".into(),
            (None, true, false, true) => "Vesper: in a call, muted".into(),
            (None, true, false, false) => "Vesper: in a call".into(),
            _ => "Vesper".into(),
        }
    }

    /// The names of the mute and deafen items. Deafened counts as muted, as in the call bar: Unmute lifts both.
    fn items(&self) -> [&'static str; 2] {
        let silent = self.call && (self.muted || self.deafened);
        [
            if silent { "Unmute" } else { "Mute" },
            if self.call && self.deafened {
                "Undeafen"
            } else {
                "Deafen"
            },
        ]
    }

    /// The dot and the slash.
    fn marks(&self) -> (bool, bool) {
        (self.unread, self.call && (self.muted || self.deafened))
    }

    fn icon(&self) -> Option<Icon> {
        let (mut rgba, n) = pixels()?;
        let (dot, slash) = self.marks();
        if slash {
            rgba = with_slash(rgba, n);
        }
        if dot {
            rgba = with_dot(rgba, n);
        }
        Icon::from_rgba(rgba, n, n).ok()
    }
}

/// The tray icon, its mute and deafen items, and what they show now.
pub struct Tray {
    icon: TrayIcon,
    items: [MenuItem; 2],
    shown: RefCell<Look>,
}

impl Tray {
    /// Shows `look`; does nothing when it is what shows already.
    pub fn show(&self, look: Look) {
        let was = self.shown.replace(look.clone());
        if was == look {
            return;
        }
        if was.marks() != look.marks() {
            let _ = self.icon.set_icon(look.icon());
        }
        if was.tooltip() != look.tooltip() {
            let _ = self.icon.set_tooltip(Some(look.tooltip()));
        }
        for (item, name) in self.items.iter().zip(look.items()) {
            if item.text() != name {
                item.set_text(name);
            }
            if item.is_enabled() != look.call {
                item.set_enabled(look.call);
            }
        }
    }
}

/// Whether a tray can be missing (Linux: it is a part of the bar or the desktop shell).
pub const NEEDS_HOST: bool = cfg!(target_os = "linux");
/// How long a start in the tray waits for one to come up.
pub const HOST_WAIT: std::time::Duration = std::time::Duration::from_secs(20);

/// Whether something shows tray icons now. Asked on the session bus, for half a second at most.
#[cfg(target_os = "linux")]
pub fn has_host() -> bool {
    let ask = async {
        let conn = zbus::Connection::session().await?;
        let watcher = zbus::Proxy::new(
            &conn,
            "org.kde.StatusNotifierWatcher",
            "/StatusNotifierWatcher",
            "org.kde.StatusNotifierWatcher",
        )
        .await?;
        watcher
            .get_property::<bool>("IsStatusNotifierHostRegistered")
            .await
    };
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(zbus::block_on(ask).unwrap_or(false));
    });
    rx.recv_timeout(std::time::Duration::from_millis(500))
        .unwrap_or(false)
}

#[cfg(not(target_os = "linux"))]
pub fn has_host() -> bool {
    true
}

/// The activation token the tray's host gave with this click, for Wayland. Only inside a click's handler.
fn click_token() -> Option<String> {
    #[cfg(target_os = "linux")]
    return ksni::current_xdg_activation_token().filter(|t| !t.is_empty());
    #[cfg(not(target_os = "linux"))]
    None
}

/// Makes the tray icon and handles its menu. `None` when the system has no tray; the app works without it.
pub fn start(cx: &mut App, view: WeakEntity<Vesper>, window: AnyWindowHandle) -> Option<Tray> {
    let look = Look::default();
    let [mute, deafen] = look.items();
    let items = [
        MenuItem::with_id("mute", mute, false, None),
        MenuItem::with_id("deafen", deafen, false, None),
    ];
    let menu = Menu::new();
    menu.append_items(&[
        &MenuItem::with_id("show", "Show Vesper", true, None),
        &items[0],
        &items[1],
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("quit", "Quit", true, None),
    ])
    .ok()?;
    let icon = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_tooltip(look.tooltip())
        .with_icon(look.icon()?)
        .build()
        .ok()?;

    let (tx, mut rx) = unbounded_channel();
    // A left click on the icon shows the window. On Windows and macOS it opens the menu.
    #[cfg(target_os = "linux")]
    {
        let tx = tx.clone();
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                ..
            } = e
            {
                let _ = tx.send(("show".to_string(), click_token()));
            }
        }));
    }
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        let _ = tx.send((e.id.0, click_token()));
    }));
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Some((id, token)) = rx.recv().await {
            let _ = match id.as_str() {
                "show" => cx.update_window(window, |_, window, cx| {
                    match token {
                        Some(t) => window.activate_window_with_token(t),
                        None => window.activate_window(),
                    }
                    cx.activate(true);
                }),
                "mute" => view.update(cx, |v, cx| v.act(Model::toggle_mute, cx)),
                "deafen" => view.update(cx, |v, cx| v.act(Model::toggle_deafen, cx)),
                "quit" => cx.update(|cx| cx.quit()),
                _ => Ok(()),
            };
        }
    })
    .detach();
    Some(Tray {
        icon,
        items,
        shown: RefCell::new(look),
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_app_icon_decodes() {
        assert!(super::Look::default().icon().is_some());
    }

    #[test]
    fn the_dot_is_red_at_the_top_right_and_leaves_the_rest() {
        let n = 32;
        let rgba = super::with_dot(vec![0u8; (n * n * 4) as usize], n);
        let at = |x: u32, y: u32| &rgba[((y * n + x) * 4) as usize..][..4];
        assert_eq!(at(24, 7), [239, 68, 68, 255], "red in the middle");
        assert_eq!(at(31, 7)[..3], [24, 24, 27], "a dark rim");
        assert_eq!(at(4, 28), [0, 0, 0, 0], "the rest is left alone");
    }

    #[test]
    fn the_badge_is_a_red_dot_on_a_clear_square() {
        let rgba = super::badge(32);
        let at = |x: u32, y: u32| &rgba[((y * 32 + x) * 4) as usize..][..4];
        assert_eq!(at(16, 16), [239, 68, 68, 255], "red in the middle");
        assert_eq!(at(31, 16)[..3], [24, 24, 27], "a dark rim");
        assert_eq!(at(0, 0), [0, 0, 0, 0], "clear corners");
    }

    #[test]
    fn the_slash_crosses_the_icon_and_leaves_the_corners() {
        let n = 32;
        let rgba = super::with_slash(vec![0u8; (n * n * 4) as usize], n);
        let at = |x: u32, y: u32| &rgba[((y * n + x) * 4) as usize..][..4];
        assert_eq!(at(2, 29), [239, 68, 68, 255], "bottom left");
        assert_eq!(at(29, 2), [239, 68, 68, 255], "top right");
        assert_eq!(at(2, 2), [0, 0, 0, 0]);
        assert_eq!(at(29, 29), [0, 0, 0, 0]);
    }

    #[test]
    fn the_tray_says_muted_only_in_a_call() {
        use super::Look;
        let mut l = Look {
            muted: true,
            ..Look::default()
        };
        assert_eq!((l.tooltip().as_str(), l.marks().1), ("Vesper", false));
        assert_eq!(l.items(), ["Mute", "Deafen"]);
        l.call = true;
        assert_eq!(l.tooltip(), "Vesper: in a call, muted");
        assert_eq!((l.items(), l.marks().1), (["Unmute", "Deafen"], true));
        (l.muted, l.deafened) = (false, true);
        assert_eq!(l.tooltip(), "Vesper: in a call, deafened");
        assert_eq!((l.items(), l.marks().1), (["Unmute", "Undeafen"], true));
        l.caller = Some("Bob".into());
        assert_eq!(l.tooltip(), "Vesper: Bob is calling");
    }
}
