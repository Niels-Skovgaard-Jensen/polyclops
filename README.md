# polyclops

Present a Typst file as a slideshow in which GIFs play.

    cargo run --release -- examples/demo.typ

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
