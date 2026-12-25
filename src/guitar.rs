//! Turns the Wiimote's 0x35 report (buttons + acceleration + 16 extension bytes) into guitar input.
//! Format: wiibrew.org, checked against real recordings (testdata/).

pub const GREEN: u16 = 1 << 0;
pub const RED: u16 = 1 << 1;
pub const YELLOW: u16 = 1 << 2;
pub const BLUE: u16 = 1 << 3;
pub const ORANGE: u16 = 1 << 4;
pub const UP: u16 = 1 << 5;
pub const DOWN: u16 = 1 << 6;
pub const PLUS: u16 = 1 << 7;
pub const MINUS: u16 = 1 << 8;
pub const HOME: u16 = 1 << 9;
pub const TILT: u16 = 1 << 10;

/// Same order as `Config::keys`.
pub const ACTIONS: [(u16, &str, &str); 11] = [
    (GREEN, "Green", "Yeşil"),
    (RED, "Red", "Kırmızı"),
    (YELLOW, "Yellow", "Sarı"),
    (BLUE, "Blue", "Mavi"),
    (ORANGE, "Orange", "Turuncu"),
    (UP, "Strum up", "Strum yukarı"),
    (DOWN, "Strum down", "Strum aşağı"),
    (PLUS, "Plus (+)", "Artı (+)"),
    (MINUS, "Minus (-)", "Eksi (-)"),
    (HOME, "Home", "Home"),
    (TILT, "Tilt", "Gitarı kaldırma"),
];

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Input {
    pub buttons: u16,
    /// 0 = released, 255 = fully pressed
    pub whammy: u8,
    /// Analog stick, -127..127 (right and up are positive)
    pub stick: [i8; 2],
}

/// The remote's long axis runs along the neck; raising the neck puts gravity on -Y (taken from recordings).
pub const NECK_UP: [f32; 3] = [0.0, -1.0, 0.0];

/// Whammy reads 17 at rest and 28 when fully pressed; at rest it can get stuck as high as 20.
const WHAMMY_DEAD: u8 = 3;

pub struct Decoder {
    rest: u8,
    full: u8,
    pose: Option<[f32; 3]>,
    tilt: bool,
    /// Filtered acceleration and the time of the last sample (ms)
    smooth: Option<([f32; 3], f64)>,
    pub accel: [u8; 3],
    pub guitar: bool,
}

impl Decoder {
    pub fn new(pose: Option<[f32; 3]>) -> Self {
        Self { rest: 17, full: 27, pose, tilt: false, smooth: None, accel: [0x80; 3], guitar: false }
    }

    /// A different remote may connect: forget the learned whammy and tilt values.
    pub fn reset(&mut self) {
        *self = Self::new(self.pose);
    }

    pub fn set_pose(&mut self, pose: Option<[f32; 3]>) {
        self.pose = pose;
        self.tilt = false;
    }

    /// `ms`: when the report arrived (only used by the tilt filter)
    pub fn decode(&mut self, r: &[u8], ms: f64) -> Option<Input> {
        if r.len() < 12 || r[0] != 0x35 {
            return None;
        }
        self.accel = [r[3], r[4], r[5]];
        let mut b = 0;
        for (on, bit) in [(r[1] & 0x10 != 0, PLUS), (r[2] & 0x10 != 0, MINUS), (r[2] & 0x80 != 0, HOME)] {
            if on {
                b |= bit;
            }
        }
        let e = &r[6..12];
        // If the bits that are always 1 don't match, there is no extension or it isn't ready yet: don't press ghost buttons.
        self.guitar = e[4] & 0xAB == 0xAB && e[5] & 0x02 == 0x02 && e.iter().any(|&x| x != 0xFF);
        let mut whammy = 0;
        let mut stick = [0; 2];
        if self.guitar {
            stick = [axis(e[0]), axis(e[1])];
            // The top two bits are 1 on the GH3 guitar and 0 on World Tour. Only World Tour has the touch strip.
            if e[0] & 0xC0 == 0 && e[1] & 0xC0 == 0 {
                b |= touch(e[2] & 0x1F);
            }
            for (byte, mask, bit) in [
                (e[5], 0x10, GREEN),
                (e[5], 0x40, RED),
                (e[5], 0x08, YELLOW),
                (e[5], 0x20, BLUE),
                (e[5], 0x80, ORANGE),
                (e[5], 0x01, UP),
                (e[4], 0x40, DOWN),
                (e[4], 0x04, PLUS),
                (e[4], 0x10, MINUS),
            ] {
                if byte & mask == 0 {
                    b |= bit;
                }
            }
            let w = e[3] & 0x1F;
            self.rest = self.rest.min(w.max(8));
            let lo = self.rest + WHAMMY_DEAD;
            whammy = (w.saturating_sub(lo) as u32 * 255 / self.full.saturating_sub(lo).max(1) as u32).min(255) as u8;
        }
        self.update_tilt(ms);
        if self.tilt {
            b |= TILT;
        }
        Some(Input { buttons: b, whammy, stick })
    }

    /// How close the neck is to the "raised" direction. Strumming causes 50 ms spikes; the 80 ms filter removes them.
    fn update_tilt(&mut self, ms: f64) {
        let raw = self.accel.map(|x| x as f32 - 128.0);
        let (mut f, last) = self.smooth.unwrap_or((raw, ms));
        let k = 1.0 - (-(ms - last).clamp(0.0, 200.0) as f32 / 80.0).exp();
        for (a, b) in f.iter_mut().zip(raw) {
            *a += (b - *a) * k;
        }
        self.smooth = Some((f, ms));
        self.tilt = match (self.pose, unit(f)) {
            // turns on at ~64 degrees, off at ~53 degrees
            (Some(p), Some(v)) => p[0] * v[0] + p[1] * v[1] + p[2] * v[2] > if self.tilt { 0.80 } else { 0.90 },
            _ => false,
        };
    }
}

/// 6-bit axis, center ~31, dead zone 6
fn axis(v: u8) -> i8 {
    let d = (v & 0x3F) as i32 - 31;
    let m = ((d.abs() - 6).max(0) * 127 / 20).min(127);
    (d.signum() * m) as i8
}

/// World Tour touch strip -> frets (0x0F = not touched)
fn touch(v: u8) -> u16 {
    match v {
        0x01..=0x05 => GREEN,
        0x06..=0x08 => GREEN | RED,
        0x09..=0x0B => RED,
        0x0C..=0x0E => RED | YELLOW,
        0x10..=0x13 => YELLOW,
        0x14..=0x16 => YELLOW | BLUE,
        0x17..=0x19 => BLUE,
        0x1A..=0x1C => BLUE | ORANGE,
        0x1D..=0x1F => ORANGE,
        _ => 0,
    }
}

pub fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let n = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (n > 8.0).then(|| v.map(|x| x / n))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(csv: &str) -> Vec<(f64, Vec<u8>)> {
        csv.lines()
            .skip(1)
            .map(|l| {
                let (t, h) = l.trim().split_once(',').unwrap();
                (t.parse().unwrap(), (0..h.len()).step_by(2).map(|i| u8::from_str_radix(&h[i..i + 2], 16).unwrap()).collect())
            })
            .filter(|(_, r): &(f64, Vec<u8>)| r[0] == 0x35)
            .collect()
    }

    #[test]
    fn real_recordings() {
        for csv in [include_str!("../testdata/mario.csv"), include_str!("../testdata/first_plus.csv")] {
            let (mut d, mut seen, mut max, mut idle) = (Decoder::new(None), 0u16, 0u8, 0);
            for (t, r) in rec(csv) {
                let i = d.decode(&r, t).unwrap();
                assert!(d.guitar);
                seen |= i.buttons;
                max = max.max(i.whammy);
                idle += (i.whammy == 0) as u32;
            }
            assert!(seen & (GREEN | RED | YELLOW | BLUE | ORANGE) != 0);
            assert!(seen & (UP | DOWN) != 0);
            assert_eq!(max, 255);
            assert!(idle > 1000);
        }
    }

    #[test]
    fn tilt_stays_off_while_playing() {
        for csv in [include_str!("../testdata/mario.csv"), include_str!("../testdata/first_plus.csv"), include_str!("../testdata/original.csv")] {
            let mut d = Decoder::new(Some(NECK_UP));
            let on = rec(csv).iter().filter(|(t, r)| d.decode(r, *t).is_some_and(|i| i.buttons & TILT != 0)).count();
            assert_eq!(on, 0);
        }
    }

    #[test]
    fn tilt_turns_on_at_any_report_rate() {
        for step in [5.0, 10.0] {
            let mut d = Decoder::new(Some(NECK_UP));
            let mut t = 0.0;
            let mut go = |a: [u8; 3], ms: f64| {
                let mut r = [0xFFu8; 22];
                r[..6].copy_from_slice(&[0x35, 0, 0, a[0], a[1], a[2]]);
                let (end, mut on) = (t + ms, false);
                while t < end {
                    t += step;
                    on = d.decode(&r, t).unwrap().buttons & TILT != 0;
                }
                on
            };
            assert!(!go([146, 114, 132], 1000.0)); // playing position
            assert!(!go([128, 104, 128], 40.0)); // short jolt
            assert!(!go([146, 114, 132], 300.0));
            assert!(go([130, 104, 130], 250.0)); // neck upright
            assert!(!go([146, 114, 132], 250.0));
        }
    }

    #[test]
    fn stick_and_touch_strip() {
        let mut r = [0x35, 0, 0, 0x84, 0x76, 0x70, 0xDF, 0xDE, 0xFF, 0xF1, 0xFF, 0xFF];
        let go = |r: &[u8]| Decoder::new(None).decode(r, 0.0).unwrap();
        assert_eq!((go(&r).stick, go(&r).buttons), ([0, 0], 0)); // GH3: the strip is ignored
        (r[6], r[7]) = (0xC0 | 63, 0xC0);
        assert_eq!(go(&r).stick, [127, -127]);
        (r[6], r[7], r[8]) = (0x20, 0x20, 0x0F); // World Tour, not touched
        assert_eq!(go(&r).buttons, 0);
        r[8] = 0x07;
        assert_eq!(go(&r).buttons, GREEN | RED);
    }

    #[test]
    fn buttons_map_correctly() {
        let base = [0x35, 0, 0, 0x84, 0x76, 0x70, 0xDF, 0xDE, 0xFF, 0xF1, 0xFF, 0xFF];
        let go = |i: usize, v: u8| {
            let mut r = base;
            r[i] = v;
            Decoder::new(None).decode(&r, 0.0).unwrap().buttons
        };
        assert_eq!(go(11, 0xFF), 0);
        assert_eq!(go(11, 0xEF), GREEN);
        assert_eq!(go(11, 0xBF), RED);
        assert_eq!(go(11, 0xF7), YELLOW);
        assert_eq!(go(11, 0xDF), BLUE);
        assert_eq!(go(11, 0x7F), ORANGE);
        assert_eq!(go(11, 0xFE), UP);
        assert_eq!(go(10, 0xBF), DOWN);
        assert_eq!(go(10, 0xFB), PLUS);
        assert_eq!(go(10, 0xEF), MINUS);
    }

    #[test]
    fn no_ghost_buttons_without_extension() {
        for fill in [0x00, 0xFF] {
            let mut r = [fill; 22];
            r[0] = 0x35;
            r[1] = 0;
            r[2] = 0;
            let mut d = Decoder::new(None);
            assert_eq!(d.decode(&r, 0.0).unwrap(), Input::default());
            assert!(!d.guitar);
        }
        assert!(Decoder::new(None).decode(&[0x35, 0], 0.0).is_none());
    }
}
