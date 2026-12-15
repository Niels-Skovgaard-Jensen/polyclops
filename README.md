# polyclops

Present a Typst file as a slideshow in which GIFs play.

    cargo run --release -- examples/demo.typ

## Usage

    polyclops deck.typ            # present (full screen by default)
    polyclops deck.typ --watch    # reload when the deck or its files change
    polyclops deck.typ --pdf out.pdf
    polyclops template/main.typ --root .   # let the deck import ../lib.typ

As in Typst, the project root (default: the deck's folder) limits which files
the deck can read; set it with `--root`. `gif` paths work like `image` paths:
`"a.gif"` is relative to the deck, `"/a.gif"` to the root.

Keys: arrows, Space, PageUp/PageDown, Home/End to move; `F` full screen;
`R` reload; `Esc` leaves full screen, then quits; `Q` quits.

With `--watch`, polyclops recompiles when the deck or any file it uses (images,
GIFs, imports) changes, keeping Typst's cache so small edits are quick. It then
jumps to the slide you edited. A compile error shows as a red banner and the
last good version stays up.

## Settings

`polyclops config` opens `~/.config/polyclops/config.toml` in `$VISUAL` /
`$EDITOR` (or the system's default editor), creating it first if needed.
`polyclops config --path` prints where it is.

    fullscreen   = true    # start in full screen
    watch        = false   # reload when files change
    follow_edits = true    # after a reload, jump to the edited slide

Flags override the file: `--watch`, `--watch=false`, `--follow-edits=false`,
`--fullscreen`, `--windowed` (`-w`).

## Editor support

`gif` is added automatically when polyclops compiles a deck, so editors such as
Tinymist report it as undefined. Run `polyclops init` in the deck's directory to
write `polyclops.typ`, then add `#import "polyclops.typ": gif` to the deck.
Both work with polyclops; plain `typst compile` also works (GIFs show as their
first frame).

## Building on Linux

Build tools and development libraries (Debian/Ubuntu package names):

    sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev

- `libssl-dev` and `pkg-config`: `typst-kit` downloads packages with OpenSSL (`native-tls`).
- `libfontconfig1-dev`: `eframe` finds system fonts through fontconfig.

At run time the window needs a display (X11 or Wayland) and a Vulkan or OpenGL
driver. On Debian/Ubuntu these usually come with the desktop; on a minimal
system install `libxkbcommon0 libwayland-client0 libx11-6 libxcb1 libvulkan1 mesa-vulkan-drivers`
(or `libgl1`). `cargo test` needs no display, since Typst uses its embedded fonts.
