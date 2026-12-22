//! Exporting a deck as a `PowerPoint` file, for when one must be handed in.
//!
//! Each page becomes a picture that fills the slide. GIFs are left out of it
//! and put on top as the files they are, which `PowerPoint` plays. What the page
//! draws over a GIF goes in one more, transparent picture above it.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{Cursor, Write as _};

use anyhow::{Context, Result, anyhow};
use image::codecs::png::{CompressionType, FilterType, PngEncoder};
use image::{ExtendedColorType, ImageEncoder};
use percent_encoding::{AsciiSet, CONTROLS, utf8_percent_encode};
use rayon::prelude::*;
use typst::foundations::Smart;
use typst::layout::{Frame, FrameItem, Point, Rect, Size, Transform};
use typst::model::{Destination, Document};
use typst::utils::{Scalar, hash128};
use typst::visualize::{Color, ExchangeFormat, Image, ImageKind, Paint, RasterFormat};
use typst_layout::Page;
use typst_render::RenderOptions;
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::compile::Compiled;
use crate::player::escape;
use crate::{assets, gif};

/// Pixels along the longer side of a page.
const PIXELS: f64 = 3840.0;

/// `PowerPoint`'s unit of length: this many are one point.
const EMU: f64 = 12700.0;

/// The longest side a slide can have, in points (56 inches).
const MAX_SIDE: f64 = 4032.0;

/// Characters that may not be in a link, though Typst allows them.
const NOT_IN_URL: &AsciiSet = &CONTROLS
    .add(b' ')
    .add(b'"')
    .add(b'<')
    .add(b'>')
    .add(b'\\')
    .add(b'^')
    .add(b'`')
    .add(b'{')
    .add(b'|')
    .add(b'}');

#[derive(Debug)]
pub struct Export {
    pub pptx: Vec<u8>,
    /// What will not work in the exported file.
    pub warnings: Vec<String>,
}

/// Exports the deck. `name` is the title if the deck does not set one.
pub fn pptx(compiled: &Compiled, name: &str) -> Result<Export> {
    export(compiled, name, PIXELS)
}

/// `pixels` is how many the longer side of a page has.
fn export(compiled: &Compiled, name: &str, pixels: f64) -> Result<Export> {
    let pages = compiled.document.pages();
    let slides = (pages.par_iter())
        .map(|page| Slide::new(page, pixels))
        .collect::<Result<Vec<_>>>()?;
    let mut warnings = Vec::new();
    for embed in &compiled.html {
        let file = embed.path.file_name().unwrap_or_default().to_string_lossy();
        let shown = match embed.poster {
            Some(true) => "the slide shows its poster instead",
            Some(false) => {
                "the slide shows an empty box; give it a picture with `poster: \"still.png\"`"
            }
            None => "the slide shows its poster, or an empty box if it has none",
        };
        let page = embed.page + 1;
        warnings.push(format!(
            "slide {page}: {file} cannot run in PowerPoint; {shown}"
        ));
    }
    for (slide, page) in slides.iter().zip(1..) {
        if slide.still > 0 {
            warnings.push(format!(
                "slide {page}: a GIF does not play, as it is skewed or cut at an angle"
            ));
        }
    }
    let title = compiled.document.info().title.as_deref().unwrap_or(name);
    Ok(Export {
        pptx: write(&slides, title)?,
        warnings,
    })
}

/// A page, taken apart into what `PowerPoint` puts together again.
struct Slide {
    /// The page's size in points.
    size: (f64, f64),
    /// What is on the slide, from back to front.
    parts: Vec<Part>,
    links: Vec<(Place, String)>,
    /// How many GIFs do not play.
    still: usize,
}

enum Part {
    /// A PNG that covers the page.
    Picture(Vec<u8>),
    Gif(Gif),
}

struct Gif {
    data: Vec<u8>,
    alt: String,
    place: Place,
}

/// Where something is on the page: a box in points, turned clockwise around
/// its center by `angle` degrees after it was flipped upside down.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Place {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
    angle: f64,
    flipped: bool,
    /// How much of an image is cut off: left, top, right, bottom, from 0 to 1.
    crop: [f64; 4],
}

impl Slide {
    fn new(page: &Page, pixels: f64) -> Result<Self> {
        let size = page.frame.size();
        let (width, height) = (size.x.to_pt(), size.y.to_pt());
        let mut found = Found::default();
        found.search(&page.frame, Transform::identity(), &mut Vec::new());

        let options = RenderOptions {
            pixel_per_pt: Scalar::new(pixels / width.max(height)),
            ..RenderOptions::default()
        };
        // Pictures are drawn first, and packed when it is clear what is in them.
        let mut parts: Vec<Result<Canvas, Gif>> = Vec::new();
        let still = found.gifs.iter().filter(|gif| gif.is_none()).count();
        let placed: Vec<bool> = found.gifs.iter().map(Option::is_some).collect();
        let mut gifs = found.gifs.into_iter().flatten();
        for layer in 0..=placed.iter().filter(|placed| **placed).count() {
            let mut page = page.clone();
            let mut split = Split {
                layer,
                at: 0,
                gifs: placed.iter(),
            };
            let drawn = split.keep(&mut page.frame);
            if layer == 0 {
                let fill = page.fill_or_white();
                page.fill = Smart::Custom(Some(fill.unwrap_or(Paint::Solid(Color::WHITE))));
            } else {
                page.fill = Smart::Custom(None);
            }
            if layer == 0 || drawn {
                let canvas = Canvas::new(&page, &options);
                // Most of the time nothing is drawn over the GIFs themselves.
                let above = parts.iter().rposition(Result::is_ok).unwrap_or(0);
                let covers = (parts.iter().skip(above))
                    .filter_map(|part| part.as_ref().err())
                    .any(|gif| canvas.touches(&gif.place, options.pixel_per_pt.get()));
                match parts.get_mut(above) {
                    Some(Ok(below)) if !covers => below.draw(&canvas),
                    _ => parts.push(Ok(canvas)),
                }
            }
            parts.extend(gifs.next().map(Err));
        }
        let parts = (parts.into_iter())
            .map(|part| match part {
                Ok(canvas) => canvas.png().map(Part::Picture),
                Err(gif) => Ok(Part::Gif(gif)),
            })
            .collect::<Result<_>>()?;
        Ok(Self {
            size: (width, height),
            parts,
            links: found.links,
            still,
        })
    }
}

/// The GIFs and links of a page.
#[derive(Default)]
struct Found {
    /// Every GIF that moves, in the order they are drawn. `None` for one that
    /// `PowerPoint` cannot show in the shape it has on the page.
    gifs: Vec<Option<Gif>>,
    links: Vec<(Place, String)>,
}

impl Found {
    /// `clips` holds the box of each clip around the frame, with the transform
    /// it is drawn with.
    fn search(&mut self, frame: &Frame, ts: Transform, clips: &mut Vec<(Transform, Rect)>) {
        for (pos, item) in frame.items() {
            let ts = ts.pre_concat(Transform::translate(pos.x, pos.y));
            match item {
                FrameItem::Group(group) => {
                    let ts = ts.pre_concat(group.transform);
                    let depth = clips.len();
                    clips.extend(group.clip.as_ref().map(|clip| (ts, clip.bbox(None))));
                    self.search(&group.frame, ts, clips);
                    clips.truncate(depth);
                }
                FrameItem::Image(image, size, _) => {
                    if let Some(data) = moving_gif(image) {
                        self.gifs.push(place(ts, *size, clips).map(|place| Gif {
                            data: gif::for_slides(data),
                            alt: image.alt().unwrap_or_default().to_string(),
                            place,
                        }));
                    }
                }
                FrameItem::Link(Destination::Url(url), size) if assets::is_web_link(url) => {
                    if let Some(place) = place(ts, *size, &[]) {
                        let url = utf8_percent_encode(url, NOT_IN_URL).to_string();
                        self.links.push((place, url));
                    }
                }
                _ => {}
            }
        }
    }
}

/// The file of a GIF with more than one picture.
fn moving_gif(image: &Image) -> Option<&[u8]> {
    match image.kind() {
        ImageKind::Raster(raster)
            if raster.format() == RasterFormat::Exchange(ExchangeFormat::Gif) =>
        {
            Some(raster.data().as_slice()).filter(|data| gif::moves(data))
        }
        _ => None,
    }
}

/// Where a box of `size` is drawn, less what `clips` cut off. `None` if that
/// is no longer a (turned) rectangle.
fn place(ts: Transform, size: Size, clips: &[(Transform, Rect)]) -> Option<Place> {
    let (width, height) = (size.x.to_pt(), size.y.to_pt());
    let (mut x0, mut y0, mut x1, mut y1) = (0.0_f64, 0.0_f64, width, height);
    for (clip, rect) in clips {
        // The clip as seen from the image. It must not be at an angle.
        let clip = ts.invert()?.pre_concat(*clip);
        let straight = clip.kx.get().abs().max(clip.ky.get().abs()) < 1e-6;
        let quarter = clip.sx.get().abs().max(clip.sy.get().abs()) < 1e-6;
        if !straight && !quarter {
            return None;
        }
        let (ax, ay) = apply(clip, rect.min);
        let (bx, by) = apply(clip, rect.max);
        (x0, x1) = (x0.max(ax.min(bx)), x1.min(ax.max(bx)));
        (y0, y1) = (y0.max(ay.min(by)), y1.min(ay.max(by)));
    }
    let (sx, ky, kx, sy) = (ts.sx.get(), ts.ky.get(), ts.kx.get(), ts.sy.get());
    let (scale_x, scale_y) = (sx.hypot(ky), kx.hypot(sy));
    let (w, h) = ((x1 - x0) * scale_x, (y1 - y0) * scale_y);
    let skewed = sx.mul_add(kx, ky * sy).abs() > 1e-6 * scale_x * scale_y;
    if skewed || w <= 0.0 || h <= 0.0 {
        return None;
    }
    let center = Point::new(
        typst::layout::Abs::pt(f64::midpoint(x0, x1)),
        typst::layout::Abs::pt(f64::midpoint(y0, y1)),
    );
    let (x, y) = apply(ts, center);
    Some(Place {
        x: x - w / 2.0,
        y: y - h / 2.0,
        w,
        h,
        angle: ky.atan2(sx).to_degrees().rem_euclid(360.0),
        flipped: sx.mul_add(sy, -(kx * ky)) < 0.0,
        crop: [x0 / width, y0 / height, 1.0 - x1 / width, 1.0 - y1 / height],
    })
}

/// Where a transform puts a point, in points.
fn apply(ts: Transform, point: Point) -> (f64, f64) {
    let (x, y) = (point.x.to_pt(), point.y.to_pt());
    (
        ts.sx.get().mul_add(x, ts.kx.get() * y) + ts.tx.to_pt(),
        ts.ky.get().mul_add(x, ts.sy.get() * y) + ts.ty.to_pt(),
    )
}

/// Takes one layer out of a page: what is drawn after `layer` GIFs and before
/// the next one. The GIFs themselves are in no layer.
struct Split<'a> {
    layer: usize,
    /// How many GIFs came before the current item.
    at: usize,
    /// For each GIF that moves, in the order of [`Found`], if it has a place.
    gifs: std::slice::Iter<'a, bool>,
}

impl Split<'_> {
    /// Removes all else from the frame. Returns whether anything is left.
    fn keep(&mut self, frame: &mut Frame) -> bool {
        let mut any = false;
        frame.retain(|item| {
            let keep = match item {
                FrameItem::Group(group) => self.keep(&mut group.frame),
                FrameItem::Tag(_) | FrameItem::Link(..) => false,
                FrameItem::Image(image, ..)
                    if moving_gif(image).is_some() && self.gifs.next() == Some(&true) =>
                {
                    self.at += 1;
                    false
                }
                _ => self.at == self.layer,
            };
            any |= keep;
            keep
        });
        any
    }
}

/// A drawn picture of a page. The colors are multiplied by alpha.
struct Canvas {
    width: u32,
    height: u32,
    pixels: Vec<[u8; 4]>,
}

impl Canvas {
    fn new(page: &Page, options: &RenderOptions) -> Self {
        let pixmap = typst_render::render(page, options);
        Self {
            width: pixmap.width(),
            height: pixmap.height(),
            pixels: pixmap.data().as_chunks().0.to_vec(),
        }
    }

    /// Whether anything is drawn in the box around `place`.
    fn touches(&self, place: &Place, scale: f64) -> bool {
        let (sin, cos) = place.angle.to_radians().sin_cos();
        let half_w = place.w.mul_add(cos.abs(), place.h * sin.abs()) / 2.0;
        let half_h = place.w.mul_add(sin.abs(), place.h * cos.abs()) / 2.0;
        let (x, y) = (place.x + place.w / 2.0, place.y + place.h / 2.0);
        let columns = pixels((x - half_w) * scale, (x + half_w) * scale, self.width);
        let rows = pixels((y - half_h) * scale, (y + half_h) * scale, self.height);
        (self.pixels.chunks_exact(self.width as usize))
            .take(rows.end)
            .skip(rows.start)
            .filter_map(|row| row.get(columns.clone()))
            .flatten()
            .any(|pixel| pixel[3] != 0)
    }

    /// Draws a picture of the same size over this one.
    fn draw(&mut self, above: &Self) {
        for (to, from) in self.pixels.iter_mut().zip(&above.pixels) {
            let rest = 255 - u16::from(from[3]);
            for (to, from) in to.iter_mut().zip(from) {
                let below = (u16::from(*to) * rest + 127) / 255;
                *to = from.saturating_add(u8::try_from(below).unwrap_or(u8::MAX));
            }
        }
    }

    fn png(&self) -> Result<Vec<u8>> {
        let opaque = self.pixels.iter().all(|pixel| pixel[3] == 255);
        let (bytes, color): (Vec<u8>, _) = if opaque {
            // Smaller without the alpha channel.
            let colors = self.pixels.iter().flat_map(|&[r, g, b, _]| [r, g, b]);
            (colors.collect(), ExtendedColorType::Rgb8)
        } else {
            let plain = self.pixels.iter().flat_map(|&[r, g, b, a]| {
                let alpha = u16::from(a).max(1);
                let full = |value: u8| {
                    let value = (u16::from(value) * 255 + alpha / 2) / alpha;
                    u8::try_from(value).unwrap_or(u8::MAX)
                };
                [full(r), full(g), full(b), a]
            });
            (plain.collect(), ExtendedColorType::Rgba8)
        };
        let mut out = Vec::new();
        PngEncoder::new_with_quality(&mut out, CompressionType::Default, FilterType::Adaptive)
            .write_image(&bytes, self.width, self.height, color)
            .context("cannot make a picture of a slide")?;
        Ok(out)
    }
}

/// The whole pixels from `start` to `end`, inside a side of `len` pixels.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "clamped to the size of a picture"
)]
fn pixels(start: f64, end: f64, len: u32) -> std::ops::Range<usize> {
    let clamp = |at: f64| at.clamp(0.0, f64::from(len)) as usize;
    clamp(start.floor())..clamp(end.ceil())
}

/// The zip file that a `PowerPoint` file is.
struct Package {
    zip: ZipWriter<Cursor<Vec<u8>>>,
    /// The number of each image, by hash, so that it is stored once.
    media: HashMap<u128, usize>,
}

impl Package {
    fn add(&mut self, name: &str, data: &[u8]) -> Result<()> {
        // Not compressed: nearly all of it is images, which are already.
        let options =
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        self.zip.start_file(name, options)?;
        self.zip.write_all(data)?;
        Ok(())
    }

    /// Adds an image and returns the path that slides use for it.
    fn image(&mut self, data: &[u8], extension: &str) -> Result<String> {
        let next = self.media.len() + 1;
        let number = *self.media.entry(hash128(data)).or_insert(next);
        let name = format!("media/image{number}.{extension}");
        if number == next {
            self.add(&format!("ppt/{name}"), data)?;
        }
        Ok(format!("../{name}"))
    }
}

const XML: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const NAMESPACES: &str = "xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\" \
     xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" \
     xmlns:p=\"http://schemas.openxmlformats.org/presentationml/2006/main\"";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";

/// A list of files that a file refers to as `rId1`, `rId2` and so on.
#[derive(Default)]
struct Relations {
    xml: String,
    count: usize,
}

impl Relations {
    fn add(&mut self, kind: &str, target: &str) -> usize {
        self.push(&format!("{OFFICE}/{kind}"), target, "")
    }

    fn push(&mut self, kind: &str, target: &str, more: &str) -> usize {
        self.count += 1;
        let _ = write!(
            self.xml,
            "<Relationship Id=\"rId{}\" Type=\"{kind}\" Target=\"{}\"{more}/>",
            self.count,
            escape(target)
        );
        self.count
    }

    fn finish(&self) -> Vec<u8> {
        let list = "http://schemas.openxmlformats.org/package/2006/relationships";
        format!(
            "{XML}<Relationships xmlns=\"{list}\">{}</Relationships>",
            self.xml
        )
        .into_bytes()
    }
}

fn write(slides: &[Slide], title: &str) -> Result<Vec<u8>> {
    let mut package = Package {
        zip: ZipWriter::new(Cursor::new(Vec::new())),
        media: HashMap::new(),
    };
    // A file has one slide size: that of the first page.
    let (width, height) = slides.first().context("the deck has no pages")?.size;
    let shrink = (MAX_SIDE / width.max(height)).min(1.0);
    let paper = (width * shrink, height * shrink);

    let mut types = String::new();
    let mut ids = String::new();
    let mut relations = Relations::default();
    relations.add("slideMaster", "slideMasters/slideMaster1.xml");
    relations.add("theme", "theme/theme1.xml");
    for (slide, number) in slides.iter().zip(1..) {
        let id = relations.add("slide", &format!("slides/slide{number}.xml"));
        let _ = write!(ids, "<p:sldId id=\"{}\" r:id=\"rId{id}\"/>", 255 + number);
        let _ = write!(
            types,
            "<Override PartName=\"/ppt/slides/slide{number}.xml\" \
             ContentType=\"application/vnd.openxmlformats-officedocument.presentationml.slide+xml\"/>"
        );
        let (xml, used) = slide_xml(slide, paper, &mut package)?;
        package.add(&format!("ppt/slides/slide{number}.xml"), xml.as_bytes())?;
        package.add(
            &format!("ppt/slides/_rels/slide{number}.xml.rels"),
            &used.finish(),
        )?;
    }

    let presentation = format!(
        "{XML}<p:presentation {NAMESPACES}><p:sldMasterIdLst>\
         <p:sldMasterId id=\"2147483648\" r:id=\"rId1\"/></p:sldMasterIdLst>\
         <p:sldIdLst>{ids}</p:sldIdLst><p:sldSz cx=\"{}\" cy=\"{}\"/>\
         <p:notesSz cx=\"6858000\" cy=\"9144000\"/></p:presentation>",
        emu(paper.0),
        emu(paper.1),
    );
    package.add("ppt/presentation.xml", presentation.as_bytes())?;
    package.add("ppt/_rels/presentation.xml.rels", &relations.finish())?;
    package.add(
        "ppt/slideMasters/slideMaster1.xml",
        include_bytes!("pptx/master.xml"),
    )?;
    let mut master = Relations::default();
    master.add("slideLayout", "../slideLayouts/slideLayout1.xml");
    master.add("theme", "../theme/theme1.xml");
    package.add(
        "ppt/slideMasters/_rels/slideMaster1.xml.rels",
        &master.finish(),
    )?;
    package.add(
        "ppt/slideLayouts/slideLayout1.xml",
        include_bytes!("pptx/layout.xml"),
    )?;
    let mut layout = Relations::default();
    layout.add("slideMaster", "../slideMasters/slideMaster1.xml");
    package.add(
        "ppt/slideLayouts/_rels/slideLayout1.xml.rels",
        &layout.finish(),
    )?;
    package.add("ppt/theme/theme1.xml", include_bytes!("pptx/theme.xml"))?;

    let core = format!(
        "{XML}<cp:coreProperties \
         xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" \
         xmlns:dc=\"http://purl.org/dc/elements/1.1/\"><dc:title>{}</dc:title></cp:coreProperties>",
        escape(title)
    );
    package.add("docProps/core.xml", core.as_bytes())?;
    let mut root = Relations::default();
    root.add("officeDocument", "ppt/presentation.xml");
    root.push(
        "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
        "docProps/core.xml",
        "",
    );
    package.add("_rels/.rels", &root.finish())?;
    package.add("[Content_Types].xml", content_types(&types).as_bytes())?;
    let file = package.zip.finish().map_err(|e| anyhow!("{e}"))?;
    Ok(file.into_inner())
}

/// The list of what each file in the package is. `slides` has the slides.
fn content_types(slides: &str) -> String {
    let main = "application/vnd.openxmlformats-officedocument.presentationml";
    format!(
        "{XML}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">\
         <Default Extension=\"rels\" \
         ContentType=\"application/vnd.openxmlformats-package.relationships+xml\"/>\
         <Default Extension=\"xml\" ContentType=\"application/xml\"/>\
         <Default Extension=\"png\" ContentType=\"image/png\"/>\
         <Default Extension=\"gif\" ContentType=\"image/gif\"/>\
         <Override PartName=\"/ppt/presentation.xml\" \
         ContentType=\"{main}.presentation.main+xml\"/>\
         <Override PartName=\"/ppt/slideMasters/slideMaster1.xml\" \
         ContentType=\"{main}.slideMaster+xml\"/>\
         <Override PartName=\"/ppt/slideLayouts/slideLayout1.xml\" \
         ContentType=\"{main}.slideLayout+xml\"/>\
         <Override PartName=\"/ppt/theme/theme1.xml\" \
         ContentType=\"application/vnd.openxmlformats-officedocument.theme+xml\"/>\
         <Override PartName=\"/docProps/core.xml\" \
         ContentType=\"application/vnd.openxmlformats-package.core-properties+xml\"/>\
         {slides}</Types>"
    )
}

/// One slide on `paper` of the given size, and the files it uses.
fn slide_xml(
    slide: &Slide,
    paper: (f64, f64),
    package: &mut Package,
) -> Result<(String, Relations)> {
    let mut relations = Relations::default();
    relations.add("slideLayout", "../slideLayouts/slideLayout1.xml");
    // A page of another shape than the first is centered, with black around it.
    let scale = (paper.0 / slide.size.0).min(paper.1 / slide.size.1);
    let left = slide.size.0.mul_add(-scale, paper.0) / 2.0;
    let top = slide.size.1.mul_add(-scale, paper.1) / 2.0;
    let on_paper = |place: &Place| Place {
        x: place.x.mul_add(scale, left),
        y: place.y.mul_add(scale, top),
        w: place.w * scale,
        h: place.h * scale,
        ..*place
    };
    let whole = Place {
        x: 0.0,
        y: 0.0,
        w: slide.size.0,
        h: slide.size.1,
        angle: 0.0,
        flipped: false,
        crop: [0.0; 4],
    };

    let mut shapes = String::new();
    // The slide itself has number 1.
    let mut id = 1;
    for part in &slide.parts {
        id += 1;
        let (name, alt, place, file) = match part {
            Part::Picture(png) => ("Slide", "", &whole, package.image(png, "png")?),
            Part::Gif(gif) => {
                let file = package.image(&gif.data, "gif")?;
                ("GIF", gif.alt.as_str(), &gif.place, file)
            }
        };
        let image = relations.add("image", &file);
        let [l, t, r, b] = place.crop.map(|part| whole_number(part * 100_000.0));
        let _ = write!(
            shapes,
            "<p:pic><p:nvPicPr><p:cNvPr id=\"{id}\" name=\"{name} {id}\" descr=\"{}\"/>\
             <p:cNvPicPr><a:picLocks noChangeAspect=\"1\"/></p:cNvPicPr><p:nvPr/></p:nvPicPr>\
             <p:blipFill><a:blip r:embed=\"rId{image}\"/>\
             <a:srcRect l=\"{l}\" t=\"{t}\" r=\"{r}\" b=\"{b}\"/>\
             <a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr>{}</p:spPr></p:pic>",
            escape(alt),
            shape(&on_paper(place)),
        );
    }
    for (place, url) in &slide.links {
        id += 1;
        let link = relations.push(
            &format!("{OFFICE}/hyperlink"),
            url,
            " TargetMode=\"External\"",
        );
        // See-through, but filled: PowerPoint takes clicks on filled shapes only.
        let _ = write!(
            shapes,
            "<p:sp><p:nvSpPr><p:cNvPr id=\"{id}\" name=\"Link {id}\">\
             <a:hlinkClick r:id=\"rId{link}\"/></p:cNvPr><p:cNvSpPr/><p:nvPr/></p:nvSpPr>\
             <p:spPr>{}<a:solidFill><a:srgbClr val=\"FFFFFF\"><a:alpha val=\"0\"/></a:srgbClr>\
             </a:solidFill><a:ln><a:noFill/></a:ln></p:spPr></p:sp>",
            shape(&on_paper(place)),
        );
    }
    let xml = format!(
        "{XML}<p:sld {NAMESPACES}><p:cSld><p:bg><p:bgPr><a:solidFill>\
         <a:srgbClr val=\"000000\"/></a:solidFill><a:effectLst/></p:bgPr></p:bg><p:spTree>\
         <p:nvGrpSpPr><p:cNvPr id=\"1\" name=\"\"/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr>\
         <p:grpSpPr/>{shapes}</p:spTree></p:cSld>\
         <p:clrMapOvr><a:masterClrMapping/></p:clrMapOvr></p:sld>"
    );
    Ok((xml, relations))
}

/// The position and outline of a rectangle.
fn shape(place: &Place) -> String {
    let flip = if place.flipped { " flipV=\"1\"" } else { "" };
    format!(
        "<a:xfrm rot=\"{}\"{flip}><a:off x=\"{}\" y=\"{}\"/><a:ext cx=\"{}\" cy=\"{}\"/></a:xfrm>\
         <a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom>",
        whole_number(place.angle * 60_000.0),
        emu(place.x),
        emu(place.y),
        emu(place.w),
        emu(place.h),
    )
}

fn emu(points: f64) -> i64 {
    whole_number(points * EMU)
}

#[expect(
    clippy::cast_possible_truncation,
    reason = "sizes on a slide are far below the limit"
)]
const fn whole_number(value: f64) -> i64 {
    value.round() as i64
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use std::path::Path;

    use super::*;
    use crate::compile::Compiler;

    fn compile(text: &str, name: &str) -> Compiled {
        let dir = std::env::temp_dir().join(format!("polyclops-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        for file in ["ball.gif", "pulse.html"] {
            std::fs::copy(Path::new("examples").join(file), dir.join(file)).expect("copies");
        }
        let deck = dir.join("deck.typ");
        let page = "#set page(width: 400pt, height: 200pt, margin: 0pt)\n";
        std::fs::write(&deck, format!("{page}{text}")).expect("writes");
        let compiled = (Compiler::new(&deck, None).expect("opens")).compile();
        let _ = std::fs::remove_dir_all(&dir);
        compiled.expect("compiles")
    }

    fn slide(text: &str, name: &str) -> Slide {
        Slide::new(&compile(text, name).document.pages()[0], 400.0).expect("draws")
    }

    /// The parts of a slide: `P` for a picture, `G` for a GIF.
    fn order(slide: &Slide) -> String {
        let letter = |part: &Part| match part {
            Part::Picture(_) => 'P',
            Part::Gif(_) => 'G',
        };
        slide.parts.iter().map(letter).collect()
    }

    fn first_gif(slide: &Slide) -> Place {
        (slide.parts.iter())
            .find_map(|part| match part {
                Part::Gif(gif) => Some(gif.place),
                Part::Picture(_) => None,
            })
            .expect("a GIF")
    }

    fn close(place: Place, x: f64, y: f64, w: f64, h: f64) {
        let off = [place.x - x, place.y - y, place.w - w, place.h - h];
        assert!(off.iter().all(|d| d.abs() < 0.01), "{place:?}");
    }

    #[test]
    fn gifs_lie_between_what_is_below_and_above_them() {
        let gif = "#place(dx: 10pt, dy: 20pt, gif(\"ball.gif\", width: 160pt))";
        let beside = slide(
            &format!("#place(dx: 300pt)[before] {gif} #place(dx: 350pt)[after]"),
            "beside",
        );
        // What does not touch the GIF needs no picture of its own.
        assert_eq!(order(&beside), "PG");
        close(first_gif(&beside), 10.0, 20.0, 160.0, 90.0);
        let over = slide(&format!("{gif} #place(dx: 50pt, dy: 50pt)[over]"), "over");
        assert_eq!(order(&over), "PGP");
        let two = slide(
            &format!("{gif} #place(dx: 40pt, dy: 40pt)[mid] {gif}"),
            "two",
        );
        assert_eq!(order(&two), "PGPG");
    }

    #[test]
    fn gifs_are_turned_and_cut_as_on_the_page() {
        let turned = "#place(dx: 100pt, dy: 50pt, rotate(90deg, gif(\"ball.gif\", width: 160pt)))";
        let place = first_gif(&slide(turned, "turned"));
        close(place, 100.0, 50.0, 160.0, 90.0);
        assert!((place.angle - 90.0).abs() < 0.01, "{place:?}");

        let cover = "#gif(\"ball.gif\", width: 80pt, height: 90pt, fit: \"cover\")";
        let place = first_gif(&slide(cover, "cover"));
        close(place, 0.0, 0.0, 80.0, 90.0);
        assert!((place.crop[0] - 0.25).abs() < 0.001 && (place.crop[2] - 0.25).abs() < 0.001);

        let mirrored = "#scale(x: -100%, gif(\"ball.gif\", width: 160pt))";
        let place = first_gif(&slide(mirrored, "mirrored"));
        assert!(
            place.flipped && (place.angle - 180.0).abs() < 0.01,
            "{place:?}"
        );

        let skewed = slide(
            "#skew(ax: 20deg, gif(\"ball.gif\", width: 160pt))",
            "skewed",
        );
        assert_eq!((order(&skewed).as_str(), skewed.still), ("P", 1));
    }

    #[test]
    fn warns_about_every_embed() {
        let text = "#html-embed(\"pulse.html\")#pagebreak()\n\
                    #html-embed(\"pulse.html\", poster: \"ball.gif\")";
        let export = export(&compile(text, "warns"), "a deck", 400.0).expect("exports");
        let [first, second] = &export.warnings[..] else {
            panic!("{:?}", export.warnings);
        };
        assert!(first.starts_with("slide 1: pulse.html cannot run in PowerPoint"));
        assert!(first.contains("poster: ") && second.contains("shows its poster"));
    }

    #[test]
    fn stores_each_file_once_and_escapes_text() {
        let text = "#link(\"https://a.example/?a=1&b=<2>\")[link] #gif(\"ball.gif\")\
                    #pagebreak() #gif(\"ball.gif\")";
        let export = export(&compile(text, "zip"), "a <deck>", 400.0).expect("exports");
        let mut zip = zip::ZipArchive::new(Cursor::new(export.pptx)).expect("a zip file");
        let gifs = zip
            .file_names()
            .filter(|name| name.as_ref().is_ok_and(|name| name.ends_with(".gif")))
            .count();
        assert_eq!(gifs, 1);
        let mut read =
            |name: &str| std::io::read_to_string(zip.by_name(name).expect("a file")).expect("text");
        assert!(read("docProps/core.xml").contains("a &lt;deck>"));
        let links = read("ppt/slides/_rels/slide1.xml.rels");
        assert!(
            links.contains("https://a.example/?a=1&amp;b=%3C2%3E"),
            "{links}"
        );
        assert!(read("ppt/slides/slide2.xml").contains("<a:off x=\"0\" y=\"0\"/>"));
    }
}
