#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod config;
mod driver;
mod engine;
mod guitar;
mod hci;
mod hid;
mod lang;
mod log;
mod output;
mod panda;
mod remotes;
mod ui;
mod vigem;
mod win;

use eframe::egui;

const NAME: &str = "Nelfense Wiitar Utility";

fn single_instance() -> bool {
    use windows_sys::Win32::{Foundation::*, System::Threading::CreateMutexW, UI::WindowsAndMessaging::*};
    // The handle stays open on purpose; Windows releases it when the program exits.
    unsafe { CreateMutexW(std::ptr::null(), 0, win::wide("Local\\NelfenseWiitarUtility").as_ptr()) };
    if win::last_error() != ERROR_ALREADY_EXISTS {
        return true;
    }
    // Already running: bring it to the front.
    unsafe {
        let h = FindWindowW(std::ptr::null(), win::wide(NAME).as_ptr());
        if !h.is_null() {
            ShowWindow(h, SW_RESTORE);
            SetForegroundWindow(h);
        }
    }
    false
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let arg = |i: usize| a.get(i).map(String::as_str).unwrap_or("");
    match arg(1) {
        "--turbo-on" | "--turbo-off" => std::process::exit(driver::elevated(arg(1), arg(2), arg(3)) as i32),
        "--install-xbox" => std::process::exit(if vigem::install() { driver::OK } else { driver::BROKEN } as i32),
        hid::FORGET_ARG => std::process::exit(hid::forget_worker(arg(2)) as i32),
        hid::PAIR_ARG => std::process::exit(hid::pair_worker() as i32),
        _ => {}
    }
    if !cfg!(feature = "demo") && !single_instance() {
        return;
    }
    if !cfg!(feature = "demo") {
        log::start();
    }
    let mut v = egui::ViewportBuilder::default().with_title(NAME).with_inner_size([860.0, 720.0]).with_min_inner_size([720.0, 520.0]);
    if let Ok(i) = image::load_from_memory(include_bytes!("../assets/icon.png")) {
        let i = i.to_rgba8();
        v = v.with_icon(egui::IconData { width: i.width(), height: i.height(), rgba: i.into_raw() });
    }
    let o = eframe::NativeOptions { viewport: v, ..Default::default() };
    let _ = eframe::run_native(NAME, o, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))));
}
