# polyclops: notes for agents

A Rust CLI that presents a Typst file as a slideshow in which GIFs play. PDFs
cannot hold playing GIFs, so polyclops compiles the deck with the `typst`
crates, turns pages into SVG and shows them in a web view.

    polyclops deck.typ [--watch] [--windowed] [--root DIR] [--pdf out.pdf] [--html out.html] [--pptx out.pptx]
    polyclops init [DIR]       # write polyclops.typ so editors resolve `gif`
    polyclops config [--path]  # open (or locate) ~/.config/polyclops/config.toml

## How it works

1. **Prelude** (`src/prelude.typ`): `gif(path, width, height, fit)` is `image`
   with a default width; the browser plays the file, PDF export shows the first
   frame. `html-embed(path, width, height, poster)` draws a placeholder and
   emits a `metadata` dictionary labelled `<polyclops-media>`: `kind: "html"`,
   `path`, the box (`w`, `h`) in pt and if there is a `poster`. It `read`s the file so `--watch` sees
   edits. Older versions also marked GIFs (`kind: "gif"`); copies of that prelude
   next to decks still work, and those markers are ignored.
2. **Compile** (`src/compile.rs`): `Compiler` owns one `PolyWorld` (a custom
   Typst `World`). The project root is `--root` or the deck's folder. The
   user's text gets `#import "__polyclops.typ": gif, html-embed;` glued onto line 1 (so
   line numbers stay right), and the prelude is served from that virtual path
   **in the deck's folder**: `image` inside `gif` resolves paths from the
   prelude's location, so this keeps `gif("a.gif")` relative to the deck.
   After compiling, `find_embeds` queries the label, resolves each path with
   `VirtualPath::join` + `realize` (Typst's rules, `/a.gif` from the root) and
   reads each marker's page position from the introspector.
3. **Viewer** (`src/viewer.rs`, not on Linux): a `tao` window with one `wry` web
   view that shows `src/player.html` plus `src/viewer.js`. A worker thread owns
   the `Compiler` and the `Watcher` and turns pages into SVG (`Deck`); unchanged
   slides are kept, found by `hash128` of the page. The main thread gets
   everything as an `Event` (compiles, page requests, messages from the player),
   so there are no locks. The window stays hidden until the player says `ready`,
   so a compile error at start-up exits without one. After a reload it calls
   `polyclops.update` with the keys of all slides and the HTML of new ones; a
   slide with the same key is not touched, so its GIFs and embeds play on. `R`
   starts them again. If the system's web process dies (macOS), the page is
   loaded again. The player and images come from memory under `polyclops://`.
4. **Watch** (`--watch`): `Watcher` (`src/watch.rs`) uses `notify`
   directly. It watches the *folders* of the deck and every project file the compile read
   (`Compiled::deps`), so saves that replace a file (temp file + rename) are
   seen, and a thread filters events to those files. After a change it waits
   until the files are quiet for `SAVE_SETTLE` (15 ms, at most 200 ms) and
   tells the worker. Metadata-only changes (`touch`) are ignored, as in
   `typst watch`. (typst-kit's watcher was used before, but its fixed 100 ms
   quiet period was most of the save-to-screen delay.) On change the worker
   recompiles, keeps the last good version on error (red banner), and with
   `follow_edits` jumps to the page of the first changed source position
   (`Compiled::page_of_edit`, using `typst_ide::jump_from_cursor` and a search
   for the nearest rendered text).
5. **Config** (`src/config.rs`): `fullscreen`, `watch`, `follow_edits`; unknown
   keys are errors. CLI flags override the file (`lib.rs`).
6. **HTML embeds** (experimental): iframes under `polyclops-embed://`, which
   serves files inside the project root only (`serve` in `src/viewer.rs`). The
   scheme gives them a normal origin (`fetch`, modules, `localStorage`) that is
   not the player's, and their sandbox lets them not replace the page. A script
   in every frame sends keys the page did not `preventDefault` to the player.
   The URL holds a hash of the file, so an edit changes the slide's key. Only
   the HTML file itself is watched, not the scripts or styles it loads.
7. **HTML export** (`--html`, `src/export.rs`): one self-contained file. Each
   page is a `typst_svg::svg` in a `<template>`; the player (`src/player.html`)
   puts only the current one in the page. `src/player.rs` fills the player in; the
   window uses it too. `typst-svg` embeds the *original*
   bytes of images, so GIFs play.
   `share_images` moves the base64 out of the SVGs so each file is stored once.
   `src/gif.rs` makes GIFs loop forever and keeps short delays, for the
   window too. Embeds are `srcdoc` iframes without `allow-same-origin`;
   `src/inline.rs` replaces their references to project files with `data:` URLs
   (`lol_html` for HTML, a small scanner for CSS) and collects warnings. Keys
   an embed does not use come back by `postMessage`.

8. **PowerPoint export** (`--pptx`, `src/pptx.rs`): view only. Each page is drawn
   with `typst-render` (3840 px on the longer side) without its moving GIFs, which
   `Found` looks up in the page's frames with their place, turn and crop. The page
   is split into layers at each GIF (`Split`); a layer that does not touch the
   GIFs below it is merged into the picture under them, so most slides are one
   PNG plus GIFs. GIFs go through `gif::for_slides`. A skewed GIF stays a still
   (with a warning), and rounded corners of a GIF become square. The fixed XML
   parts are in `src/pptx/`. After changes, open a file in PowerPoint itself: it
   is stricter than other programs and offers to "repair" files it dislikes.

## Layout

- `src/lib.rs`: CLI (clap), `init`, `config`, `--pdf`, merging config + flags;
  `run()` is the whole program.
- `src/main.rs` (`polyclops`) and `src/bin/po.rs` (`po`, a short alias): both
  only call `polyclops::run()`. `cargo install` installs both.
- `src/compile.rs`: world, compiler, embed markers, edit-to-page mapping, tests.
- `src/viewer.rs`, `src/viewer.js`: the slideshow window.
- `src/export.rs`, `src/inline.rs`, `src/gif.rs`: HTML export.
- `src/pptx.rs`, `src/pptx/`: PowerPoint export.
- `src/player.rs`, `src/player.html`: the player, for the window and the export.
- `src/watch.rs`: file watcher.
- `src/assets.rs`: finding project files by URL path, media types, which links
  may be opened; used by the viewer and the exports.
- `src/config.rs`, `src/prelude.typ`.
- `examples/phased-array/`: a full talk (`deck.typ`, `array.html`). Its GIFs come
  from `make_gifs.py` (`uv run make_gifs.py`; keep each under 1 MiB for jj). It is
  left out of the crate (`exclude` in `Cargo.toml`) for its size.
- `examples/`: `demo.typ`, `fit.typ`, `html.typ` (with `anim.html`,
  `pulse.html`). `examples/polyclops.typ` is a
  **symlink** to `src/prelude.typ`.

## Things that will bite you

- **Checking the HTML export:** `firefox --headless --screenshot` always shows a
  GIF's first frame, even in a plain `<img>`. Use WebDriver BiDi screenshots.
  WebKit may show things differently: check the window as well.
- **The window on macOS:** every frame can post IPC messages, not only the player,
  so `is_player` checks the sender's URL. `tao` takes the keyboard when it leaves
  full screen, so each resize gives it back to the web view. The window gets no
  key events; keys are handled in JS, also Cmd+Q and Cmd+W, as there is no menu.
  `requestAnimationFrame` does not run while the window is hidden, so `ready`
  must not wait for it.
- **Never hide a slide with `display: none` or `visibility: hidden`** next to
  another one: Typst's SVGs share ids, and WebKit then drops gradients and clips
  of the visible slide. Keep slides in `<template>`.
- **typst 0.15 API differs from older docs.** Fonts, files and packages come
  from `typst-kit` (`FontStore`, `FileStore`, `SystemFiles`); `FileId` is built
  from `RootedPath`; `PagedDocument` lives in `typst_layout`. Read the crate
  sources under `~/.cargo/registry/src/*/typst-*-0.15.1/` rather than guessing.
- **Keep the prelude and `placement()` in `compile.rs` in sync.** The metadata is
  a named dictionary; a missing or misnamed key silently drops the embed.
- **Incremental compiles** rely on keeping the `PolyWorld` alive, editing its
  main `Source` in place, calling `FileStore::reset`, and `comemo::evict(10)`
  after each compile. Evicting everything right after a one-shot compile used
  *more* memory (making SVGs reuses the cache), so there is one code path.
- **`clap` is pinned to 4.6.4** in `Cargo.lock` (the registry lacked a matching
  `clap_derive` for 4.6.10). Don't run a blanket `cargo update`.
- `Esc` and `Q` quit, also in full screen; `F`/`F11` toggle it. Full screen is the
  default. The mouse pointer hides after 2 s (CSS), but not over an embed.
- `typst-kit`'s `system-downloader` pulls in OpenSSL on Linux.
- **No window on Linux:** `tao` and `wry` need GTK and WebKitGTK there, so
  `viewer.rs` and `watch.rs` are left out and `polyclops deck.typ` says to use
  `--html`. Code only they use needs `allow(dead_code)` on Linux, or CI fails.
- The window has not been built or run on Windows.
- Conic gradients show pale lines in WebKit: `typst-svg` draws them as wedges.

## Working here

- Strict lints are on (`Cargo.toml`: clippy `pedantic` + `nursery`, `unwrap_used`,
  `expect_used`, `unsafe_code = "forbid"`). Keep `cargo clippy --all-targets`
  warning-free; don't weaken the lints. Run `cargo fmt`.
- CI (`.github/workflows/ci.yml`) runs on pushes and PRs to `main`: `cargo fmt
  --check`, `cargo clippy --all-targets --locked -- -D warnings` (Ubuntu) and
  `cargo test --locked` (Ubuntu and macOS). These are the required checks for
  `main`. Pushing a `v*` tag runs `release.yml`, which builds Linux x86_64 and
  macOS arm64 binaries and publishes a GitHub release.
- `cargo test` compiles the example decks (no display needed; Typst's embedded
  fonts are enough).
- Use `--release` for anything performance-related (a debug build is ~270 MB and
  slow at decoding big GIFs).
- Version control is jujutsu (`jj`), colocated with git. Start each change with
  `jj new -m "..."`, use a `jj workspace` for anything over ~50 lines, and
  update the description when done. jj refuses to snapshot files over 1 MiB;
  large test GIFs belong in `.gitignore`.
- Linux check: build and test in a `rust:latest` container (needs
  `build-essential pkg-config libssl-dev libfontconfig1-dev`, and
  `rustup component add clippy`). Give the Podman VM at least 8 GiB, or the
  compile of `typst-library` is killed for lack of memory. Set `CARGO_TARGET_DIR`
  inside the container so the macOS `target/` is not touched. See `README.md`.

## Not done / ideas

- HTML export: links between slides (`typst-svg` drops them), selectable text,
  files that embeds load at run time.
- The window on Linux (WebKitGTK).
- A native menu, so that Cmd+Q works while an embed hangs the page.
- Presenter view, speaker notes, slide overview.
- A deck that fails to compile at start-up exits instead of showing the error in
  the window.
