//! Dongle checks and driver switching for 200 Hz mode (WinUSB <-> Windows Bluetooth).
use crate::lang::t;
use crate::tr;
use crate::win::*;
use std::os::windows::process::CommandExt;
use std::ptr::{null, null_mut};
use std::time::Duration;
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::System::Shutdown::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const USB_DEVICE: GUID = GUID::from_u128(0xA5DCBF10_6530_11D2_901F_00C04FB951ED);
const USB_HUB: &str = "{f18a0e88-c30c-11d0-8815-00a0c906bed8}";
const WINUSB_CLASS: GUID = GUID::from_u128(0x88BAE032_5A81_49F0_BC3D_A4FF138216D6);
/// Interface of the "ADB Device" model in winusb.inf
pub const WINUSB_IFACE: GUID = GUID::from_u128(0xF72FE0D4_CBCB_407D_8814_9ED673D0DD6B);
/// Only the dongle tested on real hardware. Built-in Bluetooth radios are left out on purpose (they need a firmware upload).
const ID_PREFIX: &str = r"USB\VID_0A12&PID_0001\";

#[derive(Clone, PartialEq, Debug)]
pub enum Turbo {
    Unavailable(String),
    Off(String),
    On(String),
}

pub fn is_supported_id(id: &str) -> bool {
    id.len() < 200 && id.to_ascii_uppercase().starts_with(ID_PREFIX) && !id.contains('"')
}

pub fn state() -> Turbo {
    let Some((_, id)) = interfaces(&USB_DEVICE).into_iter().find(|(_, id)| is_supported_id(id)) else {
        return Turbo::Unavailable(t("No supported dongle found. For now only CSR8510 dongles (0A12:0001) are supported.", "Desteklenen bir dongle takılı değil. Şimdilik yalnızca CSR8510 (0A12:0001) destekleniyor.").into());
    };
    if service(&id).is_some_and(|s| s.eq_ignore_ascii_case("WINUSB")) {
        return Turbo::On(id);
    }
    match read_config(&id).and_then(|c| check_config(&c)) {
        Ok(()) => Turbo::Off(id),
        Err(e) => Turbo::Unavailable(e),
    }
}

fn devnode(id: &str) -> Option<u32> {
    let mut n = 0;
    (unsafe { CM_Locate_DevNodeW(&mut n, wide(id).as_ptr(), 0) } == CR_SUCCESS).then_some(n)
}

fn reg_prop(n: u32, prop: u32) -> Option<Vec<u8>> {
    let mut b = vec![0u8; 512];
    let mut len = 512;
    (unsafe { CM_Get_DevNode_Registry_PropertyW(n, prop, null_mut(), b.as_mut_ptr() as *mut _, &mut len, 0) } == CR_SUCCESS).then(|| {
        b.truncate(len as usize);
        b
    })
}

fn service(id: &str) -> Option<String> {
    let b = reg_prop(devnode(id)?, CM_DRP_SERVICE)?;
    Some(from_wide(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
}

/// 0 = running, -1 = not plugged in, -2 = not started, anything else is a Device Manager error code
fn problem(id: &str) -> i32 {
    let Some(n) = devnode(id) else { return -1 };
    let (mut st, mut pr) = (0, 0);
    if unsafe { CM_Get_DevNode_Status(&mut st, &mut pr, n, 0) } != CR_SUCCESS {
        -1
    } else if st & DN_HAS_PROBLEM != 0 {
        pr as i32
    } else if st & DN_STARTED != 0 {
        0
    } else {
        -2
    }
}

/// Reads the dongle's USB configuration through the hub, without touching the driver.
fn read_config(id: &str) -> Result<Vec<u8>, String> {
    let fail = || t("Could not read the dongle's details.", "Dongle bilgisi okunamadı.").to_string();
    let n = devnode(id).ok_or_else(fail)?;
    let port = reg_prop(n, CM_DRP_ADDRESS).filter(|b| b.len() == 4).ok_or_else(fail)?;
    let (mut p, mut pid) = (0, [0u16; 400]);
    unsafe {
        if CM_Get_Parent(&mut p, n, 0) != CR_SUCCESS || CM_Get_Device_IDW(p, pid.as_mut_ptr(), 400, 0) != CR_SUCCESS {
            return Err(fail());
        }
    }
    let hub = open(&format!(r"\\?\{}#{USB_HUB}", from_wide(&pid).replace('\\', "#")), GENERIC_WRITE, 0).map_err(|_| fail())?;
    let mut b = vec![0u8; 12 + 1024];
    b[..4].copy_from_slice(&port);
    b[4..12].copy_from_slice(&[0x80, 6, 0, 2, 0, 0, 0, 4]); // GET_DESCRIPTOR(CONFIGURATION), 1024 bytes
    let (len, mut got, ptr) = (b.len() as u32, 0, b.as_mut_ptr());
    if unsafe { DeviceIoControl(hub.0, 0x220410, ptr as *const _, len, ptr as *mut _, len, &mut got, null_mut()) } == 0 || got < 21 {
        return Err(fail());
    }
    b.truncate(got as usize);
    b.drain(..12);
    Ok(b)
}

/// WinUSB won't start the dongle unless the alternate settings run 0,1,2.. in order (cloned CSRs have 5 twice and no 6).
pub fn check_config(c: &[u8]) -> Result<(), String> {
    let mut alts: [Vec<u8>; 2] = Default::default();
    let (mut eps, mut cur, mut i) = (vec![], 0xFF, 0);
    while i + 2 <= c.len() && c[i] >= 2 && i + c[i] as usize <= c.len() {
        let d = &c[i..i + c[i] as usize];
        match d[1] {
            4 if d.len() >= 9 => {
                cur = d[2];
                if let Some(a) = alts.get_mut(cur as usize) {
                    a.push(d[3]);
                }
            }
            5 if d.len() >= 7 && cur == 0 => eps.push((d[2], d[3] & 3)),
            _ => {}
        }
        i += d.len();
    }
    if alts[0].is_empty() || ![(0x81, 3), (0x02, 2), (0x82, 2)].iter().all(|e| eps.contains(e)) {
        return Err(t("This dongle has an unexpected layout, so 200 Hz mode is not supported.", "Bu dongle beklenen Bluetooth düzeninde değil, 200 Hz modu desteklenmiyor.").into());
    }
    for a in &mut alts {
        a.sort();
        if a.iter().enumerate().any(|(i, &x)| i != x as usize) {
            return Err(t("This dongle is a faulty clone, so 200 Hz mode can't work with it. Normal mode works fine.", "Bu dongle hatalı üretilmiş bir klon, 200 Hz modu onunla çalışmıyor. Normal mod çalışır.").into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------- the part that runs as administrator

pub const OK: u32 = 0;
pub const REVERTED: u32 = 10;
pub const BROKEN: u32 = 11;

/// `NWU.exe --turbo-on <id> <lock>` or `--turbo-off <id>`; the exit code is one of the above.
/// When turning on it doesn't exit: it stays as a guard and restores the driver when the app closes for any reason.
pub fn elevated(action: &str, id: &str, lock: &str) -> u32 {
    if !is_supported_id(id) || problem(id) == -1 {
        return REVERTED;
    }
    let undo = |id: &str, good: u32| if revert(id) { good } else { BROKEN };
    if action != "--turbo-on" {
        return undo(id, OK);
    }
    if !lock.starts_with(LOCK_PREFIX) || read_config(id).and_then(|c| check_config(&c)).is_err() {
        return REVERTED;
    }
    let m = unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(lock).as_ptr()) };
    if m.is_null() {
        return REVERTED;
    }
    let m = Handle(m);
    if install(id).is_err() || !wait_started(id) {
        return undo(id, REVERTED);
    }
    let owned = id.to_string();
    if guard(&m, move || revert(&owned)) {
        OK
    } else {
        BROKEN
    }
}

const LOCK_PREFIX: &str = "Local\\NWU-";
type Undo = Box<dyn Fn() -> bool>;
thread_local! {
    static UNDO: std::cell::RefCell<Option<Undo>> = const { std::cell::RefCell::new(None) };
    static DONE: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

fn undo_once() -> bool {
    if DONE.get().is_none() {
        if let Some(f) = UNDO.take() {
            DONE.set(Some(f()));
        }
    }
    DONE.get().unwrap_or(false)
}

unsafe extern "system" fn guard_wnd(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    if m == WM_QUERYENDSESSION {
        // The computer is shutting down: give Bluetooth back first.
        ShutdownBlockReasonCreate(h, wide(t("Giving Bluetooth back to Windows", "Bluetooth Windows'a geri veriliyor")).as_ptr());
        undo_once();
        ShutdownBlockReasonDestroy(h);
        return 1;
    }
    DefWindowProcW(h, m, w, l)
}

/// `undo` runs once when the app releases the lock (closed, crashed, killed) or when Windows shuts down.
fn guard(lock: &Handle, undo: impl Fn() -> bool + 'static) -> bool {
    UNDO.set(Some(Box::new(undo)));
    DONE.set(None);
    unsafe {
        let h = CreateWindowExW(0, wide("STATIC").as_ptr(), wide("NWU guard").as_ptr(), WS_POPUP, 0, 0, 0, 0, null_mut(), null_mut(), null_mut(), null());
        if !h.is_null() {
            SetWindowLongPtrW(h, GWLP_WNDPROC, guard_wnd as *const () as isize);
        }
        while DONE.get().is_none() {
            // Released, abandoned or failed lock: undo in every case.
            if MsgWaitForMultipleObjects(1, &lock.0, 0, INFINITE, QS_ALLINPUT) != WAIT_OBJECT_0 + 1 {
                undo_once();
                break;
            }
            let mut m: MSG = std::mem::zeroed();
            while PeekMessageW(&mut m, null_mut(), 0, 0, PM_REMOVE) != 0 {
                DispatchMessageW(&m);
            }
        }
        if !h.is_null() {
            DestroyWindow(h);
        }
    }
    DONE.get().unwrap_or(false)
}

fn wait_started(id: &str) -> bool {
    (0..40).any(|_| {
        let ok = problem(id) == 0;
        if !ok {
            std::thread::sleep(Duration::from_millis(250));
        }
        ok
    })
}

fn revert(id: &str) -> bool {
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let pnp = |args: &[&str]| {
        let _ = std::process::Command::new(format!(r"{sys}\System32\pnputil.exe")).args(args).creation_flags(CREATE_NO_WINDOW).status();
    };
    pnp(&["/remove-device", id]);
    pnp(&["/scan-devices"]);
    wait_started(id) && service(id).is_some_and(|s| s.eq_ignore_ascii_case("BTHUSB"))
}

fn install(id: &str) -> Result<(), u32> {
    let chk = |ok: i32| if ok != 0 { Ok(()) } else { Err(last_error()) };
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    unsafe {
        let open = || -> Result<(HDEVINFO, SP_DEVINFO_DATA), u32> {
            let s = SetupDiCreateDeviceInfoList(null(), null_mut());
            if s as isize == -1 {
                return Err(last_error());
            }
            let mut d: SP_DEVINFO_DATA = std::mem::zeroed();
            d.cbSize = std::mem::size_of_val(&d) as u32;
            chk(SetupDiOpenDeviceInfoW(s, wide(id).as_ptr(), null_mut(), 0, &mut d))?;
            Ok((s, d))
        };
        let g = wide("{88bae032-5a81-49f0-bc3d-a4ff138216d6}");
        debug_assert_eq!(WINUSB_CLASS.data1, 0x88BAE032);
        let (s, mut d) = open()?;
        chk(SetupDiSetDeviceRegistryPropertyW(s, &mut d, SPDRP_CLASSGUID, g.as_ptr() as *const u8, g.len() as u32 * 2))?;
        SetupDiDestroyDeviceInfoList(s);
        let (s, mut d) = open()?;
        let mut p: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
        p.cbSize = std::mem::size_of_val(&p) as u32;
        chk(SetupDiGetDeviceInstallParamsW(s, &d, &mut p))?;
        p.Flags |= DI_ENUMSINGLEINF;
        p.FlagsEx |= DI_FLAGSEX_ALLOWEXCLUDEDDRVS;
        let inf = wide(&format!(r"{sys}\INF\winusb.inf"));
        p.DriverPath[..inf.len()].copy_from_slice(&inf);
        chk(SetupDiSetDeviceInstallParamsW(s, &d, &p))?;
        chk(SetupDiBuildDriverInfoList(s, &mut d, SPDIT_CLASSDRIVER))?;
        for i in 0.. {
            let mut v: SP_DRVINFO_DATA_V2_W = std::mem::zeroed();
            v.cbSize = std::mem::size_of_val(&v) as u32;
            chk(SetupDiEnumDriverInfoW(s, &d, SPDIT_CLASSDRIVER, i, &mut v))?;
            let (desc, prov) = (v.Description, v.ProviderName);
            if from_wide(&desc) == "ADB Device" && from_wide(&prov) == "Microsoft" {
                let mut reboot = 0;
                chk(DiInstallDevice(null_mut(), s, &d, &v, 0, &mut reboot))?;
                break;
            }
        }
        SetupDiDestroyDeviceInfoList(s);
    }
    Ok(())
}

fn result(code: u32) -> Result<(), String> {
    match code {
        OK => Ok(()),
        REVERTED => Err(t("200 Hz mode could not be turned on with this dongle. Normal Bluetooth is back.", "200 Hz modu bu dongle'da açılamadı. Normal Bluetooth'a geri dönüldü.").into()),
        _ => Err(t("The dongle did not switch back. Unplug it, plug it in again, then turn 200 Hz mode off once more.", "Dongle normale dönemedi. Çıkarıp tekrar tak, sonra 200 Hz modunu yeniden kapat.").into()),
    }
}

/// The elevated guard waiting in the background while 200 Hz mode is on. The lock must be released on the thread that took it.
pub struct Guard {
    proc: Handle,
    lock: Handle,
}

/// A lock anyone can open: the administrator prompt may have been approved with another account.
fn new_lock(name: &str) -> Option<Handle> {
    unsafe {
        let mut sd: SECURITY_DESCRIPTOR = std::mem::zeroed();
        let p = &mut sd as *mut _ as PSECURITY_DESCRIPTOR;
        if InitializeSecurityDescriptor(p, 1) == 0 || SetSecurityDescriptorDacl(p, 1, null(), 0) == 0 {
            return None;
        }
        let sa = SECURITY_ATTRIBUTES { nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: p, bInheritHandle: 0 };
        let h = CreateMutexW(&sa, 1, wide(name).as_ptr());
        (!h.is_null()).then(|| Handle(h))
    }
}

pub fn turn_on(id: &str) -> Result<Guard, String> {
    let name = format!("{LOCK_PREFIX}{}-{:?}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0));
    let lock = new_lock(&name).ok_or_else(|| result(REVERTED).unwrap_err())?;
    let proc = launch_elevated(&format!("--turbo-on \"{id}\" {name}"))?;
    let g = Guard { proc, lock };
    for _ in 0..900 {
        if unsafe { WaitForSingleObject(g.proc.0, 100) } == WAIT_OBJECT_0 {
            return Err(result(exit_code(&g.proc)).err().unwrap_or_else(|| result(REVERTED).unwrap_err()));
        }
        // The registered driver name isn't enough: Windows writes it first and restarts the dongle half a second later.
        // The interface only shows up once WinUSB is really running.
        if winusb_ready(id) {
            crate::log!("driver ready");
            return Ok(g);
        }
    }
    let _ = turn_off(Some(g), id);
    result(REVERTED).map(|_| unreachable!())
}

fn winusb_ready(id: &str) -> bool {
    problem(id) == 0 && interfaces(&WINUSB_IFACE).iter().any(|(_, x)| x.eq_ignore_ascii_case(id))
}

/// If there is a guard, turns it off without asking for permission again.
pub fn turn_off(g: Option<Guard>, id: &str) -> Result<(), String> {
    if let Some(g) = g {
        unsafe { ReleaseMutex(g.lock.0) };
        if unsafe { WaitForSingleObject(g.proc.0, 60_000) } == WAIT_OBJECT_0 && exit_code(&g.proc) == OK {
            return Ok(());
        }
    }
    match state() {
        Turbo::Off(_) => Ok(()),
        _ => result(run_elevated(&format!("--turbo-off \"{id}\""))?),
    }
}

fn exit_code(p: &Handle) -> u32 {
    let mut code = BROKEN;
    unsafe { GetExitCodeProcess(p.0, &mut code) };
    code
}

/// Starts our own exe as administrator.
fn launch_elevated(args: &str) -> Result<Handle, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let (verb, file, args) = (wide("runas"), wide(&exe.to_string_lossy()), wide(args));
    unsafe {
        let mut e: SHELLEXECUTEINFOW = std::mem::zeroed();
        e.cbSize = std::mem::size_of_val(&e) as u32;
        e.fMask = SEE_MASK_NOCLOSEPROCESS;
        e.lpVerb = verb.as_ptr();
        e.lpFile = file.as_ptr();
        e.lpParameters = args.as_ptr();
        if ShellExecuteExW(&mut e) == 0 {
            return Err(if last_error() == ERROR_CANCELLED {
                t("Windows permission was not given, so nothing changed.", "Yönetici izni verilmedi, hiçbir şey değişmedi.").into()
            } else {
                tr!("Could not ask for Windows permission (error {}).", "Yönetici izni istenemedi (hata {}).", last_error())
            });
        }
        Ok(Handle(e.hProcess))
    }
}

/// Starts it, waits for it to finish and returns the exit code.
pub fn run_elevated(args: &str) -> Result<u32, String> {
    let h = launch_elevated(args)?;
    if unsafe { WaitForSingleObject(h.0, 90_000) } != WAIT_OBJECT_0 {
        return Err(t("Windows took too long. Restart the computer and try again.", "Windows işlemi çok uzun sürdü. Bilgisayarı yeniden başlatıp tekrar dene.").into());
    }
    Ok(exit_code(&h))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(alts: &[u8]) -> Vec<u8> {
        let mut v = vec![9, 2, 0, 0, 2, 1, 0, 0xC0, 50, 9, 4, 0, 0, 3, 0xE0, 1, 1, 0];
        for (ep, ty) in [(0x81, 3), (2, 2), (0x82, 2)] {
            v.extend([7, 5, ep, ty, 64, 0, 1]);
        }
        for &a in alts {
            v.extend([9, 4, 1, a, 2, 0xE0, 1, 1, 0, 7, 5, 3, 1, 9, 0, 1, 7, 5, 0x83, 1, 9, 0, 1]);
        }
        v
    }

    #[test]
    fn rejects_clone_accepts_genuine() {
        assert!(check_config(&table(&[0, 1, 2, 3, 4, 5])).is_ok());
        assert!(check_config(&table(&[0, 1, 2, 3, 4, 5, 5])).unwrap_err().contains("clone"));
        assert!(check_config(&[]).is_err());
        assert!(check_config(&[9, 4, 0]).is_err());
        assert!(check_config(&[0; 64]).is_err());
    }

    #[test]
    fn only_known_dongles() {
        assert!(is_supported_id(r"USB\VID_0A12&PID_0001\6&2A873658&0&8"));
        assert!(!is_supported_id(r"USB\VID_8087&PID_0026\5&1&0&14"));
        assert!(!is_supported_id("USB\\VID_0A12&PID_0001\\6\" --x"));
    }

    /// If the app crashes (the lock's owner dies) or Windows shuts down, the driver must be restored exactly once.
    #[test]
    fn guard_always_restores_driver() {
        use std::sync::atomic::{AtomicU32, Ordering::SeqCst};
        use std::sync::Arc;
        for shutdown in [false, true] {
            let name = format!("{LOCK_PREFIX}test-{}-{shutdown}", std::process::id());
            let (tx, rx) = std::sync::mpsc::channel::<()>();
            let (ready_tx, ready) = std::sync::mpsc::channel();
            let n2 = name.clone();
            let owner = std::thread::spawn(move || {
                let l = new_lock(&n2).unwrap();
                ready_tx.send(()).unwrap();
                let _ = rx.recv();
                std::mem::forget(l); // die without releasing it
            });
            ready.recv().unwrap();
            let n = Arc::new(AtomicU32::new(0));
            let n3 = n.clone();
            let g = std::thread::spawn(move || {
                let m = Handle(unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(&name).as_ptr()) });
                assert!(!m.0.is_null());
                guard(&m, move || {
                    n3.fetch_add(1, SeqCst);
                    true
                })
            });
            std::thread::sleep(Duration::from_millis(300));
            assert_eq!(n.load(SeqCst), 0, "restored too early");
            if shutdown {
                let h = unsafe { FindWindowW(null(), wide("NWU guard").as_ptr()) };
                assert!(!h.is_null());
                assert_eq!(unsafe { SendMessageW(h, WM_QUERYENDSESSION, 0, 0) }, 1);
                unsafe { PostMessageW(h, WM_NULL, 0, 0) };
            } else {
                tx.send(()).unwrap();
                owner.join().unwrap();
            }
            assert!(g.join().unwrap());
            assert_eq!(n.load(SeqCst), 1);
        }
    }
}
