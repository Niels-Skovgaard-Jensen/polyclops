//! The slideshow window.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender, TryRecvError};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use eframe::egui::{
    self, Color32, ColorImage, Key, Rect, TextureHandle, TextureId, TextureOptions, pos2, vec2,
};
use image::AnimationDecoder;
use image::codecs::gif::GifDecoder;
use notify::event::ModifyKind;
use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher as _};
use typst::utils::{Scalar, hash128};
use typst_render::RenderOptions;

use crate::compile::{Compiled, Compiler, Placement};
use crate::config::Config;
use crate::web::{Embeds, Shown};

/// How long the mouse must be still before the cursor is hidden in full screen.
const CURSOR_HIDE_AFTER: Duration = Duration::from_secs(2);

/// Width in pixels of the first page, drawn before the window exists. Once
/// the window is up, pages are drawn at the size they take on screen.
const FIRST_PAGE_PIXELS: u32 = 2560;

/// How long the window must keep its size before pages are drawn again at
/// the new size (a resize or the full-screen animation changes it each frame).
const RESIZE_SETTLE: Duration = Duration::from_millis(150);

/// How often to check for a new GIF frame that is not ready yet.
const FRAME_POLL: Duration = Duration::from_millis(4);

/// With `--watch`, how long the files must be quiet after a change before the
/// deck reloads. A save can be a short burst of events (write, rename).
const SAVE_SETTLE: Duration = Duration::from_millis(15);

/// The longest a steady stream of changes can hold back a reload.
const SAVE_SETTLE_MAX: Duration = Duration::from_millis(200);

/// The whole texture.
const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// A decoded GIF frame and how long to show it, or an error message.
type Msg = Result<(ColorImage, Duration), String>;

/// Plays a GIF by decoding it on a background thread, one frame at a time.
///
/// Only a few frames are ever in memory, so long or large GIFs (for example
/// screen recordings) work. The thread stops when the player is dropped.
struct Player {
    rx: Receiver<Msg>,
    texture: Option<TextureHandle>,
    shown_at: Instant,
    delay: Duration,
    finished: bool,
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
            finished: false,
        }
    }

    /// Shows the next frame if the current one has been up long enough.
    fn update(&mut self, ctx: &egui::Context) -> Option<TextureId> {
        if !self.finished && self.shown_at.elapsed() >= self.delay {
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
                    self.finished = true;
                }
                Err(TryRecvError::Disconnected) => self.finished = true,
                Err(TryRecvError::Empty) => {}
            }
        }
        self.texture.as_ref().map(TextureHandle::id)
    }

    /// When the window next needs to redraw for this GIF, if it still plays.
    fn next_repaint(&self) -> Option<Duration> {
        (!self.finished).then(|| {
            self.delay
                .saturating_sub(self.shown_at.elapsed())
                .max(FRAME_POLL)
        })
    }
}

/// Decodes `path` in a loop, sending frames until the receiver is dropped.
fn stream_gif(path: &Path, tx: &SyncSender<Msg>) {
    let error = loop {
        if let Err(e) = stream_once(path, tx) {
            break e;
        }
    };
    // If the player is gone already, nobody reads this and the send just fails.
    let _ = tx.send(Err(format!("{}: {error:#}", path.display())));
}

/// Sends every frame once. Fails if the file is bad or the receiver is gone.
fn stream_once(path: &Path, tx: &SyncSender<Msg>) -> Result<()> {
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
        tx.send(Ok((image, delay)))
            .map_err(|_| anyhow!("player closed"))?;
        count += 1;
    }
    if count == 0 {
        return Err(anyhow!("no frames"));
    }
    Ok(())
}

fn is_fullscreen(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().fullscreen.unwrap_or(false))
}

/// Hides the mouse cursor in full screen once it has been still for a while.
fn update_cursor(ctx: &egui::Context) {
    if !is_fullscreen(ctx) {
        return;
    }
    let (still, down) = ctx.input(|i| (i.pointer.time_since_last_movement(), i.pointer.any_down()));
    let hide_after = CURSOR_HIDE_AFTER.as_secs_f32();
    if down {
        return;
    }
    if still >= hide_after {
        ctx.set_cursor_icon(egui::CursorIcon::None);
    } else {
        ctx.request_repaint_after(Duration::from_secs_f32(hide_after - still));
    }
}

/// A drawn page and the hash of the page it shows.
type RenderedPage = (u128, ColorImage);

/// A page texture, the hash of the page it shows and its width in pixels.
struct PageTexture {
    hash: u128,
    width: u32,
    texture: TextureHandle,
}

impl PageTexture {
    fn new(ctx: &egui::Context, index: usize, hash: u128, width: u32, image: ColorImage) -> Self {
        Self {
            hash,
            width,
            texture: upload_page(ctx, index, image),
        }
    }
}

/// Draws a page `width` pixels wide. Needs no UI, so it can run on any thread.
fn render_page(page: &typst_layout::Page, width: u32) -> ColorImage {
    let opts = RenderOptions {
        pixel_per_pt: Scalar::new(f64::from(width) / page.frame.width().to_pt()),
        ..RenderOptions::default()
    };
    let pixmap = typst_render::render(page, &opts);
    let size = [pixmap.width() as usize, pixmap.height() as usize];
    ColorImage::from_rgba_premultiplied(size, pixmap.data())
}

fn upload_page(ctx: &egui::Context, index: usize, image: ColorImage) -> TextureHandle {
    ctx.load_texture(format!("page{index}"), image, TextureOptions::LINEAR)
}

/// Draws one GIF frame into its box on the page, clipped to the box.
fn draw_gif(
    painter: &egui::Painter,
    page_origin: egui::Pos2,
    scale: f32,
    g: &Placement,
    texture: TextureId,
) {
    let origin = page_origin + vec2(g.x, g.y) * scale;
    let clip = Rect::from_min_size(origin, vec2(g.w, g.h) * scale);
    let target = Rect::from_min_size(origin + vec2(g.dx, g.dy) * scale, vec2(g.iw, g.ih) * scale);
    painter
        .with_clip_rect(clip)
        .image(texture, target, FULL_UV, Color32::WHITE);
}

/// Watches the files a deck uses on a background thread (with typst-kit's
/// watcher, as `typst watch` does) and wakes the UI when one changes.
///
/// It watches the files' folders rather than the files, so a save that
/// replaces a file (write a temporary file, rename it over) is seen too.
/// Events that arrive while the deck compiles stay queued, so none are lost.
struct Watcher {
    notify: RecommendedWatcher,
    dirs: HashSet<PathBuf>,
    tx: Sender<WatchMsg>,
    changed: Receiver<()>,
}

enum WatchMsg {
    Files(Vec<PathBuf>),
    Event(notify::Result<notify::Event>),
}

impl Watcher {
    fn start(ctx: egui::Context, deps: Vec<PathBuf>) -> Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (changed_tx, changed) = mpsc::channel();
        let events = tx.clone();
        let notify = notify::recommended_watcher(move |event| {
            let _ = events.send(WatchMsg::Event(event));
        })?;
        thread::spawn(move || {
            let mut files = HashSet::new();
            // When the first change not yet reported came in.
            let mut first: Option<Instant> = None;
            loop {
                let wait = first.map_or(Duration::MAX, |first| {
                    SAVE_SETTLE.min(SAVE_SETTLE_MAX.saturating_sub(first.elapsed()))
                });
                match rx.recv_timeout(wait) {
                    Ok(WatchMsg::Files(list)) => files = list.into_iter().collect(),
                    Ok(WatchMsg::Event(Ok(event))) => {
                        if is_change(event.kind) && event.paths.iter().any(|p| files.contains(p)) {
                            first.get_or_insert_with(Instant::now);
                        }
                    }
                    Ok(WatchMsg::Event(Err(e))) => eprintln!("polyclops: watching: {e}"),
                    Err(RecvTimeoutError::Timeout) => {
                        first = None;
                        if changed_tx.send(()).is_err() {
                            return;
                        }
                        ctx.request_repaint();
                    }
                    Err(RecvTimeoutError::Disconnected) => return,
                }
            }
        });
        let mut watcher = Self {
            notify,
            dirs: HashSet::new(),
            tx,
            changed,
        };
        watcher.watch(deps);
        Ok(watcher)
    }

    /// Watches exactly these files from now on.
    fn watch(&mut self, deps: Vec<PathBuf>) {
        let dirs: HashSet<PathBuf> = deps
            .iter()
            .filter_map(|path| path.parent())
            .map(Path::to_path_buf)
            .collect();
        for dir in self.dirs.difference(&dirs) {
            let _ = self.notify.unwatch(dir);
        }
        for dir in dirs.difference(&self.dirs) {
            if let Err(e) = self.notify.watch(dir, RecursiveMode::NonRecursive) {
                eprintln!("polyclops: cannot watch {}: {e}", dir.display());
            }
        }
        self.dirs = dirs;
        // Fails only if the thread has stopped.
        let _ = self.tx.send(WatchMsg::Files(deps));
    }

    /// True if a file changed since the last call.
    fn changed(&self) -> bool {
        self.changed.try_iter().count() > 0
    }
}

/// Whether an event can change what a compile reads. Like `typst watch`, this
/// ignores reads and metadata-only changes such as `touch`.
const fn is_change(kind: EventKind) -> bool {
    !matches!(
        kind,
        EventKind::Access(_)
            | EventKind::Other
            | EventKind::Modify(ModifyKind::Metadata(_) | ModifyKind::Other)
    )
}

struct App {
    compiler: Compiler,
    compiled: Compiled,
    page: usize,
    /// Rendered pages by index.
    pages: HashMap<usize, PageTexture>,
    /// The window size last seen and since when, to wait out resizes.
    window: (egui::Vec2, Instant),
    players: HashMap<PathBuf, Player>,
    status: Option<String>,
    watcher: Option<Watcher>,
    follow_edits: bool,
    /// Live webviews for the `html-embed` boxes on the current slide.
    embeds: Embeds,
}

impl App {
    fn last_page(&self) -> usize {
        self.compiled.document.pages().len().saturating_sub(1)
    }

    /// The current page drawn `width` pixels wide. A page drawn at another
    /// width is kept (and shown scaled) until the window size settles.
    fn page_texture(&mut self, ctx: &egui::Context, width: u32) -> Option<TextureId> {
        let settled = self.window.1.elapsed() >= RESIZE_SETTLE;
        let stale = self.pages.get(&self.page).map(|p| p.width != width);
        if stale.is_none() || (stale == Some(true) && settled) {
            let page = self.compiled.document.pages().get(self.page)?;
            let image = render_page(page, width);
            let texture = PageTexture::new(ctx, self.page, hash128(page), width, image);
            self.pages.insert(self.page, texture);
        } else if stale == Some(true) {
            ctx.request_repaint_after(RESIZE_SETTLE.saturating_sub(self.window.1.elapsed()));
        }
        self.pages.get(&self.page).map(|p| p.texture.id())
    }

    fn reload(&mut self) {
        let started = Instant::now();
        match self.compiler.compile() {
            Ok(c) => {
                eprintln!(
                    "polyclops: reloaded in {} ms",
                    started.elapsed().as_millis()
                );
                let edited = if self.follow_edits {
                    c.page_of_edit(&self.compiled)
                } else {
                    None
                };
                self.compiled = c;
                // Keep the pictures of pages the edit did not change.
                let pages = self.compiled.document.pages();
                self.pages
                    .retain(|&i, t| pages.get(i).is_some_and(|p| hash128(p) == t.hash));
                self.players.clear();
                self.embeds.clear();
                self.page = edited.unwrap_or(self.page).min(self.last_page());
                self.status = None;
            }
            Err(e) => self.status = Some(format!("{e:#}")),
        }
        // On an error this keeps watching the files of the last good compile.
        if let Some(watcher) = &mut self.watcher {
            watcher.watch(self.compiled.deps.clone());
        }
    }

    fn handle_keys(&mut self, ctx: &egui::Context) {
        let last = self.last_page();
        let fullscreen = is_fullscreen(ctx);
        let mut page = self.page;
        let (toggle_fullscreen, close, reload) = ctx.input(|i| {
            let pressed = |keys: &[Key]| keys.iter().any(|&k| i.key_pressed(k));
            if pressed(&[
                Key::ArrowRight,
                Key::ArrowDown,
                Key::PageDown,
                Key::Space,
                Key::Enter,
            ]) {
                page = (page + 1).min(last);
            }
            if pressed(&[Key::ArrowLeft, Key::ArrowUp, Key::PageUp, Key::Backspace]) {
                page = page.saturating_sub(1);
            }
            if pressed(&[Key::Home]) {
                page = 0;
            }
            if pressed(&[Key::End]) {
                page = last;
            }
            (
                pressed(&[Key::F, Key::F11]),
                pressed(&[Key::Q, Key::Escape]),
                pressed(&[Key::R]),
            )
        });
        self.page = page;
        if toggle_fullscreen {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!fullscreen));
        }
        if close {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if reload {
            self.reload();
        }
    }

    fn draw(&mut self, ui: &egui::Ui, frame: &eframe::Frame) {
        let ctx = ui.ctx().clone();
        let avail = ui.available_rect_before_wrap();
        ui.painter().rect_filled(avail, 0.0, Color32::BLACK);

        if avail.size() != self.window.0 {
            self.window = (avail.size(), Instant::now());
        }
        let Some((width_pt, height_pt)) = self.compiled.page_size(self.page) else {
            return;
        };
        let page_pt = vec2(width_pt, height_pt);
        let (rect, pixels) = page_rect(&ctx, avail, page_pt);
        let scale = rect.width() / page_pt.x;
        let Some(page_texture) = self.page_texture(&ctx, pixels) else {
            return;
        };
        ui.painter()
            .image(page_texture, rect, FULL_UV, Color32::WHITE);

        let Self {
            compiled,
            players,
            page,
            embeds,
            ..
        } = self;
        let mut next_repaint: Option<Duration> = None;
        for g in compiled.gifs.iter().filter(|g| g.page == *page) {
            if !players.contains_key(&g.path) {
                players.insert(g.path.clone(), Player::start(g.path.clone()));
            }
            let Some(player) = players.get_mut(&g.path) else {
                continue;
            };
            if let Some(texture) = player.update(&ctx) {
                draw_gif(ui.painter(), rect.min, scale, g, texture);
            }
            next_repaint = next_repaint.into_iter().chain(player.next_repaint()).min();
        }
        // Only redraw on a timer while a GIF plays; a still slide stays idle.
        if let Some(after) = next_repaint {
            ctx.request_repaint_after(after);
        }

        let shown: Vec<Shown> = (compiled.html.iter())
            .filter(|h| h.page == *page)
            .map(|h| Shown {
                path: h.path.clone(),
                rect: Rect::from_min_size(
                    rect.min + vec2(h.x, h.y) * scale,
                    vec2(h.w, h.h) * scale,
                ),
            })
            .collect();
        embeds.show(frame, &ctx, *page, &shown);

        if let Some(msg) = &self.status {
            ui.painter().text(
                avail.left_top() + vec2(8.0, 8.0),
                egui::Align2::LEFT_TOP,
                msg,
                egui::FontId::monospace(14.0),
                Color32::LIGHT_RED,
            );
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        // Keys an HTML embed had focus for but did not use count as slide keys.
        for key in self.embeds.take_keys() {
            ctx.input_mut(|i| {
                i.events.push(egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                });
            });
        }
        self.handle_keys(&ctx);
        if self.watcher.as_ref().is_some_and(Watcher::changed) {
            self.reload();
        }
        update_cursor(&ctx);
        self.draw(ui, frame);
    }
}

/// Where to draw a page of `page_pt` points so it fills `avail`, and its
/// width in physical pixels. The rectangle sits on the pixel grid and is a
/// whole number of pixels, so a page drawn at that width maps one texel to one
/// screen pixel and stays sharp on high-DPI screens.
fn page_rect(ctx: &egui::Context, avail: Rect, page_pt: egui::Vec2) -> (Rect, u32) {
    let (ppp, max_side) = ctx.input(|i| (i.pixels_per_point(), i.max_texture_side));
    #[expect(clippy::cast_precision_loss, reason = "texture sides are small")]
    let max_side = max_side as f32;
    let scale_px = (avail.width() * ppp / page_pt.x)
        .min(avail.height() * ppp / page_pt.y)
        .min(max_side / page_pt.x)
        .min(max_side / page_pt.y);
    // Typst rounds the pixmap size the same way.
    let size_px = (page_pt * scale_px).round().max(vec2(1.0, 1.0));
    let min_px = ((avail.center() * ppp) - size_px / 2.0).round();
    let rect = Rect::from_min_size(min_px / ppp, size_px / ppp);
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "a positive whole number no larger than the texture limit"
    )]
    (rect, size_px.x as u32)
}

/// Compiles the deck and draws its first page, ready to show.
fn load(input: &Path, root: Option<&Path>) -> Result<(Compiler, Compiled, Option<RenderedPage>)> {
    let mut compiler = Compiler::new(input, root)?;
    let deck = compiler.compile()?;
    let first = (deck.document.pages().first())
        .map(|page| (hash128(page), render_page(page, FIRST_PAGE_PIXELS)));
    Ok((compiler, deck, first))
}

/// Opens the presentation window.
pub fn run(input: PathBuf, root: Option<PathBuf>, settings: Config) -> Result<()> {
    // Compile while the window and GPU start up. The window stays hidden until
    // its first frame, so a deck that fails to compile still exits without one.
    let loading = thread::spawn(move || load(&input, root.as_deref()));
    let failed = Cell::new(None);
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("polyclops")
            .with_inner_size([1280.0, 720.0])
            .with_fullscreen(settings.fullscreen),
        // egui only draws the error banner; Typst has already scanned the fonts.
        system_font_fallback: false,
        ..Default::default()
    };
    let result = eframe::run_native(
        "polyclops",
        options,
        Box::new(|cc| {
            let loaded =
                (loading.join()).unwrap_or_else(|_| Err(anyhow!("the compile thread panicked")));
            let (compiler, deck, first) = loaded.map_err(|e| {
                let message = e.to_string();
                failed.set(Some(e));
                message
            })?;
            let embeds = Embeds::new(deck.root.clone());
            let watcher = if settings.watch {
                Some(Watcher::start(cc.egui_ctx.clone(), deck.deps.clone())?)
            } else {
                None
            };
            let pages = first
                .map(|(hash, image)| {
                    (
                        0,
                        PageTexture::new(&cc.egui_ctx, 0, hash, FIRST_PAGE_PIXELS, image),
                    )
                })
                .into_iter()
                .collect();
            Ok(Box::new(App {
                compiler,
                compiled: deck,
                page: 0,
                pages,
                window: (egui::Vec2::ZERO, Instant::now()),
                players: HashMap::new(),
                status: None,
                watcher,
                follow_edits: settings.follow_edits,
                embeds,
            }))
        }),
    );
    // Report a failed compile as the CLI always has, not as eframe's wrapper.
    if let Some(e) = failed.take() {
        return Err(e);
    }
    result.map_err(|e| anyhow!("{e}"))
}
