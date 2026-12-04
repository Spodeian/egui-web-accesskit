#[cfg(target_arch = "wasm32")]
use eframe::egui;
#[cfg(target_arch = "wasm32")]
use egui_web_accesskit::{LostFocus, WebAccessKitConfig, WebAccessKitPlugin};

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum Density {
    Compact,
    Spacious,
}

#[cfg(target_arch = "wasm32")]
#[derive(Clone, Copy, PartialEq, Eq)]
enum DemoTheme {
    Dark,
    Light,
}

#[cfg(target_arch = "wasm32")]
impl DemoTheme {
    fn as_str(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn scoped_row(ui: &mut egui::Ui, salt: &'static str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let row_id = ui.make_persistent_id(salt);
    ui.scope_builder(egui::UiBuilder::new().scope_id(row_id), add_contents);
}

#[cfg(target_arch = "wasm32")]
struct DemoApp {
    clicks: u32,
    accepted: bool,
    tri_checked: bool,
    tri_indeterminate: bool,
    opacity: f64,
    volume: f64,
    note: String,
    note_submitted: u32,
    force_warning: bool,
    bio: String,
    search: String,
    secret: String,
    muted: bool,
    live_status: &'static str,
    density: Density,
    retries: i32,
    progress: f32,
    theme: DemoTheme,
    show_modal: bool,
    dialog_dismissals: u32,
    dialog_confirmed: bool,
    /// Frames left before `WebAccessKitPlugin::teardown` runs (set by `?teardown=1`).
    teardown_frames: Option<u32>,
    torn_down: bool,
    /// Whether the bridge was registered at startup (`false` when the page was opened with `?bridge=off`).
    mirror_on: bool,
    /// Level of the "Section heading" (2 or 3). Changing it recreates the heading's element.
    section_level: u8,
    /// Shows a floating `egui::Window` (set by `?window=1`), whose controls mirror inside a
    /// positioned region.
    show_window: bool,
    window_clicks: u32,
    /// Renders a deterministic random UI for a step number instead of the demo (`?fuzz=1`).
    fuzz: bool,
}

#[cfg(target_arch = "wasm32")]
impl Default for DemoApp {
    fn default() -> Self {
        Self {
            clicks: 0,
            accepted: false,
            tri_checked: false,
            tri_indeterminate: true,
            opacity: 0.35,
            volume: 50.0,
            note: String::from("Type here"),
            note_submitted: 0,
            force_warning: false,
            bio: String::from("Line 1"),
            search: String::new(),
            secret: String::from("s3cr3t"),
            muted: false,
            live_status: "Audio active",
            density: Density::Compact,
            retries: 3,
            progress: 0.75,
            theme: DemoTheme::Dark,
            show_modal: false,
            dialog_dismissals: 0,
            dialog_confirmed: false,
            teardown_frames: None,
            torn_down: false,
            mirror_on: true,
            section_level: 2,
            show_window: false,
            window_clicks: 0,
            fuzz: false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl eframe::App for DemoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if let Some(frames) = self.teardown_frames {
            if frames == 0 {
                WebAccessKitPlugin::teardown(ui.ctx());
                self.teardown_frames = None;
                self.torn_down = true;
            } else {
                self.teardown_frames = Some(frames - 1);
                ui.ctx().request_repaint();
            }
        }
        if self.fuzz {
            egui::CentralPanel::default().show(ui, fuzz::show);
            // The step comes from the URL hash, which egui does not see change.
            ui.ctx().request_repaint();
            return;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            let heading = ui.heading("egui-web-accesskit demo");
            ui.ctx().accesskit_node_builder(heading.id, |node| {
                node.set_role(egui::accesskit::Role::Heading);
                node.set_level(1);
            });

            scoped_row(ui, "live_status", |ui| {
                let live_resp = ui.label(self.live_status);
                ui.ctx().accesskit_node_builder(live_resp.id, |node| {
                    node.set_live(egui::accesskit::Live::Polite);
                });
            });

            ui.separator();

            ui.columns(2, |cols| {
                cols[0].label(format!("Button clicked {} times", self.clicks));

                cols[0].horizontal(|ui| {
                    let inc = ui.button("Increment counter");
                    ui.ctx().accesskit_node_builder(inc.id, |node| {
                        node.set_description("Adds one to the click counter");
                    });
                    if inc.clicked() {
                        self.clicks += 1;
                    }

                    if ui.button("Zoom 1.5x").clicked() {
                        ui.ctx().set_zoom_factor(1.5);
                    }
                });

                cols[0].checkbox(&mut self.accepted, "Enable notifications");
                if cols[0]
                    .add(
                        egui::Checkbox::new(&mut self.tri_checked, "Tri-state option")
                            .indeterminate(self.tri_indeterminate),
                    )
                    .clicked()
                {
                    self.tri_indeterminate = false;
                }

                cols[0].add(egui::Slider::new(&mut self.opacity, 0.0..=1.0).text("Opacity"));
                let vol_resp = cols[0].add(
                    egui::Slider::new(&mut self.volume, 0.0..=100.0)
                        .step_by(5.0)
                        .text("Volume"),
                );
                cols[0].ctx().accesskit_node_builder(vol_resp.id, |node| {
                    node.set_value(format!("{}%", self.volume as i32));
                });

                let link = cols[0].hyperlink_to("egui docs", "https://docs.rs/egui");
                cols[0].ctx().accesskit_node_builder(link.id, |node| {
                    node.set_url("https://docs.rs/egui");
                });

                if self.note.starts_with('!') || self.force_warning {
                    cols[0].label("Warning banner");
                }

                scoped_row(&mut cols[0], "note_row", |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Note:");
                        let note_id = ui.make_persistent_id("note_edit");
                        let note_resp = ui
                            .add(egui::TextEdit::singleline(&mut self.note).id(note_id))
                            .labelled_by(label.id);
                        if note_resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.note_submitted += 1;
                        }
                        if ui.button("Clear note").clicked() {
                            self.note.clear();
                        }
                        if ui.button("Toggle warning").clicked() {
                            self.force_warning = !self.force_warning;
                        }
                    });
                });
                cols[0].label(format!("Note submits: {}", self.note_submitted));

                egui::CollapsingHeader::new("Advanced details").show(&mut cols[0], |ui| {
                    ui.label("Hidden detail text");
                });

                scoped_row(&mut cols[0], "bio_row", |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Bio:");
                        ui.add(
                            egui::TextEdit::multiline(&mut self.bio)
                                .hint_text("Write bio")
                                .desired_rows(2),
                        )
                        .labelled_by(label.id);
                    });
                });

                scoped_row(&mut cols[0], "token_row", |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Token:");
                        let mut token: &str = "RO-123";
                        ui.text_edit_singleline(&mut token).labelled_by(label.id);
                    });
                });

                // Explicit AccessKit autocomplete: the only field that should expose aria-autocomplete.
                scoped_row(&mut cols[0], "search_row", |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Search:");
                        let search = ui
                            .add(
                                egui::TextEdit::singleline(&mut self.search)
                                    .hint_text("Type to search"),
                            )
                            .labelled_by(label.id);
                        ui.ctx().accesskit_node_builder(search.id, |node| {
                            node.set_auto_complete(egui::accesskit::AutoComplete::List);
                        });
                    });
                });

                scoped_row(&mut cols[0], "pw_row", |ui| {
                    ui.horizontal(|ui| {
                        let label = ui.label("Password:");
                        ui.add(egui::TextEdit::singleline(&mut self.secret).password(true))
                            .labelled_by(label.id);
                        ui.label(format!("Secret length: {}", self.secret.chars().count()));
                    });
                    // Position-sensitive, so tests can tell where an edit landed without the
                    // demo revealing the password.
                    let checksum: u64 = (1u64..)
                        .zip(self.secret.chars())
                        .map(|(i, c)| i * u64::from(c))
                        .sum();
                    ui.label(format!("Secret checksum: {checksum}"));
                });

                egui::ScrollArea::vertical()
                    .id_salt("demo_scroll")
                    .max_height(55.0)
                    .show(&mut cols[0], |ui| {
                        let _ = ui.button("Top item");
                        for i in 1..8 {
                            ui.label(format!("Item {i}"));
                        }
                        if ui.button("Bottom action").clicked() {
                            self.clicks += 1;
                        }
                    });

                let more = cols[1].heading("More controls");
                cols[1].ctx().accesskit_node_builder(more.id, |node| {
                    node.set_role(egui::accesskit::Role::Heading);
                    node.set_level(2);
                });

                if cols[1]
                    .add(egui::Button::new("Mute audio").selected(self.muted))
                    .clicked()
                {
                    self.muted = !self.muted;
                    self.live_status = if self.muted {
                        "Audio muted"
                    } else {
                        "Audio active"
                    };
                }

                cols[1].horizontal(|ui| {
                    ui.label("Density:");
                    ui.radio_value(&mut self.density, Density::Compact, "Compact");
                    ui.radio_value(&mut self.density, Density::Spacious, "Spacious");
                });

                let _ = cols[1].add_enabled(false, egui::Button::new("Locked action"));

                scoped_row(&mut cols[1], "retries_row", |ui| {
                    ui.horizontal(|ui| {
                        let lbl = ui.label("Retries:");
                        ui.add(
                            egui::DragValue::new(&mut self.retries)
                                .range(0..=10)
                                .speed(1.0),
                        )
                        .labelled_by(lbl.id);
                    });
                });

                cols[1].add(egui::ProgressBar::new(self.progress).text("Sync progress"));

                egui::ComboBox::from_label("Theme")
                    .selected_text(self.theme.as_str())
                    .show_ui(&mut cols[1], |ui| {
                        ui.selectable_value(&mut self.theme, DemoTheme::Dark, "Dark");
                        ui.selectable_value(&mut self.theme, DemoTheme::Light, "Light");
                    });

                let section_name = format!("Section heading (level {})", self.section_level);
                let section = cols[1].heading(section_name);
                let section_level = usize::from(self.section_level);
                cols[1].ctx().accesskit_node_builder(section.id, |node| {
                    node.set_role(egui::accesskit::Role::Heading);
                    node.set_level(section_level);
                });
                if cols[1].button("Change section heading level").clicked() {
                    self.section_level = if self.section_level == 2 { 3 } else { 2 };
                }

                if cols[1].button("Open dialog").clicked() {
                    self.show_modal = true;
                }
                let dialog_result = if self.dialog_confirmed {
                    "confirmed"
                } else if self.dialog_dismissals > 0 {
                    "dismissed"
                } else {
                    "not yet answered"
                };
                cols[1].label(format!("Last dialog result: {dialog_result}"));
                if self.torn_down {
                    cols[1].label("Accessibility mirror: torn down");
                }
                let (mirror_button, next_mirror_on) = if self.mirror_on {
                    ("Turn screen reader mirror off", false)
                } else {
                    ("Turn screen reader mirror on", true)
                };
                if cols[1].button(mirror_button).clicked() {
                    toggle_mirror_location(next_mirror_on);
                }
                if !self.mirror_on {
                    cols[1].label(
                        "Screen reader mirror is off: the page has no DOM overlay. \
                         Press the button again from the page with the mirror on.",
                    );
                }
            });

            if self.show_modal {
                let modal_id = ui.make_persistent_id("confirm_modal");
                egui::Modal::new(modal_id).show(ui.ctx(), |ui| {
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        self.show_modal = false;
                    }
                    let dialog_id = ui.response().id;
                    ui.ctx().accesskit_node_builder(dialog_id, |node| {
                        node.set_role(egui::accesskit::Role::AlertDialog);
                        node.set_label("Confirmation dialog");
                        node.set_modal();
                    });
                    ui.label("Confirm action?");
                    ui.horizontal(|ui| {
                        if ui.button("Close dialog").clicked() {
                            self.show_modal = false;
                        }
                        if ui.button("Cancel").clicked() {
                            self.show_modal = false;
                            self.dialog_dismissals += 1;
                        }
                        if ui.button("Confirm action").clicked() {
                            self.show_modal = false;
                            self.dialog_confirmed = true;
                        }
                    });
                });
            }
        });

        if self.show_window {
            egui::Window::new("Tools")
                .default_pos([420.0, 260.0])
                .show(ui.ctx(), |ui| {
                    if ui.button("Window action").clicked() {
                        self.window_clicks += 1;
                    }
                    ui.label(format!("Window clicked {} times", self.window_clicks));
                });
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!(
        "egui-web-accesskit-demo is browser-only (wasm32-unknown-unknown). \
         Run it with `trunk serve` or build it with `trunk build` in examples/demo."
    );
    std::process::exit(1);
}

/// Reloads the page with the bridge enabled or disabled. egui keeps one plugin per type, so a
/// mounted bridge cannot be re-added in place; a reload is the reliable way to switch it.
#[cfg(target_arch = "wasm32")]
fn toggle_mirror_location(mirror_on: bool) {
    if let Some(window) = web_sys::window() {
        let search = if mirror_on { "" } else { "?bridge=off" };
        let _ = window.location().set_search(search);
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    use wasm_bindgen::JsCast as _;

    wasm_bindgen_futures::spawn_local(async {
        let window = web_sys::window().expect("no window");
        let document = window.document().expect("no document");
        let canvas = document
            .get_element_by_id("the_canvas_id")
            .expect("missing #the_canvas_id canvas")
            .dyn_into::<web_sys::HtmlCanvasElement>()
            .expect("#the_canvas_id is not an HtmlCanvasElement");

        let search = window.location().search().unwrap_or_default();
        let shadow_mode = search.contains("shadow=1");
        let lazy_mode = search.contains("lazy=1");
        let teardown_mode = search.contains("teardown=1");
        let mirror_on = !search.contains("bridge=off");
        let show_window = search.contains("window=1");
        let fuzz = search.contains("fuzz=1");
        let dismiss = search.contains("dismiss=1");
        let lost_focus = if search.contains("lost=next") {
            LostFocus::NextControl
        } else if search.contains("lost=body") {
            LostFocus::Body
        } else {
            LostFocus::Root
        };
        let config = WebAccessKitConfig::new("the_canvas_id")
            .with_lazy(lazy_mode)
            .with_lost_focus(lost_focus);

        let plugin = if shadow_mode {
            canvas.remove();
            let host = document.create_element("div").expect("shadow host");
            let _ = host.set_attribute("id", "shadow-host");
            let _ = host.set_attribute("style", "width: 100%; height: 100%;");
            document
                .body()
                .expect("no document body")
                .append_child(&host)
                .expect("append shadow host");
            let shadow = host
                .attach_shadow(&web_sys::ShadowRootInit::new(web_sys::ShadowRootMode::Open))
                .expect("attach shadow root");
            let _ = canvas.set_attribute("style", "width: 100%; height: 100%; display: block;");
            shadow
                .append_child(&canvas)
                .expect("append canvas to shadow root");
            WebAccessKitPlugin::from_canvas_with_config(canvas.clone(), config)
        } else {
            WebAccessKitPlugin::with_config(config)
        };

        let web_options = eframe::WebOptions::default();
        eframe::WebRunner::new()
            .start(
                canvas,
                web_options,
                Box::new(move |cc| {
                    if mirror_on {
                        cc.egui_ctx.add_plugin(plugin);
                    }
                    if dismiss {
                        return Ok(Box::new(DismissApp {
                            in_modal: search.contains("modal=1"),
                            ..DismissApp::default()
                        }));
                    }
                    let mut app = DemoApp {
                        mirror_on,
                        show_window,
                        fuzz,
                        ..DemoApp::default()
                    };
                    if teardown_mode {
                        app.teardown_frames = Some(3);
                    }
                    Ok(Box::new(app))
                }),
            )
            .await
            .expect("failed to start eframe");
    });
}

/// `?dismiss=1`: controls that remove or disable themselves when activated, among others, for the
/// end-to-end tests of where focus goes then (`?lost=next` / `?lost=body` pick the policy, and
/// `&modal=1` puts the controls in a modal dialog).
#[cfg(target_arch = "wasm32")]
#[derive(Default)]
struct DismissApp {
    in_modal: bool,
    dismissed: bool,
    disabled: bool,
    presses: u32,
    note: String,
}

#[cfg(target_arch = "wasm32")]
impl eframe::App for DismissApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        if self.in_modal {
            egui::CentralPanel::default().show(ui, |ui| ui.label("Behind the dialog"));
            egui::Modal::new(ui.make_persistent_id("dismiss_modal")).show(ui.ctx(), |ui| {
                let dialog_id = ui.response().id;
                ui.ctx().accesskit_node_builder(dialog_id, |node| {
                    node.set_role(egui::accesskit::Role::Dialog);
                    node.set_label("Dismiss dialog");
                    node.set_modal();
                });
                self.controls(ui);
            });
        } else {
            egui::CentralPanel::default().show(ui, |ui| self.controls(ui));
        }
    }
}

#[cfg(target_arch = "wasm32")]
impl DismissApp {
    fn controls(&mut self, ui: &mut egui::Ui) {
        if ui.button("Before").clicked() {
            self.presses += 1;
        }
        // Its own id scope, so the controls after it keep their ids once it is gone.
        if !self.dismissed
            && ui
                .push_id("dismiss", |ui| ui.button("Dismiss"))
                .inner
                .clicked()
        {
            self.dismissed = true;
        }
        if ui.button("After").clicked() {
            self.presses += 1;
        }
        if ui
            .add_enabled(!self.disabled, egui::Button::new("Disable me"))
            .clicked()
        {
            self.disabled = true;
        }
        if ui.button("Last").clicked() {
            self.presses += 1;
        }
        ui.label(format!("Pressed {} times", self.presses));
        ui.text_edit_singleline(&mut self.note);
    }
}

/// `?fuzz=1`: a deterministic random UI for a step number, so the end-to-end suite can check
/// that a page stepped through many UI changes mirrors the same DOM as one loaded straight at
/// the last step. The step is read from `#step=N` (changed in place) or `?step=N` (fresh load).
#[cfg(target_arch = "wasm32")]
mod fuzz {
    use eframe::egui::{self, accesskit::Role};

    /// Widget slots; each one's parent, kind, role and visibility depend only on `(slot, step)`.
    const SLOTS: u64 = 36;

    const CONTAINER_ROLES: [Option<Role>; 9] = [
        None,
        Some(Role::Group),
        Some(Role::ListBox),
        Some(Role::TabList),
        Some(Role::Menu),
        Some(Role::Grid),
        Some(Role::Row),
        Some(Role::Tree),
        Some(Role::List),
    ];

    const ITEM_ROLES: [Option<Role>; 7] = [
        None,
        Some(Role::Tab),
        Some(Role::ListBoxOption),
        Some(Role::MenuItem),
        Some(Role::Cell),
        Some(Role::TreeItem),
        Some(Role::ListItem),
    ];

    /// SplitMix64-style mixing: a stable pseudo-random value for `(a, b)`.
    fn mix(a: u64, b: u64) -> u64 {
        let mut z = a ^ b.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn step() -> u64 {
        let location = web_sys::window().map(|w| w.location());
        let read = |s: String| {
            s.split(['#', '?', '&'])
                .find_map(|part| part.strip_prefix("step="))
                .and_then(|v| v.parse().ok())
        };
        let hash = location.as_ref().and_then(|l| l.hash().ok());
        let search = location.as_ref().and_then(|l| l.search().ok());
        hash.and_then(read)
            .or_else(|| search.and_then(read))
            .unwrap_or(0)
    }

    pub fn show(ui: &mut egui::Ui) {
        let step = step();
        ui.label(format!("Fuzz step {step}"));
        children(ui, None, step);
    }

    fn parent(slot: u64, step: u64) -> Option<u64> {
        // Re-parent every few steps; a parent always has a lower slot, so there are no cycles.
        (slot > 0 && !mix(slot, step / 7).is_multiple_of(3))
            .then(|| mix(slot + 100, step / 7) % slot)
    }

    fn visible(slot: u64, step: u64) -> bool {
        !mix(slot + 200, step / (2 + slot % 5)).is_multiple_of(4)
    }

    fn children(ui: &mut egui::Ui, of: Option<u64>, step: u64) {
        for slot in 0..SLOTS {
            if parent(slot, step) == of && visible(slot, step) {
                widget(ui, slot, step);
            }
        }
    }

    fn widget(ui: &mut egui::Ui, slot: u64, step: u64) {
        let kind = mix(slot + 300, step / 11) % 14;
        let role_pick = mix(slot + 400, step / 5);
        let flag = (step / 3 + slot).is_multiple_of(2);
        let response = match kind {
            0 => ui.label(format!("Label {slot}")),
            1 => ui.button(format!("Button {slot}")),
            2 => {
                let mut checked = flag;
                ui.checkbox(&mut checked, format!("Check {slot}"))
            }
            3 => ui.heading(format!("Heading {slot}")),
            // A new tab, so activating a link never navigates the page under test away.
            4 => ui.add(
                egui::Hyperlink::from_label_and_url(
                    format!("Link {slot}"),
                    format!("https://example.com/{slot}"),
                )
                .open_in_new_tab(true),
            ),
            5 => ui.selectable_label(flag, format!("Select {slot}")),
            6 => ui.radio(flag, format!("Radio {slot}")),
            9 => {
                let mut text = format!("text {}", step % 5);
                ui.text_edit_singleline(&mut text)
            }
            10 => {
                let mut secret = "*".repeat((step % 4) as usize);
                ui.add(egui::TextEdit::singleline(&mut secret).password(true))
            }
            11 => {
                let mut value = (step % 10) as f32;
                ui.add(egui::Slider::new(&mut value, 0.0..=10.0).text(format!("Slider {slot}")))
            }
            12 => {
                egui::CollapsingHeader::new(format!("Section {slot}"))
                    .id_salt(("fuzz-section", slot))
                    .default_open(true)
                    .show(ui, |ui| children(ui, Some(slot), step));
                return;
            }
            13 => {
                let mut selected = (step % 3) as usize;
                egui::ComboBox::from_id_salt(("fuzz-combo", slot)).show_index(
                    ui,
                    &mut selected,
                    3,
                    |i| ["A", "B", "C"][i],
                )
            }
            _ => {
                let role = CONTAINER_ROLES[(role_pick % 9) as usize];
                let horizontal = kind == 8;
                ui.scope_builder(egui::UiBuilder::new().id_salt(("fuzz", slot)), |ui| {
                    if let Some(role) = role {
                        ui.ctx()
                            .accesskit_node_builder(ui.unique_id(), |node| node.set_role(role));
                    }
                    ui.label(format!("Container {slot}"));
                    if horizontal {
                        ui.horizontal(|ui| children(ui, Some(slot), step));
                    } else {
                        children(ui, Some(slot), step);
                    }
                });
                return;
            }
        };
        if let Some(role) = ITEM_ROLES[(role_pick % 7) as usize] {
            ui.ctx()
                .accesskit_node_builder(response.id, |node| node.set_role(role));
        }
    }
}
