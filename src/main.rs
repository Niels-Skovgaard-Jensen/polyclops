//! polyclops: present Typst slideshows with playing GIFs.

mod compile;
mod viewer;

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use clap::{Parser, Subcommand};

/// Present a Typst file as a slideshow. GIFs added with `#gif("a.gif")` play.
#[derive(Debug, Parser)]
#[command(version, about, args_conflicts_with_subcommands = true)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    /// The Typst file to present.
    input: Option<PathBuf>,
    /// Also write a PDF (GIFs appear as their first frame) and exit.
    #[arg(long, value_name = "FILE")]
    pdf: Option<PathBuf>,
    /// Start in a window instead of full screen (press F to toggle).
    #[arg(short, long)]
    windowed: bool,
}

#[derive(Debug, Subcommand)]
enum Command {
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
    println!("add to your deck: #import \"polyclops.typ\": gif");
    Ok(())
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Some(Command::Init { dir, force }) = cli.command {
        return init(&dir, force);
    }
    let Some(input) = cli.input else {
        bail!("no input file; usage: polyclops <FILE> or polyclops init");
    };
    let compiled = compile::compile(&input)?;
    if let Some(out) = cli.pdf {
        let bytes = typst_pdf::pdf(&compiled.document, &typst_pdf::PdfOptions::default())
            .map_err(|e| anyhow!("PDF export failed: {e:?}"))?;
        std::fs::write(&out, bytes).with_context(|| format!("writing {}", out.display()))?;
        return Ok(());
    }
    viewer::run(input, compiled, !cli.windowed)
}
