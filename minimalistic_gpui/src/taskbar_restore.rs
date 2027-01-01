#![windows_subsystem = "windows"]
mod tray_window;
mod update_apply;

fn main() {
    let mut args = std::env::args_os().skip(1);
    match args.next().as_deref().and_then(|s| s.to_str()) {
        Some("--apply-update") => {
            let rest: Vec<_> = args.collect();
            update_apply::run(&rest);
            return;
        }
        Some("--watch-dock") => {
            use std::io::Read;
            let _ = std::io::stdin().read(&mut [0u8; 1]);
        }
        _ => {}
    }
    tray_window::restore();
}
