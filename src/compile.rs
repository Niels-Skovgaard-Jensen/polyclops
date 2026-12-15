//! Compiling a Typst file and extracting the media placeholders.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use typst::diag::{FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Datetime, Label, Selector, Value};
use typst::introspection::{Introspector, MetadataElem};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::{LazyHash, PicoStr};
use typst::{Library, LibraryExt, World};
use typst_kit::datetime::Time;
use typst_kit::diagnostics::{DiagnosticFormat, DiagnosticWorld, termcolor};
use typst_kit::downloader::SystemDownloader;
use typst_kit::files::{FileStore, FsRoot, SystemFiles};
use typst_kit::fonts::{self, FontStore};
use typst_kit::packages::SystemPackages;
use typst_layout::PagedDocument;

pub const PRELUDE: &str = include_str!("prelude.typ");
const PRELUDE_PATH: &str = "/__polyclops.typ";
/// Prepended to the user's file, on the same line so line numbers stay intact.
const IMPORT: &str = "#import \"/__polyclops.typ\": gif;";

/// A GIF placed on a page. Coordinates are in typographic points.
#[derive(Debug, Clone)]
pub struct GifPlacement {
    /// Zero-based page index.
    pub page: usize,
    pub path: PathBuf,
    /// The box the GIF is placed in.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// The picture inside the box: offset from its corner, and size. It can be
    /// smaller than the box (`contain`) or larger (`cover`, clipped to it).
    pub dx: f32,
    pub dy: f32,
    pub iw: f32,
    pub ih: f32,
}

pub struct Compiled {
    pub document: PagedDocument,
    pub gifs: Vec<GifPlacement>,
}

struct PolyWorld {
    library: LazyHash<Library>,
    fonts: FontStore,
    files: FileStore<SystemFiles>,
    main: FileId,
    main_text: String,
    prelude: FileId,
    time: Time,
}

impl PolyWorld {
    fn new(input: &Path) -> Result<Self> {
        let input = input
            .canonicalize()
            .with_context(|| format!("cannot open {}", input.display()))?;
        let root = input.parent().context("input has no parent directory")?;
        let vpath =
            VirtualPath::virtualize(root, &input).map_err(|e| anyhow!("bad input path: {e:?}"))?;
        let main = RootedPath::new(VirtualRoot::Project, vpath).intern();
        let prelude_path = VirtualPath::new(PRELUDE_PATH).map_err(|e| anyhow!("{e:?}"))?;
        let prelude = RootedPath::new(VirtualRoot::Project, prelude_path).intern();

        let mut font_store = FontStore::new();
        font_store.extend(fonts::system());
        font_store.extend(fonts::embedded());

        let packages = SystemPackages::new(SystemDownloader::new("polyclops"));
        let files = FileStore::new(SystemFiles::new(FsRoot::new(root.into()), packages));
        let text = std::fs::read_to_string(&input)?;

        Ok(Self {
            library: LazyHash::new(Library::builder().build()),
            fonts: font_store,
            files,
            main,
            main_text: format!("{IMPORT}{text}"),
            prelude,
            time: Time::system(),
        })
    }
}

impl World for PolyWorld {
    fn library(&self) -> &LazyHash<Library> {
        &self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }
    fn main(&self) -> FileId {
        self.main
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main {
            Ok(Source::new(id, self.main_text.clone()))
        } else if id == self.prelude {
            Ok(Source::new(id, PRELUDE.to_string()))
        } else {
            self.files.source(id)
        }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main || id == self.prelude {
            return Ok(Bytes::from_string(self.source(id)?.text().to_string()));
        }
        self.files.file(id)
    }
    fn font(&self, index: usize) -> Option<Font> {
        self.fonts.font(index)
    }
    fn today(&self, offset: Option<typst::foundations::Duration>) -> Option<Datetime> {
        self.time.today(offset)
    }
}

impl DiagnosticWorld for PolyWorld {
    fn name(&self, id: FileId) -> String {
        format!("{:?}", id.vpath())
    }
}

fn print_diagnostics(world: &PolyWorld, diags: &[SourceDiagnostic]) {
    let mut out = termcolor::StandardStream::stderr(termcolor::ColorChoice::Auto);
    let _ = typst_kit::diagnostics::emit(&mut out, world, diags, DiagnosticFormat::Human);
}

/// Compiles `input` and finds all GIF placeholders.
pub fn compile(input: &Path) -> Result<Compiled> {
    let world = PolyWorld::new(input)?;
    let warned = typst::compile::<PagedDocument>(&world);
    print_diagnostics(&world, &warned.warnings);
    let document = match warned.output {
        Ok(doc) => doc,
        Err(errors) => {
            print_diagnostics(&world, &errors);
            bail!("typst compilation failed");
        }
    };
    let base = input
        .canonicalize()?
        .parent()
        .context("input has no parent directory")?
        .to_path_buf();
    let gifs = find_gifs(&document, &base);
    Ok(Compiled { document, gifs })
}

fn find_gifs(document: &PagedDocument, base: &Path) -> Vec<GifPlacement> {
    let introspector = document.introspector();
    let Some(label) = Label::new(PicoStr::intern("polyclops-media")) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for elem in introspector.query(&Selector::Label(label)) {
        let Some(meta) = elem.to_packed::<MetadataElem>() else {
            continue;
        };
        let Value::Array(items) = &meta.value else {
            continue;
        };
        let [Value::Str(kind), Value::Str(src), nums @ ..] = items.as_slice() else {
            continue;
        };
        let [w, h, dx, dy, iw, ih] = nums else {
            continue;
        };
        if kind.as_str() != "gif" {
            continue;
        }
        let (Some(w), Some(h), Some(dx), Some(dy), Some(iw), Some(ih)) = (
            number(w),
            number(h),
            number(dx),
            number(dy),
            number(iw),
            number(ih),
        ) else {
            continue;
        };
        let Some(pos) = elem.location().and_then(|l| introspector.position(l)) else {
            continue;
        };
        out.push(GifPlacement {
            page: pos.page.get() - 1,
            path: base.join(src.as_str()),
            x: to_f32(pos.point.x.to_pt()),
            y: to_f32(pos.point.y.to_pt()),
            w,
            h,
            dx,
            dy,
            iw,
            ih,
        });
    }
    out
}

/// Narrows a value in points to `f32`; precision is plenty for screen layout.
#[allow(clippy::cast_possible_truncation)]
pub const fn to_f32(v: f64) -> f32 {
    v as f32
}

const fn number(v: &Value) -> Option<f32> {
    match v {
        Value::Float(f) => Some(to_f32(*f)),
        #[allow(clippy::cast_precision_loss)]
        Value::Int(i) => Some(to_f32(*i as f64)),
        _ => None,
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn example_helper_matches_prelude() {
        let example = std::fs::read_to_string("examples/polyclops.typ").expect("readable");
        assert_eq!(example, PRELUDE, "run `polyclops init --force examples`");
    }

    #[test]
    fn contained_gif_keeps_its_aspect_ratio() {
        let compiled = compile(Path::new("examples/fit.typ")).expect("compiles");
        let g = &compiled.gifs[0];
        // The box is wide and short, the 320x180 GIF is letterboxed inside it.
        assert!(g.w / g.h > 2.0, "{g:?}");
        assert!((g.iw / g.ih - 320.0 / 180.0).abs() < 0.01, "{g:?}");
        assert!(
            g.ih <= g.h + 0.01 && g.dx > 1.0 && g.dy.abs() < 0.01,
            "{g:?}"
        );
    }

    #[test]
    fn finds_centered_gif_on_page_two() {
        let compiled = compile(Path::new("examples/demo.typ")).expect("compiles");
        assert_eq!(compiled.gifs.len(), 1);
        let g = &compiled.gifs[0];
        assert_eq!(g.page, 1);
        let page_w = to_f32(compiled.document.pages()[1].frame.width().to_pt());
        // 50% of the text width, 16:9 GIF is 320x180 so height = width * 9/16.
        assert!((g.h / g.w - 180.0 / 320.0).abs() < 0.01, "{g:?}");
        assert!(
            (g.x + g.w / 2.0 - page_w / 2.0).abs() < 1.0,
            "{g:?} page {page_w}"
        );
        assert!(g.y > 50.0 && g.y < 400.0, "{g:?}");
    }
}
