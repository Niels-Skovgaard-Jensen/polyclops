//! Exporting a deck as one HTML file that plays in any browser.
//!
//! Each page becomes an SVG. Typst puts the original files of images in it, so
//! GIFs play without further help. HTML embeds become sandboxed iframes over
//! the SVG. `player.html` is the player around the slides.

use std::collections::HashMap;
use std::fmt::Write as _;

use anyhow::{Context, Result};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use typst::model::Document;
use typst::utils::hash128;
use typst_svg::SvgOptions;

use crate::compile::Compiled;
use crate::gif;
use crate::inline::Inliner;
use crate::player;

/// What embeds may do. They cannot reach the page around them (there is no
/// `allow-same-origin`), so a deck is safe to put on a web site.
const SANDBOX: &str = "allow-scripts allow-forms allow-modals allow-popups \
                       allow-popups-to-escape-sandbox allow-downloads allow-pointer-lock";

#[derive(Debug)]
pub struct Export {
    pub html: String,
    /// What will not work in the exported file.
    pub warnings: Vec<String>,
}

/// Exports the deck. `name` is the title if the deck does not set one.
pub fn html(compiled: &Compiled, name: &str) -> Result<Export> {
    let inliner = Inliner::new(&compiled.root);
    let mut assets = Assets::default();
    let mut slides = String::new();
    for (index, page) in compiled.document.pages().iter().enumerate() {
        let (width, height) = compiled.page_size(index).context("missing page")?;
        let svg = typst_svg::svg(page, &SvgOptions::default());
        let mut slide = share_images(&svg, &mut assets);
        for embed in compiled.html.iter().filter(|h| h.page == index) {
            let id = assets.add_page(&inliner.page(&embed.path)?);
            let source = format!("data-asset=\"{id}\" sandbox=\"{SANDBOX}\"");
            slide.push_str(&player::iframe(embed, &source, (width, height)));
        }
        slides.push_str(&player::template(width / height, "", &slide));
    }
    let title = compiled.document.info().title.as_deref().unwrap_or(name);
    Ok(Export {
        html: player::page(title, &slides, &assets.html, ""),
        warnings: inliner.into_warnings(),
    })
}

/// The files used in the deck, each stored once.
#[derive(Debug, Default)]
struct Assets {
    ids: HashMap<u128, usize>,
    html: String,
}

impl Assets {
    /// Adds an image, given as base64, and returns its id.
    fn add_image(&mut self, mime: &str, data: &str) -> usize {
        self.add(mime, data, || {
            let gif = (mime == "image/gif").then(|| STANDARD.decode(data).ok());
            gif.flatten().map_or_else(
                || data.to_string(),
                |gif| STANDARD.encode(gif::for_slides(&gif)),
            )
        })
    }

    /// Adds an HTML page and returns its id.
    fn add_page(&mut self, html: &str) -> usize {
        self.add("text/html", html, || STANDARD.encode(html))
    }

    fn add(&mut self, mime: &str, key: &str, base64: impl FnOnce() -> String) -> usize {
        let next = self.ids.len();
        let id = *self.ids.entry(hash128(&(mime, key))).or_insert(next);
        if id == next {
            let _ = writeln!(
                self.html,
                "<script type=\"text/plain\" id=\"asset-{id}\" data-mime=\"{}\">{}</script>",
                player::escape(mime),
                base64()
            );
        }
        id
    }
}

/// Moves the image data in an SVG to `assets`, where slides can share it.
fn share_images(svg: &str, assets: &mut Assets) -> String {
    player::replace_images(svg, |mime, data| {
        format!("data-asset=\"{}\"", assets.add_image(mime, data))
    })
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::compile::Compiler;

    fn export(deck: &str) -> Export {
        let compiled = Compiler::new(Path::new(deck), None)
            .expect("opens")
            .compile()
            .expect("compiles");
        html(&compiled, "a <deck>").expect("exports")
    }

    /// The contents of the exported file's assets.
    fn assets(html: &str) -> Vec<Vec<u8>> {
        html.split("<script type=\"text/plain\"")
            .skip(1)
            .map(|part| {
                let start = part.find('>').expect("start") + 1;
                let end = part.find('<').expect("end");
                STANDARD.decode(&part[start..end]).expect("base64")
            })
            .collect()
    }

    #[test]
    fn exports_every_page_with_the_original_gif() {
        let export = export("examples/demo.typ");
        assert_eq!(export.html.matches("<template data-ratio").count(), 3);
        assert_eq!(export.html.matches(" data-asset=\"0\"").count(), 1);
        let ball = std::fs::read("examples/ball.gif").expect("reads");
        assert_eq!(assets(&export.html), [ball]);
        assert!(export.html.contains("<title>a &lt;deck></title>"));
        assert!(!export.html.contains("{{"));
        assert_eq!(export.warnings, [""; 0]);
    }

    #[test]
    fn gifs_have_the_size_they_ask_for() {
        let size = |deck: &str, page: usize| {
            let compiled = Compiler::new(Path::new(deck), None)
                .expect("opens")
                .compile()
                .expect("compiles");
            let (page_width, page_height) = compiled.page_size(page).expect("page");
            let svg = typst_svg::svg(&compiled.document.pages()[page], &SvgOptions::default());
            let image = &svg[svg.find("<image").expect("image")..];
            let number = |name: &str| -> f32 {
                let value = image.split(&format!(" {name}=\"")).nth(1).expect(name);
                value[..value.find('"').expect("end")].parse().expect(name)
            };
            let (width, height) = (number("width"), number("height"));
            // The GIF is 320 x 180.
            assert!((width / height - 16.0 / 9.0).abs() < 0.01);
            (width, height, page_width, page_height)
        };
        // Half the text width; the margins are 1.5 cm (42.52 pt).
        let (width, _, page, _) = size("examples/demo.typ", 1);
        assert!((width - (page - 85.04) / 2.0).abs() < 0.1, "{width}");
        // Half the text height, fitted in a box that is wider than the GIF.
        let (_, height, _, page) = size("examples/fit.typ", 0);
        assert!((height - (page - 56.69) / 2.0).abs() < 0.1, "{height}");
    }

    #[test]
    fn exports_embeds_as_sandboxed_frames() {
        let export = export("examples/html.typ");
        let page = std::fs::read("examples/anim.html").expect("reads");
        assert_eq!(assets(&export.html)[0], page);
        assert_eq!(export.html.matches("<iframe data-asset=").count(), 2);
        assert!(!SANDBOX.contains("allow-same-origin"));
        assert_eq!(export.warnings, [""; 0]);
    }

    #[test]
    fn slides_share_images() {
        let mut assets = Assets::default();
        let svg = "<image xlink:href=\"data:image/png;base64,AAAA\" width=\"1\"/>";
        let shared = "<image data-asset=\"0\" width=\"1\"/>";
        assert_eq!(share_images(svg, &mut assets), shared);
        assert_eq!(share_images(svg, &mut assets), shared);
        assert_eq!(assets.html.matches("<script").count(), 1);
    }
}
