//! The side facing the game: a virtual Xbox 360 controller (ViGEmBus) or the keyboard (no driver).
use crate::guitar::*;
use crate::lang::t;
use crate::tr;
use vigem_client::{Client, TargetId, XButtons, XGamepad, Xbox360Wired};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, serde::Serialize, serde::Deserialize)]
pub enum Kind {
    Xbox,
    Keyboard,
}

pub fn xbox_available() -> bool {
    Client::connect().is_ok()
}

pub enum Output {
    Xbox(Xbox360Wired<Client>),
    Keyboard { keys: [u16; 11], down: u16 },
}

impl Output {
    pub fn open(kind: Kind, keys: [u16; 11]) -> Result<Self, String> {
        match kind {
            Kind::Keyboard => Ok(Self::Keyboard { keys, down: 0 }),
            Kind::Xbox => {
                let c = Client::connect().map_err(|_| t("The virtual controller is not ready yet.", "Sanal kontrolcü henüz hazır değil.").to_string())?;
                let mut x = Xbox360Wired::new(c, TargetId::XBOX360_WIRED);
                x.plugin().map_err(|e| tr!("Could not open the virtual controller: {}", "Sanal kontrolcü açılamadı: {}", e))?;
                x.wait_ready().map_err(|e| tr!("The virtual controller did not start: {}", "Sanal kontrolcü hazır olmadı: {}", e))?;
                let mut o = Self::Xbox(x);
                // The driver starts with random values (whammy looked half pressed), so send the idle state right away.
                // It can also refuse for a moment after saying it's ready: retry until it accepts.
                let mut r = o.send(&Input::default());
                for _ in 0..100 {
                    if r.is_ok() {
                        break;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(20));
                    r = o.send(&Input::default());
                }
                r?;
                Ok(o)
            }
        }
    }

    pub fn send(&mut self, i: &Input) -> Result<(), String> {
        match self {
            Self::Xbox(x) => x.update(&to_pad(i)).map_err(|e| tr!("Virtual controller error: {}", "Sanal kontrolcü hatası: {}", e)),
            Self::Keyboard { keys, down } => {
                let (list, n) = key_events(keys, *down, i.buttons);
                *down = i.buttons;
                if n > 0 {
                    let sent = unsafe { SendInput(n as u32, list.as_ptr(), std::mem::size_of::<INPUT>() as i32) };
                    if sent != n as u32 {
                        return Err(t("Windows refused the key presses. If the game runs as administrator, run this app the same way.", "Windows tuşları kabul etmedi. Oyun yönetici olarak çalışıyorsa bu uygulamayı da öyle aç.").into());
                    }
                }
                Ok(())
            }
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        let _ = self.send(&Input::default()); // don't leave any key pressed
    }
}

fn to_pad(i: &Input) -> XGamepad {
    let mut b = 0u16;
    for (bit, x) in [
        (GREEN, XButtons::A),
        (RED, XButtons::B),
        (YELLOW, XButtons::Y),
        (BLUE, XButtons::X),
        (ORANGE, XButtons::LB),
        (UP, XButtons::UP),
        (DOWN, XButtons::DOWN),
        (PLUS, XButtons::START),
        (MINUS, XButtons::BACK),
        (HOME, XButtons::GUIDE),
    ] {
        if i.buttons & bit != 0 {
            b |= x;
        }
    }
    // Xbox 360 guitar layout: whammy = right stick X (-32768 at rest), tilt = right stick Y
    XGamepad {
        buttons: XButtons { raw: b },
        thumb_lx: i.stick[0] as i16 * 258,
        thumb_ly: i.stick[1] as i16 * 258,
        thumb_rx: (i.whammy as i32 * 65535 / 255 - 32768) as i16,
        thumb_ry: if i.buttons & TILT != 0 { i16::MAX } else { 0 },
        ..Default::default()
    }
}

/// If two actions share a key, it stays pressed until both are released.
fn key_events(keys: &[u16; 11], old: u16, new: u16) -> ([INPUT; 11], usize) {
    let mut out: [INPUT; 11] = unsafe { std::mem::zeroed() };
    let mut n = 0;
    let held = |state: u16, vk: u16| ACTIONS.iter().zip(keys).any(|(a, &k)| k == vk && state & a.0 != 0);
    for (idx, &vk) in keys.iter().enumerate() {
        if vk == 0 || keys[..idx].contains(&vk) {
            continue;
        }
        let (was, is) = (held(old, vk), held(new, vk));
        if was != is {
            out[n] = key(vk, is);
            n += 1;
        }
    }
    (out, n)
}

fn key(vk: u16, down: bool) -> INPUT {
    let ext = matches!(vk, VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_INSERT | VK_DELETE | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_RCONTROL | VK_RMENU | VK_DIVIDE);
    let scan = unsafe { MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) } as u16;
    let mut f = 0;
    if ext {
        f |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        f |= KEYEVENTF_KEYUP;
    }
    INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: f, time: 0, dwExtraInfo: 0 } } }
}

pub fn key_name(vk: u16) -> String {
    if vk == 0 {
        return "—".into();
    }
    let named = match vk {
        VK_UP => t("Up arrow", "Yukarı ok"),
        VK_DOWN => t("Down arrow", "Aşağı ok"),
        VK_LEFT => t("Left arrow", "Sol ok"),
        VK_RIGHT => t("Right arrow", "Sağ ok"),
        VK_SPACE => t("Space", "Boşluk"),
        VK_RETURN => "Enter",
        _ => "",
    };
    if !named.is_empty() {
        return named.into();
    }
    let mut b = [0u16; 32];
    let n = unsafe { GetKeyNameTextW((MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) << 16) as i32, b.as_mut_ptr(), 32) };
    if n > 0 {
        String::from_utf16_lossy(&b[..n as usize])
    } else {
        tr!("Key {}", "Tuş {}", vk)
    }
}

/// The first keyboard key pressed on the binding screen (mouse buttons excluded).
pub fn pressed_key() -> Option<u16> {
    (0x08..=0xDFu16)
        .filter(|v| !matches!(v, 0x10..=0x12)) // use the left/right versions instead of plain Shift/Ctrl/Alt
        .find(|&v| unsafe { GetAsyncKeyState(v as i32) } as u16 & 0x8000 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const K: [u16; 11] = [65, 83, 74, 75, 76, 38, 40, 13, 72, 0, 72];

    #[test]
    fn only_changed_keys_are_sent() {
        assert_eq!(key_events(&K, GREEN, GREEN).1, 0);
        assert_eq!(key_events(&K, GREEN, GREEN | RED).1, 1);
        assert_eq!(key_events(&K, GREEN, RED).1, 2);
        assert_eq!(key_events(&K, 0, HOME).1, 0); // not assigned
    }

    #[test]
    fn shared_key_is_not_released_early() {
        assert_eq!(key_events(&K, 0, MINUS).1, 1);
        assert_eq!(key_events(&K, MINUS, MINUS | TILT).1, 0);
        assert_eq!(key_events(&K, MINUS | TILT, TILT).1, 0);
        assert_eq!(key_events(&K, TILT, 0).1, 1);
    }

    #[test]
    fn pad_extremes() {
        let p = to_pad(&Input::default());
        assert_eq!((p.buttons.raw, p.thumb_rx, p.thumb_ry), (0, -32768, 0));
        let p = to_pad(&Input { buttons: GREEN | ORANGE | UP | TILT, whammy: 255, stick: [127, -127] });
        assert_eq!((p.buttons.raw, p.thumb_rx, p.thumb_ry), (0x1101, 32767, 32767));
    }

    /// With the real driver: from decode + send until it shows up in XInput. `cargo test --release -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn xbox_latency() {
        use std::time::{Duration, Instant};
        #[repr(C)]
        #[derive(Default)]
        struct Xs(u32, u16, [u8; 2], [i16; 4]);
        #[link(name = "xinput")]
        extern "system" {
            fn XInputGetState(i: u32, s: *mut Xs) -> u32;
        }
        let state = |i| {
            let mut s = Xs::default();
            (unsafe { XInputGetState(i, &mut s) } == 0).then_some(s)
        };
        let before: Vec<bool> = (0..4).map(|i| state(i).is_some()).collect();
        let mut o = Output::open(Kind::Xbox, K).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let slot = loop {
            if let Some(i) = (0..4).find(|&i| !before[i as usize] && state(i).is_some()) {
                break i;
            }
            assert!(Instant::now() < end, "XInput never saw it");
            std::thread::sleep(Duration::from_millis(20));
        };
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(state(slot).unwrap().3, [0, 0, -32768, 0]);
        let mut d = Decoder::new(None);
        let mut r = [0x35, 0, 0, 0x84, 0x76, 0x70, 0xDF, 0xDE, 0xFF, 0xF1, 0xFF, 0xFF];
        let mut v = vec![];
        for k in 0..2000 {
            r[11] = if k % 2 == 0 { 0xEF } else { 0xFF };
            let t = Instant::now();
            o.send(&d.decode(&r, 0.0).unwrap()).unwrap();
            while state(slot).unwrap().1 & 0x1000 != if k % 2 == 0 { 0x1000 } else { 0 } {
                assert!(t.elapsed() < Duration::from_millis(100), "lost");
            }
            v.push(t.elapsed().as_secs_f64() * 1e3);
            std::thread::sleep(Duration::from_millis(1));
        }
        v.sort_by(f64::total_cmp);
        println!("latency ms: median {:.3}  p99 {:.3}  max {:.3}", v[1000], v[1980], v[1999]);
    }
}
