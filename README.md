# polyclops

Present a Typst file as a slideshow in which GIFs play.

A PDF can only show a GIF's first frame. polyclops compiles your deck with
Typst and plays each GIF on its slide.

## Install

    cargo install --locked polyclops

This installs `polyclops` and `po`, a short name for the same program. For the
latest `main`, use
`cargo install --locked --git https://github.com/Niels-Skovgaard-Jensen/polyclops`.

## Example

In the folder with your deck and `ball.gif`, write `polyclops.typ`, which
defines `gif`:

    polyclops init

`deck.typ`:

```typst
#import "polyclops.typ": gif
#set page(paper: "presentation-16-9")
#set text(size: 28pt)

= Hello

Slides are plain Typst.

#pagebreak()

= A moving ball

#align(center, gif("ball.gif", width: 50%))
```

Present it:

    polyclops deck.typ

`gif` takes the same `width` and `height` as `image`, and `fit`: `"contain"`
(the default), `"cover"` or `"stretch"`. Paths work like `image` paths.
A complete deck is in `examples/demo.typ`.

Keys: arrows or Space to move, `F` full screen, `R` reload, `Esc` or `Q` quit.

## More

    polyclops deck.typ --watch           # reload on save, jump to the edited slide
    polyclops deck.typ --windowed        # start in a window, not full screen
    polyclops deck.typ --pdf deck.pdf    # export; GIFs show their first frame
    polyclops main.typ --root ..         # project root, as in `typst --root`
    polyclops config                     # edit default settings

The import lets editors such as Tinymist know `gif`, and lets plain `typst`
compile the deck (GIFs show their first frame). polyclops also works without
it, since it adds `gif` to the deck itself.

## Building on Linux

    sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev

The window needs X11 or Wayland and a Vulkan or OpenGL driver.

## License

Apache-2.0, see `LICENSE`.
