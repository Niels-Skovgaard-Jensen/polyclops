// A short talk with GIFs and an interactive page.
//
//     polyclops examples/phased-array/deck.typ
//     polyclops examples/phased-array/deck.typ --html talk.html
//
// `make_gifs.py` draws the GIFs.
#import "polyclops.typ": gif, html-embed

#let background = rgb("#0f141c")
#let ink = rgb("#efefef")
#let muted = rgb("#9ca3af")
#let line = rgb("#262d38")
#let blue = rgb("#338ced")
#let orange = rgb("#e76624")

#set document(title: "Pointing a beam without moving anything")
#set page(paper: "presentation-16-9", margin: (x: 1.8cm, top: 1.4cm, bottom: 1.3cm), fill: background)
#set text(font: ("Helvetica Neue", "Arial", "Libertinus Serif"), size: 21pt, fill: ink)
#set par(leading: 0.62em, spacing: 1em)
#show math.equation: set text(font: "New Computer Modern Math", size: 1.1em)

// One slide: a small label, a title that says the point, and the content.
#let slide(label, title, body) = {
  set page(footer: context {
    let part = counter(page).get().first() / counter(page).final().first()
    set text(size: 11pt, fill: muted)
    grid(
      columns: (1fr, auto), align: horizon,
      box(width: 100%, height: 2pt, fill: line, box(width: part * 100%, height: 2pt, fill: orange)),
      h(1em) + counter(page).display(),
    )
  })
  text(size: 13pt, fill: muted, tracking: 0.12em, upper(label))
  v(-0.5em)
  text(size: 34pt, weight: "bold", title)
  // The content gets the space that is left, so `100%` in it means all of that.
  block(width: 100%, height: 1fr, align(horizon, body))
}

#let quiet(body) = text(fill: muted, size: 17pt, body)

// --- Title. The GIF fills the right side, up to the edge of the slide.
#page(margin: 0pt, grid(
  columns: (1fr, 14.3cm),
  align(horizon, pad(left: 1.8cm, {
    text(size: 46pt, weight: "bold")[Pointing a beam\ without moving\ anything]
    v(0.4em)
    text(size: 21pt, fill: muted)[How phased arrays steer waves]
  })),
  gif("title.gif", width: 100%),
))

#slide("The idea", "More elements, narrower beam")[
  #let panel(count, name, note) = {
    gif("elements-" + str(count) + ".gif", width: 100%)
    v(-0.5em)
    strong(name)
    linebreak()
    quiet(note)
  }
  #grid(
    columns: (1fr, 1fr, 1fr), gutter: 1.1cm,
    panel(1, "1 element", "The same in all directions"),
    panel(2, "2 elements", "Weak to the sides"),
    panel(8, "8 elements", "A clear beam"),
  )
]

#slide("Why it works", "Waves add up like arrows")[
  #align(center, gif("phasors.gif", height: 78%))
  #grid(
    columns: (1fr, 1fr), gutter: 1.2cm,
    quiet[Straight ahead, all waves arrive together. The arrows line up.],
    quiet[To the side, each wave arrives a bit later. The arrows curl up and cancel.],
  )
]

#slide("The trick", "A small delay turns the beam")[
  #grid(
    columns: (1.25fr, 1fr), gutter: 1.2cm, align: horizon,
    gif("delays.gif", width: 100%),
    [
      Let each element wait a little longer than the one before:

      $ tau = (d sin theta) / c $

      #quiet[The wavefront tilts by the angle $theta$, and the beam goes with it.]

      #v(0.4em)
      #block(stroke: (left: 3pt + orange), inset: (left: 0.8em, y: 0.3em))[
        *25 ps* per element\
        #quiet[for 30° at 10 GHz, with $d = lambda\/2$]
      ]
    ],
  )
]

#slide("In motion", "Change the delays and the beam swings")[
  #align(center, gif("steer.gif", height: 84%))
  #v(-0.3em)
  #quiet[16 elements, half a wavelength apart, from −50° to 50°. Nothing here moves but the waves.]
]

#slide("The catch", "Too much space gives a second beam")[
  #grid(
    columns: (1.45fr, 1fr), gutter: 1cm, align: horizon,
    gif("grating.gif", width: 100%),
    [
      With wide gaps, the waves also line up in a direction you did not ask for.

      To avoid it, keep

      $ d < lambda / (1 + |sin theta|) $

      #quiet[For a beam at 30°, this is $0.67 lambda$. Half a wavelength is safe for all angles.]
    ],
  )
]

#slide("Your turn", "Drag to aim the beam")[
  #html-embed("array.html", height: 96%, poster: "array.png")
]

#slide("To take home", "Three things to remember")[
  #let card(number, color, title, body) = block(
    width: 100%, height: 76%, fill: rgb("#161d28"), radius: 10pt, inset: 1em,
    {
      block(height: 2.8em, align(horizon, text(size: 50pt, fill: color, number)))
      strong(title)
      parbreak()
      quiet(body)
    },
  )
  #grid(
    columns: (1fr, 1fr, 1fr), gutter: 0.7cm,
    card($N$, blue, "More elements", "make the beam narrower."),
    card($tau$, orange, "Delays", "set the direction. No motors needed."),
    card($lambda\/2$, blue, "Half a wavelength", "between elements avoids a second beam."),
  )
  #v(0.2em)
  #quiet[The same trick is used in radar, satellite links, 5G and medical ultrasound.]
]
