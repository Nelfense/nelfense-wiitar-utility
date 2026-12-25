//! Normal mode: HID over Windows' own Bluetooth.
use crate::engine::{Handler, Link};
use crate::lang::t;
use crate::tr;
use crate::win::*;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::Arc;
use std::time::{Duration, Instant};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::Bluetooth::*;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Devices::HumanInterfaceDevice::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::IO::DeviceIoControl;

pub struct HidLink {
    wr: Io,
    lost: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    th: Option<std::thread::JoinHandle<()>>,
}

pub struct Found {
    pub path: String,
    /// Bluetooth address (or the device id if it can't be found): used to remember the remote
    pub key: String,
    pub new_model: bool,
}

/// Takes the address out of `BTHENUM\\{..}_VID&..\\8&..&0&001A2B3C4D5E_C00000000`
fn address_in(id: &str) -> Option<String> {
    let a = id.rsplit('&').next()?.split('_').next()?;
    (a.len() == 12 && a.bytes().all(|b| b.is_ascii_hexdigit())).then(|| a.to_ascii_uppercase())
}

fn parent_id(id: &str) -> Option<String> {
    let (mut n, mut p, mut b) = (0, 0, [0u16; 400]);
    unsafe {
        (CM_Locate_DevNodeW(&mut n, wide(id).as_ptr(), 0) == CR_SUCCESS && CM_Get_Parent(&mut p, n, 0) == CR_SUCCESS && CM_Get_Device_IDW(p, b.as_mut_ptr(), 400, 0) == CR_SUCCESS)
            .then(|| from_wide(&b))
    }
}

pub fn list() -> Vec<Found> {
    let mut g = unsafe { std::mem::zeroed() };
    unsafe { HidD_GetHidGuid(&mut g) };
    let mut out = vec![];
    for (path, id) in interfaces(&g) {
        // Never open unrelated devices: a Wiimote path contains the vendor id (057E).
        if !path.to_ascii_lowercase().contains("057e") {
            continue;
        }
        let Ok(h) = open(&path, 0, 0) else { continue };
        let mut a: HIDD_ATTRIBUTES = unsafe { std::mem::zeroed() };
        a.Size = std::mem::size_of_val(&a) as u32;
        let ok = unsafe { HidD_GetAttributes(h.0, &mut a) } != 0;
        if ok && a.VendorID == 0x057E && matches!(a.ProductID, 0x0306 | 0x0330) {
            let key = parent_id(&id).and_then(|p| address_in(&p)).unwrap_or(id);
            out.push(Found { path, key, new_model: a.ProductID == 0x0330 });
        }
    }
    out
}

impl HidLink {
    pub fn open(path: &str, on: Handler) -> Result<Self, String> {
        let err = |e| match e {
            ERROR_SHARING_VIOLATION | ERROR_ACCESS_DENIED => t("Another program is using the remote. If WiitarThing is open, close it.", "Kumandayı başka bir program kullanıyor. WiitarThing açıksa kapat.").to_string(),
            e => tr!("Could not open the remote (error {})", "Kumanda açılamadı (hata {})", e),
        };
        let rd = Io::open(path, GENERIC_READ).map_err(err)?;
        let wr = Io::open(path, GENERIC_READ | GENERIC_WRITE).map_err(err)?;
        let (lost, stop) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicBool::new(false)));
        let (l, s) = (lost.clone(), stop.clone());
        let th = std::thread::spawn(move || {
            realtime_thread();
            let mut b = [0u8; 22];
            while !s.load(Relaxed) {
                match rd.read(&mut b, 250) {
                    Ok(Some(n)) if n > 0 => on(&b[..n]),
                    Ok(_) => {}
                    Err(_) => {
                        l.store(true, Relaxed);
                        return;
                    }
                }
            }
        });
        Ok(Self { wr, lost, stop, th: Some(th) })
    }
}

impl Link for HidLink {
    fn send(&self, d: &[u8]) -> Result<(), String> {
        let mut b = [0u8; 22];
        b[..d.len()].copy_from_slice(d);
        match self.wr.write(&b, 1000) {
            Ok(Some(_)) => Ok(()),
            Ok(None) => Err(t("The remote is not answering", "Kumanda yanıt vermiyor").into()),
            Err(e) => Err(tr!("Could not write to the remote (error {})", "Kumandaya yazılamadı (hata {})", e)),
        }
    }
    fn lost(&self) -> bool {
        self.lost.load(Relaxed)
    }
}

impl Drop for HidLink {
    fn drop(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.th.take() {
            let _ = t.join();
        }
    }
}

// ---------------------------------------------------------------- pairing

const HID_SERVICE: GUID = GUID::from_u128(0x00001124_0000_1000_8000_00805f9b34fb);
const IOCTL_DISCONNECT: u32 = 0x41000C;

fn radio() -> Option<Handle> {
    unsafe {
        let p = BLUETOOTH_FIND_RADIO_PARAMS { dwSize: std::mem::size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32 };
        let mut h = std::ptr::null_mut();
        let f = BluetoothFindFirstRadio(&p, &mut h);
        if f.is_null() {
            return None;
        }
        BluetoothFindRadioClose(f);
        Some(Handle(h))
    }
}

pub fn has_radio() -> bool {
    radio().is_some()
}

fn wiimotes(r: &Handle, inquiry: bool) -> Vec<BLUETOOTH_DEVICE_INFO> {
    let mut out = vec![];
    unsafe {
        let p = BLUETOOTH_DEVICE_SEARCH_PARAMS {
            dwSize: std::mem::size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
            fReturnAuthenticated: 1,
            fReturnRemembered: 1,
            fReturnUnknown: 1,
            fReturnConnected: 1,
            fIssueInquiry: inquiry as i32,
            cTimeoutMultiplier: 2,
            hRadio: r.0,
        };
        let mut d: BLUETOOTH_DEVICE_INFO = std::mem::zeroed();
        d.dwSize = std::mem::size_of_val(&d) as u32;
        let f = BluetoothFindFirstDevice(&p, &mut d);
        if f.is_null() {
            return out;
        }
        loop {
            let name = from_wide(&d.szName);
            // If the name hasn't been read yet, recognize it by device class (old model, -TR model)
            if name.starts_with("Nintendo RVL-CNT-01") || (name.is_empty() && matches!(d.ulClassofDevice, 0x002504 | 0x000508)) {
                out.push(d);
            }
            if BluetoothFindNextDevice(f, &mut d) == 0 {
                break;
            }
        }
        BluetoothFindDeviceClose(f);
    }
    out
}

// Missing from windows-sys (considered obsolete). The newer BluetoothAuthenticateDeviceEx must not be used here:
// it can hang forever with a Wiimote (seen on 2026-12-23). This one returns in ~5 s.
#[link(name = "bthprops")]
extern "system" {
    fn BluetoothAuthenticateDevice(parent: HWND, radio: HANDLE, d: *mut BLUETOOTH_DEVICE_INFO, pass: *const u16, len: u32) -> u32;
}

pub const PAIR_ARG: &str = "--pair";
const PAIR_SECS: u64 = 120;
const PAIRED: u32 = 0;
const NOT_FOUND: u32 = 1;
const REFUSED: u32 = 2;
const NO_RADIO: u32 = 3;

/// Pairing runs in a separate process: even if Windows' Bluetooth calls hang, the app never waits.
pub struct Pairing {
    child: std::process::Child,
    end: Instant,
}

impl Pairing {
    pub fn start() -> Result<Self, String> {
        let fail = |e: std::io::Error| tr!("Could not start pairing: {}", "Eşleştirme başlatılamadı: {}", e);
        let exe = std::env::current_exe().map_err(fail)?;
        let child = std::process::Command::new(exe).arg(PAIR_ARG).spawn().map_err(fail)?;
        Ok(Self { child, end: Instant::now() + Duration::from_secs(PAIR_SECS + 15) })
    }
    /// None = still running
    pub fn poll(&mut self) -> Option<Result<(), String>> {
        let code = match self.child.try_wait() {
            Ok(Some(st)) => st.code().unwrap_or(-1) as u32,
            _ if Instant::now() > self.end => return Some(Err(t("Windows did not answer. Unplug the dongle, plug it in and try again.", "Windows eşleştirmeye yanıt vermedi. Dongle'ı çıkarıp tak, tekrar dene.").into())),
            _ => return None,
        };
        Some(match code {
            PAIRED => Ok(()),
            NO_RADIO => Err(t("Bluetooth not found. Is the dongle plugged in and Bluetooth on?", "Bluetooth bulunamadı. Dongle takılı ve Bluetooth açık mı?").into()),
            REFUSED => Err(t("I saw the remote but it would not pair. Try again with the red SYNC button on the back.", "Kumanda görüldü ama eşleşemedi. Arkadaki kırmızı SYNC tuşuyla tekrar dene.").into()),
            _ => Err(t("I couldn't find a remote. Try again and press 1 and 2, or the red SYNC button on the back.", "Kumanda bulunamadı. Tekrar dene ve 1 ile 2'ye ya da arkadaki kırmızı SYNC tuşuna bas.").into()),
        })
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// true = SYNC PIN
fn pin_order(round: u32) -> [bool; 2] {
    [round % 2 == 1, round % 2 == 0]
}

fn temporary_file() -> Option<std::path::PathBuf> {
    crate::config::path().map(|p| p.with_file_name("temporary.json"))
}
fn load_temporary() -> Vec<u64> {
    temporary_file().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}
fn save_temporary(v: &[u64]) {
    if let (Some(p), Ok(j)) = (temporary_file(), serde_json::to_vec(v)) {
        let _ = std::fs::write(p, j);
    }
}

/// A remote connected with SYNC in 200 Hz mode now knows the dongle's new key, so the one stored in Windows is useless.
pub fn mark_stale(key: &str) {
    let Ok(a) = u64::from_str_radix(key, 16) else { return };
    let mut t = load_temporary();
    if !t.contains(&a) {
        t.push(a);
        save_temporary(&t);
    }
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Todo {
    Skip,
    Pair,
    /// Its record is stale: delete it, then pair
    Renew,
}

/// `seen`: the remote answered this search, so 1+2 or SYNC is being pressed right now.
/// Never touch a stored remote that didn't answer: if its SYNC pairing is deleted it can't reconnect by itself again.
fn todo(paired: bool, connected: bool, seen: bool, stale: bool) -> Todo {
    match (paired, connected) {
        (true, true) => Todo::Skip,
        (true, false) if seen || stale => Todo::Renew,
        (true, false) => Todo::Skip,
        _ if seen => Todo::Pair,
        _ => Todo::Skip,
    }
}

type Seen = std::collections::HashMap<u64, [u16; 8]>;

fn address(d: &BLUETOOTH_DEVICE_INFO) -> u64 {
    unsafe { d.Address.Anonymous.ullLong }
}
/// Windows updates this every time it sees a device. The time zone is unclear, so only check whether it changed.
fn last_seen(d: &BLUETOOTH_DEVICE_INFO) -> [u16; 8] {
    let t = &d.stLastSeen;
    [t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond, t.wMilliseconds, 0]
}

/// Runs in the child process; returns an exit code. SYNC pairs permanently: after that, pressing any button is enough.
pub fn pair_worker() -> u32 {
    crate::log::attach();
    let Some(r) = radio() else { return NO_RADIO };
    let mut info: BLUETOOTH_RADIO_INFO = unsafe { std::mem::zeroed() };
    info.dwSize = std::mem::size_of_val(&info) as u32;
    unsafe { BluetoothGetRadioInfo(r.0, &mut info) };
    let host = unsafe { info.address.Anonymous.rgBytes };
    let (start, mut result) = (Instant::now(), NOT_FOUND);
    let mut temporary = load_temporary();
    let mut before: Seen = wiimotes(&r, false).iter().map(|d| (address(d), last_seen(d))).collect();
    crate::log!("pairing started, remotes known to Windows: {}", before.len());
    let mut round = 0u32;
    while start.elapsed() < Duration::from_secs(PAIR_SECS) {
        let (mut here, mut away) = (vec![], vec![]);
        for mut d in wiimotes(&r, true) {
            let a = address(&d);
            let seen = before.insert(a, last_seen(&d)) != Some(last_seen(&d));
            let what = todo(d.fAuthenticated != 0, d.fConnected != 0, seen, temporary.contains(&a));
            if seen || what != Todo::Skip {
                crate::log!("search {round}: {a:012X} seen={seen} stored={} connected={} -> {what:?}", d.fAuthenticated != 0, d.fConnected != 0);
            }
            if what == Todo::Renew {
                let e = unsafe { BluetoothRemoveDevice(&d.Address) };
                crate::log!("old record deleted: {e}");
                temporary.retain(|&x| x != a);
                save_temporary(&temporary);
                (d.fAuthenticated, d.fRemembered) = (0, 0);
            }
            if seen && what != Todo::Skip {
                here.push(d);
            } else if d.fAuthenticated == 0 || what == Todo::Renew {
                away.push(d);
            }
        }
        // The ones that are really there come first. If there are none, try one of the old ones in turn (its last-seen time may not have been updated).
        if here.is_empty() && round % 3 == 2 && !away.is_empty() {
            here.push(away[(round / 3) as usize % away.len()]);
        }
        for mut d in here {
            match pair_one(&r, &mut d, host, round, &mut temporary) {
                PAIRED => return PAIRED,
                e => result = if e == REFUSED { REFUSED } else { result },
            }
        }
        round += 1;
    }
    result
}

fn pair_one(r: &Handle, d: &mut BLUETOOTH_DEVICE_INFO, host: [u8; 6], round: u32, temporary: &mut Vec<u64>) -> u32 {
    let (own, a) = (unsafe { d.Address.Anonymous.rgBytes }, address(d));
    let mut result = NOT_FOUND;
    // 1+2: PIN = the remote's address. SYNC: PIN = the computer's address.
    // A wrong PIN can make the remote drop, so each round starts with the other one.
    for sync in pin_order(round) {
        let pin = if sync { host } else { own }.map(u16::from);
        let e = unsafe { BluetoothAuthenticateDevice(std::ptr::null_mut(), r.0, d, pin.as_ptr(), 6) };
        crate::log!("pairing {a:012X} sync={sync}: {e}");
        match e {
            0 => {
                temporary.retain(|&x| x != a);
                if !sync {
                    temporary.push(a);
                }
                save_temporary(temporary);
                let key = format!("{a:012X}");
                for i in 0..12 {
                    let e = unsafe { BluetoothSetServiceState(r.0, d, &HID_SERVICE, BLUETOOTH_SERVICE_ENABLE) };
                    // If the service is already on, Windows returns an error; if the remote is visible, we're done.
                    if e == 0 || list().iter().any(|f| f.key == key) {
                        return PAIRED;
                    }
                    crate::log!("could not enable service: {e}");
                    if i == 5 {
                        unsafe { BluetoothSetServiceState(r.0, d, &HID_SERVICE, BLUETOOTH_SERVICE_DISABLE) };
                    }
                    std::thread::sleep(Duration::from_millis(300));
                }
                return REFUSED;
            }
            WAIT_TIMEOUT => return result, // Windows remembers it but it isn't here right now
            _ => result = REFUSED,
        }
        std::thread::sleep(Duration::from_millis(300));
    }
    result
}

pub const FORGET_ARG: &str = "--forget";

/// Removes the pairing from Windows. In a separate process: if the Bluetooth call hangs, the app doesn't wait.
pub fn forget(key: &str) {
    let Ok(exe) = std::env::current_exe() else { return };
    if let Ok(mut c) = std::process::Command::new(exe).args([FORGET_ARG, key]).spawn() {
        let end = Instant::now() + Duration::from_secs(8);
        while Instant::now() < end {
            if let Ok(Some(st)) = c.try_wait() {
                crate::log!("remote deleted, code={:?}", st.code());
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        crate::log!("remote deletion did not respond");
        let _ = c.kill();
        let _ = c.wait();
    }
}

/// Only deletes the address of a real Wiimote; other Bluetooth devices are never touched.
pub fn forget_worker(key: &str) -> u32 {
    let Some(a) = (key.len() == 12).then(|| u64::from_str_radix(key, 16).ok()).flatten() else { return NOT_FOUND };
    let Some(r) = radio() else { return NO_RADIO };
    let mut t = load_temporary();
    t.retain(|&x| x != a);
    save_temporary(&t);
    match wiimotes(&r, false).iter().find(|d| unsafe { d.Address.Anonymous.ullLong } == a) {
        Some(d) => unsafe { BluetoothRemoveDevice(&d.Address) },
        None => NOT_FOUND,
    }
}

/// Switches the remote off (to save its battery). If the address is unknown, all connected Wiimotes.
pub fn disconnect(key: &str) {
    let Some(r) = radio() else { return };
    let addr = (key.len() == 12).then(|| u64::from_str_radix(key, 16).ok()).flatten();
    for d in wiimotes(&r, false).iter().filter(|d| d.fConnected != 0) {
        let a = unsafe { d.Address.Anonymous.ullLong };
        if addr.is_some_and(|x| x != a) {
            continue;
        }
        let mut n = 0;
        unsafe { DeviceIoControl(r.0, IOCTL_DISCONNECT, &a as *const _ as *const _, 8, std::ptr::null_mut(), 0, &mut n, std::ptr::null_mut()) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Canceling must work instantly even if the Windows call hangs (regression test for the freeze).
    #[test]
    fn stuck_pairing_can_be_canceled() {
        let child = std::process::Command::new("ping").args(["-n", "30", "127.0.0.1"]).stdout(std::process::Stdio::null()).spawn().unwrap();
        let mut p = Pairing { child, end: Instant::now() + Duration::from_millis(200) };
        let t = Instant::now();
        assert!(p.poll().is_none());
        std::thread::sleep(Duration::from_millis(250));
        assert!(p.poll().unwrap().is_err());
        drop(p);
        assert!(t.elapsed() < Duration::from_secs(2));
    }

    /// The pairing of a stored remote that isn't around must not be deleted (up to 0.4.1 it was, after 12 s).
    #[test]
    fn stored_remote_is_kept() {
        assert_eq!(todo(true, false, false, false), Todo::Skip);
        assert_eq!(todo(true, true, true, true), Todo::Skip);
        assert_eq!(todo(true, false, true, false), Todo::Renew);
        assert_eq!(todo(true, false, false, true), Todo::Renew);
        assert_eq!(todo(false, false, true, false), Todo::Pair);
    }

    #[test]
    fn tries_1_2_first_then_sync() {
        assert_eq!((pin_order(0), pin_order(1)), ([false, true], [true, false]));
    }

    #[test]
    fn address_parsing() {
        let id = r"BTHENUM\{00001124-0000-1000-8000-00805F9B34FB}_VID&0002057E_PID&0330\8&1A2B3C4D&0&001A2B3C4D5E_C00000000";
        assert_eq!(address_in(id).unwrap(), "001A2B3C4D5E");
        assert!(address_in(r"HID\VID_057E&PID_0330\7&1&0&0000").is_none());
    }
}
