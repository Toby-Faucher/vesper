// A release build on Windows is a GUI app: no console window behind it.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

fn main() {
    // `--smoke`: checks a fresh machine and exits, before the single-instance check and any window.
    if vesper_desktop::smoke::requested() {
        std::process::exit(vesper_desktop::smoke::run());
    }
    if std::env::args().any(|a| a == "--help" || a == "-h") {
        print!("{}", vesper_desktop::single::HELP);
        return;
    }
    // A key bind's command (`--toggle-mute`): the running app does it, and this exits.
    if let Some(act) = vesper_desktop::single::act_arg() {
        std::process::exit(vesper_desktop::single::send_act(act));
    }
    vesper_desktop::ui::run();
}
