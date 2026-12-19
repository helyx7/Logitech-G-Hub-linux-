// Prevents an additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Before anything touches GTK: the daemon has no display.
    if std::env::args().any(|a| a == openghub_lib::daemon::FLAG) {
        openghub_lib::run_daemon()
    } else {
        openghub_lib::run()
    }
}
