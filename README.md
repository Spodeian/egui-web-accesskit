# egui-web-accesskit

[![crates.io](https://img.shields.io/crates/v/egui-web-accesskit.svg)](https://crates.io/crates/egui-web-accesskit)
[![docs.rs](https://docs.rs/egui-web-accesskit/badge.svg?version=0.38)](https://docs.rs/egui-web-accesskit/0.38)
[![CI](https://github.com/Spodeian/egui-web-accesskit/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/Spodeian/egui-web-accesskit/actions/workflows/ci.yml?query=branch%3Amain)
[![License: MIT OR Apache-2.0](https://img.shields.io/crates/l/egui-web-accesskit.svg)](#license)

A drop-in `egui::Plugin` that mirrors `egui`'s AccessKit tree to a real HTML/ARIA DOM overlay when running on `wasm32`, giving screen readers and browser accessibility tools visibility into `egui` widgets without patching `egui` or `eframe`.

**[Try the live demo](https://spodeian.github.io/egui-web-accesskit/)** with a screen reader, or inspect the mirrored DOM in your browser's developer tools.

## Version Compatibility

This repository mirrors `egui`'s minor version so there are no feature flags to juggle. **Versioning policy:** `major.minor` follows `egui`, and `patch` is ours; any breaking change of ours waits for the next `egui` minor.

| `egui` / `eframe` | `egui-web-accesskit` | Branch / Tag |
| --- | --- | --- |
| `0.38` | `0.38` | `main` / `v0.38.0` |
| `0.37` | `0.37` | `egui-0.37` / `v0.37.7` |
| `0.36` | `0.36` | `egui-0.36` / `v0.36.5` |
| `0.35` | `0.35` | `egui-0.35` / `v0.35.5` |

## Quick Start

Add the crate version matching your `egui` / `eframe` dependency to `Cargo.toml` and register `WebAccessKitPlugin` once during app setup (for example inside `eframe`'s `CreationContext` callback):

```toml
# crates/web/Cargo.toml
[features]
default = ["accesskit"]
accesskit = ["eframe/accesskit", "dep:egui-web-accesskit"]

[target.'cfg(target_arch = "wasm32")'.dependencies]
# For egui / eframe 0.38:
egui-web-accesskit = { version = "0.38", optional = true }

# Or pin a version-mirrored branch from git:
# egui-web-accesskit = { git = "https://github.com/Spodeian/egui-web-accesskit", branch = "egui-0.37", optional = true }
```

**Minimal `main.rs`:**

```rust
use egui_web_accesskit::WebAccessKitPlugin;

// Inside your eframe creation callback (`cc`):
#[cfg(feature = "accesskit")]
cc.egui_ctx.add_plugin(WebAccessKitPlugin::new("the_canvas_id"));
```

**Browser support:** Chromium, Firefox, and WebKit (all covered by the Playwright end-to-end suite in `e2e/`).

For canvases hosted inside a `ShadowRoot` on `wasm32`, construct with `WebAccessKitPlugin::from_canvas(canvas)`, or `WebAccessKitPlugin::from_canvas_with_config(canvas, config)` to pass setup options.
To defer AccessKit tree building until a screen reader user activates the lightweight toggle control (or until you call `WebAccessKitPlugin::activate(&ctx)`), use `WebAccessKitPlugin::new_lazy("the_canvas_id")` or `WebAccessKitConfig::new("the_canvas_id").with_lazy(true)`.
When unmounting an `egui::Context` outside `eframe::WebRunner::destroy` (or on `egui 0.35`/`0.36`, which do not have `Plugin::on_exit`), call `WebAccessKitPlugin::teardown(&ctx)` to remove the DOM overlay and break the repaint-wakeup reference cycle.

This crate is intended only for `wasm32` deployment. On non-`wasm32` targets the plugin compiles to a clean no-op purely so shared code and native builds keep compiling without `#[cfg]` clutter at the call site; it does nothing there, so desktop apps should keep using `eframe` / `egui-winit`'s built-in AccessKit adapters.

## How It Works

1. `Plugin::setup` enables AccessKit on the `egui::Context` (unless `lazy: true`, in which case a single invisible activation `<button data-egui-accesskit-activate>` waits until focused/clicked or `WebAccessKitPlugin::activate(&ctx)` is called), mounts `<div data-egui-accesskit="true" role="application">` aligned over the target `<canvas>`'s CSS content box (`contain: strict`, `overflow: hidden`), attaches 9 container-level delegated DOM event handlers, and registers passive `window` `"scroll"` / `"resize"` listeners plus a canvas `ResizeObserver` so layout measurements only run when viewport geometry or DPR actually changes.
2. `Plugin::output_hook` skips intermediate discarded layout passes, takes ownership of `output.platform_output.accesskit_update`, diffs changes incrementally via `accesskit_consumer::Tree` (`TreeDelta`), hoists popups attached to leaf elements (`<button>`, `<input>`, `<textarea>`, `<a>`) with `aria-controls` / `aria-expanded`, maintains O(1) modal `inert` background trapping, moves focus into a dialog opened from the keyboard (and back to its opener on close), and patches only changed DOM attributes/bounds (`position: fixed` in egui's physical pixels with scratch-buffer formatting, so outer page scrolling is O(1) and a zoom or resize rewrites only the overlay's `transform`).
3. `Plugin::input_hook` keeps `RawInput::focused` true while a mirrored DOM element has focus and drains delegated DOM events (`click`, `Enter`/`Space` activation on custom roles such as `option`, `Escape` and single-line `Enter` key forwarding, `focus` + `ScrollIntoView`, `input` / `compositionend`, masked password range edits, `select` / navigation `keyup` selection updates, `PageUp`/`PageDown` scroll actions, and arrow keys on unstepped sliders) into `RawInput::events`. On `egui 0.35`/`0.36` where `TextEdit` does not handle `Action::SetValue` / `Action::ReplaceSelectedText`, DOM text edits fall back cleanly to focus-synchronized `Key::A` + `Backspace` + `Event::Paste` / `SetTextSelection` events, and overlay focus sync never steals DOM focus away from `<canvas>` or `eframe`'s `TextAgent`.
4. `Plugin::on_exit` / `WebAccessKitPlugin::teardown` disconnects the `ResizeObserver`, tears down DOM event listeners (including capture-phase `window` listeners), clears modal `inert` attributes, and removes the overlay container.

## Customizing AccessKit Semantics in `egui`

`egui`'s built-in widgets use conservative defaults in a few places (for example `ui.heading(...)` emits `Role::Label`, and `Slider` emits a numeric value without formatted units). You can enrich any widget's AccessKit node directly via `ui.ctx().accesskit_node_builder(resp.id, ...)`:

```rust
let heading = ui.heading("Settings");
ui.ctx().accesskit_node_builder(heading.id, |node| {
    node.set_role(egui::accesskit::Role::Heading);
    node.set_level(1);
});

let slider = ui.add(egui::Slider::new(&mut volume, 0.0..=100.0).text("Volume"));
ui.ctx().accesskit_node_builder(slider.id, |node| {
    node.set_value(format!("{}%", volume as i32));
});

let inc = ui.button("Increment counter");
ui.ctx().accesskit_node_builder(inc.id, |node| {
    node.set_description("Adds one to the click counter");
});

let docs = ui.hyperlink_to("egui docs", "https://docs.rs/egui");
ui.ctx().accesskit_node_builder(docs.id, |node| {
    node.set_url("https://docs.rs/egui");
});

// Dialogs and status banners can likewise set `node.set_modal()` or
// `node.set_live(egui::accesskit::Live::Polite)`.
```

## Layout, Shadow DOM, & Input Routing Notes

- **Canvas sizing, outer scroll, and zoom:** Mirrored children use `position: fixed` in egui's physical pixels (resolved against the overlay, so nested bounded containers such as `egui::Window` add no extra offset) inside an `overflow: hidden; contain: strict` overlay synced to the canvas content box and scaled to CSS pixels by a single `transform: scale(...)` (via `getBoundingClientRect()`, `clientLeft`/`clientTop`/`clientWidth`/`clientHeight` plus computed padding, `1 / devicePixelRatio` to match eframe's pointer mapping, `window` scroll/resize, `ResizeObserver` on the canvas content and border boxes, and an `IntersectionObserver` that notices the canvas moving without resizing), so outer page scrolling is O(1) (container `left`/`top` only), host CSS layout shifts stay aligned while `egui` is idle, and `ctx.set_zoom_factor(...)` scales accurately.
- **Shadow DOM:** `WebAccessKitPlugin::from_canvas(canvas)` attaches the overlay inside the canvas's parent `ShadowRoot` and resolves focus against `shadowRoot.activeElement`.
- **Password fields:** Plaintext is never written into `DomNodeSpec` or DOM attributes. The mirrored `<input type="password">` holds one ASCII `*` per character (Chromium exposes one mask glyph per character to assistive tech, so multi-byte bullets would be read as several glyphs each). User edits are translated via diffed UTF-16 `SetTextSelection` + `ReplaceSelectedText` (or fallback paste on `0.35`/`0.36`, and `SetValue` / select-all paste when replacing all text) without leaking plaintext.
- **Removed or disabled focused controls (enforces, not defers):** `egui-web-accesskit` has no focus-policy option of its own; the focus owner decides (`egui-focus-recovery` when registered, `egui` otherwise). When a focused node is removed or disabled in the hidden DOM, the browser drops `document.activeElement` to `document.body` (or leaves focus on a now-disabled element until the next fixup) instead of following `egui`'s focus change, so the bridge **enforces** the owner's choice by re-applying DOM focus to the node `egui` (or [`egui-focus-recovery`](https://github.com/Spodeian/egui-focus-recovery)) selected — the next control when `FocusRecoveryPlugin` is registered (`egui-focus-recovery = "0.38"`), or `egui`'s root/dialog placeholder otherwise. Both configurations are verified by the end-to-end tests in Chromium and Firefox.
- **Embedded views (`egui::EmbeddedView` in `0.38`):** `eframe`'s web runner hosts below-canvas views inside `[data-egui-embedded-view-container]` and manages their pointer routing and canvas focus restoration separately. The overlay leaves pointer events pass-through (`pointer-events: none`) and avoids applying egui focus changes to the mirror while browser focus lives inside `[data-egui-embedded-view-container]`.
- **Dialogs and keyboard focus:** Opening a modal marks the background `inert`, which would otherwise drop DOM focus to `document.body` when it was on the trigger button. For DOM-driven opens the bridge moves focus to the dialog's first control, traps `Tab` / `Shift+Tab` inside it, and returns focus to the opener when it closes.
- **Text field names and autocomplete:** `aria-label` is only rewritten when the accessible name changes, so typing and Backspace do not re-announce the field. `aria-autocomplete` is mirrored only when the application explicitly sets `Node::set_auto_complete`.
- **IME & focus coordination:** Clicking or typing directly on `<canvas>` leaves focus on `<canvas>` / `eframe::TextAgent`; when editing inside a mirrored DOM `<input>` / `<textarea>`, `InputEvent.isComposing` pauses `egui` value sync until `compositionend` commits.
- **Pointer events (`pointer-events: none`):** Mirrored DOM elements have `pointer-events: none` so mouse clicks, drags, hovers, and wheel events pass straight through to the underlying `<canvas>` with zero extra hit-test latency. Chromium AT (`kIgnorePointerEventsNone`) still resolves screen-reader touch exploration from DOM bounds; platforms that strictly hit-test by pointer coordinates (such as iOS VoiceOver touch-explore) use swipe/focus navigation instead.

## Running Tests & Demo

Native `cargo test` covers the platform-independent mapper (the DOM bridge only exists on `wasm32`). Run the checks natively and for WASM:

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --target wasm32-unknown-unknown -- -D warnings
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --target wasm32-unknown-unknown
```

See [examples/demo/README.md](examples/demo/README.md) to run the interactive `eframe` demo in the browser (it is browser-only), and [e2e/README.md](e2e/README.md) to run the Playwright + axe-core browser suite, which verifies the DOM bridge.

## Known Limitations

- **Headings are not focusable in egui.** A heading's element is recreated when its level changes. Focus is only lost if a focused element is recreated, and egui does not give headings focus, so this does not occur in practice. The demo's section heading is covered by an end-to-end test.
- **Screen reader speech is not automated.** The `e2e/README.md` manual script covers NVDA and VoiceOver checks that the suite cannot.
- **`egui 0.35` / `0.36` upstream metadata:** On `egui 0.35` and `0.36`, `egui` itself does not emit `is_expanded` on `CollapsingHeader`, `read_only` on `&str` `TextEdit`, or `ListBox` roles on `ComboBox` popups (`TextEdit` DOM editing, focus, scroll actions, buttons, checkboxes, and sliders all work across `0.35`–`0.38`).
- **Role coverage:** Core interactive controls (`Button` including toggle `aria-pressed`, `DisclosureTriangle`, `Tab`/`TabList`/`TabPanel`, `Menu`/`MenuBar`/`MenuItem*`, `CheckBox` including mixed tri-state, `Switch`, `RadioButton`/`RadioGroup`, `ComboBox`/`EditableComboBox` with `ListBox`/`option`, `Table`/`Grid`/`TreeGrid` with `Row`/`Cell`/`GridCell`/`Header`, `Tree`/`TreeItem`, `Slider` stepped and unstepped, `SpinButton`/`DragValue`, `ProgressIndicator`, single-line, multiline, and password `TextEdit`, `Label`, `Image`, `Link`, landmarks, `Window`, `Dialog`/`AlertDialog` with `aria-modal` + `inert`, `Alert`/`Status` with `aria-live`, headings with `aria-level`, and lists) and rich ARIA metadata (`aria-required`, `aria-invalid`, `aria-errormessage`, `aria-describedby`, `aria-activedescendant`, `aria-orientation`, `aria-posinset`, `aria-setsize`, `aria-rowcount`/`aria-colcount`, `aria-rowindex`/`aria-colindex`) are mirrored with hierarchy context guards.

See [CHANGELOG.md](CHANGELOG.md) for release history.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or [MIT license](LICENSE-MIT) at your option.

Unless you explicitly state otherwise, any contribution intentionally submitted for inclusion in this crate by you, as defined in the Apache-2.0 license, shall be dual licensed as above, without any additional terms or conditions.
