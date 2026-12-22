//! The slideshow window: one web view that shows the same player as the HTML
//! export.
//!
//! A worker thread compiles the deck and turns its pages into SVG. The main
//! thread owns the window and answers what the page asks for. Everything
//! reaches the main thread as an [`Event`], so it needs no locks.
//!
//! The player and the slides are served from memory under `polyclops://`.
//! HTML embeds are iframes under a scheme of their own, `polyclops-embed://`,
//! which serves files of the project. Browsers keep the two apart, so an embed
//! has a normal origin (it can `fetch` its files) but cannot reach the player.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
use serde_json::json;
use tao::dpi::LogicalSize;
use tao::event::{Event as WindowMessage, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop, EventLoopBuilder, EventLoopProxy};
use tao::platform::run_return::EventLoopExtRunReturn;
use tao::window::{Fullscreen, Window, WindowBuilder};
use typst::model::Document;
use typst::utils::hash128;
use typst_svg::SvgOptions;
#[cfg(target_os = "macos")]
use wry::WebViewBuilderExtDarwin;
use wry::http::header::{CACHE_CONTROL, CONTENT_TYPE};
use wry::http::{Request, Response, StatusCode, Uri};
use wry::{NewWindowResponse, PageLoadEvent, RequestAsyncResponder, WebView, WebViewBuilder};

use crate::compile::{Compiled, Compiler, Placement};
use crate::config::Config;
use crate::watch::Watcher;
use crate::{assets, gif, player};

/// The scheme of the player and the slides. All of it comes from memory.
const PLAYER: &str = "polyclops";
/// The scheme of HTML embeds, which serves files of the project.
const EMBED: &str = "polyclops-embed";

/// The path of images; the rest is their id.
const IMAGE: &str = "/image/";

/// Path characters left as they are in URLs.
const PATH: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'/')
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'~');

/// Attributes of an embed's frame. It may do what a web page can, except
/// replace the slides (there is no `allow-top-navigation`).
/// `allow-same-origin` lets it keep its own origin, not the player's.
const EMBED_RIGHTS: &str = "sandbox=\"allow-scripts allow-same-origin allow-forms allow-modals \
     allow-popups allow-popups-to-escape-sandbox allow-downloads allow-pointer-lock\" \
     allow=\"autoplay; fullscreen\"";

/// If the page crashes again this soon, loading it once more will not help.
const CRASH_AGAIN: Duration = Duration::from_secs(5);

const BLACK: (u8, u8, u8, u8) = (0, 0, 0, 255);

/// Runs in every frame. Passes the keys an embed did not use to the player.
/// Listens early, so that a page that stops the event does not hide it.
const FORWARD_KEYS: &str = r"(() => {
  if (window === top) return;
  addEventListener('keydown', (e) => {
    const quit = e.metaKey && !e.ctrlKey && !e.altKey && /^[qw]$/i.test(e.key);
    if (!quit && (e.ctrlKey || e.metaKey || e.altKey)) return;
    const t = e.composedPath()[0];
    if (!quit && t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
    setTimeout(() => {
      if (!e.defaultPrevented) top.postMessage({ polyclopsKey: quit ? 'q' : e.key }, '*');
    }, 0);
  }, true);
})();";

/// An image of the deck, ready to be served.
struct Image {
    mime: String,
    data: Vec<u8>,
}

struct Slide {
    /// Hash of the page and embeds this was made from, to notice when it can
    /// be kept.
    source: u128,
    /// Hash of `html`: equal keys mean the same slide.
    key: String,
    ratio: f32,
    html: String,
    images: Vec<u128>,
}

/// A compiled deck as the page needs it.
struct Deck {
    title: String,
    root: PathBuf,
    slides: Vec<Arc<Slide>>,
    images: HashMap<u128, Arc<Image>>,
}

impl Deck {
    /// Turns the deck into slides, keeping those of `old` that are the same.
    fn new(compiled: &Compiled, name: &str, old: Option<&Self>) -> Self {
        let kept: HashMap<u128, &Arc<Slide>> = old
            .iter()
            .flat_map(|old| &old.slides)
            .map(|slide| (slide.source, slide))
            .collect();
        let mut images = HashMap::new();
        let mut slides = Vec::new();
        for (index, page) in compiled.document.pages().iter().enumerate() {
            let size = compiled.page_size(index).unwrap_or((1.0, 1.0));
            let frames: String = (compiled.html.iter())
                .filter(|embed| embed.page == index)
                .map(|embed| frame(embed, &compiled.root, size))
                .collect();
            let source = hash128(&(page, &frames));
            if let (Some(slide), Some(old)) = (kept.get(&source), old) {
                let shared = |id: &u128| Some((*id, Arc::clone(old.images.get(id)?)));
                images.extend(slide.images.iter().filter_map(shared));
                slides.push(Arc::clone(slide));
                continue;
            }
            let svg = typst_svg::svg(page, &SvgOptions::default());
            let mut used = Vec::new();
            let mut html = player::replace_images(&svg, |mime, base64| {
                let id = hash128(&(mime, base64));
                let known = old.and_then(|old| old.images.get(&id));
                images.entry(id).or_insert_with(|| {
                    known.map_or_else(|| Arc::new(Image::new(mime, base64)), Arc::clone)
                });
                used.push(id);
                format!("xlink:href=\"{IMAGE}{id:032x}\"")
            });
            html.push_str(&frames);
            slides.push(Arc::new(Slide {
                source,
                key: format!("{:032x}", hash128(&html)),
                ratio: size.0 / size.1,
                html,
                images: used,
            }));
        }
        let title = compiled.document.info().title.as_deref().unwrap_or(name);
        Self {
            title: title.to_string(),
            root: compiled.root.clone(),
            slides,
            images,
        }
    }

    /// The page the web view loads: the player with all slides.
    fn page(&self) -> String {
        let slides: String = (self.slides.iter())
            .map(|s| player::template(s.ratio, &format!(" data-key=\"{}\"", s.key), &s.html))
            .collect();
        let script = concat!("<script>\n", include_str!("viewer.js"), "</script>");
        player::page(&self.title, &slides, STYLE, script)
    }

    fn keys(&self) -> HashSet<String> {
        self.slides.iter().map(|slide| slide.key.clone()).collect()
    }
}

/// The window has keys for all that the bar does. The banner shows errors.
const STYLE: &str = "<style>
  #bar { display: none; }
  #status {
    position: fixed; inset: 0 0 auto; margin: 0; padding: 8px; white-space: pre-wrap;
    color: #ff8080; background: rgb(0 0 0 / 0.8); font: 14px ui-monospace, monospace;
  }
  #status:empty { display: none; }
</style>";

impl Image {
    fn new(mime: &str, base64: &str) -> Self {
        let data = STANDARD.decode(base64).unwrap_or_default();
        Self {
            mime: mime.to_string(),
            data: if mime == "image/gif" {
                gif::for_slides(&data)
            } else {
                data
            },
        }
    }
}

/// The frame of an embed. Its URL changes with the file, so that a slide
/// counts as changed when the page in it was edited.
fn frame(embed: &Placement, root: &Path, size: (f32, f32)) -> String {
    let relative = embed.path.strip_prefix(root).unwrap_or(&embed.path);
    let version = hash128(&std::fs::read(&embed.path).unwrap_or_default());
    let url = url(EMBED, relative);
    let attributes = format!("src=\"{url}?v={version:032x}\" {EMBED_RIGHTS}");
    player::iframe(embed, &attributes, size)
}

/// What the main thread is told.
enum Event {
    /// The deck was compiled.
    Compiled(Result<Reload>),
    /// The page asks for a file, by scheme and path.
    Request(&'static str, String, RequestAsyncResponder),
    /// The player sent a message.
    Player(String),
    /// The page has loaded, whether or not its script works.
    Loaded,
    /// The system's web process died, and the page with it (macOS).
    #[cfg_attr(not(target_os = "macos"), expect(dead_code))]
    Crashed,
}

struct Reload {
    deck: Arc<Deck>,
    /// The slide to go to, if an edit asks for it.
    page: Option<usize>,
    /// Start the slide again even if it did not change (`R`).
    again: bool,
}

/// What the worker is told to compile for.
enum Job {
    FileChanged,
    /// The user pressed `R`.
    Again,
}

/// Compiles the deck now and after each job, on its own thread.
fn work(
    input: &Path,
    root: Option<&Path>,
    settings: Config,
    jobs: &(Sender<Job>, Receiver<Job>),
    proxy: &EventLoopProxy<Event>,
) -> Result<()> {
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    let mut compiler = Compiler::new(input, root)?;
    let mut current = compiler.compile()?;
    let mut deck = Arc::new(Deck::new(&current, &name, None));
    let mut watcher = if settings.watch {
        let jobs = jobs.0.clone();
        let changed = move || drop(jobs.send(Job::FileChanged));
        Some(Watcher::start(changed, current.deps.clone())?)
    } else {
        None
    };
    let _ = proxy.send_event(Event::Compiled(Ok(Reload {
        deck: Arc::clone(&deck),
        page: None,
        again: false,
    })));
    while let Ok(job) = jobs.1.recv() {
        // One compile answers all jobs that came in during the last one.
        let mut again = matches!(job, Job::Again);
        for job in jobs.1.try_iter() {
            again |= matches!(job, Job::Again);
        }
        let started = Instant::now();
        let result = compiler.compile().map(|new| {
            let page = (settings.follow_edits)
                .then(|| new.page_of_edit(&current))
                .flatten();
            current = new;
            deck = Arc::new(Deck::new(&current, &name, Some(&deck)));
            let ms = started.elapsed().as_millis();
            eprintln!("polyclops: reloaded in {ms} ms");
            Reload {
                deck: Arc::clone(&deck),
                page,
                again,
            }
        });
        // On an error this keeps watching the files of the last good compile.
        if let Some(watcher) = &mut watcher {
            watcher.watch(current.deps.clone());
        }
        let _ = proxy.send_event(Event::Compiled(result));
    }
    Ok(())
}

/// The window's state, all on the main thread.
struct App {
    // Dropped before the window it is in.
    webview: WebView,
    window: Window,
    jobs: Sender<Job>,
    deck: Option<Arc<Deck>>,
    /// Requests that came in before the first compile was done.
    waiting: Vec<(&'static str, String, RequestAsyncResponder)>,
    /// Whether the player can take updates.
    ready: bool,
    /// Keys of the slides the player has, and of those in the page last
    /// served. An embed can ask for the page too, so these are not the same.
    known: HashSet<String>,
    served: HashSet<String>,
    /// Changes the player must still be told about.
    page: Option<usize>,
    again: bool,
    error: Option<String>,
    crashed: Option<Instant>,
}

impl App {
    fn new(event_loop: &EventLoop<Event>, settings: Config, jobs: Sender<Job>) -> Result<Self> {
        let window = WindowBuilder::new()
            .with_title("polyclops")
            .with_inner_size(LogicalSize::new(1280.0, 720.0))
            .with_background_color(BLACK)
            .with_fullscreen(settings.fullscreen.then_some(Fullscreen::Borderless(None)))
            // Shown once it has a slide, so a deck with errors opens no window.
            .with_visible(false)
            .build(event_loop)?;
        let webview = web_view(&event_loop.create_proxy()).build(&window)?;
        Ok(Self {
            webview,
            window,
            jobs,
            deck: None,
            waiting: Vec::new(),
            ready: false,
            known: HashSet::new(),
            served: HashSet::new(),
            page: None,
            again: false,
            error: None,
            crashed: None,
        })
    }

    /// Handles an event. Returns whether the program should end.
    fn handle(&mut self, event: Event) -> Result<bool> {
        match event {
            Event::Compiled(Ok(reload)) => {
                self.deck = Some(reload.deck);
                self.page = reload.page.or(self.page);
                self.again |= reload.again;
                self.error = None;
                for (scheme, path, responder) in std::mem::take(&mut self.waiting) {
                    responder.respond(self.respond(scheme, &path));
                }
                self.update();
            }
            // Without a first deck there is nothing to show.
            Event::Compiled(Err(e)) if self.deck.is_none() => return Err(e),
            Event::Compiled(Err(e)) => {
                self.error = Some(format!("{e:#}"));
                self.update();
            }
            Event::Request(scheme, path, responder) => {
                if self.deck.is_some() {
                    responder.respond(self.respond(scheme, &path));
                } else {
                    self.waiting.push((scheme, path, responder));
                }
            }
            Event::Loaded => self.show(),
            Event::Crashed => {
                let last = self.crashed.replace(Instant::now());
                if last.is_some_and(|last| last.elapsed() < CRASH_AGAIN) {
                    bail!("the web view keeps crashing; an HTML embed may be the cause");
                }
                eprintln!("polyclops: the web view crashed; loading the slides again");
                self.ready = false;
                self.webview.reload()?;
            }
            Event::Player(message) => match message.as_str() {
                "ready" => {
                    self.ready = true;
                    self.known = std::mem::take(&mut self.served);
                    self.update();
                    self.show();
                }
                "quit" => return Ok(true),
                "reload" => drop(self.jobs.send(Job::Again)),
                "fullscreen" => {
                    let next = (self.window.fullscreen().is_none())
                        .then_some(Fullscreen::Borderless(None));
                    self.window.set_fullscreen(next);
                }
                _ => {
                    if let Some(url) = message.strip_prefix("open ") {
                        open_link(url);
                    }
                }
            },
        }
        Ok(false)
    }

    /// Shows the window, the first time.
    fn show(&self) {
        if !self.window.is_visible() {
            self.window.set_visible(true);
            self.window.set_focus();
            let _ = self.webview.focus();
        }
    }

    /// Tells the player about the deck as it is now, with the HTML of the
    /// slides it does not have yet.
    fn update(&mut self) {
        let Some(deck) = self.deck.as_ref().filter(|_| self.ready) else {
            return;
        };
        let slides: Vec<_> = (deck.slides.iter())
            .map(|slide| {
                let new = self.known.insert(slide.key.clone());
                let html = new.then_some(&slide.html);
                json!({ "key": slide.key, "ratio": slide.ratio, "html": html })
            })
            .collect();
        // The player forgets slides that are no longer in the deck.
        self.known = deck.keys();
        let update = json!({
            "slides": slides,
            "page": self.page.take(),
            "again": std::mem::take(&mut self.again),
            "error": self.error,
        });
        let script = format!("polyclops.update({update})");
        if let Err(e) = self.webview.evaluate_script(&script) {
            eprintln!("polyclops: cannot update the slides: {e}");
        }
    }

    /// Answers a request of the page or of an embed.
    fn respond(&mut self, scheme: &str, path: &str) -> Response<Cow<'static, [u8]>> {
        let Some(deck) = &self.deck else {
            return not_found();
        };
        if scheme == EMBED {
            return serve(&deck.root, path);
        }
        if path == "/" {
            self.served = deck.keys();
            let page = deck.page().into_bytes();
            return reply("text/html; charset=utf-8", "no-store", page);
        }
        let id = path.strip_prefix(IMAGE);
        id.and_then(|id| u128::from_str_radix(id, 16).ok())
            .and_then(|id| deck.images.get(&id))
            .map_or_else(not_found, |image| {
                // The id is a hash of the image, so it never changes.
                let cache = "max-age=31536000, immutable";
                reply(&image.mime, cache, image.data.clone())
            })
    }
}

fn reply(mime: &str, cache: &str, body: Vec<u8>) -> Response<Cow<'static, [u8]>> {
    Response::builder()
        .header(CONTENT_TYPE, mime)
        .header(CACHE_CONTROL, cache)
        .body(Cow::Owned(body))
        .unwrap_or_else(|_| not_found())
}

fn not_found() -> Response<Cow<'static, [u8]>> {
    let mut response = Response::new(Cow::Borrowed(&[][..]));
    *response.status_mut() = StatusCode::NOT_FOUND;
    response
}

/// The URL under `scheme` of a file in the project, given relative to the
/// root. An empty path gives the start of all these URLs.
pub fn url(scheme: &str, relative: &Path) -> String {
    let path = relative.to_string_lossy().replace('\\', "/");
    let path = utf8_percent_encode(&path, PATH);
    if cfg!(windows) {
        format!("http://{scheme}.localhost/{path}")
    } else {
        format!("{scheme}://localhost/{path}")
    }
}

/// Answers a request for `path` with the file from the project root, or
/// 404 if it is missing or outside the root.
pub fn serve(root: &Path, path: &str) -> Response<Cow<'static, [u8]>> {
    let found = (is_inside(path).then(|| assets::find(root, root, path)))
        .flatten()
        .and_then(|file| Some((std::fs::read(&file).ok()?, file)));
    let response = match found {
        Some((bytes, file)) => Response::builder()
            .header(CONTENT_TYPE, assets::mime(&file))
            // A reload must show an edited file, not a kept copy.
            .header(CACHE_CONTROL, "no-store")
            .body(Cow::Owned(bytes)),
        None => Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(Cow::Borrowed(&[][..])),
    };
    response.unwrap_or_else(|_| Response::new(Cow::Borrowed(&[][..])))
}

/// Whether a URL path only goes down from the root. `assets::find` checks
/// the file it finds as well, but on Windows looking for a path such as
/// `\\server\share` would already contact that server.
fn is_inside(path: &str) -> bool {
    let path = percent_decode_str(path.trim_start_matches('/')).decode_utf8_lossy();
    Path::new(path.as_ref())
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

/// The web view. Its handlers only pass events on to the main loop.
fn web_view(proxy: &EventLoopProxy<Event>) -> WebViewBuilder<'static> {
    let serve = |scheme: &'static str| {
        let proxy = proxy.clone();
        move |_: &str, request: Request<Vec<u8>>, responder| {
            let path = request.uri().path().to_string();
            let _ = proxy.send_event(Event::Request(scheme, path, responder));
        }
    };
    let messages = proxy.clone();
    let loads = proxy.clone();
    let builder = WebViewBuilder::new()
        .with_background_color(BLACK)
        // Keeps no cache on disk, where an old deck could come from.
        .with_incognito(true)
        .with_asynchronous_custom_protocol(PLAYER.to_string(), serve(PLAYER))
        .with_asynchronous_custom_protocol(EMBED.to_string(), serve(EMBED))
        .with_initialization_script_for_main_only(FORWARD_KEYS, false)
        .with_ipc_handler(move |message| {
            // On macOS every frame can send messages, also those of embeds.
            if is_player(message.uri()) {
                let _ = messages.send_event(Event::Player(message.into_body()));
            }
        })
        .with_on_page_load_handler(move |event, _| {
            if matches!(event, PageLoadEvent::Finished) {
                let _ = loads.send_event(Event::Loaded);
            }
        })
        // A file dropped on the window would replace the slides.
        .with_navigation_handler(|url| !url.starts_with("file:"))
        .with_new_window_req_handler(|url, _| {
            open_link(&url);
            NewWindowResponse::Deny
        })
        .with_url(format!("{PLAYER}://localhost/"));
    #[cfg(target_os = "macos")]
    let builder = {
        let crashes = proxy.clone();
        builder.with_on_web_content_process_terminate_handler(move || {
            let _ = crashes.send_event(Event::Crashed);
        })
    };
    builder
}

/// Whether a message comes from the player's page. The browser fills in the
/// URL, so an embed cannot pretend.
fn is_player(from: &Uri) -> bool {
    url(PLAYER, Path::new(""))
        .parse::<Uri>()
        .is_ok_and(|player| {
            (from.scheme(), from.host(), from.path())
                == (player.scheme(), player.host(), player.path())
        })
}

/// Opens a link in the system's browser. Decks can hold any URL, so others
/// than web and mail addresses are ignored.
fn open_link(url: &str) {
    if !is_web_link(url) {
        return;
    }
    if let Err(e) = webbrowser::open(url) {
        eprintln!("polyclops: cannot open {url}: {e}");
    }
}

fn is_web_link(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
    })
}

/// Opens the presentation window.
pub fn run(input: PathBuf, root: Option<PathBuf>, settings: Config) -> Result<()> {
    let mut event_loop = EventLoopBuilder::with_user_event().build();
    // Compile while the window and the web view start up.
    let proxy = event_loop.create_proxy();
    let (jobs, inbox) = mpsc::channel();
    let worker_jobs = (jobs.clone(), inbox);
    thread::spawn(move || {
        let work = || work(&input, root.as_deref(), settings, &worker_jobs, &proxy);
        // The window waits for the first deck, so it must hear of a panic.
        let done = catch_unwind(AssertUnwindSafe(work))
            .unwrap_or_else(|_| Err(anyhow!("the compile thread panicked")));
        if let Err(e) = done {
            let _ = proxy.send_event(Event::Compiled(Err(e)));
        }
    });
    let mut app = App::new(&event_loop, settings, jobs)?;
    let mut result = Ok(());
    event_loop.run_return(|message, _, flow| {
        *flow = ControlFlow::Wait;
        match message {
            WindowMessage::UserEvent(event) => match app.handle(event) {
                Ok(false) => {}
                Ok(true) => *flow = ControlFlow::Exit,
                Err(e) => {
                    result = Err(e);
                    *flow = ControlFlow::Exit;
                }
            },
            WindowMessage::WindowEvent { event, .. } => match event {
                WindowEvent::CloseRequested => *flow = ControlFlow::Exit,
                // After leaving full screen `tao` gives the keyboard to its own
                // view, and then sends a last resize event.
                WindowEvent::Resized(_) => drop(app.webview.focus()),
                _ => {}
            },
            _ => {}
        }
    });
    result
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn deck(compiler: &mut Compiler, old: Option<&Deck>) -> Deck {
        Deck::new(&compiler.compile().expect("compiles"), "a deck", old)
    }

    fn compiler(path: &str) -> Compiler {
        Compiler::new(Path::new(path), None).expect("opens")
    }

    #[test]
    fn slides_refer_to_images_by_id() {
        let deck = deck(&mut compiler("examples/demo.typ"), None);
        assert_eq!((deck.title.as_str(), deck.slides.len()), ("a deck", 3));
        let [id] = deck.slides[1].images[..] else {
            panic!("one image");
        };
        let html = &deck.slides[1].html;
        assert!(html.contains(&format!("xlink:href=\"/image/{id:032x}\"")));
        assert!(!html.contains("base64"));
        let ball = std::fs::read("examples/ball.gif").expect("reads");
        assert_eq!(deck.images[&id].data, ball);
        assert_eq!(deck.images[&id].mime, "image/gif");
        assert!(!deck.page().contains("{{"));
    }

    #[test]
    fn embeds_are_frames_of_their_own_scheme() {
        let deck = deck(&mut compiler("examples/html.typ"), None);
        let html = &deck.slides[0].html;
        let url = url(EMBED, Path::new("anim.html"));
        assert!(html.contains(&format!("<iframe src=\"{url}?v=")));
        assert!(!EMBED_RIGHTS.contains("top-navigation"));
    }

    #[test]
    fn a_reload_keeps_unchanged_slides_and_their_images() {
        let dir = std::env::temp_dir().join(format!("polyclops-viewer-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        std::fs::copy("examples/ball.gif", dir.join("ball.gif")).expect("copies");
        std::fs::copy("examples/pulse.html", dir.join("pulse.html")).expect("copies");
        let path = dir.join("deck.typ");
        let text = "one #pagebreak() #gif(\"ball.gif\") #pagebreak() #html-embed(\"pulse.html\")";
        std::fs::write(&path, text).expect("writes");
        let mut compiler = Compiler::new(&path, None).expect("opens");
        let old = deck(&mut compiler, None);

        std::fs::write(&path, text.replace("one", "two")).expect("writes");
        std::fs::write(dir.join("pulse.html"), "edited").expect("writes");
        let new = deck(&mut compiler, Some(&old));
        let same: Vec<bool> = (old.slides.iter().zip(&new.slides))
            .map(|(a, b)| a.key == b.key)
            .collect();
        assert_eq!(same, [false, true, false]);
        assert!(Arc::ptr_eq(&old.slides[1], &new.slides[1]));
        assert_eq!(new.images.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn only_the_player_may_send_messages() {
        let from = |url: &str| is_player(&url.parse().expect("a URL"));
        assert!(from(&url(PLAYER, Path::new(""))));
        assert!(!from(&url(EMBED, Path::new(""))));
        assert!(!from(&url(PLAYER, Path::new("other"))));
        assert!(!from("about:srcdoc"));
        assert!(!from("https://example.com/"));
    }

    #[test]
    fn opens_web_and_mail_links_only() {
        assert!(is_web_link("https://typst.app") && is_web_link("MAILTO:a@example.com"));
        for url in ["javascript:alert(1)", "file:///etc/hosts", "", "#3"] {
            assert!(!is_web_link(url), "{url}");
        }
    }

    #[test]
    fn serves_files_inside_the_root_only() {
        let root = std::env::current_dir()
            .and_then(|d| d.canonicalize())
            .unwrap_or_default();
        let ok = serve(&root, "/examples/demo.typ");
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(
            serve(&root, "/examples/missing.html").status(),
            StatusCode::NOT_FOUND
        );
        for path in [
            "/../../etc/hosts",
            "/%2Fetc/hosts",
            "/%2e%2e/%2e%2e/etc/hosts",
        ] {
            assert_eq!(serve(&root, path).status(), StatusCode::NOT_FOUND);
        }
    }

    #[test]
    fn urls_round_trip_odd_names() {
        let url = url(EMBED, Path::new("my slides/anim #1.html"));
        assert!(url.ends_with("/my%20slides/anim%20%231.html"), "{url}");
        let path = url.split("localhost").nth(1).unwrap_or_default();
        let back = percent_decode_str(path).decode_utf8_lossy();
        assert_eq!(back, "/my slides/anim #1.html");
    }
}
