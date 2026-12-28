//! The app's settings: a small JSON file in the OS config dir. It holds no secrets (the session is in the keyring).
//! Values are clamped on load like the web's `clampSettings`, so a hand-edited or old file cannot break a call.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::voice::share::{FPS, Size, preset};

/// What runs on the microphone before Opus. The web's modes are `deepfilter`, `rnnoise`, `browser` and `off`; the
/// desktop has no browser filter, so its light mode is the web's noise gate on the raw microphone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Denoise {
    #[default]
    DeepFilter,
    Rnnoise,
    Gate,
    Off,
}

/// Who speaking lowers the other apps on this computer (Settings > Voice > Other apps).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DuckWhen {
    /// Someone else in the call.
    #[default]
    Others,
    /// Me.
    Me,
    /// Anyone.
    Both,
}

/// How much lower the other apps play, in percent.
pub const DUCK_AMOUNT: (u32, u32) = (20, 80);
/// The longest fade down and back up, in ms.
pub const DUCK_DOWN_MAX: u32 = 2_000;
pub const DUCK_UP_MAX: u32 = 5_000;

/// The share bitrate's range in kbps, the server's (`web/src/lib/share/ceiling.ts`).
pub const MIN_KBPS: u32 = 500;
pub const MAX_KBPS: u32 = 30_000;
/// How the share panel lays out the screens (the web's `vesper.shareLayout`). An unknown value reads as Grid.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShareLayout {
    Focus,
    Dock,
    #[default]
    #[serde(other)]
    Grid,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub denoise: Denoise,
    /// Echo cancellation on the microphone.
    pub echo_cancel: bool,
    /// Push to talk; otherwise the mic sends whenever it is not muted (voice activity).
    pub push_to_talk: bool,
    /// A `device_query` key name, like `V`, `F13` or `Grave`.
    pub ptt_key: String,
    /// "You are muted" when the mic hears speech while muted by hand (`voice::mix::MutedSpeech`).
    pub muted_notice: bool,
    /// 32 to 510, 64 like the web's default.
    pub bitrate_kbps: u32,
    /// The level marker, -100 to 0 dBFS (the web's `vad.thresholdDb`): the noise gate opens above it.
    pub gate_db: i32,
    /// Lower the other apps on this computer while someone speaks in the call (`duck`), off by default: how much in
    /// percent, who speaking does it, and how long fading down and back up take in ms.
    pub duck: bool,
    pub duck_amount: u32,
    pub duck_when: DuckWhen,
    pub duck_down_ms: u32,
    pub duck_up_ms: u32,
    /// Device names; `None` or a name that is gone means the system default.
    pub input_device: Option<String>,
    pub output_device: Option<String>,
    pub start_with_computer: bool,
    /// Ask GitHub for a newer release (`update.rs`). Release builds only.
    pub check_updates: bool,
    /// Each person's volume, 0 to 400 percent, by user id. Applied whenever they are in a call.
    pub volumes: HashMap<String, f32>,
    /// The sidebar is hidden (the web keeps this in localStorage).
    pub sidebar_collapsed: bool,
    /// The call bar is the small pill (the web's `vesper.callbar`).
    pub call_small: bool,
    /// Settings > Appearance, on this device only like the web's `vesper.scheme`: `dark`, `light` or `system`. An old
    /// file's `style` (Persona, Cozy, BBS, Aurora were removed) is an unknown key: ignored on load, dropped on save.
    pub scheme: String,
    /// Settings > Notifications: the ring of a DM call, and its volume, 0 to 100 (the web's `vesper.notify`).
    pub ring: bool,
    pub volume: u32,
    /// Soundboard clips, for you: 0 to 100 (the web's `vesper.clipVolume`).
    pub clip_volume: u32,
    /// The share dialog's last choice, as the web's `vesper.share`: Sharp (else Smooth), the frame rate, the size and
    /// the bitrate (none: the preset's).
    pub share_fps: u32,
    pub share_kbps: Option<u32>,
    pub share_sharp: bool,
    pub share_size: Size,
    /// Share the sound too, where the system can.
    pub share_sound: bool,
    /// 2 since the presets (v2.4); a file without it is older, and `clamped` moves its share choice to the preset.
    #[serde(default)]
    pub share_version: u32,
    /// The share panel's layout, on this device only like the web's.
    pub share_layout: ShareLayout,
    /// Settings > Notifications: a system notification for a mention, and for a direct message or a DM call.
    pub notify_mentions: bool,
    pub notify_dms: bool,
    /// Global keys that mute and deafen during a call, `device_query` names like `ptt_key`; `None` is no key.
    pub mute_key: Option<String>,
    pub deafen_key: Option<String>,
    /// Settings > App: a start with the computer opens in the tray, and what the window's close button does.
    pub start_in_tray: bool,
    pub on_close: OnClose,
    /// The window's place and size when it last moved, restored at the next start.
    pub window: Option<SavedWindow>,
    /// The emoji picked last (in the composer or as a reaction), most recent first, on this device like the web's
    /// `vesper.emoji.recent`. The picker's Recent tab shows them; before any pick it shows QUICK (`emoji_sets`).
    pub recent_emoji: Vec<String>,
}

/// What the window's close button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OnClose {
    /// Always to the tray.
    Tray,
    /// Always quit, ending a call.
    Quit,
    /// Quit, but a call keeps going with the window in the tray (how it always worked).
    #[default]
    #[serde(other)]
    Call,
}

impl OnClose {
    /// Whether the close button takes the window to the tray; else it quits.
    pub fn to_tray(self, in_call: bool) -> bool {
        match self {
            OnClose::Tray => true,
            OnClose::Quit => false,
            OnClose::Call => in_call,
        }
    }
}

/// The window's bounds in global screen pixels, the restored size when it is maximized.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct SavedWindow {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub maximized: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            denoise: Denoise::DeepFilter,
            echo_cancel: true,
            push_to_talk: false,
            // Not Space as on the web: a global Space would open the mic on every jump in a game.
            ptt_key: "Grave".into(),
            muted_notice: true,
            bitrate_kbps: 64,
            gate_db: -50,
            duck: false,
            duck_amount: 50,
            duck_when: DuckWhen::Others,
            duck_down_ms: 150,
            duck_up_ms: 800,
            input_device: None,
            output_device: None,
            start_with_computer: false,
            check_updates: true,
            volumes: HashMap::new(),
            sidebar_collapsed: false,
            call_small: false,
            scheme: "dark".into(),
            ring: true,
            volume: 50,
            clip_volume: 60,
            share_fps: 15,
            share_kbps: None,
            share_sharp: true,
            share_size: Size::P1440,
            share_sound: true,
            share_version: 2,
            share_layout: ShareLayout::Grid,
            // On, unlike the web: a desktop app needs no permission prompt first.
            notify_mentions: true,
            notify_dms: true,
            mute_key: None,
            deafen_key: None,
            start_in_tray: false,
            on_close: OnClose::Call,
            window: None,
            recent_emoji: vec![],
        }
    }
}

impl Settings {
    pub fn clamped(mut self) -> Settings {
        self.bitrate_kbps = self.bitrate_kbps.clamp(32, 510);
        self.gate_db = self.gate_db.clamp(-100, 0);
        self.volume = self.volume.min(100);
        self.duck_amount = self.duck_amount.clamp(DUCK_AMOUNT.0, DUCK_AMOUNT.1);
        self.duck_down_ms = self.duck_down_ms.min(DUCK_DOWN_MAX);
        self.duck_up_ms = self.duck_up_ms.min(DUCK_UP_MAX);
        let (fps, size) = preset(self.share_sharp);
        if self.share_version < 2 {
            // From before the presets, as the web's `loadShareSettings`: the bitrate was the old suggestion (made for
            // 60 fps at up to 1080p), and Sharp's frame rate nearly always the old default of 60.
            if self.share_sharp {
                self.share_fps = u32::from(fps);
            }
            (self.share_kbps, self.share_size, self.share_version) = (None, size, 2);
        }
        if !FPS.iter().any(|&f| u32::from(f) == self.share_fps) {
            self.share_fps = u32::from(fps);
        }
        self.share_kbps = self
            .share_kbps
            .filter(|k| (MIN_KBPS..=MAX_KBPS).contains(k));
        if crate::voice::ptt::parse_key(&self.ptt_key).is_none() {
            self.ptt_key = Settings::default().ptt_key;
        }
        for k in [&mut self.mute_key, &mut self.deafen_key] {
            *k = k
                .take()
                .filter(|k| crate::voice::ptt::parse_key(k).is_some());
        }
        self.window = self.window.filter(|w| {
            [w.x, w.y, w.w, w.h].iter().all(|v| v.is_finite()) && w.w >= 200. && w.h >= 200.
        });
        crate::emoji_sets::clean_recent(&mut self.recent_emoji);
        let max = crate::voice::mix::MAX_VOLUME;
        self.volumes.retain(|_, v| v.is_finite());
        self.volumes
            .values_mut()
            .for_each(|v| *v = v.clamp(0.0, max));
        self
    }

    /// The settings file, or defaults when it is missing. A value this build cannot read (a newer build's mode, a
    /// typo) falls back on its own, keeping the rest. A file that is not JSON at all is kept as `settings.json.bad`.
    pub fn load(path: &Path) -> Settings {
        let Ok(bytes) = std::fs::read(path) else {
            return Settings::default();
        };
        let Ok(Value::Object(mut file)) = serde_json::from_slice::<Value>(&bytes) else {
            let _ = std::fs::write(path.with_extension("json.bad"), &bytes);
            return Settings::default();
        };
        if let Some(Value::Object(v)) = file.get_mut("volumes") {
            v.retain(|_, n| n.is_number());
        }
        let Ok(Value::Object(mut s)) = serde_json::to_value(Settings::default()) else {
            unreachable!("settings are a JSON object");
        };
        s.insert("share_version".into(), 0.into()); // a file without it is from before the presets
        for (k, v) in file {
            let old = s.insert(k.clone(), v);
            if serde_json::from_value::<Settings>(Value::Object(s.clone())).is_err() {
                match old {
                    Some(o) => s.insert(k, o),
                    None => s.remove(&k),
                };
            }
        }
        serde_json::from_value::<Settings>(Value::Object(s))
            .unwrap_or_default()
            .clamped()
    }

    /// Written to a temporary file and renamed over the old one, so a crash mid-write never leaves half a file.
    pub fn save(&self, path: &Path) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(self).expect("settings are JSON");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)
            .and_then(|()| std::fs::rename(&tmp, path))
            .map_err(|e| e.to_string())
    }
}

/// `<config dir>/Vesper/settings.json`: `%APPDATA%` on Windows, `~/Library/Application Support` on macOS,
/// `$XDG_CONFIG_HOME` on Linux.
pub fn path() -> Option<PathBuf> {
    Some(dirs::config_dir()?.join("Vesper").join("settings.json"))
}

/// The argument a start with the computer passes when it should open in the tray.
pub const IN_TRAY: &str = "--in-tray";

/// Turns starting with the computer on or off: the Run key on Windows, a login item on macOS, an autostart entry on
/// Linux (`~/.config/autostart`). `in_tray` adds `--in-tray` to it. The error is a sentence for the user.
pub fn set_start_with_computer(on: bool, in_tray: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let launch = auto_launch::AutoLaunchBuilder::new()
        .set_app_name("Vesper")
        .set_app_path(&exe.to_string_lossy())
        .set_args(if in_tray { &[IN_TRAY][..] } else { &[] })
        .build()
        .map_err(|e| format!("Could not set start with the computer: {e}"))?;
    let r = if on {
        launch.enable()
    } else if launch.is_enabled().unwrap_or(true) {
        launch.disable()
    } else {
        Ok(())
    };
    r.map_err(|e| format!("Could not set start with the computer: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_share_choice_from_before_the_presets_moves_to_its_preset() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("settings.json");
        let load = |json: &str| {
            std::fs::write(&p, json).unwrap();
            let s = Settings::load(&p);
            (
                s.share_sharp,
                s.share_fps,
                s.share_kbps,
                s.share_size,
                s.share_version,
            )
        };
        // Sharp at the old default of 60 fps and the old suggestion: the Sharp preset.
        let old = r#"{"share_fps": 60, "share_kbps": 8000, "share_sharp": true}"#;
        assert_eq!(load(old), (true, 15, None, Size::P1440, 2));
        // Smooth keeps its frame rate; the size and bitrate are the preset's.
        let old = r#"{"share_fps": 30, "share_kbps": 9000, "share_sharp": false}"#;
        assert_eq!(load(old), (false, 30, None, Size::P1080, 2));
        // A new file keeps its own choice.
        let new = r#"{"share_fps": 5, "share_kbps": 3000, "share_sharp": true, "share_size": "full", "share_version": 2}"#;
        assert_eq!(load(new), (true, 5, Some(3000), Size::Full, 2));
        let bad =
            r#"{"share_fps": 45, "share_sharp": false, "share_size": "4k", "share_version": 2}"#;
        assert_eq!(
            load(bad),
            (false, 60, None, Size::P1440, 2),
            "bad values: the preset's"
        );
    }

    #[test]
    fn round_trip_defaults_and_clamps() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a").join("settings.json");
        assert_eq!(Settings::load(&p), Settings::default(), "missing file");
        let s = Settings {
            denoise: Denoise::Gate,
            echo_cancel: false,
            push_to_talk: true,
            ptt_key: "F13".into(),
            muted_notice: false,
            bitrate_kbps: 96,
            gate_db: -42,
            duck: true,
            duck_amount: 70,
            duck_when: DuckWhen::Both,
            duck_down_ms: 0,
            duck_up_ms: 1_500,
            input_device: Some("USB mic".into()),
            output_device: None,
            start_with_computer: true,
            check_updates: false,
            volumes: HashMap::from([("0123456789abcdef0123456789abcdef".into(), 250.0)]),
            sidebar_collapsed: true,
            call_small: true,
            scheme: "system".into(),
            ring: false,
            volume: 30,
            clip_volume: 35,
            share_fps: 30,
            share_kbps: Some(4_000),
            share_sharp: false,
            share_size: Size::Full,
            share_sound: false,
            share_version: 2,
            share_layout: ShareLayout::Dock,
            notify_mentions: false,
            notify_dms: false,
            mute_key: Some("F14".into()),
            deafen_key: Some("F15".into()),
            start_in_tray: true,
            on_close: OnClose::Tray,
            window: Some(SavedWindow {
                x: -1900.,
                y: 40.,
                w: 1200.,
                h: 800.,
                maximized: true,
            }),
            recent_emoji: vec!["🎉".into(), ":sambruh:".into()],
        };
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p), s);

        std::fs::write(
            &p,
            r#"{"bitrate_kbps": 9000, "ptt_key": "Nope", "denoise": "off", "volumes": {"a": 900, "b": -5}, "share_fps": 45, "share_kbps": 90000, "recent_emoji": ["", "🙂", "🙂"]}"#,
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!(
            (s.bitrate_kbps, s.ptt_key.as_str(), s.denoise),
            (510, "Grave", Denoise::Off)
        );
        assert_eq!(
            (s.volumes["a"], s.volumes["b"]),
            (400.0, 0.0),
            "volumes clamped"
        );
        assert!(s.echo_cancel, "on when the file does not say");
        assert_eq!(s.recent_emoji, ["🙂"], "no blanks or repeats");
        assert_eq!(
            (s.share_fps, s.share_kbps, s.share_size),
            (15, None, Size::P1440),
            "share settings clamped"
        );

        // Every mode is saved by its name; files from before RNNoise keep their mode.
        for (name, d) in [
            ("deepfilter", Denoise::DeepFilter),
            ("rnnoise", Denoise::Rnnoise),
            ("gate", Denoise::Gate),
            ("off", Denoise::Off),
        ] {
            let s = Settings {
                denoise: d,
                ..Settings::default()
            };
            s.save(&p).unwrap();
            assert!(
                std::fs::read_to_string(&p)
                    .unwrap()
                    .contains(&format!(r#""denoise": "{name}""#))
            );
            assert_eq!(Settings::load(&p), s);
        }

        // An old file's style is ignored: the look is Vesper with the scheme it had.
        std::fs::write(&p, r#"{"style": "cozy", "scheme": "light"}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!(s.scheme, "light");
        s.save(&p).unwrap();
        assert!(!std::fs::read_to_string(&p).unwrap().contains("style"));

        // One value this build cannot read falls back alone; the rest, volumes too, stay.
        std::fs::write(
            &p,
            r#"{"denoise": "future", "bitrate_kbps": -1, "push_to_talk": true, "volumes": {"a": 50, "b": "x"}}"#,
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!(
            (s.denoise, s.bitrate_kbps, s.push_to_talk),
            (Denoise::DeepFilter, 64, true)
        );
        assert_eq!(s.volumes, HashMap::from([("a".into(), 50.0)]));

        // Ducking: off unless the file says so, and its numbers kept in range.
        std::fs::write(
            &p,
            r#"{"duck": true, "duck_amount": 95, "duck_when": "me", "duck_down_ms": 9000, "duck_up_ms": 9000}"#,
        )
        .unwrap();
        let s = Settings::load(&p);
        assert!(!Settings::default().duck, "off by default");
        assert_eq!(
            (
                s.duck,
                s.duck_amount,
                s.duck_when,
                s.duck_down_ms,
                s.duck_up_ms
            ),
            (true, 80, DuckWhen::Me, DUCK_DOWN_MAX, DUCK_UP_MAX)
        );
        std::fs::write(&p, r#"{"duck_amount": 5, "duck_when": "later"}"#).unwrap();
        let s = Settings::load(&p);
        assert_eq!((s.duck_amount, s.duck_when), (20, DuckWhen::Others));

        // Keys that are not keys go, a window too small to use is forgotten, an unknown close choice is the default.
        std::fs::write(
            &p,
            r#"{"mute_key": "Nope", "deafen_key": "F2", "window": {"x": 0, "y": 0, "w": 50, "h": 50, "maximized": false}, "on_close": "later"}"#,
        )
        .unwrap();
        let s = Settings::load(&p);
        assert_eq!((s.mute_key, s.deafen_key.as_deref()), (None, Some("F2")));
        assert_eq!((s.window, s.on_close), (None, OnClose::Call));

        std::fs::write(&p, "not json").unwrap();
        assert_eq!(Settings::load(&p), Settings::default());
        assert_eq!(
            std::fs::read_to_string(p.with_extension("json.bad")).unwrap(),
            "not json",
            "kept for the user"
        );
        Settings::default().save(&p).unwrap();
        assert!(!p.with_extension("json.tmp").exists());
    }

    #[test]
    fn close_goes_to_the_tray_when_the_setting_says() {
        let to = |c: OnClose| (c.to_tray(false), c.to_tray(true));
        assert_eq!(to(OnClose::Tray), (true, true));
        assert_eq!(to(OnClose::Quit), (false, false));
        assert_eq!(to(OnClose::Call), (false, true));
    }
}
