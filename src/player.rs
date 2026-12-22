//! The HTML page that shows slides: `player.html` with the slides filled in.
//! Shared by the HTML export and the slideshow window.

use std::fmt::Write as _;

use crate::compile::Placement;

const PLAYER: &str = include_str!("player.html");

/// How Typst's SVGs refer to the data of an image.
const IMAGE_DATA: &str = "xlink:href=\"data:";

/// Fills in the player. `slides` holds one [`template`] for each slide,
/// `assets` the files they share and `script` more for the page to run, if any.
pub fn page(title: &str, slides: &str, assets: &str, script: &str) -> String {
    fill_in(&[
        ("{{title}}", &escape(title)),
        ("{{slides}}", slides),
        ("{{assets}}", assets),
        ("{{script}}", script),
    ])
}

/// One slide. `attributes` are extra attributes, starting with a space.
pub fn template(ratio: f32, attributes: &str, html: &str) -> String {
    format!("<template data-ratio=\"{ratio}\"{attributes}>{html}</template>\n")
}

/// Replaces the data of each image in an SVG. `attribute` gets the media type
/// and the base64 data, and returns the attribute to write instead.
pub fn replace_images(svg: &str, mut attribute: impl FnMut(&str, &str) -> String) -> String {
    let mut out = String::with_capacity(svg.len().min(1 << 20));
    let mut rest = svg;
    while let Some(at) = rest.find(IMAGE_DATA) {
        let (before, url) = (&rest[..at], &rest[at + IMAGE_DATA.len()..]);
        let end = url.find('"').unwrap_or(url.len());
        out.push_str(before);
        if let Some((mime, data)) = url[..end].split_once(";base64,") {
            out.push_str(&attribute(mime, data));
            rest = url.get(end + 1..).unwrap_or_default();
        } else {
            out.push_str(IMAGE_DATA);
            rest = url;
        }
    }
    out.push_str(rest);
    out
}

/// The frame for an HTML embed, placed in percent of the page's size.
/// `attributes` say what it loads and what it may do.
pub fn iframe(embed: &Placement, attributes: &str, (width, height): (f32, f32)) -> String {
    let name = embed.path.file_name().unwrap_or_default();
    let mut out = String::new();
    let _ = write!(
        out,
        "<iframe {attributes} title=\"{}\" allowfullscreen \
         style=\"left:{}%;top:{}%;width:{}%;height:{}%\"></iframe>",
        escape(&name.to_string_lossy()),
        embed.x / width * 100.0,
        embed.y / height * 100.0,
        embed.w / width * 100.0,
        embed.h / height * 100.0,
    );
    out
}

/// Replaces each marker in the player, in the order they occur. Markers in
/// the values themselves are left alone.
fn fill_in(values: &[(&str, &str)]) -> String {
    let mut out = String::new();
    let mut rest = PLAYER;
    for (marker, value) in values {
        if let Some((before, after)) = rest.split_once(marker) {
            out.push_str(before);
            out.push_str(value);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

pub fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_data_of_images_only() {
        let svg = "<image xlink:href=\"data:image/png;base64,AAAA\" width=\"1\"/>";
        let replaced = replace_images(svg, |mime, data| format!("src=\"{mime} {data}\""));
        assert_eq!(replaced, "<image src=\"image/png AAAA\" width=\"1\"/>");
        // Other data URLs, such as in links, stay.
        let link = "<a xlink:href=\"data:,hi\"/>";
        assert_eq!(replace_images(link, |_, _| String::new()), link);
    }

    #[test]
    fn fills_in_every_marker_once() {
        let page = page("a <deck>", "{{assets}}", "", "");
        assert!(page.contains("<title>a &lt;deck></title>"));
        // The one marker left is in the slides, which are not searched.
        assert_eq!(page.matches("{{").count(), 1);
    }
}
