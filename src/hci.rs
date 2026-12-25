//! 200 Hz mode: drives the dongle directly over WinUSB (HCI + L2CAP + HID).
use crate::engine::{Handler, Link};
use crate::lang::t;
use crate::tr;
use crate::win::*;
use std::collections::VecDeque;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use windows_sys::Win32::Devices::Usb::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OVERLAPPED;

type Res<T> = Result<T, String>;

pub trait Usb: Send + Sync {
    fn command(&self, b: &[u8]) -> Res<()>;
    fn acl_out(&self, b: &[u8]) -> Res<()>;
    /// Blocks; None = closed
    fn read_event(&self, b: &mut [u8]) -> Option<usize>;
    fn read_acl(&self, b: &mut [u8]) -> Option<usize>;
    fn abort(&self);
}

pub struct WinUsb {
    h: WINUSB_INTERFACE_HANDLE,
    _file: Handle,
    closed: AtomicBool,
}
unsafe impl Send for WinUsb {}
unsafe impl Sync for WinUsb {}

impl WinUsb {
    pub fn open() -> Res<Self> {
        let (path, _) = interfaces(&crate::driver::WINUSB_IFACE)
            .into_iter()
            .find(|(_, id)| crate::driver::is_supported_id(id))
            .ok_or(t("Dongle not found.", "Dongle bulunamadı."))?;
        let file = open(&path, GENERIC_READ | GENERIC_WRITE, FILE_FLAG_OVERLAPPED)
            .map_err(|e| if e == ERROR_ACCESS_DENIED { t("Another program is using the dongle.", "Dongle'ı başka bir program kullanıyor.").into() } else { tr!("Could not open the dongle (error {})", "Dongle açılamadı (hata {})", e) })?;
        let mut h = unsafe { std::mem::zeroed() };
        if unsafe { WinUsb_Initialize(file.0, &mut h) } == 0 {
            return Err(tr!("Could not start the dongle (error {})", "Dongle başlatılamadı (hata {})", last_error()));
        }
        Ok(Self { h, _file: file, closed: AtomicBool::new(false) })
    }
    fn read(&self, pipe: u8, b: &mut [u8]) -> Option<usize> {
        let mut n = 0;
        if self.closed.load(SeqCst) || unsafe { WinUsb_ReadPipe(self.h, pipe, b.as_mut_ptr(), b.len() as u32, &mut n, null_mut()) } == 0 {
            return None;
        }
        Some(n as usize)
    }
}

impl Usb for WinUsb {
    fn command(&self, b: &[u8]) -> Res<()> {
        let s = WINUSB_SETUP_PACKET { RequestType: 0x20, Request: 0, Value: 0, Index: 0, Length: b.len() as u16 };
        let mut n = 0;
        if unsafe { WinUsb_ControlTransfer(self.h, s, b.as_ptr() as *mut u8, b.len() as u32, &mut n, null_mut()) } == 0 {
            return Err(tr!("The dongle refused a command (error {})", "Dongle komut almadı (hata {})", last_error()));
        }
        Ok(())
    }
    fn acl_out(&self, b: &[u8]) -> Res<()> {
        let mut n = 0;
        if unsafe { WinUsb_WritePipe(self.h, 2, b.as_ptr(), b.len() as u32, &mut n, null_mut()) } == 0 {
            return Err(tr!("The dongle refused data (error {})", "Dongle veri almadı (hata {})", last_error()));
        }
        Ok(())
    }
    fn read_event(&self, b: &mut [u8]) -> Option<usize> {
        self.read(0x81, &mut b[..16])
    }
    fn read_acl(&self, b: &mut [u8]) -> Option<usize> {
        self.read(0x82, b)
    }
    fn abort(&self) {
        self.closed.store(true, SeqCst);
        unsafe {
            WinUsb_AbortPipe(self.h, 0x81);
            WinUsb_AbortPipe(self.h, 0x82);
        }
    }
}
impl Drop for WinUsb {
    fn drop(&mut self) {
        unsafe { WinUsb_Free(self.h) };
    }
}

#[derive(Clone, Copy, Default)]
struct Chan {
    remote: u16,
    open: bool,
    refused: bool,
    cfg_in: bool,
    cfg_out: bool,
}

#[derive(Default)]
struct Inner {
    events: VecDeque<Vec<u8>>,
    own: [u8; 6],
    pin_is_host: bool,
    /// Where the data of the connection being set up will go
    pending: Option<Handler>,
}

#[derive(Default)]
struct Chans {
    c: [Chan; 2], // local ids 0x40 (control) and 0x41 (data)
    sig: u8,
}

/// Connection to a single remote.
struct Conn {
    handle: u16,
    lost: AtomicBool,
    chans: Mutex<Chans>,
    cv: Condvar,
    on: Handler,
}

struct State {
    usb: Box<dyn Usb>,
    inner: Mutex<Inner>,
    cv: Condvar,
    conns: Mutex<Vec<Arc<Conn>>>,
    dead: AtomicBool,
    stop: AtomicBool,
}

pub struct Host {
    s: Arc<State>,
    th: Vec<std::thread::JoinHandle<()>>,
}

/// A connected remote; dropping it closes the connection.
pub struct HciLink {
    s: Arc<State>,
    c: Arc<Conn>,
}

pub struct Remote {
    raw: [u8; 10], // address(6) + scan mode + 0 + clock(2)
}

fn u16le(b: &[u8], i: usize) -> u16 {
    u16::from_le_bytes([b[i], b[i + 1]])
}
fn slot(cid: u16) -> Option<usize> {
    matches!(cid, 0x40 | 0x41).then(|| cid as usize - 0x40)
}

impl State {
    fn cmd_raw(&self, op: u16, p: &[u8]) -> Res<()> {
        let mut b = vec![op as u8, (op >> 8) as u8, p.len() as u8];
        b.extend(p);
        self.usb.command(&b)
    }
    fn wait(&self, ms: u64, f: impl Fn(&[u8]) -> bool) -> Option<Vec<u8>> {
        let end = Instant::now() + Duration::from_millis(ms);
        let mut g = self.inner.lock().unwrap();
        loop {
            if let Some(i) = g.events.iter().position(|e| f(e)) {
                return g.events.remove(i);
            }
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() || self.stop.load(Relaxed) || self.dead.load(Relaxed) {
                return None;
            }
            g = self.cv.wait_timeout(g, left).unwrap().0;
        }
    }
    /// Waits for Command Complete and returns what follows the status byte.
    fn cmd(&self, op: u16, p: &[u8]) -> Res<Vec<u8>> {
        self.cmd_raw(op, p)?;
        let e = self
            .wait(3000, |x| x[0] == 0x0E && x.len() >= 6 && u16le(x, 3) == op)
            .ok_or_else(|| tr!("The dongle did not answer (command {:04X})", "Dongle yanıt vermedi (komut {:04X})", op))?;
        Ok(e[6..].to_vec())
    }
    /// Waits for Command Status.
    fn cmd_s(&self, op: u16, p: &[u8]) -> Res<()> {
        self.cmd_raw(op, p)?;
        let e = self
            .wait(3000, |x| x[0] == 0x0F && x.len() >= 6 && u16le(x, 4) == op)
            .ok_or_else(|| tr!("The dongle did not answer (command {:04X})", "Dongle yanıt vermedi (komut {:04X})", op))?;
        if e[2] != 0 {
            return Err(tr!("The dongle rejected command {:04X} (error {:02X})", "Dongle komutu reddetti (komut {:04X}, hata {:02X})", op, e[2]));
        }
        Ok(())
    }
    fn on_event(&self, e: Vec<u8>) {
        match e[0] {
            0x17 if e.len() >= 8 => {
                let _ = self.cmd_raw(0x040C, &e[2..8]); // no stored key
                return;
            }
            0x16 if e.len() >= 8 => {
                let g = self.inner.lock().unwrap();
                let pin: [u8; 6] = if g.pin_is_host { g.own } else { e[2..8].try_into().unwrap() };
                drop(g);
                let mut p = e[2..8].to_vec();
                p.push(6);
                p.extend(pin);
                p.extend([0; 10]);
                let _ = self.cmd_raw(0x040D, &p);
                return;
            }
            0x13 => return, // number of completed packets
            0x05 if e.len() >= 6 => {
                crate::log!("dongle: connection ended, reason {:02X}", e[5]);
                if let Some(c) = self.conn(u16le(&e, 3)) {
                    c.lose();
                }
            }
            0x03 if e.len() >= 5 && e[2] == 0 => {
                if let Some(on) = self.inner.lock().unwrap().pending.take() {
                    let c = Conn { handle: u16le(&e, 3) & 0xFFF, lost: AtomicBool::new(false), chans: Default::default(), cv: Condvar::new(), on };
                    self.conns.lock().unwrap().push(Arc::new(c));
                }
            }
            _ => {}
        }
        let mut g = self.inner.lock().unwrap();
        g.events.push_back(e);
        if g.events.len() > 200 {
            g.events.pop_front();
        }
        self.cv.notify_all();
    }
    fn conn(&self, handle: u16) -> Option<Arc<Conn>> {
        self.conns.lock().unwrap().iter().find(|c| c.handle == handle & 0xFFF).cloned()
    }
    fn send_l2(&self, c: &Conn, cid: u16, p: &[u8]) -> Res<()> {
        if c.lost.load(Relaxed) {
            return Err(t("The remote is not connected", "Kumanda bağlı değil").into());
        }
        let n = p.len() as u16;
        let mut b = Vec::with_capacity(8 + p.len());
        for v in [c.handle | 0x2000, n + 4, n, cid] {
            b.extend(v.to_le_bytes());
        }
        b.extend(p);
        self.usb.acl_out(&b)
    }
    fn sig(&self, c: &Conn, code: u8, id: u8, p: &[u8]) {
        let mut b = vec![code, id, p.len() as u8, 0];
        b.extend(p);
        let _ = self.send_l2(c, 1, &b);
    }
    fn on_l2(&self, c: &Conn, p: &[u8]) {
        let (len, cid) = (u16le(p, 0) as usize, u16le(p, 2));
        let d = &p[4..4 + len];
        if cid == 1 {
            let mut i = 0;
            while i + 4 <= d.len() {
                let n = u16le(d, i + 2) as usize;
                if i + 4 + n > d.len() {
                    return;
                }
                self.on_sig(c, d[i], d[i + 1], &d[i + 4..i + 4 + n]);
                i += 4 + n;
            }
        } else if d.len() >= 2 && d[0] == 0xA1 {
            (c.on)(&d[1..]);
        }
    }
    fn on_sig(&self, c: &Conn, code: u8, id: u8, d: &[u8]) {
        let mut g = c.chans.lock().unwrap();
        match code {
            3 if d.len() >= 8 => {
                if let Some(i) = slot(u16le(d, 2)) {
                    let r = u16le(d, 4);
                    if r == 0 && !g.c[i].open {
                        g.c[i].remote = u16le(d, 0);
                        g.c[i].open = true;
                        g.sig = g.sig.wrapping_add(1).max(1);
                        self.sig(c, 4, g.sig, &[d[0], d[1], 0, 0, 1, 2, 0xB9, 0]); // MTU 185
                    } else if r > 1 {
                        g.c[i].refused = true;
                    }
                }
            }
            4 if d.len() >= 4 => {
                if let Some(i) = slot(u16le(d, 0)) {
                    let r = g.c[i].remote.to_le_bytes();
                    self.sig(c, 5, id, &[r[0], r[1], 0, 0, 0, 0]);
                    g.c[i].cfg_in = true;
                }
            }
            5 if d.len() >= 6 => {
                if let Some(i) = slot(u16le(d, 0)) {
                    if u16le(d, 4) == 0 {
                        g.c[i].cfg_out = true;
                    } else {
                        g.c[i].refused = true;
                    }
                }
            }
            2 if d.len() >= 4 => self.sig(c, 3, id, &[0, 0, d[2], d[3], 2, 0, 0, 0]),
            6 if d.len() >= 4 => {
                self.sig(c, 7, id, d);
                c.lost.store(true, Relaxed);
            }
            8 => self.sig(c, 9, id, d),
            10 if d.len() >= 2 => self.sig(c, 11, id, &[d[0], d[1], 1, 0]),
            _ => {}
        }
        c.cv.notify_all();
    }
    fn event_loop(&self) {
        let (mut b, mut acc) = ([0u8; 64], Vec::new());
        while let Some(n) = self.usb.read_event(&mut b) {
            acc.extend_from_slice(&b[..n]);
            while acc.len() >= 2 && acc.len() >= 2 + acc[1] as usize {
                let rest = acc.split_off(2 + acc[1] as usize);
                self.on_event(std::mem::replace(&mut acc, rest));
            }
        }
        self.died();
    }
    fn acl_loop(&self) {
        realtime_thread();
        let (mut b, mut acc) = ([0u8; 1024], Vec::with_capacity(2048));
        // Partial packets are collected separately for each remote.
        let mut parts: Vec<(Arc<Conn>, Vec<u8>)> = vec![];
        while let Some(n) = self.usb.read_acl(&mut b) {
            acc.extend_from_slice(&b[..n]);
            let mut at = 0;
            while acc.len() - at >= 4 {
                let len = u16le(&acc, at + 2) as usize;
                if acc.len() - at < 4 + len {
                    break;
                }
                let (head, body) = (at, at + 4);
                at += 4 + len;
                let handle = u16le(&acc, head) & 0xFFF;
                let i = match parts.iter().position(|(c, _)| c.handle == handle && !c.lost.load(Relaxed)) {
                    Some(i) => i,
                    None => {
                        let Some(c) = self.conn(handle) else { continue };
                        parts.retain(|(c, _)| !c.lost.load(Relaxed));
                        parts.push((c, Vec::with_capacity(512)));
                        parts.len() - 1
                    }
                };
                let (c, l2) = &mut parts[i];
                if acc[head + 1] >> 4 & 3 != 1 {
                    l2.clear();
                }
                l2.extend_from_slice(&acc[body..body + len]);
                if l2.len() >= 4 && l2.len() >= 4 + u16le(l2, 0) as usize {
                    self.on_l2(c, l2);
                    l2.clear();
                }
            }
            acc.drain(..at);
        }
        self.died();
    }
    fn died(&self) {
        self.dead.store(true, Relaxed);
        for c in self.conns.lock().unwrap().iter() {
            c.lose();
        }
        self.cv.notify_all();
    }
}

impl Conn {
    fn lose(&self) {
        self.lost.store(true, Relaxed);
        self.cv.notify_all();
    }
}

impl Host {
    pub fn start(usb: Box<dyn Usb>) -> Res<Self> {
        let s = Arc::new(State {
            usb,
            inner: Default::default(),
            cv: Condvar::new(),
            conns: Default::default(),
            dead: AtomicBool::new(false),
            stop: AtomicBool::new(false),
        });
        let (a, b) = (s.clone(), s.clone());
        let h = Self { s, th: vec![std::thread::spawn(move || a.event_loop()), std::thread::spawn(move || b.acl_loop())] };
        h.s.cmd(0x0C03, &[])?; // Reset
        std::thread::sleep(Duration::from_millis(200));
        let own = h.s.cmd(0x1009, &[])?;
        if own.len() < 6 {
            return Err(t("Could not read the dongle's address", "Dongle adresi okunamadı").into());
        }
        h.s.inner.lock().unwrap().own.copy_from_slice(&own[..6]);
        h.s.cmd(0x0C56, &[0])?; // simple pairing off, the Wiimote doesn't support it
        h.s.cmd(0x080F, &[5, 0])?; // allow role switch + sniff
        Ok(h)
    }

    pub fn dead(&self) -> bool {
        self.s.dead.load(Relaxed)
    }

    /// Searches for ~2.5 s.
    pub fn find(&self) -> Res<Option<Remote>> {
        self.s.inner.lock().unwrap().events.clear();
        self.s.cmd_s(0x0401, &[0x33, 0x8B, 0x9E, 2, 0])?;
        while let Some(e) = self.s.wait(4000, |x| matches!(x[0], 1 | 2)) {
            if e[0] == 1 {
                return Ok(None);
            }
            let n = e.get(2).copied().unwrap_or(0) as usize;
            if e.len() < 3 + n * 14 {
                continue;
            }
            for i in 0..n {
                let (cod, clk) = (3 + n * 9 + i * 3, 3 + n * 12 + i * 2);
                // Original Wiimote and the -TR model
                if !matches!((e[cod], e[cod + 1], e[cod + 2]), (0x04, 0x25, 0) | (0x08, 0x05, 0)) {
                    continue;
                }
                let mut raw = [0u8; 10];
                raw[..6].copy_from_slice(&e[3 + i * 6..9 + i * 6]);
                raw[6] = e[3 + n * 6 + i];
                raw[8] = e[clk];
                raw[9] = e[clk + 1] | 0x80;
                self.s.cmd(0x0402, &[])?;
                return Ok(Some(Remote { raw }));
            }
        }
        if self.dead() {
            Err(t("The dongle was disconnected", "Dongle bağlantısı koptu").into())
        } else {
            Ok(None)
        }
    }

    pub fn name(&self, r: &Remote) -> Option<String> {
        self.s.cmd_s(0x0419, &r.raw).ok()?;
        let e = self.s.wait(6000, |x| x[0] == 7)?;
        (e.len() > 9 && e[2] == 0).then(|| String::from_utf8_lossy(&e[9..]).split('\0').next().unwrap_or("").to_string())
    }

    pub fn connect(&self, r: &Remote, pin_is_host: bool, on: Handler) -> Res<HciLink> {
        {
            let mut g = self.s.inner.lock().unwrap();
            g.events.clear();
            g.pin_is_host = pin_is_host;
            g.pending = Some(on);
        }
        let mut p = r.raw[..6].to_vec();
        p.extend([0x18, 0xCC]);
        p.extend(&r.raw[6..]);
        p.push(0); // no role switch: we are the master
        crate::log!("connecting {} pin={}", r.address(), if pin_is_host { "dongle" } else { "remote" });
        self.s.cmd_s(0x0405, &p)?;
        let e = self.s.wait(8000, |x| x[0] == 3 && x.len() >= 5).ok_or(t("Could not connect to the remote", "Kumandaya bağlanılamadı"))?;
        if e[2] != 0 {
            return Err(tr!("Could not connect to the remote (error {:02X})", "Kumandaya bağlanılamadı (hata {:02X})", e[2]));
        }
        let c = self.s.conn(u16le(&e, 3)).ok_or(t("Could not connect to the remote", "Kumandaya bağlanılamadı"))?;
        let l = HciLink { s: self.s.clone(), c }; // if this fails, dropping it closes the connection
        self.s.cmd_s(0x0411, &l.h())?;
        let e = l.wait(8000, 6).ok_or(t("Could not pair with the remote", "Kumandayla eşleşilemedi"))?;
        if e[2] != 0 {
            return Err(tr!("Could not pair with the remote (error {:02X})", "Kumandayla eşleşilemedi (hata {:02X})", e[2]));
        }
        crate::log!("paired, opening channels");
        l.channel(0x11, 0x40)?;
        l.channel(0x13, 0x41)?;
        Ok(l)
    }
}

impl Remote {
    /// The address the way Windows writes it (12 hex digits)
    pub fn address(&self) -> String {
        self.raw[..6].iter().rev().map(|b| format!("{b:02X}")).collect()
    }
}

impl HciLink {
    fn h(&self) -> [u8; 2] {
        self.c.handle.to_le_bytes()
    }
    /// Is this event for this connection (status e[2], handle e[3..5])
    fn wait(&self, ms: u64, code: u8) -> Option<Vec<u8>> {
        self.s.wait(ms, |x| x[0] == code && x.len() >= 5 && u16le(x, 3) & 0xFFF == self.c.handle)
    }

    fn channel(&self, psm: u8, cid: u8) -> Res<()> {
        let i = cid as usize - 0x40;
        let end = Instant::now() + Duration::from_secs(5);
        let mut g = self.c.chans.lock().unwrap();
        g.sig = g.sig.wrapping_add(1).max(1);
        self.s.sig(&self.c, 2, g.sig, &[psm, 0, cid, 0]);
        loop {
            let c = g.c[i];
            if c.open && c.cfg_in && c.cfg_out {
                return Ok(());
            }
            if c.refused || self.c.lost.load(Relaxed) || Instant::now() > end {
                return Err(t("Could not open the remote's data channel", "Kumandanın veri kanalı açılamadı").into());
            }
            g = self.c.cv.wait_timeout(g, Duration::from_millis(200)).unwrap().0;
        }
    }

    /// Chosen by measurement: the old model only reaches 200 Hz with sniff, while the -TR drops packets in sniff.
    pub fn go_fast(&self, new_model: bool) -> Res<()> {
        let mut p = self.h().to_vec();
        if new_model {
            p.extend([0, 2]);
            for v in [8000u32, 16000, 5000, u32::MAX] {
                p.extend(v.to_le_bytes());
            }
            self.s.cmd_s(0x0807, &p)?;
            self.wait(4000, 0x0D)
        } else {
            p.extend([8, 0, 8, 0, 1, 0, 0, 0]); // 8 x 0.625 = 5 ms
            self.s.cmd_s(0x0803, &p)?;
            self.wait(5000, 0x14)
        }
        .filter(|e| e[2] == 0)
        .map(|_| ())
        .ok_or_else(|| t("The remote did not accept fast mode", "Kumanda hızlı modu kabul etmedi").into())
    }
}

impl Link for HciLink {
    fn send(&self, d: &[u8]) -> Res<()> {
        let cid = self.c.chans.lock().unwrap().c[1].remote;
        let mut b = vec![0xA2];
        b.extend(d);
        self.s.send_l2(&self.c, cid, &b)
    }
    fn lost(&self) -> bool {
        self.c.lost.load(Relaxed)
    }
}

impl Drop for HciLink {
    fn drop(&mut self) {
        let h = self.h();
        if !self.lost() && self.s.cmd_raw(0x0406, &[h[0], h[1], 0x13]).is_ok() {
            self.wait(500, 5);
        }
        self.c.lose();
        self.s.conns.lock().unwrap().retain(|c| !Arc::ptr_eq(c, &self.c));
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        if !self.dead() {
            let _ = self.s.cmd(0x0C03, &[]);
        }
        self.s.stop.store(true, Relaxed);
        self.s.usb.abort();
        for t in self.th.drain(..) {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::sync::atomic::AtomicU16;
    use std::sync::mpsc::*;

    /// Fake dongle + fake Wiimote.
    pub struct Fake {
        ev: (Mutex<Sender<Vec<u8>>>, Mutex<Receiver<Vec<u8>>>),
        acl: (Mutex<Sender<Vec<u8>>>, Mutex<Receiver<Vec<u8>>>),
        host_pin: bool,
        authed: AtomicBool,
        handle: AtomicU16,
        log: Arc<Mutex<Vec<Vec<u8>>>>,
    }
    const OWN: [u8; 6] = [1, 2, 0, 4, 5, 6]; // contains a zero: the PIN must survive it
    const REM: [u8; 6] = [9, 8, 7, 6, 5, 4];

    impl Fake {
        pub fn new(host_pin: bool, log: Arc<Mutex<Vec<Vec<u8>>>>) -> Self {
            let (a, b) = channel();
            let (c, d) = channel();
            Self { ev: (Mutex::new(a), Mutex::new(b)), acl: (Mutex::new(c), Mutex::new(d)), host_pin, authed: AtomicBool::new(false), handle: AtomicU16::new(0x29), log }
        }
        fn e(&self, code: u8, p: &[u8]) {
            let mut v = vec![code, p.len() as u8];
            v.extend(p);
            for c in v.chunks(16) {
                self.ev.0.lock().unwrap().send(c.to_vec()).unwrap();
            }
        }
        fn l2(&self, h: u16, cid: u16, p: &[u8]) {
            let mut v = vec![];
            for x in [0x2000 | h, p.len() as u16 + 4, p.len() as u16, cid] {
                v.extend(x.to_le_bytes());
            }
            v.extend(p);
            // Split USB read
            let (a, b) = v.split_at(5);
            let t = self.acl.0.lock().unwrap();
            t.send(a.to_vec()).unwrap();
            t.send(b.to_vec()).unwrap();
        }
    }
    impl Usb for Fake {
        fn command(&self, b: &[u8]) -> Res<()> {
            let (op, p) = (u16le(b, 0), &b[3..]);
            assert_eq!(p.len(), b[2] as usize);
            let done = |x: &[u8]| {
                let mut v = vec![1, b[0], b[1], 0];
                v.extend(x);
                self.e(0x0E, &v)
            };
            let status = || self.e(0x0F, &[0, 1, b[0], b[1]]);
            let h = self.handle.load(Relaxed) as u8;
            let with = |a: &[u8], z: &[u8]| [a, z].concat();
            match op {
                0x1009 => done(&OWN),
                0x0401 => {
                    status();
                    self.e(2, &with(&with(&[1], &REM), &[1, 0, 0, 0x08, 0x05, 0, 0x34, 0x12]));
                }
                0x0419 => {
                    status();
                    let mut n = b"Nintendo RVL-CNT-01-TR".to_vec();
                    n.resize(248, 0);
                    self.e(7, &with(&with(&[0], &REM), &n));
                }
                0x0405 => {
                    status();
                    self.handle.fetch_add(1, Relaxed);
                    self.authed.store(false, Relaxed);
                    self.e(3, &with(&with(&[0, h + 1, 0], &REM), &[1, 0]));
                }
                0x0411 => {
                    status();
                    self.e(0x17, &REM);
                }
                0x040C => {
                    done(&REM);
                    self.e(0x16, &REM);
                }
                0x040D => {
                    done(&REM);
                    let ok = p[6] == 6 && p[7..13] == if self.host_pin { OWN } else { REM };
                    self.authed.store(ok, Relaxed);
                    self.e(6, &[if ok { 0 } else { 5 }, h, 0]);
                }
                0x0807 => {
                    status();
                    let mut v = [0; 21];
                    v[1] = p[0];
                    self.e(0x0D, &v);
                }
                0x0406 => {
                    status();
                    self.e(5, &[0, p[0], 0, 0x16]);
                }
                _ => done(&[]),
            }
            Ok(())
        }
        fn acl_out(&self, b: &[u8]) -> Res<()> {
            assert!(self.authed.load(Relaxed));
            let (h, cid, d) = (u16le(b, 0) & 0xFFF, u16le(b, 6), &b[8..]);
            if cid != 1 {
                self.log.lock().unwrap().push([&[cid as u8], d].concat());
                self.l2(h, 0x41, &[&[0xA1, 0x35][..], &[h as u8; 21]].concat());
                return Ok(());
            }
            match d[0] {
                2 => {
                    let r = d[6] + 0x20;
                    self.l2(h, 1, &[3, d[1], 8, 0, r, 0, d[6], 0, 1, 0, 0, 0]); // pending
                    self.l2(h, 1, &[3, d[1], 8, 0, r, 0, d[6], 0, 0, 0, 0, 0]);
                }
                4 => {
                    let l = d[4] - 0x20;
                    self.l2(h, 1, &[5, d[1], 6, 0, l, 0, 0, 0, 0, 0]);
                    self.l2(h, 1, &[4, 9, 4, 0, l, 0, 0, 0]);
                }
                _ => {}
            }
            Ok(())
        }
        fn read_event(&self, b: &mut [u8]) -> Option<usize> {
            let v = self.ev.1.lock().unwrap().recv().ok().filter(|v| !v.is_empty())?;
            b[..v.len()].copy_from_slice(&v);
            Some(v.len())
        }
        fn read_acl(&self, b: &mut [u8]) -> Option<usize> {
            let v = self.acl.1.lock().unwrap().recv().ok().filter(|v| !v.is_empty())?;
            b[..v.len()].copy_from_slice(&v);
            Some(v.len())
        }
        fn abort(&self) {
            let _ = self.ev.0.lock().unwrap().send(vec![]);
            let _ = self.acl.0.lock().unwrap().send(vec![]);
        }
    }

    #[test]
    fn end_to_end_with_fake_remote() {
        for host_pin in [false, true] {
            let log = Arc::new(Mutex::new(vec![]));
            let to = || {
                let (tx, rx) = channel();
                let tx = Mutex::new(tx);
                let on: Handler = Arc::new(move |r: &[u8]| tx.lock().unwrap().send(r.to_vec()).unwrap());
                (on, rx)
            };
            let h = Host::start(Box::new(Fake::new(host_pin, log.clone()))).unwrap();
            let r = h.find().unwrap().unwrap();
            assert_eq!(r.address(), "040506070809");
            assert_eq!(h.name(&r).unwrap(), "Nintendo RVL-CNT-01-TR");
            assert!(h.connect(&r, !host_pin, to().0).is_err());
            // Two remotes at once: each one's data must go to its own player.
            let ((on1, rx1), (on2, rx2)) = (to(), to());
            let a = h.connect(&r, host_pin, on1).unwrap();
            let b = h.connect(&r, host_pin, on2).unwrap();
            a.go_fast(true).unwrap();
            b.go_fast(true).unwrap();
            for (l, rx, tag) in [(&a, &rx1, 0x2B), (&b, &rx2, 0x2C), (&a, &rx1, 0x2B)] {
                l.send(&[0x12, 4, 0x35]).unwrap();
                let got = rx.recv_timeout(Duration::from_secs(2)).unwrap();
                assert_eq!((got.len(), got[0], got[1]), (22, 0x35, tag));
            }
            assert_eq!(log.lock().unwrap()[0], [0x61, 0xA2, 0x12, 4, 0x35]);
            drop(a); // closing one must not affect the other
            assert!(!b.lost());
            b.send(&[0x12, 4, 0x35]).unwrap();
            assert_eq!(rx2.recv_timeout(Duration::from_secs(2)).unwrap()[1], 0x2C);
            assert!(rx1.try_recv().is_err());
        }
    }
}
