//! The slideshow window.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{
    self, Color32, ColorImage, Key, Rect, TextureHandle, TextureOptions, pos2, vec2,
};
use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;
use typst_render::RenderOptions;

use crate::compile::{self, Compiled, GifPlacement};

/// Target width in pixels of rendered pages.
const PAGE_PIXELS: f32 = 2560.0;

struct Frame {
    texture: TextureHandle,
    delay: Duration,
}

struct Animation {
    frames: Vec<Frame>,
    total: Duration,
}

impl Animation {
    fn frame_at(&self, t: Duration) -> &Frame {
        let total = self.total.as_millis().max(1);
        let mut left = t.as_millis() % total;
        for f in &self.frames {
            let d = f.delay.as_millis();
            if left < d {
                return f;
            }
            left -= d;
        }
        &self.frames[0]
    }
}

fn load_animation(ctx: &egui::Context, path: &Path) -> Result<Animation> {
    let file = std::io::BufReader::new(std::fs::File::open(path)?);
    let decoder = GifDecoder::new(file)?;
    let mut frames = Vec::new();
    let mut total = Duration::ZERO;
    for (i, frame) in decoder.into_frames().enumerate() {
        let frame = frame?;
        let (num, den) = frame.delay().numer_denom_ms();
        let delay = Duration::from_millis(u64::from(num / den.max(1)).max(20));
        let buf = frame.into_buffer();
        let size = [buf.width() as usize, buf.height() as usize];
        let image = ColorImage::from_rgba_unmultiplied(size, buf.as_raw());
        let texture = ctx.load_texture(
            format!("{}#{i}", path.display()),
            image,
            TextureOptions::LINEAR,
        );
        total += delay;
        frames.push(Frame { texture, delay });
    }
    if frames.is_empty() {
        return Err(anyhow!("{} has no frames", path.display()));
    }
    Ok(Animation { frames, total })
}

struct App {
    input: PathBuf,
    compiled: Compiled,
    page: usize,
    pages: HashMap<usize, TextureHandle>,
    anims: HashMap<PathBuf, Option<Animation>>,
    start: Instant,
    status: Option<String>,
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
                self.anims.clear();
                self.page = self
                    .page
                    .min(self.compiled.document.pages().len().saturating_sub(1));
                self.status = None;
            }
            Err(e) => self.status = Some(format!("{e:#}")),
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

        let elapsed = self.start.elapsed();
        let here: Vec<GifPlacement> = self
            .compiled
            .gifs
            .iter()
            .filter(|g| g.page == self.page)
            .cloned()
            .collect();
        for g in here {
            let anim = self.anims.entry(g.path.clone()).or_insert_with(|| {
                load_animation(&ctx, &g.path)
                    .map_err(|e| eprintln!("polyclops: {e:#}"))
                    .ok()
            });
            let Some(anim) = anim else { continue };
            let r = Rect::from_min_size(rect.min + vec2(g.x, g.y) * scale, vec2(g.w, g.h) * scale);
            ui.painter().image(
                anim.frame_at(elapsed).texture.id(),
                r,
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
        self.handle_keys(&ui.ctx().clone());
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
                anims: HashMap::new(),
                start: Instant::now(),
                status: None,
            }))
        }),
    )
    .map_err(|e| anyhow!("{e}"))
}
