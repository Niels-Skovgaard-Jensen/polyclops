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
    img
  })
})
