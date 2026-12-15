// Injected by polyclops. Do not edit.
// `gif` draws the first frame of a GIF (so PDF export looks right) and
// records its position and size so the viewer can play it on top.
// The metadata holds the box (width, height) and the picture inside it
// (offset x, offset y, width, height), all in points.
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
      "gif", path,
      m.width / 1pt, m.height / 1pt,
      (m.width - iw) / 2 / 1pt, (m.height - ih) / 2 / 1pt,
      iw / 1pt, ih / 1pt,
    )) <polyclops-media>]
    img
  })
})
