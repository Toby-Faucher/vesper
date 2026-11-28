//! The Windows backend: WASAPI audio sessions, the per-app sliders of the volume mixer, on every playback device.
//! Through the `wasapi` crate (vendored with a session volume wrapper, desktop/vendor/wasapi/PATCHED.txt), so this
//! crate has no unsafe code. COM lives on the ducking thread, which builds this backend.

use std::collections::HashMap;

use wasapi::{DeviceEnumerator, Direction, SimpleAudioVolume};

use super::{Backend, Stream};

pub struct Wasapi {
    devices: DeviceEnumerator,
    /// Each session's volume from the last `streams`, by instance id.
    volumes: HashMap<String, SimpleAudioVolume>,
}

impl Wasapi {
    pub fn new() -> Result<Wasapi, String> {
        // S_FALSE (already initialized) is fine too.
        let hr = wasapi::initialize_mta();
        if hr.is_err() {
            return Err(format!("COM did not start: {hr:?}"));
        }
        let devices = DeviceEnumerator::new().map_err(|e| e.to_string())?;
        Ok(Wasapi {
            devices,
            volumes: HashMap::new(),
        })
    }
}

impl Backend for Wasapi {
    fn streams(&mut self) -> Result<Vec<Stream>, String> {
        let list = self
            .devices
            .get_device_collection(Direction::Render)
            .map_err(|e| e.to_string())?;
        let mut out = vec![];
        self.volumes.clear();
        for device in &list {
            // A device that went away mid-list, or has no sessions, is skipped.
            let Ok(device) = device else { continue };
            let Ok(sessions) = device
                .get_iaudiosessionmanager()
                .and_then(|m| m.get_audiosessionenumerator())
            else {
                continue;
            };
            let n = sessions.get_count().unwrap_or(0);
            for i in 0..n {
                let Ok(s) = sessions.get_session(i) else {
                    continue;
                };
                let (Ok(pid), Ok(key), Ok(app), Ok(vol)) = (
                    s.get_process_id(),
                    s.get_session_instance_identifier(),
                    s.get_session_identifier(),
                    s.get_simpleaudiovolume(),
                ) else {
                    continue;
                };
                // Pid 0 is the system sounds session: left alone.
                if pid == 0 {
                    continue;
                }
                let Ok(level) = vol.get_master_volume() else {
                    continue;
                };
                out.push(Stream {
                    key: key.clone(),
                    app: format!("wasapi:{app}"),
                    pid,
                    volume: vec![level],
                });
                self.volumes.insert(key, vol);
            }
        }
        Ok(out)
    }

    fn set(&mut self, key: &str, volume: &[f32]) -> Result<(), String> {
        let v = self.volumes.get(key).ok_or("the session ended")?;
        let level = volume.first().copied().unwrap_or(1.0);
        v.set_master_volume(level).map_err(|e| e.to_string())
    }
}
