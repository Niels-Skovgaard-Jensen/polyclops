// Injected by polyclops. Do not edit.
// `gif` is `image` with a default size. The slideshow and the HTML export play
// the file; PDF export shows its first frame.
#let gif(path, width: 100%, height: auto, fit: "contain") = image(
  path,
  width: width,
  height: height,
  fit: fit,
)

// `html-embed` reserves a box for an HTML page and records where it is, in
// points. The slideshow shows the live, interactive page over the box; PDF export shows `poster` (an image
// path) or a placeholder. Reading the file makes it part of the deck, so
// `--watch` reloads the page when it changes.
#let html-embed(path, width: 100%, height: 50%, poster: none) = layout(size => {
  let _ = read(path)
  let m = measure(
    width: size.width,
    height: size.height,
    block(width: width, height: height),
  )
  block(width: m.width, height: m.height, breakable: false, {
    [#metadata((
      kind: "html",
      path: path,
      w: m.width / 1pt,
      h: m.height / 1pt,
      poster: poster != none,
    )) <polyclops-media>]
    if poster != none {
      image(poster, width: 100%, height: 100%, fit: "contain")
    } else {
      rect(
        width: 100%,
        height: 100%,
        fill: luma(245),
        stroke: (paint: luma(180), dash: "dashed"),
        align(center + horizon, text(fill: luma(120), size: 0.7em)[HTML: #path]),
      )
    }
  })
})
