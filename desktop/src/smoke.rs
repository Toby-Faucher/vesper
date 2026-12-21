//! `vesper-desktop --smoke`: starts nothing visible, checks what a fresh machine must have, prints one line for each
//! check, and exits with 0 when none failed. CI runs it on the Windows build, and a friend can run it when the app
//! does not start (`Vesper.exe --smoke`, then read the log, see `logfile`).
//!
//! It checks that the log folder can be written, that the sound system lists its devices, that Opus and RNNoise run,
//! and that the settings folder is known. It does not open a window or a microphone, so a machine with no sound
//! card or no graphics card passes it; that is not a check of the window or of a call.

use std::path::Path;

/// Whether this launch is a smoke run.
pub fn requested() -> bool {
    std::env::args().any(|a| a == "--smoke")
}

/// One check: its name, and its result as a short sentence (an error is a sentence too).
type Check = (&'static str, Result<String, String>);

fn logs(dir: Option<&Path>) -> Result<String, String> {
    let dir = dir.ok_or("no local data folder")?;
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let probe = dir.join("smoke.tmp");
    std::fs::write(&probe, b"ok").map_err(|e| e.to_string())?;
    std::fs::remove_file(&probe).map_err(|e| e.to_string())?;
    Ok(format!("writable, {}", dir.display()))
}

fn devices() -> Result<String, String> {
    // A panic in a sound driver is a failed check, not a crash of the check.
    let (input, output) = std::panic::catch_unwind(crate::voice::device_names)
        .map_err(|_| "listing the devices panicked".to_string())?;
    Ok(format!("{} input, {} output", input.len(), output.len()))
}

fn opus() -> Result<String, String> {
    let mut e = opus::Encoder::new(48_000, opus::Channels::Mono, opus::Application::Voip)
        .map_err(|e| e.to_string())?;
    let mut out = [0u8; 1275];
    let n = e
        .encode_float(&[0.0f32; 960], &mut out)
        .map_err(|e| e.to_string())?;
    Ok(format!("encoded 20 ms into {n} bytes"))
}

fn rnnoise() -> Result<String, String> {
    let mut f = crate::voice::denoise::rnnoise(&[])?;
    let frame = vec![0.0f32; vesper_dsp::HOP];
    f.process(&frame)?;
    Ok("one frame".into())
}

fn settings() -> Result<String, String> {
    let p = crate::settings::path().ok_or("no config folder")?;
    Ok(p.display().to_string())
}

/// Runs the checks, logs and prints them, and returns the exit code: 0, or 1 when one failed.
pub fn run() -> i32 {
    // Nobody can click a dialog in CI: a panic here ends the run with its message in the log.
    crate::fatal::quiet();
    let dir = crate::logfile::dir();
    if let Some(d) = &dir {
        crate::logfile::start(d);
    }
    let checks: Vec<Check> = vec![
        ("log folder", logs(dir.as_deref())),
        ("sound devices", devices()),
        ("opus", opus()),
        ("rnnoise", rnnoise()),
        ("settings file", settings()),
    ];
    let mut failed = 0;
    for (name, r) in &checks {
        let line = match r {
            Ok(s) => format!("smoke {name}: ok, {s}"),
            Err(e) => {
                failed += 1;
                format!("smoke {name}: FAILED, {e}")
            }
        };
        log::info!(target: "vesper::smoke", "{line}");
        println!("{line}");
    }
    log::logger().flush();
    i32::from(failed > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checks_that_need_no_hardware_pass() {
        assert!(opus().unwrap().starts_with("encoded 20 ms into "));
        assert_eq!(rnnoise().unwrap(), "one frame");
        let dir = tempfile::tempdir().unwrap();
        assert!(logs(Some(dir.path())).unwrap().starts_with("writable, "));
        assert_eq!(logs(None).unwrap_err(), "no local data folder");
    }
}
