//! The Linux backend: `pactl`, which talks to PulseAudio and to PipeWire's pulse server alike. Each app's stream is a
//! sink input; its volume is set per channel in pactl's raw steps (65536 is 100 %).
//!
//! `pactl -f json` needs pactl 16 or newer (2022). The parsing is plain functions, tested on every platform.

use std::process::Command;

use serde_json::Value;

use super::{Backend, Stream};

/// pactl's 100 %.
const NORM: f32 = 65536.0;

/// Runs `pactl`.
pub struct Pactl;

impl Backend for Pactl {
    fn streams(&mut self) -> Result<Vec<Stream>, String> {
        let out = Command::new("pactl")
            .args(["-f", "json", "list", "sink-inputs"])
            .env("LC_ALL", "C")
            .output()
            .map_err(|e| match e.kind() {
                std::io::ErrorKind::NotFound => {
                    "Lowering other apps needs pactl (PulseAudio or PipeWire's pulse tools)."
                        .to_string()
                }
                _ => format!("pactl did not run: {e}"),
            })?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(if err.contains("-f") || err.contains("format") {
                "Lowering other apps needs pactl 16 or newer.".into()
            } else {
                format!("pactl failed: {}", err.trim())
            });
        }
        parse(&out.stdout)
    }

    fn set(&mut self, key: &str, volume: &[f32]) -> Result<(), String> {
        let out = Command::new("pactl")
            .args(set_args(key, volume))
            .output()
            .map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
        }
    }
}

/// `set-sink-input-volume <index> <raw>...`, one raw volume per channel.
pub fn set_args(key: &str, volume: &[f32]) -> Vec<String> {
    ["set-sink-input-volume".to_string(), key.to_string()]
        .into_iter()
        .chain(
            volume
                .iter()
                .map(|v| ((v.max(0.0) * NORM).round() as u32).to_string()),
        )
        .collect()
}

/// The streams in `pactl -f json list sink-inputs`. A stream it cannot read is skipped.
pub fn parse(json: &[u8]) -> Result<Vec<Stream>, String> {
    let v: Value =
        serde_json::from_slice(json).map_err(|e| format!("pactl's list is not JSON: {e}"))?;
    let list = v.as_array().ok_or("pactl's list is not a list")?;
    Ok(list.iter().filter_map(stream).collect())
}

fn stream(v: &Value) -> Option<Stream> {
    let key = v.get("index")?.as_u64()?.to_string();
    let props = v.get("properties");
    let prop = |name: &str| props.and_then(|p| p.get(name)).and_then(Value::as_str);
    let pid = prop("application.process.id")
        .and_then(|p| p.parse().ok())
        .unwrap_or(0);
    let app = prop("application.process.binary")
        .or_else(|| prop("application.name"))
        .or_else(|| prop("media.name"))
        .unwrap_or("")
        .to_string();
    // The channels in their order: serde_json's map sorts the volume object's keys, the channel map does not.
    let vol = v.get("volume")?.as_object()?;
    let names: Vec<&str> = v
        .get("channel_map")
        .and_then(Value::as_str)
        .map(|m| m.split(',').map(str::trim).collect())
        .unwrap_or_default();
    let raw = |c: &Value| c.get("value").and_then(Value::as_u64);
    let volume: Vec<f32> = if !names.is_empty() && names.iter().all(|n| vol.contains_key(*n)) {
        names
            .iter()
            .map(|n| raw(&vol[*n]))
            .collect::<Option<Vec<u64>>>()?
    } else {
        vol.values().map(raw).collect::<Option<Vec<u64>>>()?
    }
    .into_iter()
    .map(|r| r as f32 / NORM)
    .collect();
    if volume.is_empty() {
        return None;
    }
    Some(Stream {
        key,
        app: format!("pactl:{app}"),
        pid,
        volume,
    })
}
