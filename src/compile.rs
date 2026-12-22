//! Compiling a Typst file and finding its HTML embeds.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use anyhow::{Context, Result, anyhow, bail};
use typst::diag::{FileResult, SourceDiagnostic};
use typst::foundations::{Bytes, Content, Datetime, Label, Selector, Value};
use typst::introspection::{Introspector, MetadataElem};
use typst::syntax::{FileId, RootedPath, Source, VirtualPath, VirtualRoot};
use typst::text::{Font, FontBook};
use typst::utils::{LazyHash, PicoStr};
use typst::{Library, LibraryExt, World};
use typst_ide::jump_from_cursor;
use typst_kit::datetime::Time;
use typst_kit::diagnostics::{DiagnosticFormat, DiagnosticWorld, termcolor};
use typst_kit::downloader::SystemDownloader;
use typst_kit::files::{FileStore, FsRoot, SystemFiles};
use typst_kit::fonts::{self, FontStore};
use typst_kit::packages::SystemPackages;
use typst_layout::{PagedDocument, PagedIntrospector};

pub const PRELUDE: &str = include_str!("prelude.typ");
/// The prelude's virtual file name, in the deck's folder.
const PRELUDE_NAME: &str = "__polyclops.typ";
/// Prepended to the user's file, on the same line so line numbers stay intact.
const IMPORT: &str = "#import \"__polyclops.typ\": gif, html-embed;";

/// An HTML embed placed on a page. Coordinates are in typographic points.
#[derive(Debug, Clone)]
pub struct Placement {
    /// Zero-based page index.
    pub page: usize,
    pub path: PathBuf,
    /// The box it is placed in.
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// Whether a picture stands in for it where it cannot run. `None` if the
    /// deck has a copy of the prelude from before this was recorded.
    pub poster: Option<bool>,
}

// Linux has no slideshow window yet, and only that needs all of this.
#[cfg_attr(target_os = "linux", allow(dead_code))]
pub struct Compiled {
    pub document: PagedDocument,
    /// HTML pages to show live (`html-embed`).
    pub html: Vec<Placement>,
    /// The project root; the viewer serves HTML embeds' files from inside it.
    pub root: PathBuf,
    /// Files the compile read from the project (the deck, images, imports).
    pub deps: Vec<PathBuf>,
    /// The deck's source as compiled (with the injected import on line 1).
    source: Source,
}

/// How far from an edit to look for rendered text, in bytes.
const EDIT_SEARCH: usize = 400;

impl Compiled {
    /// The page showing the first place where this deck's source differs from
    /// `old`, or `None` if the deck itself is unchanged.
    ///
    /// Typst can only map text that is drawn back to a page, so this looks
    /// outward from the edit for the closest such text.
    #[cfg_attr(target_os = "linux", allow(dead_code))]
    pub fn page_of_edit(&self, old: &Self) -> Option<usize> {
        let after = self.source.text();
        let (at, _) = old.source.lines().replacement_range(after)?;
        let page_at = |cursor: usize| {
            jump_from_cursor(&self.document, &self.source, cursor)
                .first()
                .map(|position| position.page.get() - 1)
        };
        (0..=EDIT_SEARCH)
            .flat_map(|d| [at.checked_sub(d), at.checked_add(d)])
            .flatten()
            .filter(|&cursor| after.is_char_boundary(cursor))
            .find_map(page_at)
    }

    /// Width and height of a page in points.
    pub fn page_size(&self, index: usize) -> Option<(f32, f32)> {
        let size = self.document.pages().get(index)?.frame.size();
        Some((to_f32(size.x.to_pt()), to_f32(size.y.to_pt())))
    }
}

/// Fonts and the standard library are the same for every compile, so they are
/// set up once and reused when the deck is reloaded.
static FONTS: OnceLock<FontStore> = OnceLock::new();
static LIBRARY: OnceLock<LazyHash<Library>> = OnceLock::new();

fn shared_fonts() -> &'static FontStore {
    FONTS.get_or_init(|| {
        let mut store = FontStore::new();
        store.extend(fonts::system());
        store.extend(fonts::embedded());
        store
    })
}

struct PolyWorld {
    library: &'static LazyHash<Library>,
    fonts: &'static FontStore,
    root: PathBuf,
    /// The deck's folder inside the project; `gif` paths resolve from here.
    deck_dir: VirtualPath,
    input: PathBuf,
    files: FileStore<SystemFiles>,
    main: FileId,
    /// The deck, edited in place on each compile so Typst can reparse and
    /// recompile incrementally.
    main_source: Source,
    prelude: FileId,
    time: Time,
}

impl PolyWorld {
    /// Prepares for the next compile of a (possibly edited) deck.
    fn set_text(&mut self, text: &str) {
        self.main_source.replace(&format!("{IMPORT}{text}"));
        self.files.reset();
        self.time = Time::system();
    }

    /// The project files read during the last compile, including the deck.
    fn dependencies(&mut self) -> Vec<PathBuf> {
        let (loader, ids) = self.files.dependencies();
        let mut paths = vec![self.input.clone()];
        paths.extend(
            ids.filter(|id| matches!(id.root(), VirtualRoot::Project))
                .filter_map(|id| loader.resolve(id).ok()),
        );
        paths
    }

    /// `root` is the project root; by default the deck's folder, as in Typst.
    fn new(input: &Path, root: Option<&Path>) -> Result<Self> {
        let input = input
            .canonicalize()
            .with_context(|| format!("cannot open {}", input.display()))?;
        let root = match root {
            Some(root) => root
                .canonicalize()
                .with_context(|| format!("cannot open root {}", root.display()))?,
            None => input
                .parent()
                .context("input has no parent directory")?
                .to_path_buf(),
        };
        let vpath = VirtualPath::virtualize(&root, &input).map_err(|_| {
            anyhow!(
                "{} is not inside the root {}",
                input.display(),
                root.display()
            )
        })?;
        // The prelude sits next to the deck, so the paths `gif` gets resolve
        // from the deck's folder, as `image` paths in the deck do.
        let deck_dir = vpath.parent().context("input has no parent directory")?;
        let prelude_path = deck_dir.join(PRELUDE_NAME).map_err(|e| anyhow!("{e:?}"))?;
        let main = RootedPath::new(VirtualRoot::Project, vpath).intern();
        let prelude = RootedPath::new(VirtualRoot::Project, prelude_path).intern();

        let packages = SystemPackages::new(SystemDownloader::new("polyclops"));
        let files = FileStore::new(SystemFiles::new(FsRoot::new(root.clone()), packages));

        Ok(Self {
            library: LIBRARY.get_or_init(|| LazyHash::new(Library::builder().build())),
            fonts: shared_fonts(),
            root,
            deck_dir,
            input,
            files,
            main,
            main_source: Source::new(main, String::new()),
            prelude,
            time: Time::system(),
        })
    }
}

impl World for PolyWorld {
    fn library(&self) -> &LazyHash<Library> {
        self.library
    }
    fn book(&self) -> &LazyHash<FontBook> {
        self.fonts.book()
    }
    fn main(&self) -> FileId {
        self.main
    }
    fn source(&self, id: FileId) -> FileResult<Source> {
        if id == self.main {
            Ok(self.main_source.clone())
        } else if id == self.prelude {
            Ok(Source::new(id, PRELUDE.to_string()))
        } else {
            self.files.source(id)
        }
    }
    fn file(&self, id: FileId) -> FileResult<Bytes> {
        if id == self.main || id == self.prelude {
            return self
                .source(id)
                .map(|source| Bytes::from_string(source.text().to_string()));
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

/// Compiles one deck again and again. It keeps its state between compiles, so
/// Typst only redoes the work that an edit affects.
pub struct Compiler {
    world: PolyWorld,
}

impl Compiler {
    /// `root` is the project root; by default the deck's folder, as in Typst.
    pub fn new(input: &Path, root: Option<&Path>) -> Result<Self> {
        Ok(Self {
            world: PolyWorld::new(input, root)?,
        })
    }

    /// Reads the deck from disk, compiles it and finds all HTML embeds.
    pub fn compile(&mut self) -> Result<Compiled> {
        let input = &self.world.input;
        let text = std::fs::read_to_string(input)
            .with_context(|| format!("cannot read {}", input.display()))?;
        self.compile_text(&text)
    }

    fn compile_text(&mut self, text: &str) -> Result<Compiled> {
        self.world.set_text(text);
        let result = self.compile_current();
        // Keep the results of recent compiles, drop older ones. Dropping them
        // all right away does not save memory: rendering reuses them.
        comemo::evict(10);
        result
    }

    fn compile_current(&mut self) -> Result<Compiled> {
        let world = &mut self.world;
        let warned = typst::compile::<PagedDocument>(&*world);
        print_diagnostics(world, &warned.warnings);
        let document = match warned.output {
            Ok(doc) => doc,
            Err(errors) => {
                print_diagnostics(world, &errors);
                let messages: Vec<&str> =
                    errors.iter().take(3).map(|e| e.message.as_str()).collect();
                bail!("typst compilation failed: {}", messages.join("; "));
            }
        };
        // Typst's own rules: `/a.gif` is from the root, `a.gif` from the deck.
        let resolve = |path: &str| world.deck_dir.join(path).ok()?.realize(&world.root).ok();
        let html = find_embeds(&document, resolve);
        let deps = world.dependencies();
        Ok(Compiled {
            document,
            html,
            root: world.root.clone(),
            deps,
            source: world.main_source.clone(),
        })
    }
}

/// All `html-embed` markers in the document.
fn find_embeds(
    document: &PagedDocument,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Vec<Placement> {
    let Some(label) = Label::new(PicoStr::intern("polyclops-media")) else {
        return Vec::new();
    };
    let introspector = document.introspector();
    introspector
        .query(&Selector::Label(label))
        .iter()
        .filter_map(|elem| placement(elem, introspector, &resolve))
        .collect()
}

/// Reads one marker: the metadata the prelude emits plus its position. Copies
/// of the prelude from older versions also mark GIFs, which need nothing.
fn placement(
    elem: &Content,
    introspector: &PagedIntrospector,
    resolve: impl Fn(&str) -> Option<PathBuf>,
) -> Option<Placement> {
    let meta = elem.to_packed::<MetadataElem>()?;
    let Value::Dict(dict) = &meta.value else {
        return None;
    };
    let Ok(Value::Str(kind)) = dict.get("kind") else {
        return None;
    };
    let Ok(Value::Str(path)) = dict.get("path") else {
        return None;
    };
    if kind.as_str() != "html" {
        return None;
    }
    let num = |key: &str| -> Option<f32> {
        let value = dict.get(key).ok()?.clone();
        value.cast::<f64>().ok().map(to_f32)
    };
    let pos = introspector.position(elem.location()?)?;
    Some(Placement {
        page: pos.page.get() - 1,
        path: resolve(path.as_str())?,
        x: to_f32(pos.point.x.to_pt()),
        y: to_f32(pos.point.y.to_pt()),
        w: num("w")?,
        h: num("h")?,
        poster: match dict.get("poster") {
            Ok(Value::Bool(poster)) => Some(*poster),
            _ => None,
        },
    })
}

/// Narrows a value in points to `f32`; precision is plenty for screen layout.
#[allow(clippy::cast_possible_truncation)]
const fn to_f32(v: f64) -> f32 {
    v as f32
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    fn compiler(path: &str) -> Compiler {
        Compiler::new(Path::new(path), None).expect("opens")
    }

    #[test]
    fn root_lets_a_deck_reach_up_and_gifs_resolve_like_typst() {
        let root = std::env::temp_dir().join(format!("polyclops-root-{}", std::process::id()));
        std::fs::create_dir_all(root.join("deck")).expect("temp dir");
        std::fs::copy("examples/ball.gif", root.join("ball.gif")).expect("copy gif");
        std::fs::write(root.join("lib.typ"), "#let who = [lib]").expect("write");
        let deck = root.join("deck/main.typ");
        let text = "#import \"../lib.typ\": who\n#who\n\
                    #gif(\"/ball.gif\", width: 2cm)\n#gif(\"../ball.gif\", width: 2cm)\n";
        std::fs::write(&deck, text).expect("write");

        assert!(
            Compiler::new(&deck, None)
                .expect("opens")
                .compile()
                .is_err()
        );
        let compiled = Compiler::new(&deck, Some(&root))
            .expect("opens")
            .compile()
            .expect("compiles");
        let gif = root.canonicalize().expect("exists").join("ball.gif");
        assert!(compiled.deps.contains(&gif), "{:?}", compiled.deps);
        // A root that does not contain the deck is an error.
        std::fs::create_dir_all(root.join("other")).expect("temp dir");
        let outside = Compiler::new(&deck, Some(&root.join("other")));
        assert!(outside.is_err_and(|e| e.to_string().contains("is not inside the root")));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn finds_the_page_of_an_edit() {
        let path = Path::new("examples/demo.typ");
        let text = std::fs::read_to_string(path).expect("readable");
        let mut compiler = Compiler::new(path, None).expect("opens");
        let old = compiler.compile_text(&text).expect("compiles");
        let mut page_of = |from: &str, to: &str| {
            let new = compiler
                .compile_text(&text.replace(from, to))
                .expect("compiles");
            new.page_of_edit(&old)
        };
        assert_eq!(
            page_of("Hello, polyclops", "Hello again, polyclops"),
            Some(0)
        );
        assert_eq!(
            page_of("Text below the GIF.", "Some text below the GIF."),
            Some(1)
        );
        assert_eq!(page_of("The end", "The very end"), Some(2));
        assert_eq!(old.page_of_edit(&old), None);
    }

    #[test]
    fn finds_html_embeds_and_watches_their_files() {
        let compiled = compiler("examples/html.typ").compile().expect("compiles");
        let pages: Vec<_> = compiled.html.iter().map(|h| h.page).collect();
        assert_eq!(pages, [0, 1]);
        let first = &compiled.html[0];
        assert!(first.path.ends_with("examples/anim.html"), "{first:?}");
        // Full text width, 75% of the space left below the heading.
        assert!(first.w > 600.0 && first.h > 200.0, "{first:?}");
        let second = &compiled.html[1];
        assert!((second.w / first.w - 0.6).abs() < 0.01, "{second:?}");
        assert!(compiled.deps.iter().any(|p| p.ends_with("anim.html")));
    }

    #[test]
    fn reports_project_files_as_dependencies() {
        let compiled = compiler("examples/demo.typ").compile().expect("compiles");
        let has = |name: &str| compiled.deps.iter().any(|p| p.ends_with(name));
        assert!(
            has("demo.typ") && has("ball.gif") && has("polyclops.typ"),
            "{:?}",
            compiled.deps
        );
    }
}
