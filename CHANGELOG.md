# Changelog

All notable changes to `egui-web-accesskit` are documented here.
The crate versions mirror `egui`'s minor version:

- `0.38.x` (`main` branch) targets `egui` / `eframe` `0.38`
- `0.37.x` (`egui-0.37` branch) targets `egui` / `eframe` `0.37`
- `0.36.x` (`egui-0.36` branch) targets `egui` / `eframe` `0.36`
- `0.35.x` (`egui-0.35` branch) targets `egui` / `eframe` `0.35`

## Unreleased

## 0.38.1

### Fixed
- A panel's resize handle now states its value and range (`aria-valuenow`, `aria-valuemin`,
  `aria-valuemax`), which ARIA requires of a focusable separator.

## 0.38.0

### Changed
- Updated `egui` / `eframe` target compatibility to `0.38` (`E1`).
- Protected browser focus inside `eframe`'s `egui::EmbeddedView` containers (`[data-egui-embedded-view-container]`): DOM tree updates no longer steal focus back into the AccessKit mirror while an embedded view holds active browser focus (`focus_in_embedded_view` / `should_apply_focus_change`).
- Verified `eframe` 0.38 web lifecycle (`beforeunload` calling `on_exit`, `<canvas>` `user-select: none` / `dragstart` isolation), `CollapsingHeader` atoms, and IME focus-preservation compatibility.
- Updated `e2e` dev dependencies (`@playwright/test` `1.65.2`, `prettier` `3.10.2`) and `examples/demo` against `egui-focus-recovery` `0.38.0`.

## 0.37.7

### Changed
- Release automation: added tag-triggered crates.io trusted publishing workflow (`.github/workflows/release.yml`).
- Documentation and CI: finished crates.io checklist and documented `egui-web-accesskit`'s focus enforcement policy with `egui-focus-recovery` (P6a–P6c).
- CI: the live demo page is built and published from `main` only (the latest working version), straight to GitHub Pages. The shared `gh-pages` branch and the per-branch demo pages are gone.

## 0.37.6 / 0.36.6 / 0.35.6

### Changed
- Documentation only: source comments that read as informal notes now say "Known limitation", and one constant's documentation sentence is corrected. No behaviour change.

## 0.37.5 / 0.36.5 / 0.35.5

### Added
- `WebAccessKitPlugin::from_canvas_with_config`: `from_canvas` with a `WebAccessKitConfig`, so a canvas element (for example inside a Shadow DOM) can be set up lazily.
- Demo: a reload-based screen reader mirror toggle (`?bridge=off`, and a button that reloads the page with the opposite setting). egui keeps one plugin per type, so a torn-down bridge cannot be re-added in place.
- Demo: a section heading whose level toggles between 2 and 3, with an end-to-end test that focus stays on the control that changes it.
- Unit tests for the wasm32-only helpers in `src/dom.rs` (`wasm-bindgen-test`), run by CI.
- Demo build script (`examples/demo/build-dist.sh`) with a release profile, the wasm32 baseline target features, explicit `wasm-opt -Oz` and HTML minification.
- CI: each branch builds and publishes only its own demo page (to its own directory on `gh-pages`, serialised so pushes to different branches cannot race), then smoke-tests that page. Also formatting, licence (`cargo-deny`) and Prettier gates. Firefox runs headed under Xvfb as a non-required job.

### Changed
- The root region is no longer a Tab stop while no egui widget has focus. AccessKit counts the focused node as focusable, and egui reports its root as focused then, so the root got `tabindex="0"`: a nameless first Tab stop that came and went as focus moved.
- Mirrored elements are positioned in egui's physical pixels, and the overlay maps them to CSS pixels with one `transform: scale(...)`. A zoom, device-pixel-ratio or canvas-size change now rewrites the overlay's transform instead of every element's position and size.
- The overlay stays aligned under an ancestor's CSS `zoom` and when an ancestor of the canvas has a `transform`, `filter` or `contain` that makes it the containing block of fixed-position elements. Zoom multiplied the overlay's own position, size and scale a second time, and a containing-block ancestor offset it. After each sync the overlay measures where it landed and solves for the `left`, `top` and scale that put it on the canvas content box.
- Moving the canvas's padding or border from one side to the other (same total) moves the content box without moving or resizing either box; a change to the canvas's own `style` or `class` attribute now realigns the overlay.
- The overlay follows the canvas when the host page moves it without resizing anything (a margin, transform or sibling change). No resize, scroll or `ResizeObserver` event fires then, so the mirror stayed at the old position. An `IntersectionObserver` whose root margin shrinks the viewport to the canvas's rectangle now notices the move. While an ancestor clips the canvas, a move can leave what the observer sees unchanged (the clipping ancestor moving with the canvas), so the canvas rect is also compared on each egui update then; such a move made while egui is idle is caught at its next frame.
- The overlay starts at the canvas content box, after its padding, where egui draws and eframe maps the pointer from. It used to start inside the border only, so a padded canvas shifted every mirrored control by the padding. The canvas's border box is now observed too, so a padding or border change made by the host page realigns the overlay even when the content box keeps its size.
- The overlay's scale is `1 / devicePixelRatio`, the exact inverse of eframe's pointer mapping, instead of the canvas buffer ratio. The buffer size is rounded, and the browser can report it in device pixels that differ from `devicePixelRatio`, so controls could be mirrored away from where egui hit-tests them (an `egui::Window` button was missed under a forced 2x device scale).
- DOM event listeners no longer reach into the bridge. They read what they need from the element (a `data-ak-kind` stamp, `type`, `readonly`) and shared state, and queue events. Decisions that need the tree (whether egui should follow DOM focus, which clicked inputs to resync, lazy activation) are made once per frame when the queue is drained. Before, 15 listener paths borrowed the bridge and silently dropped their work if it was busy. The modal Tab trap reads a `data-ak-top-modal` marker, and focus placeholders are marked with `data-ak-placeholder` instead of being tracked separately. Scroll and resize listeners now set a shared dirty flag first, so a realign they cannot run immediately still happens on the next update.
- Focus handling for keyboard-opened dialogs and lazy activation is now a platform-independent state machine (`src/focus.rs`). It reads the page through a small interface the DOM layer implements, only when a decision needs it, and returns the focus move to make. This replaces three loose fields and four methods that interleaved decisions with DOM queries, and every scenario (controls mirrored a frame late, an empty dialog the user leaves, pointer-opened dialogs, focus return, activation) is now unit-tested natively.
- Managed DOM attributes are now computed as data: `dom_attributes(spec)` returns the full attribute set, and the bridge writes only the entries that differ from the old spec's set. This replaces 35 hand-written per-attribute change checks, so an attribute can no longer go stale because a check missed a field it depends on. It also removes `min`, `max` and `step` from an `<input>` whose type changes away from `range`, which the old checks left behind.
- Demo wasm: 5.69 MB to 4.23 MB raw, and 1.76 MB to 1.56 MB gzipped. The JS glue is not minified, because trunk's subresource-integrity hash would break.

### Fixed
- `LICENSE-APACHE` now holds the verbatim Apache License 2.0 text; the previous copy had reworded clauses.
- Focus fell to `document.body` when egui removed or disabled the focused control (for example a button that hides or disables itself when activated from the keyboard), leaving screen readers with no focused element. The bridge now follows egui, which reports its root as focused then: the app's root region takes focus (inside an open modal dialog, the dialog), and Tab and Shift+Tab from it reach the first and last control, as egui gives them with nothing focused. The bridge also now follows a focus change egui makes in the same update that removes the focused control, so a plugin that moves focus to the next control, such as [`egui-focus-recovery`](https://github.com/Spodeian/egui-focus-recovery), works on the web too. The demo's `?dismiss=1` page and end-to-end tests cover removal, disabling and the modal case, with and without that plugin.
- Keyboard activation of a dialog trigger (Enter or Space) no longer drops DOM focus to `document.body`. The modal's `inert` background is applied to the focused trigger, so the bridge now moves focus into the dialog, traps `Tab` / `Shift+Tab` inside it, and restores focus to the trigger on close.
- Typing and Backspace in text fields no longer rewrite `aria-label` on every keystroke, which screen readers announced again (for example as "blank" once the field was empty).
- Password fields no longer expose three mask glyphs per character. The DOM mask is now ASCII `*`, which Chromium exposes as one glyph per character.
- `aria-autocomplete` is no longer emitted by default. It is mirrored only when the application sets `Node::set_auto_complete`.
- Links whose URL has a multi-byte character near the start (for example `日本語のページ`) no longer panic the wasm module while the `href` scheme is checked.
- Replacing one emoji with another in a password field no longer inserts U+FFFD. Emoji that share a UTF-16 high surrogate made the password diff split a surrogate pair.
- Roles that depend on a node's ancestors or descendants (tabs, menu items, list box options, rows, cells, tree items and their containers) are now recomputed when the tree's structure changes. Before, a tab whose parent became a `TabList` kept no `role`, because only nodes whose own data changed were re-mapped.
- An element that stops carrying its name as text (for example a combobox button that becomes a plain button, keeping its `<button>` tag) now drops its old text. Before, it kept the previous value as content.
- An element recreated for a new tag (for example a link whose role becomes a cell) no longer keeps its old text. All child nodes were moved across, including the old text, which a non-text tag never overwrote, so screen readers read the old name as content. Only mirrored child elements are moved now.
- A node whose role changes to or from `TextRun` under the same id now gains or loses its DOM element. Before, the element stayed behind (to `TextRun`) or was never attached (from `TextRun`).
- Password edits are now forwarded as the exact edit the browser made: the field's value and selection are captured on `beforeinput` (and on `compositionstart` for IME input) and compared with the caret after the edit. The value comparison remains only as a fallback, checked against `beforeinput`'s `data`.
- Characters typed into a password field no longer stay in the DOM as plaintext. The field was only re-masked when its character count changed, so a typed character kept its real value until something else changed the length. It is now re-masked after every edit, with the caret and selection restored.
- Typing or deleting a `*` in the middle of a password field now edits at the caret. Before, it was applied at the end of the password, because a run of `*` masks gave no position.
- A mirrored checkbox or radio button whose state egui keeps after a click (for example an indeterminate checkbox) now returns to egui's state. Before, it kept the browser's toggled `checked` value.
- Updating a list item, heading, link, label or text-bearing cell that has mirrored child elements no longer detaches those children from the DOM.
- Controls inside an `egui::Window` are now mirrored at their real position. The window mirrors as a positioned `<section>`, and `position: absolute` children added its offset a second time, which misplaced screen reader highlights and touch exploration. Mirrored elements now use `position: fixed`, which resolves against the overlay.
- The mirror now realigns when content above the canvas changes the document's size, not only on scroll, window resize or canvas resize.
- With nested modal dialogs, the innermost dialog is now treated as the top one for the `inert` background and the `Tab` focus trap.
- An element recreated while a modal is open (for example a background heading that changes level) is now made `inert` again.
- Moving DOM focus into a text field no longer replaces the selection there with egui's cursor-at-end. egui resets its cursor when it gains focus, and the bridge wrote that back over a selection the user, the browser or a screen reader had just made. This also caused the intermittent "full selection" failure in the main end-to-end test.
- When a node changes between a container tag and a leaf tag (for example a label that becomes a link), its children are now moved to match. Before, they could stay nested inside a `<button>` or `<a>`, or stay hoisted with a stale `aria-controls`.

### Testing & Demo
- A keyboard-interaction fuzz test sends random keys (Tab, Shift+Tab, Space, Enter, arrows, typing, Backspace, Escape) to the `?fuzz=1` UI while it changes, checking mirror invariants, page errors and that focus never stays on a removed element after every action (`FUZZ_ACTIONS` runs longer). The differential fuzz test now also fails on page or console errors.
- A high-density display test checks the overlay's `scale(0.5)` transform and that a real click at a mirrored control's centre reaches egui at a device pixel ratio of 2, in all three browsers.
- Added Playwright regression tests for keyboard dialog focus, Backspace attribute churn, password mask exposure, and `aria-autocomplete`. `PW_CHROME_PATH` selects a specific Chromium binary for `npm test`.
- Demo gained an explicitly autocompleted `Search:` field.

## 0.37.4 / 0.36.4 / 0.35.4

### Performance
- Replaced per-node event listeners with container-level event delegation across 9 shared handlers on the overlay element, eliminating per-widget `Closure` allocations and attach/detach DOM churn.
- Replaced per-frame `TreeBridge` intermediate `Vec<BridgeOp>` allocation with structured `TreeDelta` vectors and eliminated heap `Vec` allocation inside `has_descendant`.
- Added dirty-flagged `sync_viewport()` gating (`scroll`, `resize`, `ResizeObserver`, DPR, or canvas backing-buffer size changes) so steady 60fps `egui` frames incur zero forced DOM layout reads (`getBoundingClientRect`, `client*`, `offset*`).
- Tracked active modal nodes in a `HashSet<NodeId>` with a `modal_dirty` guard for O(1) modal `inert` synchronization when zero or one modal is active.
- Reused a scratch `String` buffer in `apply_bounds` and avoided redundant `width`/`height`/`position` style writes when only coordinates changed.
- Added opt-in lazy AccessKit activation via `WebAccessKitConfig::with_lazy(true)`, `WebAccessKitPlugin::new_lazy(...)`, and `WebAccessKitPlugin::activate(&ctx)`.

### Accessibility & Keyboard
- Forwarded `Escape` (when not composing) and single-line `Enter` (non-composing, unmodified `<input>`) keypresses into `egui::RawInput::events` so modals, popups, and `TextEdit::singleline` submit handlers work when DOM overlay elements hold focus.
- Mirrored additional WAI-ARIA metadata on `DomNodeSpec` and DOM elements: `aria-required`, `aria-invalid`, `aria-errormessage`, `aria-describedby`, `aria-activedescendant`, `aria-orientation`, 1-based `aria-posinset`, `aria-setsize`, `aria-rowcount`, `aria-colcount`, 1-based `aria-rowindex`, and 1-based `aria-colindex`.

### Demo & Testing
- Added `/?lazy=1` query mode, `Escape` modal dismissal, and single-line `Enter` submission counter to `examples/demo`.
- Added Firefox (`--project=firefox` / `npm run test:firefox`) alongside headless Chrome in `e2e/playwright.config.mjs`.

## 0.37.3 / 0.36.3 / 0.35.3

- Updated Playwright E2E and documentation for release readiness; clarified `pointer-events: none` behavior and unified `WebAccessKitPlugin::setup` / `teardown` lifecycle notes.

## 0.37.2 / 0.36.2 / 0.35.2

- Fixed canvas border/padding CSS transform alignment (`clientLeft`/`clientTop`/`offsetWidth`), modal `inert` background trapping, hoisted leaf popups (`aria-controls` / `aria-expanded`), and added Shadow DOM hosting via `WebAccessKitPlugin::from_canvas`.

## 0.37.1 / 0.36.1 / 0.35.1

- Added `WebAccessKitPlugin::teardown`, idle viewport listeners (`ResizeObserver`, capture scroll, resize), toggle/radio/checkbox/combobox/grid/tree role mapping with hierarchy guards, IME composition deferral, and UTF-16 password diffing.

## 0.37.0 / 0.36.0 / 0.35.0

- Initial release mirroring `egui`'s AccessKit tree to an overlaid HTML/ARIA DOM with two-way action, focus, scroll, slider, and text/selection synchronization.
