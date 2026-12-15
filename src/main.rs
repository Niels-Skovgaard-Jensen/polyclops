//! polyclops: present Typst slideshows with playing GIFs.

mod compile;
mod viewer;

use std::path::PathBuf;

use anyhow::{Context, Result};
use clap::Parser;

/// Present a Typst file as a slideshow. GIFs added with `#gif("a.gif")` play.
#[derive(Debug, Parser)]
#[command(version, about)]
struct Cli {
    /// The Typst file to present.
    input: PathBuf,
    /// Also write a PDF (GIFs appear as their first frame) and exit.
    #[arg(long, value_name = "FILE")]
    pdf: Option<PathBuf>,
    /// Start in full screen.
    #[arg(short, long)]
    fullscreen: bool,
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let compiled = compile::compile(&cli.input)?;
    if let Some(out) = cli.pdf {
        let bytes = typst_pdf::pdf(&compiled.document, &typst_pdf::PdfOptions::default())
            .map_err(|e| anyhow::anyhow!("PDF export failed: {e:?}"))?;
        std::fs::write(&out, bytes).with_context(|| format!("writing {}", out.display()))?;
        return Ok(());
    }
    viewer::run(cli.input, compiled, cli.fullscreen)
}
