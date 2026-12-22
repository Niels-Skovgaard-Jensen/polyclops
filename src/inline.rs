//! Turns an HTML page and the files it loads into one HTML text, by replacing
//! each reference to a project file with a `data:` URL.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use lol_html::html_content::{ContentType, Element};
use lol_html::{HandlerResult, RewriteStrSettings, element, rewrite_str, text};

use crate::assets;

/// Attributes that make a page load a file, as (selector, attribute).
const SOURCES: [(&str, &str); 13] = [
    ("script[src]", "src"),
    ("img[src]", "src"),
    ("source[src]", "src"),
    ("video[src]", "src"),
    ("video[poster]", "poster"),
    ("audio[src]", "src"),
    ("track[src]", "src"),
    ("input[src]", "src"),
    ("embed[src]", "src"),
    ("iframe[src]", "src"),
    ("object[data]", "data"),
    ("image", "href"),
    ("image", "xlink:href"),
];

/// The longest text in quotes that a script may use as a file name.
const MAX_NAME: usize = 200;

/// Inlines pages of one project and collects what could not be inlined.
#[derive(Debug)]
pub struct Inliner<'a> {
    /// The project root; files outside it are not read.
    root: &'a Path,
    warnings: RefCell<BTreeSet<String>>,
    /// The files being inlined right now, to stop at circular references.
    open: RefCell<Vec<PathBuf>>,
}

impl<'a> Inliner<'a> {
    pub const fn new(root: &'a Path) -> Self {
        Self {
            root,
            warnings: RefCell::new(BTreeSet::new()),
            open: RefCell::new(Vec::new()),
        }
    }

    /// What will not work in the pages inlined so far.
    pub fn into_warnings(self) -> Vec<String> {
        self.warnings.into_inner().into_iter().collect()
    }

    /// The page in `file` with the files it loads inside it.
    pub fn page(&self, file: &Path) -> Result<String> {
        let file = file
            .canonicalize()
            .with_context(|| format!("cannot open {}", file.display()))?;
        let bytes = std::fs::read(&file).with_context(|| format!("reading {}", file.display()))?;
        self.open.borrow_mut().push(file.clone());
        let page = self.html(&String::from_utf8_lossy(&bytes), &file);
        self.open.borrow_mut().pop();
        page
    }

    fn warn(&self, from: &Path, problem: &str) {
        let from = from.strip_prefix(self.root).unwrap_or(from);
        let warning = format!("{}: {problem}", from.display());
        self.warnings.borrow_mut().insert(warning);
    }

    fn html(&self, html: &str, file: &Path) -> Result<String> {
        let mut settings = RewriteStrSettings::new();
        for (selector, attribute) in SOURCES {
            settings = settings.append_element_content_handler(element!(selector, move |el| {
                self.attribute(el, attribute, file)
            }));
        }
        let style = RefCell::new(String::new());
        let script = RefCell::new(String::new());
        let settings = settings
            .append_element_content_handler(element!("link[href]", |el| self.link(el, file)))
            .append_element_content_handler(element!("[srcset]", |el| {
                if let Some(old) = el.get_attribute("srcset") {
                    el.set_attribute("srcset", &self.srcset(&unescape(&old), file))?;
                }
                Ok(())
            }))
            .append_element_content_handler(element!("[style]", |el| {
                if let Some(old) = el.get_attribute("style") {
                    let new = self.css(&unescape(&old), file);
                    el.set_attribute("style", &new.replace('&', "&amp;"))?;
                }
                Ok(())
            }))
            // Text comes in pieces; the last one is replaced by the whole.
            .append_element_content_handler(text!("style", |piece| {
                style.borrow_mut().push_str(piece.as_str());
                if piece.last_in_text_node() {
                    let css = self.css(&style.take(), file);
                    piece.replace(&css, ContentType::Html);
                } else {
                    piece.remove();
                }
                Ok(())
            }))
            .append_element_content_handler(text!("script", |piece| {
                script.borrow_mut().push_str(piece.as_str());
                if piece.last_in_text_node() {
                    self.check_script(&script.take(), file, file);
                }
                Ok(())
            }));
        rewrite_str(html, settings).map_err(|e| anyhow!("{}: {e}", file.display()))
    }

    fn attribute(&self, el: &mut Element<'_, '_>, name: &str, file: &Path) -> HandlerResult {
        let Some(url) = el.get_attribute(name) else {
            return Ok(());
        };
        if let Some(data) = self.data_url(&unescape(&url), file, file) {
            el.set_attribute(name, &data)?;
            // The hash of the file no longer matches if its text was changed.
            el.remove_attribute("integrity");
        }
        Ok(())
    }

    fn link(&self, el: &mut Element<'_, '_>, file: &Path) -> HandlerResult {
        let rel = el.get_attribute("rel").unwrap_or_default();
        let is = |name: &str| rel.split_whitespace().any(|r| r.eq_ignore_ascii_case(name));
        if is("stylesheet") {
            return self.attribute(el, "href", file);
        }
        // Hints to load files early, and icons, which a page in a slide does
        // not show.
        if ["preload", "modulepreload", "prefetch", "icon"]
            .iter()
            .any(|name| is(name))
        {
            el.remove();
        }
        Ok(())
    }

    /// Inlines the candidates of a `srcset`, such as `a.png 1x, b.png 2x`.
    fn srcset(&self, srcset: &str, file: &Path) -> String {
        if srcset.contains("data:") {
            return srcset.to_string();
        }
        let candidates: Vec<_> = srcset
            .split(',')
            .map(str::trim)
            .filter(|candidate| !candidate.is_empty())
            .map(|candidate| {
                let (url, size) = candidate
                    .split_once(char::is_whitespace)
                    .unwrap_or((candidate, ""));
                let data = self.data_url(url, file, file);
                format!("{} {size}", data.as_deref().unwrap_or(url))
            })
            .collect();
        candidates.join(", ")
    }

    /// Inlines what `url(...)` and `@import "..."` refer to in a stylesheet.
    fn css(&self, css: &str, file: &Path) -> String {
        let mut out = String::with_capacity(css.len());
        let mut rest = css;
        let mut import = false;
        while let Some(c) = rest.chars().next() {
            let len = if rest.starts_with("/*") {
                rest.find("*/").map_or(rest.len(), |end| end + 2)
            } else if starts_with_ignore_case(rest, "url(") {
                import = false;
                let len = url_token_len(rest);
                let inner = rest[4..len].trim_end_matches(')').trim();
                if let Some(data) = self.data_url(unquote(inner), file, file) {
                    out.push_str("url(");
                    out.push_str(&data);
                    out.push(')');
                    rest = &rest[len..];
                    continue;
                }
                len
            } else if starts_with_ignore_case(rest, "@import") {
                import = true;
                "@import".len()
            } else if c == '"' || c == '\'' {
                let len = string_len(rest);
                if std::mem::take(&mut import)
                    && let Some(data) = self.data_url(unquote(&rest[..len]), file, file)
                {
                    out.push_str("url(");
                    out.push_str(&data);
                    out.push(')');
                    rest = &rest[len..];
                    continue;
                }
                len
            } else {
                import &= c.is_whitespace();
                c.len_utf8()
            };
            out.push_str(&rest[..len]);
            rest = &rest[len..];
        }
        out
    }

    /// The file that `url` in `file` refers to as a `data:` URL. `None` if the
    /// URL should stay as it is: it is not a project file, or cannot be read.
    /// `page` is the file named in warnings.
    fn data_url(&self, url: &str, file: &Path, page: &Path) -> Option<String> {
        let url = url.trim();
        if url.is_empty() || url.starts_with('#') {
            return None;
        }
        if url.starts_with("//") || has_scheme(url, "http") || has_scheme(url, "https") {
            self.warn(page, &format!("{url} needs an internet connection"));
            return None;
        }
        if scheme(url).is_some() {
            return None;
        }
        let (path, fragment) = url
            .split_once('#')
            .map_or((url, None), |(path, fragment)| (path, Some(fragment)));
        let path = path.split('?').next().unwrap_or(path);
        let dir = file.parent()?;
        let Some(target) = assets::locate(self.root, dir, path) else {
            self.warn(page, &format!("{url} not found"));
            return None;
        };
        if !target.starts_with(self.root) {
            let problem = format!("{url} is outside the project root; set it with --root");
            self.warn(page, &problem);
            return None;
        }
        let mime = assets::mime(&target);
        let data = match self.contents(&target, mime) {
            Ok(data) => data,
            Err(e) => {
                self.warn(page, &format!("{url} left out: {e:#}"));
                return None;
            }
        };
        let mut out = format!(
            "data:{};base64,{}",
            mime.replace(' ', ""),
            STANDARD.encode(data)
        );
        // The part of an SVG file to show, for example.
        if let Some(fragment) = fragment
            && fragment
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_.=,".contains(c))
        {
            out.push('#');
            out.push_str(fragment);
        }
        Some(out)
    }

    /// The bytes of `file`, with the files it loads inlined too.
    fn contents(&self, file: &Path, mime: &str) -> Result<Vec<u8>> {
        if self.open.borrow().iter().any(|open| open == file) {
            return Err(anyhow!("it includes itself"));
        }
        let bytes = std::fs::read(file)?;
        self.open.borrow_mut().push(file.to_path_buf());
        let text = || String::from_utf8_lossy(&bytes);
        let changed = if mime.starts_with("text/html") {
            self.html(&text(), file).map(Some)
        } else if mime.starts_with("text/css") {
            Ok(Some(self.css(&text(), file)))
        } else {
            if mime.starts_with("text/javascript") {
                let page = self.open.borrow().first().cloned();
                self.check_script(&text(), file, page.as_deref().unwrap_or(file));
            }
            Ok(None)
        };
        self.open.borrow_mut().pop();
        Ok(changed?.map_or(bytes, String::into_bytes))
    }

    /// Warns about project files that a script names, such as
    /// `fetch("data.json")`: it cannot load them from the exported file.
    fn check_script(&self, script: &str, file: &Path, page: &Path) {
        let mut found = BTreeSet::new();
        for (at, quote) in script.match_indices(['"', '\'', '`']) {
            let rest = script.as_bytes().get(at + 1..).unwrap_or_default();
            let Some(len) = (rest.iter().take(MAX_NAME)).position(|b| *b == quote.as_bytes()[0])
            else {
                continue;
            };
            let name = &script[at + 1..at + 1 + len];
            // A file name has an extension and none of these characters.
            if !name.contains('.') || name.contains([' ', '\n', ';', '(', '<', '$']) {
                continue;
            }
            let name = name.split(['?', '#']).next().unwrap_or(name);
            // `fetch` starts from the page, `import` from the script.
            let named = [page, file]
                .iter()
                .find_map(|from| assets::find(self.root, from.parent()?, name));
            if named.is_some() {
                found.insert(name);
            }
        }
        for name in found {
            let problem = format!("a script names {name}; it cannot load it from the export");
            self.warn(file, &problem);
        }
    }
}

/// The scheme of a URL such as `mailto:me`, if it has one.
fn scheme(url: &str) -> Option<&str> {
    let (scheme, _) = url.split_once(':')?;
    let valid = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
    valid.then_some(scheme)
}

fn has_scheme(url: &str, name: &str) -> bool {
    scheme(url).is_some_and(|scheme| scheme.eq_ignore_ascii_case(name))
}

fn starts_with_ignore_case(text: &str, start: &str) -> bool {
    text.get(..start.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(start))
}

/// Length of the string in quotes at the start of `text`, quotes included.
fn string_len(text: &str) -> usize {
    let mut chars = text.char_indices();
    let quote = chars.next().map(|(_, c)| c);
    while let Some((at, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if Some(c) == quote {
            return at + 1;
        }
    }
    text.len()
}

/// Length of the `url(...)` at the start of `text`.
fn url_token_len(text: &str) -> usize {
    let inner = text[4..].trim_start();
    let start = text.len() - inner.len();
    let quoted = if inner.starts_with(['"', '\'']) {
        string_len(inner)
    } else {
        0
    };
    inner[quoted..]
        .find(')')
        .map_or(text.len(), |end| start + quoted + end + 1)
}

fn unquote(text: &str) -> &str {
    ['"', '\'']
        .iter()
        .find_map(|&q| text.strip_prefix(q)?.strip_suffix(q))
        .unwrap_or(text)
}

/// Decodes the entities that occur in URLs and styles in attributes.
fn unescape(value: &str) -> String {
    value
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    /// A project folder that is removed at the end of the test.
    struct Project(PathBuf);

    impl Project {
        fn new(name: &str, files: &[(&str, &str)]) -> Self {
            let dir = format!("polyclops-inline-{name}-{}", std::process::id());
            let dir = std::env::temp_dir().join(dir);
            for (path, text) in files {
                let path = dir.join(path);
                std::fs::create_dir_all(path.parent().expect("parent")).expect("temp dir");
                std::fs::write(path, text).expect("write");
            }
            Self(dir.canonicalize().expect("exists"))
        }

        /// Inlines `page.html` of the project folder `root`.
        fn inline(&self, root: &str, page: &str) -> (String, Vec<String>) {
            let root = self.0.join(root).canonicalize().expect("exists");
            let inliner = Inliner::new(&root);
            let html = inliner.page(&root.join(page)).expect("inlines");
            (html, inliner.into_warnings())
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn data(mime: &str, text: &str) -> String {
        format!("data:{mime};base64,{}", STANDARD.encode(text))
    }

    const CSS: &str = "text/css;charset=utf-8";
    const JS: &str = "text/javascript;charset=utf-8";

    #[test]
    fn inlines_scripts_styles_and_images() {
        let project = Project::new(
            "all",
            &[
                (
                    "sub/page.html",
                    "<link rel=stylesheet href='../a.css'>\
                     <script defer src='my%20app.js?v=1' integrity=x></script>\
                     <img src='/a&amp;b.svg' srcset='/a&amp;b.svg 1x, ../a.css 2x'>\
                     <p style='background: url(&quot;../a&amp;b.svg#x&quot;)'>Hi</p>\
                     <style>p { background: URL( '../a&b.svg' ) }</style>",
                ),
                ("sub/my app.js", "let done;"),
                (
                    "a.css",
                    "@import 'b.css'; /* url(no.png) */ i::after { content: 'url(no)' }",
                ),
                ("b.css", "b{}"),
                ("a&b.svg", "<svg/>"),
            ],
        );
        let (html, warnings) = project.inline(".", "sub/page.html");
        let svg = data("image/svg+xml", "<svg/>");
        let imported = format!(
            "@import url({}); /* url(no.png) */ i::after {{ content: 'url(no)' }}",
            data(CSS, "b{}")
        );
        let css = data(CSS, &imported);
        for part in [
            format!("href=\"{css}\""),
            format!("<script defer src=\"{}\"></script>", data(JS, "let done;")),
            format!("<img src=\"{svg}\" srcset=\"{svg} 1x, {css} 2x\">"),
            format!("<p style=\"background: url({svg}#x)\">Hi</p>"),
            format!("<style>p {{ background: url({svg}) }}</style>"),
        ] {
            assert!(html.contains(&part), "{part}\nnot in\n{html}");
        }
        assert_eq!(warnings, [""; 0]);
    }

    #[test]
    fn leaves_and_reports_what_it_cannot_inline() {
        let page = "<img src='https://example.com/a.png'><img src='missing.png'>\
                    <img src='../secret.txt'><img src='data:,x'><a href='#top'>up</a>\
                    <script>fetch('numbers.json'); let s = 'no.json';</script>";
        let project = Project::new(
            "warn",
            &[
                ("deck/page.html", page),
                ("deck/numbers.json", "[1]"),
                ("secret.txt", "secret"),
            ],
        );
        let (html, warnings) = project.inline("deck", "page.html");
        assert_eq!(html, page);
        assert_eq!(
            warnings,
            [
                "page.html: ../secret.txt is outside the project root; set it with --root",
                "page.html: a script names numbers.json; it cannot load it from the export",
                "page.html: https://example.com/a.png needs an internet connection",
                "page.html: missing.png not found",
            ]
        );
    }

    #[test]
    fn inlines_frames_but_stops_at_circles() {
        let project = Project::new(
            "circle",
            &[
                ("page.html", "<iframe src=inner.html></iframe>"),
                ("inner.html", "<iframe src=page.html></iframe>"),
            ],
        );
        let (html, warnings) = project.inline(".", "page.html");
        let inner = data("text/html;charset=utf-8", "<iframe src=page.html></iframe>");
        assert_eq!(html, format!("<iframe src=\"{inner}\"></iframe>"));
        assert_eq!(
            warnings,
            ["inner.html: page.html left out: it includes itself"]
        );
    }

    #[test]
    fn unfinished_css_is_kept() {
        let project = Project::new("css", &[("a.css", "")]);
        let inliner = Inliner::new(&project.0);
        for css in ["a { b: url(", "a { b: url('x", "/* é", "@import", "'\\"] {
            assert_eq!(inliner.css(css, &project.0.join("a.css")), css);
        }
    }
}
