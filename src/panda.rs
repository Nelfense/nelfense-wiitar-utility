//! Pixel art cyborg panda. The frames are in assets/panda.png (made by art/panda.py); the low frame rate is intentional.
use eframe::egui::{self, pos2, vec2, Color32, Painter, Pos2, Rect, TextureHandle};

/// Guitar colors of the players
pub const GUITARS: [Color32; 4] = [Color32::from_rgb(68, 200, 80), Color32::from_rgb(226, 62, 62), Color32::from_rgb(58, 134, 255), Color32::from_rgb(255, 159, 28)];
pub const FRETS: [Color32; 5] =
    [Color32::from_rgb(46, 204, 113), Color32::from_rgb(235, 77, 75), Color32::from_rgb(246, 211, 45), Color32::from_rgb(64, 145, 255), Color32::from_rgb(255, 146, 43)];

/// Size of one frame (pixels)
pub const W: f32 = 36.0;
pub const H: f32 = 36.0;
/// Very low on purpose: 2 frames per second
const FPS: f64 = 2.0;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Pose {
    Idle,
    /// Looking at the paper while its cybernetic eye zooms in and out
    Search,
    /// Hammering the dongle
    Work,
    Oops,
    Play,
}

impl Pose {
    /// (row, frames in order)
    fn strip(self) -> (usize, &'static [usize]) {
        match self {
            Pose::Idle => (0, &[0, 0, 1, 1, 0, 0, 1, 1, 0, 2]),
            Pose::Search => (1, &[0, 0, 1, 1]),
            Pose::Work => (2, &[0, 1]),
            Pose::Oops => (3, &[0, 1]),
            Pose::Play => (4, &[0, 1]),
        }
    }
}

pub struct Sprites {
    sheets: [TextureHandle; 4],
}

/// The key colors in the drawing are replaced with the player's guitar color.
fn paint(img: &image::RgbaImage, c: Color32) -> image::RgbaImage {
    let mix = |k: f32, to: f32| [c.r(), c.g(), c.b()].map(|v| (v as f32 * (1.0 - k) + to * k) as u8);
    let (dark, light) = (mix(0.42, 0.0), mix(0.55, 255.0));
    let mut o = img.clone();
    for p in o.pixels_mut() {
        let n = match [p[0], p[1], p[2]] {
            [255, 0, 255] => [c.r(), c.g(), c.b()],
            [170, 0, 170] => dark,
            [255, 150, 255] => light,
            _ => continue,
        };
        p.0[..3].copy_from_slice(&n);
    }
    o
}

impl Sprites {
    pub fn load(ctx: &egui::Context) -> Self {
        let open = |b: &[u8]| image::load_from_memory(b).map(|i| i.to_rgba8()).unwrap_or_default();
        let up = |n: String, i: &image::RgbaImage| {
            let c = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], i);
            ctx.load_texture(n, c, egui::TextureOptions::NEAREST)
        };
        let sheet = open(include_bytes!("../assets/panda.png"));
        Self {
            sheets: std::array::from_fn(|i| up(format!("panda{i}"), &paint(&sheet, GUITARS[i]))),
        }
    }

    /// `at`: top left corner of the frame, `px`: size of one art pixel on the screen
    pub fn draw(&self, p: &Painter, at: Pos2, px: f32, pose: Pose, player: usize, now: f64) {
        let (row, seq) = pose.strip();
        // Each player is slightly offset so the group doesn't jump in unison
        let f = seq[((now * FPS) as usize + player) % seq.len()];
        let (u, v) = (1.0 / 3.0, 1.0 / 5.0);
        let uv = Rect::from_min_size(pos2(f as f32 * u, row as f32 * v), vec2(u, v));
        p.image(self.sheets[player].id(), Rect::from_min_size(at, vec2(W, H) * px), uv, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_are_filled_and_guitar_is_colored() {
        let img = image::load_from_memory(include_bytes!("../assets/panda.png")).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (W as u32 * 3, H as u32 * 5));
        for pose in [Pose::Idle, Pose::Search, Pose::Work, Pose::Oops, Pose::Play] {
            let (row, seq) = pose.strip();
            for &f in seq {
                let full = (0..W as u32 * H as u32).filter(|i| img.get_pixel(f as u32 * W as u32 + i % W as u32, row as u32 * H as u32 + i / W as u32)[3] > 0).count();
                assert!(full > 500, "{pose:?} {f}");
            }
        }
        assert!(img.pixels().any(|p| p.0[..3] == [255, 0, 255]));
        assert!(!paint(&img, GUITARS[1]).pixels().any(|p| p.0[..3] == [255, 0, 255]));
    }
}
