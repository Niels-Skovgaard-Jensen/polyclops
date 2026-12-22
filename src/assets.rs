//! Files that `html-embed` pages load from the project, and links in slides.
//! Shared by the viewer and the exports.

use std::path::{Path, PathBuf};

use percent_encoding::percent_decode_str;

/// Finds the file a page in `dir` means by the URL path `path`: from `root`
/// if it starts with a slash, else from `dir`. `None` if the file is missing
/// or outside `root`, which must be canonical.
pub fn find(root: &Path, dir: &Path, path: &str) -> Option<PathBuf> {
    locate(root, dir, path).filter(|file| file.starts_with(root))
}

/// Like [`find`], but also returns files outside `root`.
pub fn locate(root: &Path, dir: &Path, path: &str) -> Option<PathBuf> {
    let base = if path.starts_with('/') { root } else { dir };
    let relative = percent_decode_str(path.trim_start_matches('/')).decode_utf8_lossy();
    let file = base.join(relative.as_ref()).canonicalize().ok()?;
    file.is_file().then_some(file)
}

/// The media type of a file, from its extension.
pub fn mime(file: &Path) -> &'static str {
    let ext = file.extension().and_then(|e| e.to_str()).unwrap_or("");
    match ext.to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        _ => "application/octet-stream",
    }
}

/// Whether a link may be opened: a web or mail address, not a script or file.
pub fn is_web_link(url: &str) -> bool {
    url.split_once(':').is_some_and(|(scheme, _)| {
        ["http", "https", "mailto"]
            .iter()
            .any(|known| scheme.eq_ignore_ascii_case(known))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_web_and_mail_links_only() {
        assert!(is_web_link("https://typst.app") && is_web_link("MAILTO:a@example.com"));
        for url in ["javascript:alert(1)", "file:///etc/hosts", "", "#3"] {
            assert!(!is_web_link(url), "{url}");
        }
    }
}
