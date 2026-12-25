//! Connection manager. Data path: reader thread -> decode -> send to the game (on the same thread, no waiting).
//! Every player has their own reader thread, decoder and virtual controller; they never wait for each other.
use crate::config::Config;
use crate::driver::{self, Turbo};
use crate::guitar::{Decoder, Input};
use crate::lang::t;
use crate::output::{Kind, Output};
use crate::remotes::Gen;
use crate::tr;
use crate::{hci, hid};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, Ordering::*};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const MAX: usize = 4;
pub type Handler = Arc<dyn Fn(&[u8]) + Send + Sync>;

pub trait Link: Send + Sync {
    fn send(&self, d: &[u8]) -> Result<(), String>;
    fn lost(&self) -> bool;
}

pub enum Cmd {
    /// Look for a new remote
    Pair,
    CancelPair,
    Disconnect(usize),
    /// Remove the pairing from Windows
    Forget(String),
    SetTurbo(bool),
    /// Install the virtual Xbox controller
    Setup,
    Apply(Config),
    Quit,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Phase {
    Idle,
    Searching,
    Connecting,
    Switching,
}

#[derive(Clone)]
pub struct Status {
    pub phase: Phase,
    pub turbo: Turbo,
    pub error: Option<String>,
    pub output_error: Option<String>,
    /// Error from trying to turn 200 Hz mode off
    pub off_error: Option<String>,
    pub radio: bool,
    pub xbox: bool,
    pub installing: bool,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Remote {
    pub key: String,
    pub new_model: bool,
}

struct Core {
    out: Option<Output>,
    dec: Decoder,
    last: Input,
}

pub struct Player {
    core: Mutex<Core>,
    /// Some = connected and sending data
    pub remote: Mutex<Option<Remote>>,
    /// buttons | whammy << 16
    pub live: AtomicU32,
    pub accel: AtomicU32,
    pub reports: AtomicU32,
    pub guitar: AtomicBool,
    /// 255 = unknown
    pub battery: AtomicU8,
    /// Built-in MotionPlus: 0 = not known yet, 1 = no, 2 = yes
    inside: AtomicU8,
    seen: AtomicBool,
    asked: AtomicBool,
    reinit: AtomicBool,
    out_failed: AtomicBool,
}

pub struct Shared {
    t0: Instant,
    pub players: [Player; MAX],
    pub status: Mutex<Status>,
    wake: Mutex<Option<Box<dyn Fn() + Send>>>,
}

/// MotionPlus id (0xA600FA): built-in ones start with 01 00 A6 20, add-on ones with 00 00 A6 20; without one it returns an error.
fn built_in(r: &[u8]) -> bool {
    r[3] & 0x0F == 0 && r[6] == 1 && r[8..10] == [0xA6, 0x20]
}

impl Player {
    fn new(cfg: &Config) -> Self {
        Self {
            core: Mutex::new(Core { out: None, dec: Decoder::new(cfg.pose()), last: Input::default() }),
            remote: Mutex::new(None),
            live: AtomicU32::new(0),
            accel: AtomicU32::new(0),
            reports: AtomicU32::new(0),
            guitar: AtomicBool::new(false),
            battery: AtomicU8::new(255),
            inside: AtomicU8::new(0),
            seen: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            reinit: AtomicBool::new(false),
            out_failed: AtomicBool::new(false),
        }
    }

    /// Hot path.
    fn on_report(&self, r: &[u8], ms: f64) {
        self.seen.store(true, Relaxed);
        match r[0] {
            0x35 => {
                let mut c = self.core.lock().unwrap();
                let Some(i) = c.dec.decode(r, ms) else { return };
                if i != c.last {
                    c.last = i;
                    if let Some(o) = &mut c.out {
                        if o.send(&i).is_err() {
                            self.out_failed.store(true, Relaxed);
                        }
                    }
                }
                self.live.store(i.buttons as u32 | (i.whammy as u32) << 16, Relaxed);
                let a = c.dec.accel;
                self.accel.store(u32::from_le_bytes([a[0], a[1], a[2], 0]), Relaxed);
                self.guitar.store(c.dec.guitar, Relaxed);
                self.reports.fetch_add(1, Relaxed);
            }
            0x20 if r.len() >= 7 => {
                self.battery.store((r[6] as u32 * 100 / 200).min(100) as u8, Relaxed);
                // An unrequested status means the guitar was plugged in or out; the data mode has to be set up again.
                if !self.asked.swap(false, Relaxed) {
                    self.reinit.store(true, Relaxed);
                }
            }
            0x21 if r.len() >= 12 && r[4..6] == [0x00, 0xFA] => {
                self.inside.store(1 + built_in(r) as u8, Relaxed);
            }
            _ => {}
        }
    }

    /// None = not known yet
    pub fn gen(&self, r: &Remote) -> Option<Gen> {
        match (r.new_model, self.inside.load(Relaxed)) {
            (true, _) => Some(Gen::Plus),
            (_, 0) => None,
            (_, 1) => Some(Gen::Original),
            _ => Some(Gen::EarlyPlus),
        }
    }

    /// So that no key stays pressed.
    fn release(&self) {
        let mut c = self.core.lock().unwrap();
        c.last = Input::default();
        c.dec.reset();
        if let Some(o) = &mut c.out {
            let _ = o.send(&Input::default());
        }
        drop(c);
        self.live.store(0, Relaxed);
        self.guitar.store(false, Relaxed);
        self.battery.store(255, Relaxed);
    }

    fn ask_status(&self, l: &dyn Link) {
        self.asked.store(true, Relaxed);
        let _ = l.send(&[0x15, 0]);
    }
}

impl Shared {
    pub fn new(cfg: &Config) -> Arc<Self> {
        Arc::new(Self {
            t0: Instant::now(),
            players: std::array::from_fn(|_| Player::new(cfg)),
            status: Mutex::new(Status { phase: Phase::Idle, turbo: driver::state(), error: None, output_error: None, off_error: None, radio: true, xbox: true, installing: false }),
            wake: Mutex::new(None),
        })
    }
    pub fn on_change(&self, f: impl Fn() + Send + 'static) {
        *self.wake.lock().unwrap() = Some(Box::new(f));
    }
    pub fn edit(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status.lock().unwrap());
        if let Some(w) = &*self.wake.lock().unwrap() {
            w();
        }
    }
    pub fn release_all(&self) {
        self.players.iter().for_each(Player::release);
    }
}

fn nap(ms: u64) {
    std::thread::sleep(Duration::from_millis(ms));
}

/// Player light, unencrypted extension mode, continuous 0x35 reports.
fn init(l: &dyn Link, player: usize) -> Result<(), String> {
    let reg = |a: u8, v: u8| {
        let mut b = [0u8; 22];
        b[..7].copy_from_slice(&[0x16, 4, 0xA4, 0, a, 1, v]);
        b
    };
    l.send(&[0x11, 0x10 << player])?;
    nap(40);
    l.send(&reg(0xF0, 0x55))?;
    nap(60);
    l.send(&reg(0xFB, 0x00))?;
    nap(60);
    l.send(&[0x12, 4, 0x35])
}

/// A remote that is connected (or expected to answer).
struct Session {
    slot: usize,
    link: Box<dyn Link>,
    remote: Remote,
    path: String,
    opened: Instant,
    /// Has it answered yet: Windows can keep listing the path of a remote that is switched off
    alive: bool,
    count: u32,
    fresh: Instant,
    kicked: bool,
    battery: Instant,
    /// When the generation was last asked for, and how many times
    asked: (Instant, u32),
}

impl Session {
    /// `proven`: we made the connection ourselves, so we don't question whether it answers
    fn new(s: &Shared, slot: usize, link: Box<dyn Link>, remote: Remote, path: String, proven: bool) -> Self {
        let p = &s.players[slot];
        p.seen.store(proven, Relaxed);
        p.inside.store(0, Relaxed);
        if !proven {
            p.ask_status(&*link);
        }
        let now = Instant::now();
        Self { slot, link, remote, path, opened: now, alive: false, count: p.reports.load(Relaxed), fresh: now, kicked: false, battery: now, asked: (now, 0) }
    }

    /// false = finished
    fn tick(&mut self, s: &Shared) -> bool {
        let p = &s.players[self.slot];
        if self.link.lost() {
            return false;
        }
        if !self.alive {
            if !p.seen.load(Relaxed) {
                return self.opened.elapsed() < Duration::from_millis(700);
            }
            self.alive = true;
            self.fresh = Instant::now();
            p.reinit.store(true, Relaxed);
        }
        if p.reinit.swap(false, Relaxed) && init(&*self.link, self.slot).is_err() {
            crate::log!("{}: could not write setup", self.remote.key);
            return false;
        }
        let n = p.reports.load(Relaxed);
        if n != self.count {
            (self.count, self.fresh, self.kicked) = (n, Instant::now(), false);
            let mut r = p.remote.lock().unwrap();
            if r.is_none() {
                *r = Some(self.remote.clone());
                crate::log!("player {} ready: {} new_model={}", self.slot + 1, self.remote.key, self.remote.new_model);
                drop(r);
                p.ask_status(&*self.link);
                s.edit(|x| x.error = None);
            }
        } else if self.fresh.elapsed() > Duration::from_secs(6) {
            crate::log!("{}: no data for 6 s", self.remote.key);
            return false;
        } else if self.fresh.elapsed() > Duration::from_secs(2) && !self.kicked {
            self.kicked = true;
            p.reinit.store(true, Relaxed);
        }
        // A remote with the old id: is it the original or the first Plus?
        if !self.remote.new_model && p.inside.load(Relaxed) == 0 && self.asked.1 < 5 && (self.asked.1 == 0 || self.asked.0.elapsed() > Duration::from_secs(1)) {
            self.asked = (Instant::now(), self.asked.1 + 1);
            let _ = self.link.send(&[0x17, 0x04, 0xA6, 0x00, 0xFA, 0x00, 0x06]);
        }
        if self.battery.elapsed() > Duration::from_secs(120) {
            self.battery = Instant::now();
            p.ask_status(&*self.link);
        }
        true
    }
}

struct Manager {
    s: Arc<Shared>,
    rx: Receiver<Cmd>,
    cfg: Config,
    quit: bool,
    sessions: Vec<Session>,
    /// Last owner of each player slot: a remote that drops returns to the same slot
    owner: [Option<String>; MAX],
    /// Paths that don't answer or were just closed are skipped for a while
    skip: Vec<(String, Instant)>,
    scanned: Option<Instant>,
    /// When the dongle/Bluetooth state was last read
    checked: Option<Instant>,
    pairing: Option<hid::Pairing>,
    // 200 Hz mode
    host: Option<hci::Host>,
    open_host: fn() -> Result<hci::Host, String>,
    /// When the dongle first failed to open
    host_down: Option<Instant>,
    guard: Option<driver::Guard>,
    seek_until: Option<Instant>,
    tries: u32,
}

pub fn spawn(s: Arc<Shared>, cfg: Config) -> (Sender<Cmd>, std::thread::JoinHandle<()>) {
    let (tx, rx) = std::sync::mpsc::channel();
    let th = std::thread::spawn(move || {
        let mut m = Manager::new(s, rx, cfg);
        m.open_outputs();
        while !m.quit {
            m.step();
        }
        m.pairing = None;
        m.close_sessions();
        m.host = None;
        for p in &m.s.players {
            p.core.lock().unwrap().out = None;
        }
        // If there is a guard, it restores the driver itself once the lock is released.
    });
    (tx, th)
}

/// Player slot for a remote: its old slot first, then a free one nobody owns, then any free one.
fn pick_slot(busy: [bool; MAX], owner: &[Option<String>; MAX], key: &str) -> Option<usize> {
    let free = |i: &usize| !busy[*i];
    (0..MAX).filter(free).find(|&i| owner[i].as_deref() == Some(key)).or_else(|| (0..MAX).find(free))
}

impl Manager {
    fn new(s: Arc<Shared>, rx: Receiver<Cmd>, cfg: Config) -> Self {
        Self {
            s,
            rx,
            cfg,
            quit: false,
            sessions: vec![],
            owner: Default::default(),
            skip: vec![],
            scanned: None,
            checked: None,
            pairing: None,
            host: None,
            open_host: || hci::Host::start(Box::new(hci::WinUsb::open()?)),
            host_down: None,
            guard: None,
            seek_until: None,
            tries: 0,
        }
    }

    // ------------------------------------------------ virtual controllers

    fn open_output(&self, i: usize) {
        let kind = self.cfg.kind();
        if kind == Kind::Keyboard && i > 0 {
            self.s.edit(|s| s.output_error = Some(t("Keyboard mode is for one player only. Switch to Xbox controller for co-op.", "Klavye modu tek kişiliktir. Birlikte oynamak için Xbox kontrolcüsüne geç.").into()));
            return;
        }
        let new = Output::open(kind, self.cfg.keys);
        let err = new.as_ref().err().cloned();
        let p = &self.s.players[i];
        let mut c = p.core.lock().unwrap();
        c.out = new.ok();
        c.last = Input::default();
        drop(c);
        p.out_failed.store(false, Relaxed);
        self.s.edit(|s| s.output_error = err);
    }

    fn close_output(&self, i: usize) {
        let old = self.s.players[i].core.lock().unwrap().out.take();
        drop(old); // dropping it releases the keys
    }

    /// The first controller is always there (so the game sees it from the start); the others open when their remote connects.
    fn open_outputs(&self) {
        (0..MAX).for_each(|i| self.close_output(i));
        self.s.edit(|s| s.output_error = None);
        for i in 0..MAX {
            if i == 0 || self.sessions.iter().any(|x| x.slot == i && x.alive) {
                self.open_output(i);
            }
        }
        let xbox = crate::output::xbox_available();
        self.s.edit(|s| s.xbox = xbox);
    }

    // ------------------------------------------------ commands

    fn command(&mut self, c: Cmd) {
        match c {
            Cmd::Apply(c) => {
                let reopen = c.output != self.cfg.output || c.keys != self.cfg.keys;
                self.cfg = c;
                for p in &self.s.players {
                    p.core.lock().unwrap().dec.set_pose(self.cfg.pose());
                }
                if reopen {
                    self.open_outputs();
                }
            }
            Cmd::Setup => {
                self.s.edit(|s| s.installing = true);
                let r = crate::vigem::request();
                self.open_outputs();
                self.s.edit(|s| {
                    s.installing = false;
                    if r.is_err() {
                        s.output_error = r.err();
                    }
                });
            }
            Cmd::Pair => {
                self.s.edit(|s| s.error = None);
                if self.turbo_on() {
                    self.command_seek();
                } else if self.pairing.is_none() {
                    match hid::Pairing::start() {
                        Ok(p) => self.pairing = Some(p),
                        Err(e) => self.fail(e),
                    }
                }
            }
            Cmd::CancelPair => {
                self.pairing = None;
                self.seek_until = None;
            }
            Cmd::Disconnect(i) => {
                if let Some(at) = self.sessions.iter().position(|x| x.slot == i) {
                    let x = self.sessions.remove(at);
                    self.skip.push((x.path.clone(), Instant::now() + Duration::from_secs(4)));
                    let key = x.remote.key.clone();
                    self.end(x);
                    if self.host.is_none() {
                        hid::disconnect(&key);
                    }
                    if i > 0 {
                        self.close_output(i);
                    }
                }
            }
            Cmd::Forget(key) => hid::forget(&key),
            Cmd::SetTurbo(on) => self.set_turbo(on),
            Cmd::Quit => self.quit = true,
        }
    }

    fn command_seek(&mut self) {
        self.seek_until = Some(Instant::now() + Duration::from_secs(30));
    }

    fn set_turbo(&mut self, on: bool) {
        crate::log!("200 Hz requested: {on}");
        self.s.edit(|s| {
            s.phase = Phase::Switching;
            s.error = None;
            s.off_error = None;
        });
        self.pairing = None;
        self.seek_until = None;
        self.close_sessions();
        self.host = None;
        match (on, driver::state()) {
            (true, Turbo::Off(id)) => match driver::turn_on(&id) {
                Ok(g) => self.guard = Some(g),
                Err(e) => self.fail(e),
            },
            (true, Turbo::Unavailable(e)) => self.fail(e),
            (false, Turbo::On(id)) => {
                let r = driver::turn_off(self.guard.take(), &id);
                crate::log!("200 Hz turn-off result: {r:?}");
                self.s.edit(|s| s.off_error = r.err());
            }
            _ => {}
        }
        self.checked = None;
        self.refresh();
        self.s.edit(|s| s.phase = Phase::Idle);
    }

    fn fail(&self, e: String) {
        crate::log!("error: {e}");
        self.s.edit(|s| s.error = Some(e));
    }
    fn turbo_on(&self) -> bool {
        matches!(self.s.status.lock().unwrap().turbo, Turbo::On(_))
    }

    // ------------------------------------------------ remotes

    fn end(&self, x: Session) {
        if x.alive {
            crate::log!("player {} left, lost={}", x.slot + 1, x.link.lost());
        }
        let p = &self.s.players[x.slot];
        drop(x); // stop reading first
        *p.remote.lock().unwrap() = None;
        p.release();
        self.s.edit(|_| {});
    }

    fn close_sessions(&mut self) {
        for x in std::mem::take(&mut self.sessions) {
            self.end(x);
        }
    }

    fn slot_for(&self, key: &str) -> Option<usize> {
        let mut busy = [false; MAX];
        self.sessions.iter().for_each(|x| busy[x.slot] = true);
        pick_slot(busy, &self.owner, key)
    }

    fn handler(&self, slot: usize) -> Handler {
        let s = self.s.clone();
        Arc::new(move |r: &[u8]| s.players[slot].on_report(r, s.t0.elapsed().as_secs_f64() * 1e3))
    }

    fn refresh(&mut self) {
        if self.checked.is_some_and(|t| t.elapsed() < Duration::from_secs(3)) {
            return;
        }
        self.checked = Some(Instant::now());
        let turbo = driver::state();
        let radio = matches!(turbo, Turbo::On(_)) || hid::has_radio();
        self.s.edit(|s| {
            s.turbo = turbo;
            s.radio = radio;
        });
    }

    fn step(&mut self) {
        let mut next = self.rx.recv_timeout(Duration::from_millis(50)).ok();
        while let Some(c) = next {
            self.command(c);
            if self.quit {
                return;
            }
            next = self.rx.try_recv().ok();
        }
        self.tick();
        self.refresh();
        if self.turbo_on() {
            self.pairing = None;
            if let Err(e) = self.seek() {
                self.close_sessions();
                self.host = None;
                self.checked = None;
                self.fail(e);
                nap(1000);
            }
        } else {
            if self.host.take().is_some() {
                self.close_sessions(); // the dongle was unplugged
            }
            self.scan();
            if let Some(r) = self.pairing.as_mut().and_then(|p| p.poll()) {
                self.pairing = None;
                self.scanned = None;
                if let Err(e) = r {
                    self.fail(e);
                }
            }
            self.phase(if self.pairing.is_some() { Phase::Searching } else { Phase::Idle });
        }
    }

    fn phase(&self, p: Phase) {
        if self.s.status.lock().unwrap().phase != p {
            self.s.edit(|s| s.phase = p);
        }
    }

    fn tick(&mut self) {
        let mut i = 0;
        while i < self.sessions.len() {
            let was = self.sessions[i].alive;
            if self.sessions[i].tick(&self.s) {
                let (slot, new) = (self.sessions[i].slot, self.sessions[i].alive && !was);
                if new {
                    // The search ends when someone connects; press the button again for the next player.
                    self.pairing = None;
                    self.seek_until = None;
                    self.owner[slot] = Some(self.sessions[i].remote.key.clone());
                    if self.s.players[slot].core.lock().unwrap().out.is_none() {
                        self.open_output(slot);
                    }
                }
                i += 1;
            } else {
                let x = self.sessions.remove(i);
                self.skip.push((x.path.clone(), Instant::now() + Duration::from_secs(1)));
                self.end(x);
            }
        }
        for i in 0..MAX {
            if self.s.players[i].out_failed.swap(false, Relaxed) {
                self.close_output(i);
                self.open_output(i);
            }
        }
    }

    /// Normal mode: remotes connected by Windows.
    fn scan(&mut self) {
        if self.sessions.len() == MAX || self.scanned.is_some_and(|t| t.elapsed() < Duration::from_millis(500)) {
            return;
        }
        self.scanned = Some(Instant::now());
        self.skip.retain(|x| x.1 > Instant::now());
        for f in hid::list() {
            if self.skip.iter().any(|x| x.0 == f.path) || self.sessions.iter().any(|x| x.path == f.path) {
                continue;
            }
            let Some(slot) = self.slot_for(&f.key) else { return };
            match hid::HidLink::open(&f.path, self.handler(slot)) {
                Err(e) => {
                    self.skip.push((f.path, Instant::now() + Duration::from_secs(2)));
                    self.fail(e);
                }
                Ok(l) => self.sessions.push(Session::new(&self.s, slot, Box::new(l), Remote { key: f.key, new_model: f.new_model }, f.path, false)),
            }
        }
    }

    /// 200 Hz mode: searches constantly while nobody is connected, then only on request (searching slows connected guitars down).
    fn seek(&mut self) -> Result<(), String> {
        if self.host.is_none() {
            match (self.open_host)() {
                Ok(h) => {
                    crate::log!("dongle opened");
                    self.host = Some(h);
                    self.host_down = None;
                    self.s.edit(|s| s.error = None);
                }
                Err(e) => {
                    crate::log!("could not open dongle: {e}");
                    // Give a newly plugged-in dongle time to settle; only tell the user if it keeps failing.
                    if self.host_down.get_or_insert_with(Instant::now).elapsed() > Duration::from_secs(5) {
                        return Err(e);
                    }
                    self.phase(Phase::Connecting);
                    nap(300);
                    return Ok(());
                }
            }
        }
        let h = self.host.as_ref().unwrap();
        if h.dead() {
            return Err(t("The dongle was disconnected", "Dongle bağlantısı koptu").into());
        }
        if self.seek_until.is_some_and(|t| t < Instant::now()) {
            self.seek_until = None;
        }
        // Wait for the first data from the one that just connected
        if self.sessions.iter().any(|x| self.s.players[x.slot].remote.lock().unwrap().is_none()) {
            self.phase(Phase::Connecting);
            return Ok(());
        }
        if self.sessions.len() == MAX || !(self.sessions.is_empty() || self.seek_until.is_some()) {
            self.phase(Phase::Idle);
            return Ok(());
        }
        self.phase(Phase::Searching);
        let Some(r) = h.find()? else { return Ok(()) };
        let key = r.address();
        let Some(slot) = self.slot_for(&key) else { return Ok(()) };
        self.phase(Phase::Connecting);
        let name = h.name(&r);
        crate::log!("found: {key} {name:?}");
        let new_model = name.is_some_and(|n| n.contains("-TR"));
        // A remote opened with 1+2 expects its own address as the PIN; one opened with SYNC expects ours.
        let sync = self.tries % 2 == 1;
        match h.connect(&r, sync, self.handler(slot)) {
            Err(e) => {
                self.tries += 1;
                if self.tries > 1 {
                    self.fail(tr!("{}. Press 1 and 2 again. (If that doesn't work, press the red SYNC button on the back.)", "{}. 1 ve 2'ye tekrar bas. (Çalışmazsa arkadaki kırmızı SYNC tuşuna bas.)", e));
                }
            }
            Ok(l) => {
                if sync {
                    hid::mark_stale(&key);
                }
                self.tries = 0;
                self.seek_until = None;
                let slow = l.go_fast(new_model).err();
                self.sessions.push(Session::new(&self.s, slot, Box::new(l), Remote { key: key.clone(), new_model }, key, true));
                if let Some(e) = slow {
                    self.fail(e);
                }
            }
        }
        Ok(())
    }
}

/// Simulated players for taking screenshots.
#[cfg(feature = "demo")]
pub fn demo(s: Arc<Shared>, n: usize) {
    std::thread::spawn(move || {
        let keys = [("DEMO00000001", true), ("DEMO00000002", false), ("DEMO00000003", false), ("DEMO00000004", true)];
        for (p, k) in s.players.iter().zip(keys).take(n) {
            *p.remote.lock().unwrap() = Some(Remote { key: k.0.into(), new_model: k.1 });
            p.guitar.store(true, Relaxed);
            p.battery.store(72, Relaxed);
            p.inside.store(if k.0.ends_with('3') { 2 } else { 1 }, Relaxed);
        }
        for k in 0u32.. {
            nap(5);
            for (i, p) in s.players.iter().enumerate().take(n) {
                if i == 1 && k % 2 == 1 || i == 3 && k % 3 != 0 {
                    continue; // different speeds
                }
                p.reports.fetch_add(1, Relaxed);
                let beat = k / 60 + i as u32;
                let mut b = 1u32 << (beat * 7 % 5);
                if k % 60 < 25 {
                    b |= crate::guitar::UP as u32;
                }
                if i == 2 {
                    b |= crate::guitar::TILT as u32;
                }
                p.live.store(b | (beat * 40 % 255) << 16, Relaxed);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn player_slots() {
        let mut o: [Option<String>; MAX] = Default::default();
        assert_eq!(pick_slot([false; 4], &o, "A"), Some(0));
        o[0] = Some("A".into());
        o[1] = Some("B".into());
        assert_eq!(pick_slot([false; 4], &o, "B"), Some(1)); // the second player dropped and returns to the same slot
        assert_eq!(pick_slot([true, false, false, false], &o, "C"), Some(1));
        assert_eq!(pick_slot([true; 4], &o, "D"), None);
    }

    /// Two players' data must not mix; the keys of a player who drops must be released.
    #[test]
    fn two_players_stay_separate() {
        let s = Shared::new(&Config::default());
        let r = |frets: u8| [0x35, 0, 0, 0x84, 0x76, 0x70, 0xDF, 0xDE, 0xFF, 0xF1, 0xFF, frets];
        s.players[0].on_report(&r(0xEF), 0.0);
        s.players[1].on_report(&r(0xBF), 0.0);
        let live = |i: usize| s.players[i].live.load(Relaxed) as u16;
        assert_eq!((live(0), live(1)), (crate::guitar::GREEN, crate::guitar::RED));
        s.players[0].release();
        assert_eq!((live(0), live(1)), (0, crate::guitar::RED));
    }

    #[test]
    fn detects_generation() {
        let s = Shared::new(&Config::default());
        let p = &s.players[0];
        let old = Remote { key: "A".into(), new_model: false };
        let reply = |err: u8, id: [u8; 6]| [&[0x21, 0, 0, 0x50 | err, 0x00, 0xFA][..], &id].concat();
        assert_eq!(p.gen(&old), None);
        for (r, g) in [
            (reply(0, [1, 0, 0xA6, 0x20, 0, 5]), Gen::EarlyPlus),
            (reply(0, [0, 0, 0xA6, 0x20, 0, 5]), Gen::Original), // add-on MotionPlus
            (reply(7, [0; 6]), Gen::Original),
        ] {
            p.on_report(&r, 0.0);
            assert_eq!(p.gen(&old), Some(g));
        }
        assert_eq!(p.gen(&Remote { new_model: true, ..old }), Some(Gen::Plus));
    }

    /// 200 Hz flow with a fake dongle: a dongle that isn't ready at first must not show an error,
    /// a connecting remote must not be dropped, and a second player must not be searched for until the button is pressed.
    #[test]
    fn fast_mode_flow() {
        static TRY: AtomicU32 = AtomicU32::new(0);
        let s = Shared::new(&Config::default());
        let (_tx, rx) = std::sync::mpsc::channel();
        let mut m = Manager::new(s.clone(), rx, Config { output: Some(Kind::Keyboard), ..Default::default() });
        m.open_host = || {
            if TRY.fetch_add(1, Relaxed) < 2 {
                return Err("not ready".into());
            }
            hci::Host::start(Box::new(hci::tests::Fake::new(false, Default::default())))
        };
        let count = |s: &Shared| s.players.iter().filter(|p| p.remote.lock().unwrap().is_some()).count();
        let run = |m: &mut Manager| {
            for _ in 0..4 {
                m.tick();
                m.seek().unwrap();
                assert_eq!(m.s.status.lock().unwrap().error, None);
                nap(30);
            }
        };
        run(&mut m);
        run(&mut m);
        assert_eq!((count(&s), m.sessions.len()), (1, 1), "searched for a second player without being asked");
        assert_eq!(s.status.lock().unwrap().phase, Phase::Idle);
        m.command_seek();
        run(&mut m);
        run(&mut m);
        assert_eq!((count(&s), m.sessions.len()), (2, 2));
        m.close_sessions();
        assert_eq!(count(&s), 0);
    }
}
