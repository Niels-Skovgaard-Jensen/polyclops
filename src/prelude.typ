// Injected by polyclops. Do not edit.
// `gif` draws the first frame of a GIF (so PDF export looks right) and
// records its position and size so the viewer can play it on top.
#let gif(path, width: 100%, height: auto, fit: "contain") = layout(size => {
  let img = image(path, width: width, height: height, fit: fit)
  let m = measure(width: size.width, height: size.height, img)
  block(width: m.width, height: m.height, breakable: false, {
    [#metadata(("gif", path, m.width / 1pt, m.height / 1pt)) <polyclops-media>]
    img
  })
})
