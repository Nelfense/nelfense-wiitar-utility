//! Interface language: English by default, Turkish in the settings.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static TURKISH: AtomicBool = AtomicBool::new(false);

pub fn set_turkish(on: bool) {
    TURKISH.store(on, Relaxed);
}
pub fn turkish() -> bool {
    TURKISH.load(Relaxed)
}
/// Fixed text
pub fn t(en: &'static str, tr: &'static str) -> &'static str {
    if turkish() {
        tr
    } else {
        en
    }
}
/// Text with variables
#[macro_export]
macro_rules! tr {
    ($en:literal, $tr:literal $(, $a:expr)*) => {
        if $crate::lang::turkish() { format!($tr $(, $a)*) } else { format!($en $(, $a)*) }
    };
}
