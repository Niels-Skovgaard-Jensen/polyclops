# PolyClops

A minimal typst slideshow viewer with animated GIF support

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
A minimal deck is in `examples/demo.typ`. For a real talk, with animated plots
and an interactive page, see `examples/phased-array/deck.typ`.

Keys: arrows or Space to move, `F` full screen, `R` reload, `Esc` or `Q` quit.
A click goes to the next slide, and web links open in your browser.

The slideshow window works on macOS. It should work on Windows, but is not tested
there. On Linux there is no window yet: use `--html` (see below) and a browser.
Conic gradients show thin pale lines on macOS.

## HTML embeds (experimental)

`html-embed` puts a live web page in a slide: CSS and JavaScript animations
run, and you can click, drag and type in it.

```typst
#import "polyclops.typ": gif, html-embed

#html-embed("anim.html", width: 80%, height: 60%)
```

The page can load its own scripts, styles and images from the project. Keys
the page does not use still move the slides. PDF export shows a placeholder,
or an image given as `poster: "still.png"`. Try `examples/html.typ`.
An embed runs in the same page as the slides, so one that hangs also stops the
slides. On macOS, what it keeps in `localStorage` is lost when polyclops closes.

## Export to HTML

    polyclops deck.typ --html deck.html

This writes one file that plays in any browser, also offline: GIFs play and
HTML embeds are live (on Linux too). Send it by mail or put it on a web site.
The keys are the same; clicking, swiping and links such as `deck.html#3` work
too.

The scripts, styles, images and fonts an embed loads are put in the file.
What a script loads while it runs (`fetch("data.json")`, `import "./b.js"`) is
not, and embeds cannot use `localStorage`. polyclops warns about files it had
to leave out. Slide text cannot be selected, and links between slides do not
work.

## Export to PowerPoint

    polyclops deck.typ --pptx deck.pptx

For when a conference asks for a PowerPoint file. It looks like your deck, but
cannot be edited: each slide is a picture, with the GIFs on top as real GIFs that
play. Fonts do not need to be installed, and web links work.

HTML embeds cannot run in PowerPoint. Give them a `poster`, which the slide then
shows; polyclops warns about each embed. All slides get the size of the first
page, and a page of another shape gets black bars.

## More

    polyclops deck.typ --watch           # reload on save, jump to the edited slide
    polyclops deck.typ --windowed        # start in a window, not full screen
    polyclops deck.typ --pdf deck.pdf    # export; GIFs show their first frame
    polyclops deck.typ --html deck.html  # export; plays in any browser
    polyclops deck.typ --pptx deck.pptx  # export; slides as pictures, GIFs play
    polyclops main.typ --root ..         # project root, as in `typst --root`
    polyclops config                     # edit default settings

The import lets editors such as Tinymist know `gif`, and lets plain `typst`
compile the deck (GIFs show their first frame). polyclops also works without
it, since it adds `gif` to the deck itself.

## Building on Linux

    sudo apt install build-essential pkg-config libssl-dev libfontconfig1-dev

This builds the exports (`--html`, `--pptx`, `--pdf`); there is no window on Linux yet.

## License

Apache-2.0, see `LICENSE`.
