//! The virtual Xbox controller driver (ViGEmBus, BSD-3, signed by Microsoft) ships inside the exe.
use crate::driver::{run_elevated, OK};
use crate::output::xbox_available;
use crate::win::*;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;

const FILES: [(&str, &[u8]); 3] = [
    ("vigembus.inf", include_bytes!("../vigembus/vigembus.inf")),
    ("ViGEmBus.cat", include_bytes!("../vigembus/ViGEmBus.cat")),
    ("ViGEmBus.sys", include_bytes!("../vigembus/ViGEmBus.sys")),
];
const HWID: &str = r"Nefarius\ViGEmBus\Gen1";
const SYSTEM_CLASS: GUID = GUID::from_u128(0x4D36E97D_E325_11CE_BFC1_08002BE10318);

pub fn request() -> Result<(), String> {
    if xbox_available() {
        return Ok(());
    }
    match run_elevated("--install-xbox")? {
        OK if ready() => Ok(()),
        _ => Err(crate::lang::t("The virtual controller could not be set up. Keyboard mode still works.", "Sanal kontrolcü kurulamadı. Klavye modu çalışmaya devam ediyor.").into()),
    }
}

fn ready() -> bool {
    (0..40).any(|_| {
        let ok = xbox_available();
        if !ok {
            std::thread::sleep(Duration::from_millis(250));
        }
        ok
    })
}

/// Runs as administrator.
pub fn install() -> bool {
    if xbox_available() {
        return true;
    }
    // A folder only administrators can write to; Windows also checks the signature.
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let dir = std::path::PathBuf::from(sys).join("Temp").join(format!("wiitar-{}", std::process::id()));
    if std::fs::create_dir(&dir).is_err() {
        return false;
    }
    let ok = FILES.iter().all(|(n, b)| std::fs::write(dir.join(n), b).is_ok()) && unsafe { add_device(&dir.join(FILES[0].0).to_string_lossy()) } && ready();
    let _ = std::fs::remove_dir_all(&dir);
    ok
}

unsafe fn hwid_of(set: HDEVINFO, d: &SP_DEVINFO_DATA) -> String {
    let mut b = [0u16; 512];
    SetupDiGetDeviceRegistryPropertyW(set, d, SPDRP_HARDWAREID, null_mut(), b.as_mut_ptr() as *mut u8, 1022, null_mut());
    from_wide(&b)
}

unsafe fn new_info() -> SP_DEVINFO_DATA {
    let mut d: SP_DEVINFO_DATA = std::mem::zeroed();
    d.cbSize = std::mem::size_of::<SP_DEVINFO_DATA>() as u32;
    d
}

unsafe fn node_exists() -> bool {
    let set = SetupDiGetClassDevsW(null(), wide("ROOT").as_ptr(), null_mut(), DIGCF_ALLCLASSES | DIGCF_PRESENT);
    if set as isize == -1 {
        return false;
    }
    let mut d = new_info();
    let mut found = false;
    for i in 0.. {
        if SetupDiEnumDeviceInfo(set, i, &mut d) == 0 {
            break;
        }
        found |= hwid_of(set, &d).eq_ignore_ascii_case(HWID);
    }
    SetupDiDestroyDeviceInfoList(set);
    found
}

unsafe fn add_device(inf: &str) -> bool {
    let update = || {
        let mut reboot = 0;
        UpdateDriverForPlugAndPlayDevicesW(null_mut(), wide(HWID).as_ptr(), wide(inf).as_ptr(), INSTALLFLAG_FORCE, &mut reboot) != 0
    };
    if node_exists() {
        return update();
    }
    let set = SetupDiCreateDeviceInfoList(&SYSTEM_CLASS, null_mut());
    if set as isize == -1 {
        return false;
    }
    let mut d = new_info();
    let mut id: Vec<u16> = wide(HWID);
    id.push(0); // REG_MULTI_SZ
    let registered = SetupDiCreateDeviceInfoW(set, wide("System").as_ptr(), &SYSTEM_CLASS, null(), null_mut(), DICD_GENERATE_ID, &mut d) != 0
        && SetupDiSetDeviceRegistryPropertyW(set, &mut d, SPDRP_HARDWAREID, id.as_ptr() as *const u8, id.len() as u32 * 2) != 0
        && SetupDiCallClassInstaller(DIF_REGISTERDEVICE, set, &d) != 0;
    let ok = registered && update();
    if registered && !ok {
        SetupDiCallClassInstaller(DIF_REMOVE, set, &d); // don't leave a half-finished install behind
    }
    SetupDiDestroyDeviceInfoList(set);
    ok
}
