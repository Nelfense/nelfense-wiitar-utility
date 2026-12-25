//! Shared Windows helpers.
use std::ptr::{null, null_mut};
use windows_sys::core::GUID;
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::System::IO::*;

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
pub fn from_wide(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}
pub fn last_error() -> u32 {
    unsafe { GetLastError() }
}

pub struct Handle(pub HANDLE);
unsafe impl Send for Handle {}
unsafe impl Sync for Handle {}
impl Drop for Handle {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

pub fn open(path: &str, access: u32, flags: u32) -> Result<Handle, u32> {
    let h = unsafe { CreateFileW(wide(path).as_ptr(), access, FILE_SHARE_READ | FILE_SHARE_WRITE, null(), OPEN_EXISTING, flags, null_mut()) };
    if h == INVALID_HANDLE_VALUE {
        Err(last_error())
    } else {
        Ok(Handle(h))
    }
}

/// Read/write with a timeout (overlapped). Ok(None) = time ran out and the operation was canceled.
pub struct Io {
    pub file: Handle,
    event: Handle,
}
impl Io {
    pub fn open(path: &str, access: u32) -> Result<Self, u32> {
        let file = open(path, access, FILE_FLAG_OVERLAPPED)?;
        let e = unsafe { CreateEventW(null(), 1, 0, null()) };
        if e.is_null() {
            return Err(last_error());
        }
        Ok(Self { file, event: Handle(e) })
    }
    fn run(&self, ms: u32, start: impl FnOnce(*mut OVERLAPPED) -> i32) -> Result<Option<usize>, u32> {
        unsafe {
            let mut ov: OVERLAPPED = std::mem::zeroed();
            ov.hEvent = self.event.0;
            if start(&mut ov) == 0 {
                let e = last_error();
                if e != ERROR_IO_PENDING {
                    return Err(e);
                }
            }
            let timed_out = WaitForSingleObject(self.event.0, ms) != WAIT_OBJECT_0;
            if timed_out {
                CancelIoEx(self.file.0, &ov);
            }
            // Wait after canceling too: the operation must be finished while ov is still on the stack.
            let mut n = 0;
            if GetOverlappedResult(self.file.0, &ov, &mut n, 1) != 0 {
                return Ok(Some(n as usize));
            }
            match last_error() {
                ERROR_OPERATION_ABORTED if timed_out => Ok(None),
                e => Err(e),
            }
        }
    }
    pub fn read(&self, b: &mut [u8], ms: u32) -> Result<Option<usize>, u32> {
        self.run(ms, |ov| unsafe { ReadFile(self.file.0, b.as_mut_ptr(), b.len() as u32, null_mut(), ov) })
    }
    pub fn write(&self, b: &[u8], ms: u32) -> Result<Option<usize>, u32> {
        self.run(ms, |ov| unsafe { WriteFile(self.file.0, b.as_ptr(), b.len() as u32, null_mut(), ov) })
    }
}

/// Device interfaces that are plugged in: (path, device id)
pub fn interfaces(guid: &GUID) -> Vec<(String, String)> {
    let mut out = vec![];
    unsafe {
        let set = SetupDiGetClassDevsW(guid, null(), null_mut(), DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if set as isize == -1 {
            return out;
        }
        for i in 0.. {
            let mut d: SP_DEVICE_INTERFACE_DATA = std::mem::zeroed();
            d.cbSize = std::mem::size_of_val(&d) as u32;
            if SetupDiEnumDeviceInterfaces(set, null(), guid, i, &mut d) == 0 {
                break;
            }
            let mut buf = [0u64; 260]; // aligned to 8 bytes
            let det = buf.as_mut_ptr() as *mut SP_DEVICE_INTERFACE_DETAIL_DATA_W;
            (*det).cbSize = std::mem::size_of::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>() as u32;
            let mut info: SP_DEVINFO_DATA = std::mem::zeroed();
            info.cbSize = std::mem::size_of_val(&info) as u32;
            if SetupDiGetDeviceInterfaceDetailW(set, &d, det, 2080, null_mut(), &mut info) == 0 {
                continue;
            }
            let p = std::slice::from_raw_parts((buf.as_ptr() as *const u16).add(2), 1030);
            let mut id = [0u16; 400];
            SetupDiGetDeviceInstanceIdW(set, &info, id.as_mut_ptr(), 400, null_mut());
            out.push((from_wide(p), from_wide(&id)));
        }
        SetupDiDestroyDeviceInfoList(set);
    }
    out
}

pub fn realtime_thread() {
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) };
}
