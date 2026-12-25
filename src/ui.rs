//! Interface: black and green, with pandas at the top left that react to what is going on.
use crate::config::Config;
use crate::driver::Turbo;
use crate::engine::{self, Cmd, Phase, Remote, Shared, Status, MAX};
use crate::guitar::*;
use crate::lang::{self, t};
use crate::output::{self, Kind};
use crate::panda::{self, Pose, Sprites, FRETS, GUITARS};
use crate::remotes::{self, Entry, Gen, GENS, MODELS};
use crate::tr;
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontId, Rect, RichText, Sense, Shape, Stroke, StrokeKind, TextureHandle, Vec2};
use std::sync::atomic::Ordering::Relaxed;
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::{Duration, Instant};

const BG: Color32 = Color32::from_rgb(6, 9, 7);
const PANEL: Color32 = Color32::from_rgb(14, 21, 16);
const LINE: Color32 = Color32::from_rgb(33, 52, 39);
const ACCENT: Color32 = Color32::from_rgb(91, 230, 106);
const TEXT: Color32 = Color32::from_rgb(226, 238, 228);
const DIM: Color32 = Color32::from_rgb(139, 160, 145);
const BAD: Color32 = Color32::from_rgb(255, 96, 92);
const MID: Color32 = Color32::from_rgb(250, 208, 60);
const BITS: [u16; 5] = [GREEN, RED, YELLOW, BLUE, ORANGE];

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Play,
    History,
    Good,
    Settings,
    Advanced,
}

/// Saving the star power angle: press the button, raise the guitar, and the pose is taken when the time is up
#[derive(Clone, Copy, PartialEq)]
enum Angle {
    Idle,
    /// Player, and when the pose will be taken
    Count(usize, Instant),
    /// Whether it was saved, and when
    Done(bool, Instant),
}

#[derive(Clone, Copy, PartialEq)]
enum Closing {
    No,
    /// 200 Hz mode is being turned off, then the window will close
    Wait,
    Failed,
    Force,
}

pub struct App {
    s: Arc<Shared>,
    tx: Sender<Cmd>,
    th: Option<std::thread::JoinHandle<()>>,
    cfg: Config,
    tab: Tab,
    photos: Vec<TextureHandle>,
    pandas: Sprites,
    /// Speed measurement: time, and per player (counter, updates/s)
    rate_at: Instant,
    rate: [(u32, f32); MAX],
    binding: Option<usize>,
    armed: bool,
    confirm_turbo: bool,
    angle: Angle,
    picking: Option<String>,
    /// Remote waiting for the delete confirmation
    deleting: Option<String>,
    /// Remotes that were deleted but whose connection hasn't closed yet
    leaving: Vec<String>,
    show_mine: bool,
    closing: Closing,
}

fn theme(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = BG;
    v.window_fill = PANEL;
    v.window_stroke = Stroke::new(1.0f32, ACCENT.gamma_multiply(0.6));
    v.extreme_bg_color = Color32::from_rgb(3, 5, 4);
    v.override_text_color = Some(TEXT);
    v.hyperlink_color = ACCENT;
    v.selection.bg_fill = Color32::from_rgb(30, 96, 44);
    v.selection.stroke = Stroke::new(1.0f32, ACCENT);
    let w = &mut v.widgets;
    for (x, fill, line) in [
        (&mut w.inactive, Color32::from_rgb(24, 38, 28), LINE),
        (&mut w.hovered, Color32::from_rgb(33, 58, 40), ACCENT.gamma_multiply(0.7)),
        (&mut w.active, Color32::from_rgb(40, 84, 51), ACCENT),
        (&mut w.open, Color32::from_rgb(24, 38, 28), LINE),
    ] {
        x.bg_fill = fill;
        x.weak_bg_fill = fill;
        x.bg_stroke = Stroke::new(1.0f32, line);
        x.fg_stroke = Stroke::new(1.5f32, TEXT);
        x.corner_radius = CornerRadius::same(8);
    }
    ctx.set_visuals(v);
    ctx.style_mut(|s| {
        s.spacing.button_padding = vec2(14.0, 7.0);
        s.spacing.item_spacing = vec2(8.0, 8.0);
        for k in [egui::TextStyle::Body, egui::TextStyle::Button] {
            s.text_styles.insert(k, FontId::proportional(14.5));
        }
    });
}

fn card<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let r = egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0f32, LINE))
        .corner_radius(12)
        .inner_margin(16)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(RichText::new(title).color(ACCENT).strong().size(16.0));
            add(ui)
        })
        .inner;
    ui.add_space(4.0);
    r
}

/// From the measurements: ~200 is best, ~100 is normal for an old remote, below that data is being lost.
fn rate_color(r: f32) -> Color32 {
    match r {
        r if r >= 170.0 => ACCENT,
        r if r >= 85.0 => MID,
        _ => BAD,
    }
}

const LEVEL: [Color32; 3] = [BAD, MID, ACCENT];

fn unix_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn ago(secs: u64) -> String {
    match secs {
        0..=3599 => t("less than an hour ago", "bir saatten kısa süre önce").into(),
        3600..=86399 => tr!("{} h ago", "{} saat önce", secs / 3600),
        _ => tr!("{} days ago", "{} gün önce", secs / 86400),
    }
}

fn dots(now: f64) -> &'static str {
    [".", "..", "...", "...."][(now / 0.4) as usize % 4]
}

struct Say {
    title: String,
    /// Growing dots: it really is working
    busy: bool,
    sub: String,
    color: Color32,
}

fn say(title: impl Into<String>, busy: bool, sub: impl Into<String>, color: Color32) -> Say {
    Say { title: title.into(), busy, sub: sub.into(), color }
}

fn speech(st: &Status, closing: Closing, players: &[(usize, Remote)], s: &Shared) -> (Pose, Say) {
    if closing == Closing::Wait {
        return (Pose::Work, say(t("Giving Bluetooth back to Windows", "Bluetooth Windows'a geri veriliyor"), true, t("The app will close by itself in a moment.", "Uygulama birazdan kendiliğinden kapanacak."), ACCENT));
    }
    if st.phase == Phase::Switching {
        return (Pose::Work, say(t("Changing the dongle's mode", "Dongle'ın modu değiştiriliyor"), true, t("If Windows asks for permission, choose Yes.", "Windows izin isterse Evet de."), ACCENT));
    }
    if st.installing {
        return (Pose::Work, say(t("Getting the virtual controller ready", "Sanal kontrolcü hazırlanıyor"), true, t("If Windows asks for permission, choose Yes. This happens only once.", "Windows izin isterse Evet de. Bu yalnızca bir kez olur."), ACCENT));
    }
    if let Some(e) = &st.error {
        return (Pose::Oops, say(t("Hmm, that didn't work", "Hmm, olmadı"), st.phase == Phase::Searching, e.clone(), BAD));
    }
    let how = t("Press 1 and 2 on the remote at the same time. (If that doesn't work, press the red SYNC button on the back.)", "Kumandada 1 ve 2'ye aynı anda bas. (Çalışmazsa arkadaki kırmızı SYNC tuşuna bas.)");
    let how = match st.turbo {
        Turbo::On(_) => how.to_string(),
        // 1+2 pairs temporarily; SYNC pairs permanently
        _ => format!("{how} {}", t("If you pair with SYNC, the remote remembers this computer.", "SYNC ile eşleştirirsen kumanda bu bilgisayarı hatırlar.")),
    };
    match st.phase {
        Phase::Connecting => return (Pose::Search, say(t("Found one! Connecting", "Buldum! Bağlanıyor"), true, t("Keep the remote close to the dongle.", "Kumandayı dongle'a yakın tut."), ACCENT)),
        Phase::Searching => {
            return (Pose::Search, say(t("Looking for your remote", "Kumandan aranıyor"), true, how, ACCENT));
        }
        _ => {}
    }
    if players.is_empty() {
        return if st.radio {
            (Pose::Idle, say(t("Hi! Press a button on your remote", "Selam! Kumandanda bir tuşa bas"), false, t("First time with this remote? Click “Pair a remote”.", "Bu kumandayı ilk kez mi kullanıyorsun? “Kumanda eşleştir”e tıkla."), ACCENT))
        } else {
            (Pose::Oops, say(t("I can't find Bluetooth", "Bluetooth bulunamadı"), false, t("Plug in the dongle and turn Bluetooth on in Windows.", "Dongle'ı tak ve Windows'ta Bluetooth'u aç."), BAD))
        };
    }
    if let Some((i, _)) = players.iter().find(|p| !s.players[p.0].guitar.load(Relaxed)) {
        return (Pose::Idle, say(tr!("Player {}: where's the guitar?", "Oyuncu {}: gitar nerede?", i + 1), false, t("The remote is connected. Now plug it into the guitar.", "Kumanda bağlı. Şimdi onu gitara tak."), MID));
    }
    let sub = t("Keep this app open while you play.", "Çalarken bu uygulama açık kalsın.");
    (Pose::Idle, say(if players.len() > 1 { t("The band is ready!", "Grup hazır!") } else { t("Ready to rock!", "Çalmaya hazır!") }, false, sub, ACCENT))
}

impl App {
    pub fn new(cc: &eframe::CreationContext) -> Self {
        let mut cfg = Config::load();
        lang::set_turkish(cfg.turkish);
        theme(&cc.egui_ctx);
        let photos = MODELS
            .iter()
            .map(|m| {
                let i = image::load_from_memory(m.png).map(|i| i.to_rgba8()).unwrap_or_default();
                let c = egui::ColorImage::from_rgba_unmultiplied([i.width() as usize, i.height() as usize], &i);
                let o = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
                cc.egui_ctx.load_texture(m.id, c, o)
            })
            .collect();
        let setup = cfg.output != Some(Kind::Keyboard) && !cfg.setup_asked && !output::xbox_available();
        let s = Shared::new(&cfg);
        let ctx = cc.egui_ctx.clone();
        s.on_change(move || ctx.request_repaint());
        #[cfg(not(feature = "demo"))]
        let (tx, th) = engine::spawn(s.clone(), cfg.clone());
        #[cfg(feature = "demo")]
        let (tx, th) = {
            let var = |k: &str| std::env::var(k).unwrap_or_default();
            engine::demo(s.clone(), var("NWU_N").parse().unwrap_or(0));
            lang::set_turkish(var("NWU_TR") == "1");
            s.edit(|x| match var("NWU_S").as_str() {
                "search" => x.phase = Phase::Searching,
                "work" => x.phase = Phase::Switching,
                "error" => x.error = Some("I couldn't find a remote. Press the red SYNC button and try again.".into()),
                "turbo" => x.turbo = Turbo::On("demo".into()),
                _ => {}
            });
            (std::sync::mpsc::channel().0, std::thread::spawn(|| {}))
        };
        if setup {
            cfg.setup_asked = true;
            cfg.save();
            let _ = tx.send(Cmd::Setup); // first launch: a single Windows prompt
        }
        let tab = match std::env::var("NWU_TAB").as_deref() {
            Ok("settings") if cfg!(feature = "demo") => Tab::Settings,
            Ok("history") if cfg!(feature = "demo") => Tab::History,
            Ok("good") if cfg!(feature = "demo") => Tab::Good,
            Ok("advanced") if cfg!(feature = "demo") => Tab::Advanced,
            _ => Tab::Play,
        };
        Self {
            s,
            tx,
            th: Some(th),
            cfg,
            tab,
            photos,
            pandas: Sprites::load(&cc.egui_ctx),
            rate_at: Instant::now(),
            rate: [(0, 0.0); MAX],
            binding: None,
            armed: false,
            confirm_turbo: false,
            angle: Angle::Idle,
            picking: std::env::var("NWU_PICK").ok().filter(|_| cfg!(feature = "demo")),
            deleting: None,
            leaving: vec![],
            show_mine: cfg!(feature = "demo"),
            closing: Closing::No,
        }
    }

    fn apply(&self) {
        self.cfg.save();
        self.cmd(Cmd::Apply(self.cfg.clone()));
    }
    fn cmd(&self, c: Cmd) {
        let _ = self.tx.send(c);
    }

    fn capture_angle(&mut self, players: &[(usize, Remote)]) {
        match self.angle {
            Angle::Count(i, _) if !players.iter().any(|p| p.0 == i) => self.angle = Angle::Done(false, Instant::now()),
            Angle::Count(i, at) if Instant::now() >= at => {
                let a = self.s.players[i].accel.load(Relaxed).to_le_bytes();
                let pose = unit([a[0], a[1], a[2]].map(|x| x as f32 - 128.0));
                if pose.is_some() {
                    self.cfg.tilt_pose = pose;
                    self.apply();
                }
                self.angle = Angle::Done(pose.is_some(), Instant::now());
            }
            Angle::Done(_, at) if at.elapsed() > Duration::from_secs(5) => self.angle = Angle::Idle,
            _ => {}
        }
    }

    fn capture_key(&mut self) {
        let Some(i) = self.binding else { return };
        let k = output::pressed_key();
        if !self.armed {
            self.armed = k.is_none(); // wait until all keys are released first
        } else if let Some(k) = k {
            if k != 0x1B {
                self.cfg.keys[i] = k;
                self.apply();
            }
            self.binding = None;
        }
    }

    /// The window doesn't close while 200 Hz mode is on: Bluetooth is given back first, then it closes by itself.
    fn guard_close(&mut self, ctx: &egui::Context, st: &Status) {
        let turbo = matches!(st.turbo, Turbo::On(_));
        let busy = st.phase == Phase::Switching;
        if ctx.input(|i| i.viewport().close_requested()) && self.closing != Closing::Force && (turbo || busy) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if matches!(self.closing, Closing::No | Closing::Failed) {
                self.start_off();
            }
        }
        if self.closing == Closing::Wait && !busy {
            if !turbo {
                self.closing = Closing::Force;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if st.off_error.is_some() {
                self.closing = Closing::Failed;
            }
        }
        if self.closing == Closing::Failed {
            egui::Modal::new("close".into()).show(ctx, |ui| {
                ui.set_width(430.0);
                ui.label(RichText::new(t("200 Hz mode is still on", "200 Hz modu hâlâ açık")).size(20.0).strong().color(BAD));
                if let Some(e) = &st.off_error {
                    ui.label(e);
                }
                ui.label(t("If you leave it like this, your other Bluetooth devices won't work with this dongle.", "Böyle bırakırsan diğer Bluetooth cihazların bu dongle ile çalışmaz."));
                ui.horizontal(|ui| {
                    if ui.button(RichText::new(t("Turn it off and close", "Kapat ve çık")).strong().color(ACCENT)).clicked() {
                        self.start_off();
                    }
                    if ui.button(t("Go back", "Geri dön")).clicked() {
                        self.closing = Closing::No;
                    }
                    if ui.button(RichText::new(t("Close anyway", "Yine de çık")).color(BAD)).clicked() {
                        self.closing = Closing::Force;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
        }
    }
    fn start_off(&mut self) {
        self.closing = Closing::Wait;
        self.s.status.lock().unwrap().off_error = None;
        self.cmd(Cmd::SetTurbo(false));
    }

    // ------------------------------------------------ top: pandas and the speech bubble

    fn stage(&mut self, ui: &mut egui::Ui, st: &Status, players: &[(usize, Remote)], now: f64) {
        let (pose, say) = speech(st, self.closing, players, &self.s);
        let extra = players.is_empty(); // a new panda only appears when a new remote connects
        let n = players.len() + extra as usize;

        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 204.0), Sense::hover());
        let p = ui.painter_at(r);
        p.rect_filled(r, 14.0, Color32::from_rgb(9, 15, 11));
        p.line_segment([pos2(r.left(), r.bottom() - 18.0), pos2(r.right(), r.bottom() - 18.0)], Stroke::new(1.0f32, LINE));
        p.rect_stroke(r, 14.0, Stroke::new(1.0f32, LINE), StrokeKind::Inside);

        let room = (r.width() - 285.0) / n as f32;
        let w = room.min(150.0);
        // Make one art pixel a whole number of screen pixels so all squares are the same size
        let ppp = ui.ctx().pixels_per_point();
        let px = ((w.min(146.0) / panda::W * ppp).floor().max(1.0)) / ppp;
        let at = |i: usize| {
            let q = pos2(r.left() + 14.0 + w * (i as f32 + 0.5) - panda::W * px / 2.0, r.bottom() - 18.0 - panda::H * px);
            pos2((q.x * ppp).round() / ppp, (q.y * ppp).round() / ppp)
        };
        for (k, (i, _)) in players.iter().enumerate() {
            let pose = if self.s.players[*i].guitar.load(Relaxed) { Pose::Play } else { Pose::Idle };
            self.pandas.draw(&p, at(k), px, pose, *i, now);
        }
        if extra {
            self.pandas.draw(&p, at(0), px, pose, 0, now);
        }

        // Speech bubble
        let left = r.left() + 14.0 + w * n as f32 + 22.0;
        let b = Rect::from_min_max(pos2(left, r.top() + 22.0), pos2((left + 430.0).min(r.right() - 14.0), r.bottom() - 58.0));
        let (fill, edge) = (Color32::from_rgb(18, 30, 22), Stroke::new(1.5f32, say.color.gamma_multiply(0.75)));
        p.rect(b, 14.0, fill, edge, StrokeKind::Inside);
        let ty = b.top() + 58.0;
        p.add(Shape::convex_polygon(vec![pos2(b.left() + 1.5, ty - 9.0), pos2(b.left() - 15.0, ty + 7.0), pos2(b.left() + 1.5, ty + 9.0)], fill, Stroke::NONE));
        p.line_segment([pos2(b.left() + 0.5, ty - 9.0), pos2(b.left() - 15.0, ty + 7.0)], edge);
        p.line_segment([pos2(b.left() - 15.0, ty + 7.0), pos2(b.left() + 0.5, ty + 9.0)], edge);
        let make = |size: f32| {
        let mut job = egui::text::LayoutJob { wrap: egui::text::TextWrapping { max_width: b.width() - 32.0, ..Default::default() }, ..Default::default() };
        let f = |s: f32, c: Color32| egui::TextFormat { font_id: FontId::proportional(s), color: c, ..Default::default() };
        job.append(&say.title, 0.0, f(19.0, say.color));
        if say.busy {
            // All four dots always take up space and only the current ones are visible, so the text doesn't move.
            let on = dots(now);
            job.append(on, 0.0, f(19.0, say.color));
            job.append(&"...."[on.len()..], 0.0, f(19.0, Color32::TRANSPARENT));
        }
        job.append("\n", 0.0, f(6.0, DIM));
        job.append(&say.sub, 0.0, egui::TextFormat { line_height: Some(size * 1.42), ..f(size, TEXT) });
        p.layout_job(job)
        };
        // When the bubble is narrow, the text shrinks instead of overflowing
        let mut g = make(14.5);
        for size in [13.0, 11.5, 10.5] {
            if g.size().y > b.height() - 10.0 {
                g = make(size);
            }
        }
        p.galley(pos2(b.left() + 16.0, b.center().y - g.size().y / 2.0), g, TEXT);
    }

    // ------------------------------------------------ player card

    fn player(&mut self, ui: &mut egui::Ui, i: usize, remote: &Remote) {
        let x = self.s.clone();
        let x = &x.players[i];
        let live = x.live.load(Relaxed);
        let (b, whammy) = (live as u16, (live >> 16) as f32 / 255.0);
        let e = self.cfg.remotes.get(&remote.key).cloned().unwrap_or_default();
        let (m, picked) = (remotes::index(&e.photo), e.picked);
        egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0f32, GUITARS[i].gamma_multiply(0.55))).corner_radius(12).inner_margin(14).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_top(|ui| {
                let (r, resp) = ui.allocate_exact_size(vec2(74.0, 176.0), Sense::click());
                let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).on_hover_text(t("Click to choose the photo of your remote", "Kumandanın fotoğrafını seçmek için tıkla"));
                ui.painter().rect(r, 10.0, Color32::from_rgb(22, 33, 26), Stroke::new(1.0f32, if resp.hovered() { ACCENT } else { LINE }), StrokeKind::Inside);
                self.photo(ui, m, r.shrink(8.0));
                if resp.clicked() {
                    self.picking = Some(remote.key.clone());
                }
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(tr!("PLAYER {}", "OYUNCU {}", i + 1)).size(12.0).strong().color(GUITARS[i]));
                        let bat = x.battery.load(Relaxed);
                        if bat != 255 {
                            ui.label(RichText::new(tr!("Battery {}%", "Pil %{}", bat)).size(12.0).color(if bat < 15 { BAD } else { DIM }));
                        }
                    });
                    ui.label(RichText::new(MODELS[m].name(e.gen())).size(18.0).strong());
                    if !picked {
                        ui.label(RichText::new(t("Not this one? Click the photo.", "Bu değil mi? Fotoğrafa tıkla.")).size(12.0).color(DIM));
                    }
                    let v = self.rate[i].1;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        ui.label(RichText::new(format!("{v:.0}")).size(25.0).strong().color(rate_color(v)));
                        ui.label(RichText::new(t("updates per second", "veri / saniye")).size(12.5).color(DIM));
                    })
                    .response
                    .on_hover_text(t("How often the guitar sends data. Green: about 200, the best. Yellow: about 100, normal for older remotes. Red: slower than normal.", "Gitarın saniyede kaç kez veri gönderdiği. Yeşil: 200 civarı, en iyisi. Sarı: 100 civarı, eski kumandalarda normal. Kırmızı: normalden yavaş."));
                    self.frets(ui, b, whammy);
                    if ui.button(t("Disconnect", "Bağlantıyı kes")).clicked() {
                        self.cmd(Cmd::Disconnect(i));
                    }
                });
            });
        });
    }

    fn photo(&self, ui: &egui::Ui, m: usize, r: Rect) {
        let s = self.photos[m].size_vec2();
        let k = (r.width() / s.x).min(r.height() / s.y);
        ui.painter().image(self.photos[m].id(), Rect::from_center_size(r.center(), s * k), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
    }

    fn frets(&self, ui: &mut egui::Ui, b: u16, whammy: f32) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width().min(260.0), 40.0), Sense::hover());
        let p = ui.painter();
        let w = r.width() / 6.0;
        for i in 0..5 {
            let at = pos2(r.left() + w * (i as f32 + 0.5), r.top() + 13.0);
            if b & BITS[i] != 0 {
                p.circle_filled(at, 16.0, FRETS[i].gamma_multiply(0.25));
                p.circle_filled(at, 12.5, FRETS[i]);
            } else {
                p.circle_stroke(at, 11.0, Stroke::new(2.5f32, FRETS[i].gamma_multiply(0.55)));
            }
        }
        for (bit, up) in [(UP, -1.0f32), (DOWN, 1.0f32)] {
            let c = pos2(r.left() + w * 5.5, r.top() + 13.0 + up * 8.0);
            let col = if b & bit != 0 { TEXT } else { Color32::from_rgb(52, 70, 58) };
            p.add(Shape::convex_polygon(vec![c + vec2(-8.0, -up * 4.0), c + vec2(8.0, -up * 4.0), c + vec2(0.0, up * 5.0)], col, Stroke::NONE));
        }
        let bar = Rect::from_min_size(pos2(r.left() + 6.0, r.top() + 32.0), vec2(w * 5.0 - 12.0, 5.0));
        p.rect_filled(bar, 3.0, Color32::from_rgb(30, 45, 35));
        p.rect_filled(Rect::from_min_size(bar.min, vec2(bar.width() * whammy, 5.0)), 3.0, ACCENT);
        if b & TILT != 0 {
            p.text(pos2(r.left() + w * 5.5, r.top() + 34.0), Align2::CENTER_CENTER, "★", FontId::proportional(15.0), Color32::from_rgb(120, 225, 255));
        }
    }

    // ------------------------------------------------ tabs

    fn play(&mut self, ui: &mut egui::Ui, st: &Status, players: &[(usize, Remote)]) {
        if !players.is_empty() {
            let cols = if players.len() > 1 && ui.available_width() > 600.0 { 2 } else { 1 };
            for row in players.chunks(cols) {
                ui.columns(cols, |c| {
                    for (ui, (i, r)) in c.iter_mut().zip(row) {
                        self.player(ui, *i, r);
                    }
                });
            }
        }
        let searching = matches!(st.phase, Phase::Searching | Phase::Connecting);
        let turbo = matches!(st.turbo, Turbo::On(_));
        if st.phase != Phase::Switching && players.len() < MAX && st.radio {
            ui.horizontal(|ui| {
                let big = |s: &str, c: Color32| egui::Button::new(RichText::new(s).size(16.0).strong().color(c)).min_size(vec2(200.0, 40.0));
                if searching && !(turbo && players.is_empty()) {
                    if ui.add(big(t("Stop looking", "Aramayı durdur"), TEXT)).clicked() {
                        self.cmd(Cmd::CancelPair);
                    }
                } else if !searching {
                    let s = if players.is_empty() { t("Pair a remote", "Kumanda eşleştir") } else { t("Add another player", "Oyuncu ekle") };
                    if ui.add(big(s, ACCENT)).clicked() {
                        self.cmd(Cmd::Pair);
                    }
                    if !players.is_empty() {
                        ui.label(RichText::new(t("Up to 4 guitars. Already paired ones join when you press a button.", "En fazla 4 gitar. Eşleşmiş kumanda, tuşuna basınca katılır.")).color(DIM).size(13.0));
                    }
                }
            });
            ui.add_space(4.0);
        }
        self.output_notice(ui, st);
        self.turbo_card(ui, st);
    }

    fn output_notice(&mut self, ui: &mut egui::Ui, st: &Status) {
        let missing = !st.xbox && !st.installing && self.cfg.output != Some(Kind::Keyboard);
        if !missing && st.output_error.is_none() {
            return;
        }
        card(ui, t("Virtual controller", "Sanal kontrolcü"), |ui| {
            if let Some(e) = &st.output_error {
                ui.label(RichText::new(e).color(BAD));
            }
            if missing {
                ui.label(t("The game needs a virtual Xbox controller for whammy, tilt and co-op. It is built into this app, and Windows asks for permission once.", "Whammy, tilt ve birlikte oynama için oyuna sanal bir Xbox kontrolcüsü gerekiyor. Uygulamanın içinde hazır, Windows bir kez izin ister."));
                if ui.button(t("Set it up", "Hazırla")).clicked() {
                    self.cmd(Cmd::Setup);
                }
            }
        });
    }

    fn turbo_card(&mut self, ui: &mut egui::Ui, st: &Status) {
        card(ui, t("200 Hz mode", "200 Hz modu"), |ui| {
            ui.label(t(
                "If your dongle supports it, this turns on 200 Hz Bluetooth mode, which makes your guitar a little faster, mostly with older remotes. You can't use other Bluetooth devices while this mode is active.",
                "Dongle'ın destekliyorsa 200 Hz Bluetooth modunu açar. Bu, daha çok eski kumandalarda hızını az da olsa artırır. Bu mod açıkken başka Bluetooth cihazları kullanamazsın.",
            ));
            let idle = st.phase != Phase::Switching;
            match &st.turbo {
                Turbo::Unavailable(e) => {
                    ui.add_enabled(false, egui::Button::new(t("Turn on", "Aç")));
                    ui.label(RichText::new(e).color(MID));
                }
                Turbo::Off(_) if !self.confirm_turbo => {
                    if ui.add_enabled(idle, egui::Button::new(t("Turn on", "Aç"))).clicked() {
                        self.confirm_turbo = true;
                    }
                }
                Turbo::Off(_) => {
                    ui.label(RichText::new(t("Bluetooth headphones, keyboards and mice on this dongle will stop until you turn it off. Closing the app turns it off for you. Windows will ask for permission.", "Bu dongle'a bağlı Bluetooth kulaklık, klavye ve fareler, modu kapatana kadar çalışmaz. Uygulamayı kapatınca mod da kendiliğinden kapanır. Windows izin isteyecek.")).color(MID));
                    ui.horizontal(|ui| {
                        if ui.button(RichText::new(t("Got it, turn on", "Anladım, aç")).strong().color(ACCENT)).clicked() {
                            self.confirm_turbo = false;
                            self.cmd(Cmd::SetTurbo(true));
                        }
                        if ui.button(t("Cancel", "Vazgeç")).clicked() {
                            self.confirm_turbo = false;
                        }
                    });
                }
                Turbo::On(_) => {
                    ui.label(RichText::new(t("It's on. It turns off by itself when you close the app.", "Açık. Uygulamayı kapatınca kendiliğinden kapanır.")).strong().color(ACCENT));
                    if ui.add_enabled(idle, egui::Button::new(t("Turn off", "Kapat"))).clicked() {
                        self.cmd(Cmd::SetTurbo(false));
                    }
                }
            }
            if let (Some(e), Closing::No) = (&st.off_error, self.closing) {
                ui.label(RichText::new(e).color(BAD));
            }
        });
    }

    fn history(&mut self, ui: &mut egui::Ui, players: &[(usize, Remote)]) {
        card(ui, t("Wiimote history", "Wiimote geçmişi"), |ui| {
            ui.label(RichText::new(t("Every remote you have connected. Deleting one also removes its pairing from Windows, so you'll need to pair it again to use it.", "Bağladığın bütün kumandalar. Sildiğin kumandanın Windows'taki eşleşmesi de kalkar, kullanmak için yeniden eşleştirmen gerekir.")).color(DIM));
            if self.cfg.remotes.is_empty() {
                ui.label(t("Nothing here yet. Connect a remote and it will show up.", "Henüz kumanda yok. Bir kumanda bağlayınca burada görünür."));
            }
        });
        let slot = |k: &str| players.iter().find(|p| p.1.key == k).map(|p| p.0);
        let mut list: Vec<(String, Entry)> = self.cfg.remotes.iter().map(|(k, e)| (k.clone(), e.clone())).collect();
        list.sort_by_key(|(k, e)| (slot(k).unwrap_or(MAX), std::cmp::Reverse(e.seen)));
        for (key, e) in list {
            let on = slot(&key);
            let edge = on.map_or(LINE, |i| GUITARS[i].gamma_multiply(0.55));
            egui::Frame::new().fill(PANEL).stroke(Stroke::new(1.0f32, edge)).corner_radius(12).inner_margin(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let m = remotes::index(&e.photo);
                    let (r, _) = ui.allocate_exact_size(vec2(44.0, 84.0), Sense::hover());
                    self.photo(ui, m, r);
                    ui.add_space(6.0);
                    ui.vertical(|ui| {
                        ui.label(RichText::new(MODELS[m].name(e.gen())).size(17.0).strong());
                        if let Some(g) = e.gen {
                            ui.label(RichText::new(g.name()).size(13.0).color(LEVEL[g.level()]));
                        }
                        match on {
                            Some(i) => ui.label(RichText::new(tr!("Connected now, player {}", "Şu an bağlı, oyuncu {}", i + 1)).size(13.0).color(ACCENT)),
                            None if e.seen > 0 => ui.label(RichText::new(tr!("Last connected {}", "Son bağlantı: {}", ago(unix_now().saturating_sub(e.seen)))).size(13.0).color(DIM)),
                            None => ui.label(RichText::new(t("Not connected", "Bağlı değil")).size(13.0).color(DIM)),
                        };
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if self.deleting.as_ref() != Some(&key) {
                            if ui.button(RichText::new(t("Delete", "Sil")).color(BAD)).clicked() {
                                self.deleting = Some(key.clone());
                            }
                            return;
                        }
                        if ui.button(t("Cancel", "Vazgeç")).clicked() {
                            self.deleting = None;
                        }
                        if ui.button(RichText::new(t("Yes, delete", "Evet, sil")).strong().color(BAD)).clicked() {
                            self.delete(&key, on);
                        }
                    });
                });
            });
        }
    }

    fn delete(&mut self, key: &str, slot: Option<usize>) {
        self.deleting = None;
        self.cfg.remotes.remove(key);
        self.cfg.forget.push(key.into()); // removed from Windows once the connection closes (and 200 Hz mode is off)
        self.cfg.save();
        if let Some(i) = slot {
            self.leaving.push(key.into());
            self.cmd(Cmd::Disconnect(i));
        }
    }

    fn good(&mut self, ui: &mut egui::Ui, st: &Status, players: &[(usize, Remote)]) {
        card(ui, t("Which one is mine?", "Benimki hangisi?"), |ui| {
            if players.is_empty() {
                ui.label(RichText::new(t("Connect a remote and I'll tell you.", "Bir kumanda bağla, söyleyeyim.")).color(DIM));
                return;
            }
            if !self.show_mine {
                if ui.button(RichText::new(t("Which one is mine?", "Benimki hangisi?")).size(16.0).strong().color(ACCENT)).clicked() {
                    self.show_mine = true;
                }
                return;
            }
            for (i, r) in players {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(tr!("PLAYER {}", "OYUNCU {}", i + 1)).size(12.0).strong().color(GUITARS[*i]));
                    // If it hasn't answered yet, look at its entry in the history
                    match self.cfg.remotes.get(&r.key).and_then(|e| e.gen) {
                        Some(g) => {
                            ui.label(RichText::new(g.name()).size(16.0).strong());
                            ui.label(RichText::new(g.verdict()).size(14.5).strong().color(LEVEL[g.level()]));
                        }
                        None => {
                            ui.label(t("I couldn't tell yet. Reconnect the remote and look again.", "Henüz anlayamadım. Kumandayı yeniden bağlayıp tekrar bak."));
                        }
                    }
                });
                let v = self.rate[*i].1;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(t("Right now:", "Şu an:")).color(DIM));
                    ui.label(RichText::new(tr!("{} updates per second", "saniyede {} veri", v.round())).strong().color(rate_color(v)));
                    if matches!(st.turbo, Turbo::On(_)) {
                        ui.label(RichText::new(t("(200 Hz mode is on)", "(200 Hz modu açık)")).color(DIM));
                    }
                });
            }
        });
        for g in GENS {
            let c = LEVEL[g.level()];
            card(ui, g.name(), |ui| {
                ui.label(RichText::new(g.verdict()).size(15.5).strong().color(c));
                ui.label(RichText::new(g.about()).color(DIM));
                let (normal, fast) = g.speed();
                egui::Grid::new(g.name()).num_columns(2).spacing([18.0, 4.0]).show(ui, |ui| {
                    for (a, b) in [(t("Normal mode", "Normal mod"), normal), (t("200 Hz mode", "200 Hz modu"), fast)] {
                        ui.label(RichText::new(a).color(DIM));
                        ui.label(b);
                        ui.end_row();
                    }
                });
            });
        }
        ui.label(RichText::new(t(
            "The ms value is the average wait for the next update, not the total delay. Measured with a CSR8510 dongle, 20 seconds per test, one remote of each kind. Color doesn't affect speed.",
            "ms değeri bir sonraki veriye kadar geçen ortalama süredir, toplam gecikme değildir. CSR8510 dongle ile, her türden bir kumandayla, 20 saniyelik testlerle ölçüldü. Renk hızı etkilemez.",
        )).size(12.5).color(DIM));
    }

    fn settings(&mut self, ui: &mut egui::Ui, players: &[(usize, Remote)]) {
        card(ui, t("Language", "Dil"), |ui| {
            ui.horizontal(|ui| {
                let was = self.cfg.turkish;
                ui.selectable_value(&mut self.cfg.turkish, false, "English");
                ui.selectable_value(&mut self.cfg.turkish, true, "Türkçe");
                if was != self.cfg.turkish {
                    lang::set_turkish(self.cfg.turkish);
                    self.cfg.save();
                }
            });
        });
        card(ui, t("Star power by tilting", "Gitarı kaldırınca star power"), |ui| {
            if ui.checkbox(&mut self.cfg.tilt, t("Raise the neck of the guitar to use star power", "Gitarın sapını yukarı kaldırınca star power açılsın")).changed() {
                self.angle = Angle::Idle;
                self.apply();
            }
            if !self.cfg.tilt {
                return;
            }
            ui.label(RichText::new(t("Want a different angle? Press the button, raise the guitar to where you want star power to turn on, and hold it still.", "Farklı bir açı mı istiyorsun? Düğmeye bas, gitarı star power açılmasını istediğin gibi kaldır ve sabit tut.")).color(DIM));
            ui.horizontal_wrapped(|ui| {
                if let Angle::Count(_, at) = self.angle {
                    let left = at.saturating_duration_since(Instant::now()).as_secs_f32().ceil().max(1.0);
                    ui.label(RichText::new(tr!("Raise the guitar and hold it still: {}", "Gitarı kaldır ve sabit tut: {}", left)).size(17.0).strong().color(MID));
                    if ui.button(t("Cancel", "Vazgeç")).clicked() {
                        self.angle = Angle::Idle;
                    }
                    return;
                }
                for (i, _) in players {
                    if ui.button(tr!("Save player {}'s angle", "Oyuncu {}'in açısını kaydet", i + 1)).clicked() {
                        self.angle = Angle::Count(*i, Instant::now() + Duration::from_secs(3));
                    }
                }
                if players.is_empty() {
                    ui.label(RichText::new(t("Connect a guitar first.", "Önce bir gitar bağla.")).color(DIM));
                }
                if self.cfg.tilt_pose.is_some() && ui.button(t("Use the default angle", "Hazır açıya dön")).clicked() {
                    self.cfg.tilt_pose = None;
                    self.angle = Angle::Idle;
                    self.apply();
                }
            });
            if let Angle::Done(ok, _) = self.angle {
                ui.label(if ok {
                    RichText::new(t("Saved", "Kaydedildi")).strong().color(ACCENT)
                } else {
                    RichText::new(t("Couldn't save. Check that the guitar is connected and try again.", "Kaydedilemedi. Gitarın bağlı olduğuna bakıp tekrar dene.")).color(BAD)
                });
            }
        });
        card(ui, t("About", "Hakkında"), |ui| {
            ui.label(format!("{} {}", crate::NAME, env!("CARGO_PKG_VERSION")));
            ui.collapsing(t("Photo credits", "Fotoğrafların kaynakları"), |ui| {
                ui.label(RichText::new(remotes::credits()).size(12.5).color(DIM));
            });
        });
    }

    fn advanced(&mut self, ui: &mut egui::Ui, st: &Status) {
        card(ui, t("How the game sees your guitar", "Oyun gitarını nasıl görsün?"), |ui| {
            let auto = if st.xbox { Kind::Xbox } else { Kind::Keyboard };
            let now = self.cfg.output.unwrap_or(auto);
            let mut k = now;
            for (v, on, name, text) in [
                (
                    Kind::Xbox,
                    st.xbox,
                    t("Xbox controller (recommended)", "Xbox kontrolcüsü (önerilen)"),
                    t("The game sees an Xbox controller. Everything works: frets, strum, whammy, tilt and up to 4 players. Leave it here unless you have a reason not to.", "Oyun bir Xbox kontrolcüsü görür. Her şey çalışır: perdeler, strum, whammy, tilt ve 4 kişiye kadar oyun. Özel bir sebebin yoksa burada bırak."),
                ),
                (
                    Kind::Keyboard,
                    true,
                    t("Keyboard mode", "Klavye modu"),
                    t("Your guitar types on the keyboard: when you press the green fret, Windows thinks you pressed the A key. Use it only if the virtual controller can't be set up, for example on a school or work computer where you don't have administrator rights.\n\nLimits: whammy doesn't work, only one player can play, and if you switch to another window your guitar will type letters there.", "Gitarın klavyede tuşa basıyormuş gibi davranır: yeşil perdeye bastığında Windows A tuşuna basıldığını sanır. Bunu yalnızca sanal kontrolcü kurulamıyorsa kullan, örneğin yönetici iznin olmayan bir okul ya da iş bilgisayarında.\n\nEksikleri: whammy çalışmaz, tek kişi oynayabilir ve başka bir pencereye geçersen gitarın oraya harf yazar."),
                ),
            ] {
                ui.add_enabled_ui(on, |ui| ui.radio_value(&mut k, v, RichText::new(name).size(16.0).strong()));
                ui.indent(name, |ui| ui.label(RichText::new(text).color(DIM)));
                ui.add_space(4.0);
            }
            if k != now {
                self.cfg.output = (k == Kind::Keyboard).then_some(k); // Xbox = automatic
                self.apply();
            }
        });
        if self.cfg.output == Some(Kind::Keyboard) || !st.xbox {
            card(ui, t("Keyboard keys", "Klavye tuşları"), |ui| {
                ui.label(RichText::new(t("Click a key to change it. Esc cancels.", "Değiştirmek için tuşa tıkla. Esc vazgeçer.")).color(DIM));
                egui::Grid::new("keys").num_columns(4).spacing([18.0, 8.0]).show(ui, |ui| {
                    for (i, (_, en, tr)) in ACTIONS.iter().enumerate() {
                        ui.label(t(en, tr));
                        let s = if self.binding == Some(i) { t("Press a key…", "Bir tuşa bas…").into() } else { output::key_name(self.cfg.keys[i]) };
                        if ui.add(egui::Button::new(s).min_size(vec2(120.0, 0.0))).clicked() {
                            (self.binding, self.armed) = (Some(i), false);
                        }
                        if i % 2 == 1 {
                            ui.end_row();
                        }
                    }
                });
            });
        }
        self.output_notice(ui, st);
    }

    fn picker(&mut self, ctx: &egui::Context) {
        let Some(key) = self.picking.clone() else { return };
        let r = egui::Modal::new("photo".into()).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.label(RichText::new(t("Which remote is this?", "Bu hangi kumanda?")).size(20.0).strong().color(ACCENT));
            ui.label(RichText::new(t("Bluetooth doesn't tell me its color, so pick it once and I'll remember.", "Bluetooth kumandanın rengini söylemiyor. Bir kez seç, sonra hep hatırlarım.")).color(DIM));
            egui::Grid::new("photos").spacing([10.0, 10.0]).show(ui, |ui| {
                let gen = self.cfg.remotes.get(&key).map(Entry::gen).unwrap_or(Gen::Original);
                for (n, (i, m)) in MODELS.iter().enumerate().filter(|x| x.1.fits(gen)).enumerate() {
                    let (r, resp) = ui.allocate_exact_size(vec2(130.0, 176.0), Sense::click());
                    let on = self.cfg.remotes.get(&key).is_some_and(|x| x.photo == m.id);
                    let edge = if on || resp.hovered() { ACCENT } else { LINE };
                    ui.painter().rect(r, 10.0, Color32::from_rgb(22, 33, 26), Stroke::new(if on { 2.0f32 } else { 1.0 }, edge), StrokeKind::Inside);
                    self.photo(ui, i, Rect::from_min_max(r.min + Vec2::splat(8.0), r.max - vec2(8.0, 42.0)));
                    let g = ui.painter().layout(m.name(gen), FontId::proportional(12.5), TEXT, 116.0);
                    ui.painter().galley(pos2(r.center().x - g.size().x / 2.0, r.bottom() - 21.0 - g.size().y / 2.0), g, TEXT);
                    if resp.clicked() {
                        let e = self.cfg.remotes.entry(key.clone()).or_default();
                        (e.photo, e.picked) = (m.id.into(), true);
                        self.cfg.save();
                        self.picking = None;
                    }
                    if n % 4 == 3 {
                        ui.end_row();
                    }
                }
            });
        });
        if r.should_close() {
            self.picking = None;
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.capture_key();
        let st = self.s.status.lock().unwrap().clone();
        self.guard_close(ctx, &st);
        // Draw less while the game is in front, and nothing while minimized.
        let (focused, hidden, now) = ctx.input(|i| (i.focused, i.viewport().minimized == Some(true), i.time));
        ctx.request_repaint_after(Duration::from_millis(if hidden { 1000 } else if focused || self.binding.is_some() { 33 } else { 100 }));

        let players: Vec<(usize, Remote)> = (0..MAX).filter_map(|i| self.s.players[i].remote.lock().unwrap().clone().map(|r| (i, r))).collect();
        self.capture_angle(&players);
        self.leaving.retain(|k| players.iter().any(|p| &p.1.key == k));
        let players: Vec<_> = players.into_iter().filter(|p| !self.leaving.contains(&p.1.key)).collect();
        for (i, r) in &players {
            let changed = remotes::remember(&mut self.cfg.remotes, &r.key, self.s.players[*i].gen(r), unix_now());
            let waiting = self.cfg.forget.len();
            self.cfg.forget.retain(|k| k != &r.key); // it reconnected: don't delete it anymore
            if (changed || waiting != self.cfg.forget.len()) && !cfg!(feature = "demo") {
                self.cfg.save();
            }
        }
        if self.leaving.is_empty() && !self.cfg.forget.is_empty() && st.radio && st.phase == Phase::Idle && !matches!(st.turbo, Turbo::On(_)) {
            for k in std::mem::take(&mut self.cfg.forget) {
                self.cmd(Cmd::Forget(k));
            }
            self.cfg.save();
        }
        let dt = self.rate_at.elapsed().as_secs_f32();
        if dt >= 1.0 {
            self.rate_at = Instant::now();
            for (x, p) in self.rate.iter_mut().zip(&self.s.players) {
                let n = p.reports.load(Relaxed);
                *x = (n, n.wrapping_sub(x.0) as f32 / dt);
            }
        }

        egui::TopBottomPanel::bottom("footer").show_separator_line(false).frame(egui::Frame::new().fill(BG).inner_margin(egui::Margin { left: 14, right: 14, top: 0, bottom: 6 })).show(ctx, |ui| {
            ui.vertical_centered(|ui| ui.label(RichText::new(t("Not affiliated with Nintendo.", "Nintendo ile ilişkili değildir.")).size(11.5).color(DIM)));
        });
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG).inner_margin(14)).show(ctx, |ui| {
            ui.horizontal(|ui| {
                let wide = ui.available_width() > 800.0;
                ui.label(RichText::new("NELFENSE").size(17.0).strong().color(ACCENT));
                if wide {
                    ui.label(RichText::new("WIITAR UTILITY").size(17.0).color(TEXT));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    for (v, s) in [(Tab::Advanced, t("Advanced", "Gelişmiş")), (Tab::Settings, t("Settings", "Ayarlar")), (Tab::Good, t("Is my Wiimote good?", "Wiimote'um iyi mi?")), (Tab::History, t("Wiimote history", "Wiimote geçmişi")), (Tab::Play, t("Connect", "Bağlan"))] {
                        let on = self.tab == v;
                        if ui.add(egui::Button::new(RichText::new(s).color(if on { ACCENT } else { DIM })).selected(on).corner_radius(8)).clicked() {
                            self.tab = v;
                            self.binding = None;
                            self.deleting = None;
                            self.angle = Angle::Idle;
                        }
                    }
                });
            });
            self.stage(ui, &st, &players, now);
            ui.add_space(4.0);
            egui::ScrollArea::vertical().id_salt(self.tab as u8).auto_shrink(false).show(ui, |ui| match self.tab {
                Tab::Play => self.play(ui, &st, &players),
                Tab::History => self.history(ui, &players),
                Tab::Good => self.good(ui, &st, &players),
                Tab::Settings => self.settings(ui, &players),
                Tab::Advanced => self.advanced(ui, &st),
            });
        });
        self.picker(ctx);
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.cmd(Cmd::Quit);
        self.s.release_all(); // release any pressed keys right away
        // The window closes even if the manager thread is stuck in a Windows call.
        let end = Instant::now() + Duration::from_millis(2500);
        while self.th.as_ref().is_some_and(|t| !t.is_finished()) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
