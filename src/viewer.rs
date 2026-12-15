//! The slideshow window.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{
    self, Color32, ColorImage, Key, Rect, TextureHandle, TextureOptions, pos2, vec2,
};
use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;
use typst_render::RenderOptions;

use crate::compile::{self, Compiled, GifPlacement};

/// How long the mouse must be still before the cursor is hidden in full screen.
const CURSOR_HIDE_AFTER: Duration = Duration::from_secs(2);

/// Target width in pixels of rendered pages.
const PAGE_PIXELS: f32 = 2560.0;

/// A decoded frame and how long to show it.
type FrameMsg = (ColorImage, Duration);

/// Plays a GIF by decoding it on a background thread, one frame at a time.
///
/// Only a few frames are ever in memory, so long or large GIFs (for example
/// screen recordings) work. The thread stops when the player is dropped.
struct Player {
    rx: Receiver<Result<FrameMsg, String>>,
    texture: Option<TextureHandle>,
    shown_at: Instant,
    delay: Duration,
    failed: bool,
}

impl Player {
    fn start(path: PathBuf) -> Self {
        let (tx, rx) = mpsc::sync_channel(3);
        thread::spawn(move || stream_gif(&path, &tx));
        Self {
            rx,
            texture: None,
            shown_at: Instant::now(),
            delay: Duration::ZERO,
            failed: false,
        }
    }

    /// Shows the next frame if the current one has been up long enough.
    fn update(&mut self, ctx: &egui::Context) -> Option<&TextureHandle> {
        let due = self.texture.is_none() || self.shown_at.elapsed() >= self.delay;
        if due && !self.failed {
            match self.rx.try_recv() {
                Ok(Ok((image, delay))) => {
                    if let Some(texture) = &mut self.texture {
                        texture.set(image, TextureOptions::LINEAR);
                    } else {
                        self.texture = Some(ctx.load_texture("gif", image, TextureOptions::LINEAR));
                    }
                    self.shown_at = Instant::now();
                    self.delay = delay;
                }
                Ok(Err(message)) => {
                    eprintln!("polyclops: {message}");
                    self.failed = true;
                }
                Err(_) => {}
            }
        }
        self.texture.as_ref()
    }
}

/// Decodes `path` in a loop, sending frames until the receiver is dropped.
fn stream_gif(path: &Path, tx: &SyncSender<Result<FrameMsg, String>>) {
    loop {
        match stream_once(path, tx) {
            Ok(true) => {}
            Ok(false) => return,
            Err(e) => {
                // A failed send only means the player is gone already.
                let _ = tx.send(Err(format!("{}: {e:#}", path.display())));
                return;
            }
        }
    }
}

/// Sends every frame once. Returns `Ok(false)` if the receiver is gone.
fn stream_once(path: &Path, tx: &SyncSender<Result<FrameMsg, String>>) -> Result<bool> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let decoder = GifDecoder::new(file)?;
    let mut count = 0_usize;
    for frame in decoder.into_frames() {
        let frame = frame?;
        let (num, den) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(num / den.max(1)).max(20));
        let buf = frame.into_buffer();
        let size = [buf.width() as usize, buf.height() as usize];
        let image = ColorImage::from_rgba_unmultiplied(size, buf.as_raw());
        if tx.send(Ok((image, delay))).is_err() {
            return Ok(false);
        }
        count += 1;
    }
    if count == 0 {
        return Err(anyhow!("no frames"));
    }
    Ok(true)
}

struct App {
    input: PathBuf,
    compiled: Compiled,
    page: usize,
    pages: HashMap<usize, TextureHandle>,
    players: HashMap<PathBuf, Player>,
    status: Option<String>,
    last_mouse_move: Instant,
}

impl App {
    fn page_texture(&mut self, ctx: &egui::Context) -> Option<&TextureHandle> {
        let page = self.page;
        if let std::collections::hash_map::Entry::Vacant(e) = self.pages.entry(page) {
            let typst_page = self.compiled.document.pages().get(page)?;
            let width_pt = compile::to_f32(typst_page.frame.width().to_pt());
            let opts = RenderOptions {
                pixel_per_pt: typst::utils::Scalar::new(f64::from(PAGE_PIXELS / width_pt)),
                ..RenderOptions::default()
            };
            let pixmap = typst_render::render(typst_page, &opts);
            let size = [pixmap.width() as usize, pixmap.height() as usize];
            let image = ColorImage::from_rgba_premultiplied(size, pixmap.data());
            e.insert(ctx.load_texture(format!("page{page}"), image, TextureOptions::LINEAR));
        }
        self.pages.get(&page)
    }

    fn reload(&mut self) {
        match compile::compile(&self.input) {
            Ok(c) => {
                self.compiled = c;
                self.pages.clear();
                self.players.clear();
                self.page = self
                    .page
                    .min(self.compiled.document.pages().len().saturating_sub(1));
                self.status = None;
            }
            Err(e) => self.status = Some(format!("{e:#}")),
        }
    }

    /// Hides the mouse cursor in full screen once it has been still for a while.
    fn update_cursor(&mut self, ctx: &egui::Context) {
        let (moved, fullscreen) = ctx.input(|i| {
            (
                i.pointer.delta() != egui::Vec2::ZERO || i.pointer.any_down(),
                i.viewport().fullscreen.unwrap_or(false),
            )
        });
        if moved {
            self.last_mouse_move = Instant::now();
        }
        if fullscreen && self.last_mouse_move.elapsed() >= CURSOR_HIDE_AFTER {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let last = self.compiled.document.pages().len().saturating_sub(1);
        let (next, prev, first, end, full, quit, reload) = ctx.input(|i| {
            (
                i.key_pressed(Key::ArrowRight)
                    || i.key_pressed(Key::ArrowDown)
                    || i.key_pressed(Key::PageDown)
                    || i.key_pressed(Key::Space)
                    || i.key_pressed(Key::Enter),
                i.key_pressed(Key::ArrowLeft)
                    || i.key_pressed(Key::ArrowUp)
                    || i.key_pressed(Key::PageUp)
                    || i.key_pressed(Key::Backspace),
                i.key_pressed(Key::Home),
                i.key_pressed(Key::End),
                i.key_pressed(Key::F) || i.key_pressed(Key::F11),
                i.key_pressed(Key::Q),
                i.key_pressed(Key::R),
            )
        });
        if next {
            self.page = (self.page + 1).min(last);
        }
        if prev {
            self.page = self.page.saturating_sub(1);
        }
        if first {
            self.page = 0;
        }
        if end {
            self.page = last;
        }
        if full {
            let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if ctx.input(|i| i.viewport().fullscreen.unwrap_or(false)) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
            } else {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if quit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if reload {
            self.reload();
        }
    }

    fn draw(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx().clone();
        let avail = ui.available_rect_before_wrap();
        ui.painter().rect_filled(avail, 0.0, Color32::BLACK);

        let Some(tex) = self.page_texture(&ctx).cloned() else {
            return;
        };
        let Some(typst_page) = self.compiled.document.pages().get(self.page) else {
            return;
        };
        let page_pt = vec2(
            compile::to_f32(typst_page.frame.width().to_pt()),
            compile::to_f32(typst_page.frame.height().to_pt()),
        );
        let scale = (avail.width() / page_pt.x).min(avail.height() / page_pt.y);
        let rect = Rect::from_center_size(avail.center(), page_pt * scale);
        ui.painter().image(
            tex.id(),
            rect,
            Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
            Color32::WHITE,
        );

        let here: Vec<GifPlacement> = self
            .compiled
            .gifs
            .iter()
            .filter(|g| g.page == self.page)
            .cloned()
            .collect();
        for g in here {
            let player = self
                .players
                .entry(g.path.clone())
                .or_insert_with(|| Player::start(g.path.clone()));
            let Some(texture) = player.update(&ctx) else {
                continue;
            };
            let origin = rect.min + vec2(g.x, g.y) * scale;
            let clip = Rect::from_min_size(origin, vec2(g.w, g.h) * scale);
            let target =
                Rect::from_min_size(origin + vec2(g.dx, g.dy) * scale, vec2(g.iw, g.ih) * scale);
            ui.painter().with_clip_rect(clip).image(
                texture.id(),
                target,
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }

        if let Some(msg) = &self.status {
            ui.painter().text(
                avail.left_top() + vec2(8.0, 8.0),
                egui::Align2::LEFT_TOP,
                msg,
                egui::FontId::monospace(14.0),
                Color32::LIGHT_RED,
            );
        }
        // Keep animating.
        ctx.request_repaint_after(Duration::from_millis(16));
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.handle_keys(&ctx);
        self.update_cursor(&ctx);
        self.draw(ui);
    }
}

/// Opens the presentation window.
pub fn run(input: PathBuf, compiled: Compiled, fullscreen: bool) -> Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("polyclops")
            .with_inner_size([1280.0, 720.0])
            .with_fullscreen(fullscreen),
        ..Default::default()
    };
    eframe::run_native(
        "polyclops",
        options,
        Box::new(move |_cc| {
            Ok(Box::new(App {
                input,
                compiled,
                page: 0,
                pages: HashMap::new(),
                players: HashMap::new(),
                status: None,
                last_mouse_move: Instant::now(),
            }))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}
