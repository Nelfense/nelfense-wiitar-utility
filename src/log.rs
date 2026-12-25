//! Short log for troubleshooting: %APPDATA%\NWU\log.txt (never sent anywhere).
use std::io::Write;
use std::sync::Mutex;

static FILE: Mutex<Option<std::fs::File>> = Mutex::new(None);

/// The child process appends to the same file.
pub fn attach() {
    if let Some(p) = crate::config::path() {
        *FILE.lock().unwrap() = std::fs::OpenOptions::new().append(true).open(p.with_file_name("log.txt")).ok();
    }
}

pub fn start() {
    let Some(p) = crate::config::path().map(|p| p.with_file_name("log.txt")) else { return };
    let _ = std::fs::create_dir_all(p.parent().unwrap());
    if std::fs::metadata(&p).is_ok_and(|m| m.len() > 300_000) {
        let _ = std::fs::rename(&p, p.with_file_name("log-old.txt"));
    }
    *FILE.lock().unwrap() = std::fs::OpenOptions::new().create(true).append(true).open(p).ok();
    write(&format!("==== {} {}", crate::NAME, env!("CARGO_PKG_VERSION")));
}

pub fn write(s: &str) {
    if let Some(f) = &mut *FILE.lock().unwrap() {
        let t = unsafe {
            let mut t = std::mem::zeroed();
            windows_sys::Win32::System::SystemInformation::GetLocalTime(&mut t);
            t
        };
        let _ = writeln!(f, "{:02}-{:02} {:02}:{:02}:{:02}.{:03} {s}", t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds);
    }
}

#[macro_export]
macro_rules! log {
    ($($a:tt)*) => { $crate::log::write(&format!($($a)*)) };
}
