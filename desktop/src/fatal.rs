//! A fatal error the user can see. A release build on Windows has no console, so a panic or a window that will not
//! open (no usable graphics driver, say) used to end the app with nothing on screen. [`show`] puts the message and the
//! log's place in a dialog. It is made with PowerShell's message box, so it needs no window system of ours and no
//! `unsafe`; on other systems the message goes to the log and to stderr only.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

static QUIET: AtomicBool = AtomicBool::new(false);

/// No dialog from now on: `--smoke` runs where nobody could click it.
pub fn quiet() {
    QUIET.store(true, Ordering::Relaxed);
}

/// The longest message shown: a panic message can hold a whole debug dump.
const MAX: usize = 400;

/// What the dialog says: the first line of `what`, cut at [`MAX`] characters, and where the log is.
pub fn text(what: &str, log_dir: Option<&Path>) -> String {
    let first = what.lines().next().unwrap_or("").trim();
    let mut shown: String = first.chars().take(MAX).collect();
    if first.chars().count() > MAX {
        shown.push_str("...");
    }
    let mut out = format!("Vesper stopped.\n\n{shown}");
    if let Some(d) = log_dir {
        out.push_str(&format!(
            "\n\nMore is in the log file:\n{}",
            d.join("vesper.log").display()
        ));
    }
    out
}

/// Logs `what` as an error and shows it in a dialog, which returns when the user closes it.
pub fn show(what: &str) {
    log::error!(target: "vesper::fatal", "{}", what.lines().next().unwrap_or(""));
    log::logger().flush();
    if QUIET.load(Ordering::Relaxed) {
        return;
    }
    let message = text(what, crate::logfile::dir().as_deref());
    dialog(&message);
}

#[cfg(windows)]
fn dialog(message: &str) {
    use std::os::windows::process::CommandExt;
    /// No console window for the PowerShell process.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // The text goes in an environment variable, so no quoting of it can break the script.
    let script = "Add-Type -AssemblyName PresentationFramework; \
        [void][System.Windows.MessageBox]::Show($env:VESPER_ERROR, 'Vesper', 'OK', 'Error')";
    let _ = std::process::Command::new("powershell.exe")
        .args(["-NoProfile", "-NonInteractive", "-Command", script])
        .env("VESPER_ERROR", message)
        .creation_flags(CREATE_NO_WINDOW)
        .status();
}

#[cfg(not(windows))]
fn dialog(message: &str) {
    eprintln!("{message}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_first_line_and_names_the_log() {
        let t = text("it broke\nat src/x.rs:1", Some(Path::new("/logs")));
        assert!(t.starts_with("Vesper stopped.\n\nit broke"));
        assert!(!t.contains("src/x.rs"));
        assert!(t.ends_with("vesper.log"));
        assert!(!text("x", None).contains("log file"));
    }

    #[test]
    fn cuts_a_long_line_on_a_character() {
        let t = text(&"é".repeat(MAX + 50), None);
        assert!(t.ends_with("..."));
        assert_eq!(t.matches('é').count(), MAX);
    }
}
