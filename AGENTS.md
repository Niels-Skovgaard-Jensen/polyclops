# polyclops: notes for agents

A Rust CLI that presents a Typst file as a slideshow in which GIFs play. PDFs
cannot hold playing GIFs, so polyclops compiles the deck with the `typst`
crates, renders pages to bitmaps, and plays each GIF over a placeholder box.

    polyclops deck.typ [--watch] [--windowed] [--root DIR] [--pdf out.pdf] [--html out.html]
    polyclops init [DIR]       # write polyclops.typ so editors resolve `gif`
    polyclops config [--path]  # open (or locate) ~/.config/polyclops/config.toml

## How it works

1. **Prelude** (`src/prelude.typ`): defines `gif(path, width, height, fit)`. It
   draws the GIF with Typst's `image` (so PDF export shows the first frame) and
   emits a `metadata` dictionary labelled `<polyclops-media>`: `kind`, `path`,
   the box (`w`, `h`) and the picture inside it (`dx`, `dy`, `iw`, `ih`), in pt.
   The picture rect differs from the box for `fit: "contain"` / `"cover"`.
2. **Compile** (`src/compile.rs`): `Compiler` owns one `PolyWorld` (a custom
   Typst `World`). The project root is `--root` or the deck's folder. The
   user's text gets `#import "__polyclops.typ": gif;` glued onto line 1 (so
   line numbers stay right), and the prelude is served from that virtual path
   **in the deck's folder**: `image` inside `gif` resolves paths from the
   prelude's location, so this keeps `gif("a.gif")` relative to the deck.
   After compiling, `find_media` queries the label, resolves each path with
   `VirtualPath::join` + `realize` (Typst's rules, `/a.gif` from the root) and
   reads each marker's page position from the introspector.
3. **Viewer** (`src/viewer.rs`): egui/eframe window. Pages are rendered with
   `typst-render` at the size they take on screen in physical pixels
   (`page_rect`: pixel-aligned, so one texel is one screen pixel; capped at
   the GPU's texture limit) and cached as textures with that width. After a
   resize the old texture is shown scaled until the size has been still for
   `RESIZE_SETTLE`, then the page is drawn again. At start-up `run`
   compiles and renders page 0 (2560 px wide, as the screen size is not yet
   known) on a thread while eframe opens the window and
   GPU (the window stays hidden until its first frame, so a compile error still
   exits without one). eframe's own system font scan is off
   (`system_font_fallback: false`). Each GIF has a
   `Player`: a background thread decodes frames one at a time (loops forever)
   and sends them over a small bounded channel, so memory stays constant even
   for huge GIFs. The UI keeps one texture per GIF and swaps the picture.
4. **Watch** (`--watch`): `Watcher` (`src/watch.rs`) uses `notify` directly. It watches the
   *folders* of the deck and every project file the compile read
   (`Compiled::deps`), so saves that replace a file (temp file + rename) are
   seen, and a thread filters events to those files. After a change it waits
   until the files are quiet for `SAVE_SETTLE` (15 ms, at most 200 ms) and
   wakes the UI. Metadata-only changes (`touch`) are ignored, as in
   `typst watch`. (typst-kit's watcher was used before, but its fixed 100 ms
   quiet period was most of the save-to-screen delay.) On change it
   recompiles, keeps the last good version on error (red banner), and with
   `follow_edits` jumps to the page of the first changed source position
   (`Compiled::page_of_edit`, using `typst_ide::jump_from_cursor` and a search
   for the nearest rendered text). Page textures are stored with
   `hash128(page)` and kept across a reload when the page did not change.
5. **Config** (`src/config.rs`): `fullscreen`, `watch`, `follow_edits`; unknown
   keys are errors. CLI flags override the file (`lib.rs`).
6. **HTML embeds** (experimental, `src/web.rs`): `html-embed(path, width,
   height, poster)` in the prelude emits a `kind: "html"` marker (found into
   `Compiled::html`) and `read`s the file so `--watch` sees edits. The viewer
   puts a `wry` child webview over each box on the current slide (built from
   the `eframe::Frame` window handle, bounds in logical px = egui points x
   zoom). Pages load from a custom `polyclops://` scheme that serves files
   inside the project root only. An injected script sends keys the page did
   not `preventDefault` over IPC; they are pushed into egui's input so slide
   keys work while a webview has focus. Webviews are rebuilt when the slide
   changes and dropped on every reload. Not on Linux (`wry` needs WebKitGTK
   and only supports child webviews on X11): there `Embeds` is a stub and the
   slide shows the placeholder. Only the HTML file itself is watched, not the
   scripts or styles it loads.
7. **HTML export** (`--html`, `src/export.rs`): one self-contained file. Each
   page is a `typst_svg::svg` in a `<template>`; the player (`src/player.html`)
   puts only the current one in the page. `src/player.rs` fills the player in; the
   `--web` window uses it too. `typst-svg` embeds the *original*
   bytes of images, so GIFs play and the `gif` markers are not needed.
   `share_images` moves the base64 out of the SVGs so each file is stored once.
   `src/gif.rs` makes GIFs loop forever and keeps short delays, as the viewer
   does. Embeds are `srcdoc` iframes without `allow-same-origin`;
   `src/inline.rs` replaces their references to project files with `data:` URLs
   (`lol_html` for HTML, a small scanner for CSS) and collects warnings. Keys
   an embed does not use come back by `postMessage`.

8. **Web view window** (`--web`, experimental, `src/live.rs`): a second viewer to
   compare with the egui one; keep one of the two in the end. A `tao` window
   with one `wry` web view that shows `player.html` plus `src/live.js`. A worker
   thread owns the `Compiler` and the `Watcher` and turns pages into SVG
   (`Deck`); unchanged slides are kept, found by `hash128` of the page. The main
   thread gets everything as an `Event` (compiles, page requests, messages from
   the player), so there are no locks. After a reload it calls
   `polyclops.update` with the keys of all slides and the HTML of new ones; a
   slide with the same key is not touched, so its GIFs and embeds play on.
   The player and images come from memory under `polyclops://`. Embeds are
   iframes under `polyclops-embed://` (files of the project), so they have a
   normal origin but cannot reach the player.
   Not on Linux yet: `tao` and `wry` need GTK and WebKitGTK there.

## Layout

- `src/lib.rs`: CLI (clap), `init`, `config`, `--pdf`, merging config + flags;
  `run()` is the whole program.
- `src/main.rs` (`polyclops`) and `src/bin/po.rs` (`po`, a short alias): both
  only call `polyclops::run()`. `cargo install` installs both.
- `src/compile.rs`: world, compiler, GIF markers, edit-to-page mapping, tests.
- `src/viewer.rs`: window, key handling, GIF players, cursor hiding.
- `src/web.rs`: HTML embed webviews (non-Linux) and the Linux stub.
- `src/export.rs`, `src/inline.rs`, `src/gif.rs`: HTML export.
- `src/player.rs`, `src/player.html`: the player, for the export and `--web`.
- `src/live.rs`, `src/live.js`: the `--web` window.
- `src/watch.rs`: file watcher, used by both windows.
- `src/assets.rs`: finding project files by URL path, media types; used by both
  `web.rs` and `inline.rs`.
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
  Keep the player's keys in sync with `handle_keys` in `viewer.rs`.
- **`--web` on macOS:** every frame can post IPC messages, not only the player,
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
  a named dictionary; a missing or misnamed key silently drops the GIF.
- **Incremental compiles** rely on keeping the `PolyWorld` alive, editing its
  main `Source` in place, calling `FileStore::reset`, and `comemo::evict(10)`
  after each compile. Evicting everything right after a one-shot compile used
  *more* memory (rendering reuses the cache), so there is one code path.
- **`clap` is pinned to 4.6.4** in `Cargo.lock` (the registry lacked a matching
  `clap_derive` for 4.6.10). Don't run a blanket `cargo update`.
- **Cursor hiding** only runs in full screen. `Esc` and `Q` quit, also in full
  screen; `F`/`F11` toggle it. Full screen is the default.
- `typst-kit`'s `system-downloader` pulls in OpenSSL on Linux.
- The window itself has not been checked on Linux; only build, tests and clippy.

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
- HTML embeds in the viewer on Linux (needs WebKitGTK, GTK event pumping, X11 only).
- Presenter view, speaker notes, slide overview.
- A deck that fails to compile at start-up exits instead of showing the error in
  the window.
- Pages after the first render on the UI thread on first visit (a short hitch
  is possible). Reloads also compile on the UI thread. A compile worker thread
  that owns the `Compiler` would fix both and could show start-up errors too.
