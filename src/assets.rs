//! Files that `html-embed` pages load from the project. Shared by the viewer,
//! which serves them, and the HTML export, which inlines them.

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
