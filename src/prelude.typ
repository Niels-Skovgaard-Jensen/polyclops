// Injected by polyclops. Do not edit.
// `gif` draws the first frame of a GIF (so PDF export looks right) and
// records its position and size so the viewer can play it on top.
// The metadata is a dictionary: `kind`, `path`, the box (`w`, `h`) and the
// picture inside it (`dx`, `dy`, `iw`, `ih`), all in points.
#let gif(path, width: 100%, height: auto, fit: "contain") = layout(size => {
  let img = image(path, width: width, height: height, fit: fit)
  let m = measure(width: size.width, height: size.height, img)
  let nat = measure(image(path))
  let (iw, ih) = if fit == "stretch" {
    (m.width, m.height)
  } else {
    let sx = m.width / nat.width
    let sy = m.height / nat.height
    let s = if fit == "cover" { calc.max(sx, sy) } else { calc.min(sx, sy) }
    (nat.width * s, nat.height * s)
  }
  block(width: m.width, height: m.height, breakable: false, {
    [#metadata((
      kind: "gif",
      path: path,
      w: m.width / 1pt,
      h: m.height / 1pt,
      dx: (m.width - iw) / 2 / 1pt,
      dy: (m.height - ih) / 2 / 1pt,
      iw: iw / 1pt,
      ih: ih / 1pt,
    )) <polyclops-media>]
    // Not `img`: a size in percent would count from this block, so twice.
    image(path, width: 100%, height: 100%, fit: fit)
  })
})

// `html-embed` reserves a box for an HTML page. The viewer shows the page in a
// live, interactive webview over the box; PDF export shows `poster` (an image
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
      dx: 0,
      dy: 0,
      iw: m.width / 1pt,
      ih: m.height / 1pt,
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
