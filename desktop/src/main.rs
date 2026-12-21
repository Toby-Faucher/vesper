// A release build on Windows is a GUI app: no console window behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    // `--smoke`: checks a fresh machine and exits, before the single-instance check and any window.
    if vesper_desktop::smoke::requested() {
        std::process::exit(vesper_desktop::smoke::run());
    }
    vesper_desktop::ui::run();
}
