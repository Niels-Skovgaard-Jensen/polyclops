//! Live HTML embeds: a native webview over each `html-embed` box on the
//! current slide. Not on Linux, where the slide shows the placeholder.

use std::path::PathBuf;

use eframe::egui;

pub use imp::Embeds;
#[cfg(not(target_os = "linux"))]
pub use imp::{serve, url};

/// One `html-embed` on the current slide: its file and where it is on screen.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub struct Shown {
    pub path: PathBuf,
    pub rect: egui::Rect,
}

#[cfg(not(target_os = "linux"))]
mod imp {
    use std::borrow::Cow;
    use std::path::{Component, Path, PathBuf};
    use std::sync::mpsc::{self, Receiver, Sender};

    use eframe::egui;
    use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, percent_decode_str, utf8_percent_encode};
    use wry::dpi::{LogicalPosition, LogicalSize};
    use wry::http::{
        Request, Response, StatusCode,
        header::{CACHE_CONTROL, CONTENT_TYPE},
    };
    use wry::{Rect, WebView, WebViewBuilder};

    use super::Shown;
    use crate::assets;

    /// The URL scheme the pages are served from. Files come from the project
    /// root, so pages can load their own scripts, styles and images.
    const SCHEME: &str = "polyclops";

    /// Path characters left as they are in URLs.
    const PATH: &AsciiSet = &NON_ALPHANUMERIC
        .remove(b'/')
        .remove(b'-')
        .remove(b'_')
        .remove(b'.')
        .remove(b'~');

    /// Sends the host keys the page did not use (it did not call
    /// `preventDefault`), so slide keys work while the webview has focus.
    /// Typing in form fields is left alone.
    const FORWARD_KEYS: &str = r"
        window.addEventListener('keydown', (e) => {
          const t = e.target;
          if (t && (t.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(t.tagName))) return;
          setTimeout(() => { if (!e.defaultPrevented) window.ipc.postMessage(e.key); }, 0);
        });
    ";

    /// The webviews of the current slide.
    pub struct Embeds {
        root: PathBuf,
        /// The slide and the files its webviews were made for.
        made_for: Option<(usize, Vec<PathBuf>)>,
        /// Each webview with the index of its embed in `shown` and its rect.
        views: Vec<(usize, WebView, egui::Rect)>,
        keys_tx: Sender<String>,
        keys: Receiver<String>,
    }

    impl Embeds {
        pub fn new(root: PathBuf) -> Self {
            let (keys_tx, keys) = mpsc::channel();
            Self {
                root,
                made_for: None,
                views: Vec::new(),
                keys_tx,
                keys,
            }
        }

        /// Shows exactly `shown` for slide `page`, making webviews when the
        /// slide or its embeds change and moving them when the layout does.
        pub fn show(
            &mut self,
            window: &eframe::Frame,
            ctx: &egui::Context,
            page: usize,
            shown: &[Shown],
        ) {
            let wanted = (page, shown.iter().map(|s| s.path.clone()).collect());
            if self.made_for.as_ref() != Some(&wanted) {
                self.clear();
                self.views = (shown.iter().enumerate())
                    .filter_map(|(i, s)| match self.make(window, ctx, s) {
                        Ok(view) => Some((i, view, s.rect)),
                        Err(e) => {
                            eprintln!("polyclops: cannot show {}: {e}", s.path.display());
                            None
                        }
                    })
                    .collect();
                self.made_for = Some(wanted);
            }
            let zoom = ctx.zoom_factor();
            for (i, view, rect) in &mut self.views {
                let Some(s) = shown.get(*i) else { continue };
                if *rect != s.rect {
                    *rect = s.rect;
                    let _ = view.set_bounds(bounds(s.rect, zoom));
                }
            }
        }

        /// Removes all webviews; the next `show` makes them again, which also
        /// loads the pages afresh.
        pub fn clear(&mut self) {
            if let Some((_, view, _)) = self.views.first() {
                // Give the keyboard back to the slides.
                let _ = view.focus_parent();
            }
            self.views.clear();
            self.made_for = None;
        }

        /// Keys the pages passed on since the last call.
        pub fn take_keys(&self) -> Vec<egui::Key> {
            self.keys
                .try_iter()
                .filter_map(|name| egui::Key::from_name(&name))
                .collect()
        }

        fn make(
            &self,
            window: &eframe::Frame,
            ctx: &egui::Context,
            shown: &Shown,
        ) -> wry::Result<WebView> {
            let relative = shown.path.strip_prefix(&self.root).unwrap_or(&shown.path);
            let root = self.root.clone();
            let keys = self.keys_tx.clone();
            let ctx = ctx.clone();
            WebViewBuilder::new()
                .with_bounds(bounds(shown.rect, ctx.zoom_factor()))
                .with_focused(false)
                .with_initialization_script(FORWARD_KEYS)
                .with_ipc_handler(move |message: Request<String>| {
                    let _ = keys.send(message.into_body());
                    ctx.request_repaint();
                })
                .with_custom_protocol(SCHEME.to_string(), move |_, request| {
                    serve(&root, request.uri().path())
                })
                .with_url(url(SCHEME, relative))
                .build_as_child(window)
        }
    }

    impl std::fmt::Debug for Embeds {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("Embeds")
                .field("made_for", &self.made_for)
                .finish_non_exhaustive()
        }
    }

    /// Where a webview goes, in the window's logical pixels.
    fn bounds(rect: egui::Rect, zoom: f32) -> Rect {
        Rect {
            position: LogicalPosition::new(rect.min.x * zoom, rect.min.y * zoom).into(),
            size: LogicalSize::new(rect.width() * zoom, rect.height() * zoom).into(),
        }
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

    #[cfg(test)]
    mod tests {
        use super::*;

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
            let url = url(SCHEME, Path::new("my slides/anim #1.html"));
            assert!(url.ends_with("/my%20slides/anim%20%231.html"), "{url}");
            let path = url.split("localhost").nth(1).unwrap_or_default();
            let back = percent_decode_str(path).decode_utf8_lossy();
            assert_eq!(back, "/my slides/anim #1.html");
        }
    }
}

/// On Linux the slide shows the embed's placeholder; nothing to do.
#[cfg(target_os = "linux")]
mod imp {
    use std::path::PathBuf;

    use eframe::egui;

    use super::Shown;

    #[derive(Debug)]
    pub struct Embeds;

    // Same methods as the real `Embeds`, so the viewer needs no `cfg`.
    #[allow(clippy::unused_self, clippy::needless_pass_by_ref_mut)]
    impl Embeds {
        pub fn new(_root: PathBuf) -> Self {
            Self
        }

        pub const fn show(
            &mut self,
            _window: &eframe::Frame,
            _ctx: &egui::Context,
            _page: usize,
            _shown: &[Shown],
        ) {
        }

        pub const fn clear(&mut self) {}

        pub const fn take_keys(&self) -> Vec<egui::Key> {
            Vec::new()
        }
    }
}
