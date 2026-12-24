#![windows_subsystem = "windows"]
mod tray_window;

fn main() {
    if std::env::args().nth(1).as_deref() == Some("--watch-dock") {
        use std::io::Read;
        let _ = std::io::stdin().read(&mut [0u8; 1]);
    }
    tray_window::restore();
}
