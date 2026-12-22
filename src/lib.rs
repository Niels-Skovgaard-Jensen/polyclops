//! polyclops: present Typst slideshows with playing GIFs.

mod assets;
mod compile;
mod config;
mod export;
mod gif;
mod inline;
mod player;
mod pptx;
#[cfg(not(target_os = "linux"))]
mod viewer;
#[cfg(not(target_os = "linux"))]
mod watch;

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};

use crate::compile::{Compiled, Compiler};
use crate::config::Config;

/// Present a Typst file as a slideshow. GIFs added with `#gif("a.gif")` play.
#[derive(Debug, Parser)]
#[command(version, about, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Cmd>,
    /// The Typst file to present.
    input: Option<PathBuf>,
    /// Project root: files outside it cannot be read. Default: the deck's folder.
    #[arg(long, value_name = "DIR")]
    root: Option<PathBuf>,
    /// Also write a PDF (GIFs appear as their first frame) and exit.
    #[arg(long, value_name = "FILE")]
    pdf: Option<PathBuf>,
    /// Also write one HTML file that plays in any browser (GIFs and HTML embeds
    /// included) and exit.
    #[arg(long, value_name = "FILE")]
    html: Option<PathBuf>,
    /// Also write a `PowerPoint` file with each slide as a picture (GIFs play, HTML
    /// embeds do not) and exit.
    #[arg(long, value_name = "FILE")]
    pptx: Option<PathBuf>,
    /// Reload when the deck or any file it uses changes [config: watch].
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL")]
    watch: Option<bool>,
    /// After a reload, jump to the slide that was edited [config: `follow_edits`].
    #[arg(long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL")]
    follow_edits: Option<bool>,
    /// Start in full screen [config: fullscreen].
    #[arg(short, long, num_args = 0..=1, default_missing_value = "true", value_name = "BOOL")]
    fullscreen: Option<bool>,
    /// Start in a window (same as --fullscreen=false). Press F to toggle.
    #[arg(short, long, conflicts_with = "fullscreen")]
    windowed: bool,
}

#[derive(Debug, Subcommand)]
enum Cmd {
    /// Open the config file in your editor (creating it if needed).
    Config {
        /// Only print the file's location.
        #[arg(long)]
        path: bool,
    },
    /// Write `polyclops.typ` into a directory, so editors such as Tinymist can
    /// resolve `gif`. Import it with `#import "polyclops.typ": gif`.
    Init {
        /// Directory to write into.
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// Overwrite an existing `polyclops.typ`.
        #[arg(long)]
        force: bool,
    },
}

fn init(dir: &Path, force: bool) -> Result<()> {
    let path = dir.join("polyclops.typ");
    if path.exists() && !force {
        bail!("{} exists; use --force to overwrite", path.display());
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    std::fs::write(&path, compile::PRELUDE)
        .with_context(|| format!("writing {}", path.display()))?;
    println!("wrote {}", path.display());
    println!("add to your deck: #import \"polyclops.typ\": gif, html-embed");
    Ok(())
}

/// The command that opens a file: `editor` if given, else the system default.
fn editor_command(editor: Option<&str>) -> Command {
    if let Some(editor) = editor {
        // The variable may hold arguments too, such as "code --wait".
        let mut words = editor.split_whitespace();
        let mut command = Command::new(words.next().unwrap_or_default());
        command.args(words);
        return command;
    }
    if cfg!(target_os = "macos") {
        let mut command = Command::new("open");
        command.arg("-t");
        command
    } else if cfg!(target_os = "windows") {
        let mut command = Command::new("cmd");
        command.args(["/C", "start", ""]);
        command
    } else {
        Command::new("xdg-open")
    }
}

/// Opens `path` in `$VISUAL` or `$EDITOR`, or else the system's default editor.
fn open_in_editor(path: &Path) -> Result<()> {
    let editor = ["VISUAL", "EDITOR"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.trim().is_empty());
    let mut command = editor_command(editor.as_deref());
    let status = command
        .arg(path)
        .status()
        .with_context(|| format!("could not start the editor ({command:?})"))?;
    if !status.success() {
        bail!("the editor exited with {status}");
    }
    Ok(())
}

fn write_pdf(compiled: &Compiled, out: &Path) -> Result<()> {
    let bytes = typst_pdf::pdf(&compiled.document, &typst_pdf::PdfOptions::default())
        .map_err(|e| anyhow!("PDF export failed: {e:?}"))?;
    std::fs::write(out, bytes).with_context(|| format!("writing {}", out.display()))
}

/// Writes the deck as one HTML file and says what will not work in it.
fn write_html(compiled: &Compiled, input: &Path, out: &Path) -> Result<()> {
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    let export = export::html(compiled, &name)?;
    warn(&export.warnings);
    std::fs::write(out, export.html).with_context(|| format!("writing {}", out.display()))
}

/// Writes the deck as a `PowerPoint` file and says what will not work in it.
fn write_pptx(compiled: &Compiled, input: &Path, out: &Path) -> Result<()> {
    let name = input.file_stem().unwrap_or_default().to_string_lossy();
    let export = pptx::pptx(compiled, &name)?;
    warn(&export.warnings);
    std::fs::write(out, export.pptx).with_context(|| format!("writing {}", out.display()))
}

fn warn(warnings: &[String]) {
    for warning in warnings {
        eprintln!("polyclops: warning: {warning}");
    }
}

/// Runs the command line. Both binaries, `polyclops` and its short alias `po`,
/// call this.
///
/// # Errors
///
/// If the deck cannot be compiled or shown, or a subcommand fails.
pub fn run() -> Result<()> {
    let cli = Cli::parse();
    match cli.command {
        Some(Cmd::Init { dir, force }) => return init(&dir, force),
        Some(Cmd::Config { path: true }) => {
            let path = config::path().context("cannot find a config directory")?;
            println!("{}", path.display());
            return Ok(());
        }
        Some(Cmd::Config { path: false }) => {
            return open_in_editor(&config::create_if_missing()?);
        }
        None => {}
    }
    let Some(input) = cli.input else {
        bail!("no input file; usage: polyclops <FILE> or polyclops init");
    };
    let config = Config::load()?;
    let settings = Config {
        fullscreen: !cli.windowed && cli.fullscreen.unwrap_or(config.fullscreen),
        watch: cli.watch.unwrap_or(config.watch),
        follow_edits: cli.follow_edits.unwrap_or(config.follow_edits),
    };
    if cli.pdf.is_some() || cli.html.is_some() || cli.pptx.is_some() {
        let compiled = Compiler::new(&input, cli.root.as_deref())?.compile()?;
        if let Some(out) = cli.pdf {
            write_pdf(&compiled, &out)?;
        }
        if let Some(out) = cli.html {
            write_html(&compiled, &input, &out)?;
        }
        if let Some(out) = cli.pptx {
            write_pptx(&compiled, &input, &out)?;
        }
        return Ok(());
    }
    present(input, cli.root, settings)
}

#[cfg(not(target_os = "linux"))]
fn present(input: PathBuf, root: Option<PathBuf>, settings: Config) -> Result<()> {
    viewer::run(input, root, settings)
}

#[cfg(target_os = "linux")]
fn present(_: PathBuf, _: Option<PathBuf>, _: Config) -> Result<()> {
    bail!(
        "the slideshow window does not work on Linux yet; use --html and open the file in a browser"
    );
}
