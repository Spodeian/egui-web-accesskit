use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;
use web_sys::{
    AddEventListenerOptions, Document, Element, Event, FocusOptions, HtmlCanvasElement,
    HtmlElement, HtmlInputElement, HtmlTextAreaElement, InputEvent, IntersectionObserver,
    IntersectionObserverEntry, IntersectionObserverInit, KeyboardEvent, ResizeObserver, ShadowRoot,
    Window,
};

use crate::LostFocus;
use crate::attrs::{
    InteractionKind, attribute_changes, disclosure, dom_attributes, dom_element_id, is_stepper,
    natively_focusable, text_content,
};
use crate::focus::{FocusAction, FocusAt, FocusEnv, FocusMachine};
use crate::mapper::{
    DomNodeSpec, DomTag, TreeBridge, TreeDelta, click_action, decrement_action, focus_action,
    increment_action, replace_selected_text_action, scroll_action, scroll_into_view_action,
    set_numeric_value_action, set_value_action,
};
use egui::accesskit::{Action, ActionRequest, NodeId, Rect, Toggled};

pub(crate) enum PendingDomEvent {
    Action(ActionRequest),
    KeyPress(egui::Key),
    SetValue {
        target_node: NodeId,
        value: String,
    },
    ReplaceRange {
        target_node: NodeId,
        anchor_utf16: usize,
        focus_utf16: usize,
        text: String,
    },
    TextSelection {
        target_node: NodeId,
        anchor_utf16: usize,
        focus_utf16: usize,
    },
    /// DOM focus moved onto a mirrored node; the drain decides whether egui should follow.
    DomFocus(NodeId),
    /// The lazy activation control was used. `button_focused` is captured when the event
    /// fires: by the time the queue is drained, focus may have moved on (eframe can move it to
    /// the canvas), and focus must still be brought into the mirror.
    Activate {
        button_focused: bool,
    },
}

impl PendingDomEvent {
    fn target_node(&self) -> Option<NodeId> {
        match self {
            Self::Action(req) => Some(req.target_node),
            Self::KeyPress(_) | Self::Activate { .. } => None,
            Self::DomFocus(node) => Some(*node),
            Self::SetValue { target_node, .. }
            | Self::ReplaceRange { target_node, .. }
            | Self::TextSelection { target_node, .. } => Some(*target_node),
        }
    }

    fn is_text_mutation(&self) -> bool {
        match self {
            Self::SetValue { .. } | Self::ReplaceRange { .. } => true,
            Self::Action(req) => {
                matches!(req.action, Action::SetValue | Action::ReplaceSelectedText)
            }
            Self::KeyPress(_)
            | Self::TextSelection { .. }
            | Self::DomFocus(_)
            | Self::Activate { .. } => false,
        }
    }

    fn targets_text_state(&self, node: NodeId) -> bool {
        if self.target_node() != Some(node) {
            return false;
        }
        match self {
            Self::SetValue { .. } | Self::ReplaceRange { .. } | Self::TextSelection { .. } => true,
            Self::Action(req) => matches!(
                req.action,
                Action::SetValue | Action::ReplaceSelectedText | Action::SetTextSelection
            ),
            Self::KeyPress(_) | Self::DomFocus(_) | Self::Activate { .. } => false,
        }
    }
}

pub(crate) type ActionQueue = Arc<Mutex<Vec<PendingDomEvent>>>;

/// A password field's DOM state just before an edit, used to forward that edit to egui.
#[derive(Clone, Default)]
struct PasswordBefore {
    /// The (masked) DOM value.
    value: String,
    /// The DOM selection `(start, end)` in UTF-16 units, captured on `beforeinput`.
    selection: Option<(usize, usize)>,
    /// `beforeinput`'s `data` for insertions, used to cross-check the inserted text.
    data: Option<String>,
}

impl PasswordBefore {
    /// A baseline value with no edit in progress.
    fn value(value: String) -> Self {
        Self {
            value,
            ..Self::default()
        }
    }
}
type RepaintWakeup = Rc<RefCell<Option<Box<dyn Fn()>>>>;
type ActivateCallback = Box<dyn FnMut()>;

thread_local! {
    static BRIDGES: RefCell<HashMap<u64, WebDomBridge>> = RefCell::new(HashMap::new());
    static PENDING_CANVASES: RefCell<HashMap<u64, HtmlCanvasElement>> = RefCell::new(HashMap::new());
}

pub(crate) fn stash_pending_canvas(id: u64, canvas: HtmlCanvasElement) {
    PENDING_CANVASES.with(|pending| {
        pending.borrow_mut().insert(id, canvas);
    });
}

pub(crate) fn insert_bridge(id: u64, bridge: WebDomBridge) {
    BRIDGES.with(|bridges| {
        bridges.borrow_mut().insert(id, bridge);
    });
}

pub(crate) fn with_bridge_mut<R>(id: u64, f: impl FnOnce(&mut WebDomBridge) -> R) -> Option<R> {
    BRIDGES.with(|bridges| bridges.borrow_mut().get_mut(&id).map(f))
}

pub(crate) fn try_with_bridge_mut<R>(id: u64, f: impl FnOnce(&mut WebDomBridge) -> R) -> Option<R> {
    BRIDGES.with(|bridges| {
        let Ok(mut map) = bridges.try_borrow_mut() else {
            return None;
        };
        map.get_mut(&id).map(f)
    })
}

/// [`crate::WebAccessKitPlugin::activate`], called from application code outside the hooks.
pub(crate) fn activate_bridge(id: u64) {
    let cb = try_with_bridge_mut(id, |bridge| {
        let button_focused = bridge.activate_button.as_ref().is_some_and(|btn| {
            active_element_for(bridge.container.as_ref(), &bridge.document).as_ref() == Some(btn)
        });
        bridge.take_activation(false, button_focused)
    })
    .flatten();
    if let Some(mut cb) = cb {
        cb();
    }
}

pub(crate) fn install_viewport_listeners(id: u64) {
    with_bridge_mut(id, |bridge| bridge.install_viewport_listeners(id));
}

pub(crate) fn drain_pending_events(
    id: u64,
    ctx: &egui::Context,
    queue: &ActionQueue,
    out: &mut Vec<egui::Event>,
) {
    let drained = {
        let Ok(mut pending) = queue.lock() else {
            return;
        };
        if pending.is_empty() {
            return;
        }
        pending.drain(..).collect::<Vec<_>>()
    };

    let (deferred, activate) = with_bridge_mut(id, |bridge| {
        bridge.dom_action_in_flight = true;
        let current_focus = bridge.tree.focused_id();
        let mut focus_requested = HashSet::new();
        let mut deferred = Vec::new();
        let mut activate = None;

        for event in drained {
            if !deferred.is_empty() {
                deferred.push(event);
                continue;
            }
            match event {
                PendingDomEvent::Action(req) => {
                    if req.action == Action::Focus {
                        focus_requested.insert(req.target_node);
                    }
                    if req.action == Action::Click
                        && bridge
                            .tree
                            .spec(req.target_node)
                            .is_some_and(|s| s.tag == DomTag::Input)
                    {
                        // The browser toggles `checked` natively; resync after egui handles the
                        // click in case it keeps the old state (e.g. indeterminate checkboxes).
                        bridge.pending_reconcile.insert(req.target_node);
                    }
                    out.push(egui::Event::AccessKitActionRequest(req));
                }
                PendingDomEvent::DomFocus(node) => {
                    let Some(spec) = bridge.tree.spec(node) else {
                        continue;
                    };
                    if InteractionKind::from_spec(spec) == InteractionKind::Text
                        && supports_dom_selection(spec)
                    {
                        // egui moves its cursor to the end when it gains focus; keep the
                        // selection the user or browser made in the DOM instead.
                        bridge
                            .focus_owned_selection
                            .insert(node, FOCUS_SELECTION_UPDATES);
                    }
                    if spec.focusable && !spec.disabled && Some(node) != bridge.tree.root_id() {
                        focus_requested.insert(node);
                        out.push(egui::Event::AccessKitActionRequest(focus_action(node)));
                        out.push(egui::Event::AccessKitActionRequest(
                            scroll_into_view_action(node),
                        ));
                    }
                }
                PendingDomEvent::Activate { button_focused } => {
                    activate = bridge.take_activation(true, button_focused);
                }
                PendingDomEvent::KeyPress(key) => {
                    out.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                    out.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: false,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                PendingDomEvent::SetValue { target_node, value } => {
                    if bridge.tree.supports_text_edit_actions(target_node) {
                        bridge.pending_reconcile.insert(target_node);
                        out.push(egui::Event::AccessKitActionRequest(set_value_action(
                            target_node,
                            value,
                        )));
                    } else if should_defer_for_focus(
                        bridge,
                        current_focus,
                        target_node,
                        &mut focus_requested,
                        out,
                    ) {
                        deferred.push(PendingDomEvent::SetValue { target_node, value });
                    } else {
                        bridge.pending_reconcile.insert(target_node);
                        out.extend(TreeBridge::fallback_set_value_events(value));
                    }
                }
                PendingDomEvent::ReplaceRange {
                    target_node,
                    anchor_utf16,
                    focus_utf16,
                    text,
                } => {
                    if bridge.tree.supports_text_edit_actions(target_node) {
                        if let Some(req) = bridge.tree.set_text_selection_action(
                            target_node,
                            anchor_utf16,
                            focus_utf16,
                        ) {
                            out.push(egui::Event::AccessKitActionRequest(req));
                        }
                        bridge.pending_reconcile.insert(target_node);
                        out.push(egui::Event::AccessKitActionRequest(
                            replace_selected_text_action(target_node, text),
                        ));
                    } else if should_defer_for_focus(
                        bridge,
                        current_focus,
                        target_node,
                        &mut focus_requested,
                        out,
                    ) {
                        deferred.push(PendingDomEvent::ReplaceRange {
                            target_node,
                            anchor_utf16,
                            focus_utf16,
                            text,
                        });
                    } else {
                        bridge.pending_reconcile.insert(target_node);
                        out.extend(bridge.tree.fallback_replace_range_events(
                            target_node,
                            anchor_utf16,
                            focus_utf16,
                            text,
                        ));
                    }
                }
                PendingDomEvent::TextSelection {
                    target_node,
                    anchor_utf16,
                    focus_utf16,
                } => {
                    if !bridge.tree.supports_text_edit_actions(target_node)
                        && should_defer_for_focus(
                            bridge,
                            current_focus,
                            target_node,
                            &mut focus_requested,
                            out,
                        )
                    {
                        deferred.push(PendingDomEvent::TextSelection {
                            target_node,
                            anchor_utf16,
                            focus_utf16,
                        });
                    } else if let Some(req) = bridge.tree.set_text_selection_action(
                        target_node,
                        anchor_utf16,
                        focus_utf16,
                    ) {
                        out.push(egui::Event::AccessKitActionRequest(req));
                    }
                }
            }
        }

        if deferred.is_empty() {
            bridge.deferred_focus_target = None;
        }
        (deferred, activate)
    })
    .unwrap_or_default();
    // Outside the bridge borrow: this enables AccessKit and requests a repaint.
    if let Some(mut activate) = activate {
        activate();
    }

    if !deferred.is_empty() {
        if let Ok(mut pending) = queue.lock() {
            let tail = pending.split_off(0);
            pending.extend(deferred);
            pending.extend(tail);
        }
        ctx.request_repaint();
    }
}

fn should_defer_for_focus(
    bridge: &mut WebDomBridge,
    current_focus: Option<NodeId>,
    target_node: NodeId,
    focus_requested: &mut HashSet<NodeId>,
    out: &mut Vec<egui::Event>,
) -> bool {
    if current_focus == Some(target_node) {
        return false;
    }
    let can_focus = bridge
        .tree
        .spec(target_node)
        .is_some_and(|s| s.focusable && !s.disabled);
    if !can_focus || bridge.deferred_focus_target == Some(target_node) {
        return false;
    }
    bridge.deferred_focus_target = Some(target_node);
    if focus_requested.insert(target_node) {
        out.push(egui::Event::AccessKitActionRequest(focus_action(
            target_node,
        )));
        out.push(egui::Event::AccessKitActionRequest(
            scroll_into_view_action(target_node),
        ));
    }
    true
}

pub(crate) fn has_dom_focus(id: u64) -> bool {
    BRIDGES.with(|bridges| {
        bridges
            .borrow()
            .get(&id)
            .is_some_and(WebDomBridge::has_dom_focus)
    })
}

pub(crate) fn remove_bridge(id: u64) {
    PENDING_CANVASES.with(|pending| {
        pending.borrow_mut().remove(&id);
    });
    let bridge = BRIDGES.with(|bridges| bridges.borrow_mut().remove(&id));
    if let Some(mut bridge) = bridge {
        bridge.destroy();
    }
}

struct AttachedListener {
    target: web_sys::EventTarget,
    event_type: &'static str,
    capture: bool,
    closure: Closure<dyn FnMut(Event)>,
}

impl Drop for AttachedListener {
    fn drop(&mut self) {
        let _ = self.target.remove_event_listener_with_callback_and_bool(
            self.event_type,
            self.closure.as_ref().unchecked_ref(),
            self.capture,
        );
    }
}

struct ActiveResizeObserver {
    observers: Vec<ResizeObserver>,
    style_observer: Option<web_sys::MutationObserver>,
    _closure: Closure<dyn FnMut()>,
}

impl Drop for ActiveResizeObserver {
    fn drop(&mut self) {
        for observer in &self.observers {
            observer.disconnect();
        }
        if let Some(observer) = &self.style_observer {
            observer.disconnect();
        }
    }
}

/// Notices the canvas moving without resizing (a host margin or sibling change), which fires no
/// resize, scroll or ResizeObserver event. The observer's root margin shrinks the viewport to
/// the canvas's own rectangle, so any move changes the intersection ratio. It is re-armed after
/// every viewport sync.
struct MoveObserver {
    state: Rc<MoveState>,
    closure: Closure<dyn FnMut(js_sys::Array, IntersectionObserver)>,
}

struct MoveState {
    current: RefCell<Option<IntersectionObserver>>,
    /// The ratio the canvas had when the observer was armed (below 1 when an ancestor clips it).
    threshold: Cell<f64>,
    first: Cell<bool>,
    /// The canvas's bounding rect when the observer was armed.
    armed_rect: Cell<Option<(f64, f64, f64, f64)>>,
}

impl Drop for MoveObserver {
    fn drop(&mut self) {
        if let Some(observer) = self.state.current.borrow_mut().take() {
            observer.disconnect();
        }
    }
}

pub(crate) struct WebDomBridge {
    bridge_id: u64,
    window: Window,
    document: Document,
    canvas: Option<Element>,
    container: Element,
    activated: bool,
    activate_button: Option<Element>,
    activate_cb: Option<ActivateCallback>,
    tree: TreeBridge,
    elements: HashMap<NodeId, Element>,
    hoisted_children: HashMap<NodeId, Vec<NodeId>>,
    viewport_listeners: Vec<AttachedListener>,
    resize_observer: Option<ActiveResizeObserver>,
    move_observer: Option<MoveObserver>,
    modal_nodes: HashSet<NodeId>,
    modal_dirty: bool,
    /// Focus decisions for keyboard-opened dialogs and lazy activation.
    focus_machine: FocusMachine,
    lost_focus: LostFocus,
    inert_elements: Vec<Element>,
    queue: ActionQueue,
    repaint_wakeup: RepaintWakeup,
    syncing_focus: Rc<Cell<bool>>,
    syncing_selection: Rc<Cell<bool>>,
    dom_owned_selection: Rc<RefCell<HashSet<NodeId>>>,
    /// Text fields that just took DOM focus, with the updates left before the flag expires.
    /// Their DOM selection wins over egui's focus-gain cursor reset, which lands one or two
    /// updates later depending on the egui version; the expiry stops a stale flag from
    /// overriding a later egui-driven selection change.
    focus_owned_selection: HashMap<NodeId, u8>,
    /// Elements given a temporary `tabindex="-1"` so a dialog or the root region can hold focus.
    /// Some element carries `data-ak-placeholder` (a temporary `tabindex="-1"`), so the next
    /// idle update must check whether to release it.
    placeholder_marked: Rc<Cell<bool>>,
    composing_nodes: Rc<RefCell<HashSet<NodeId>>>,
    password_prev: Rc<RefCell<HashMap<NodeId, PasswordBefore>>>,
    pending_reconcile: HashSet<NodeId>,
    dom_action_in_flight: bool,
    deferred_focus_target: Option<NodeId>,
    /// Set by scroll / resize listeners without borrowing the bridge, so a realign they could
    /// not run themselves still happens on the next update.
    viewport_dirty: Rc<Cell<bool>>,
    last_dpr: f64,
    last_buf_size: (u32, u32),
    last_canvas_rect: Option<(f64, f64, f64, f64)>,
    last_scale: Option<(f64, f64)>,
    /// The overlay's `left`, `top` and transform scale as last written, after correcting for
    /// an ancestor's zoom, transform or containing block.
    overlay_written: Option<[f64; 4]>,
    bounds_buf: String,
}

impl WebDomBridge {
    pub(crate) fn mount(
        id: u64,
        canvas_id: &str,
        lazy: bool,
        lost_focus: LostFocus,
        queue: ActionQueue,
        wakeup: Box<dyn Fn()>,
        activate: ActivateCallback,
    ) -> Option<Self> {
        let window = web_sys::window()?;
        let document = window.document()?;

        let pending_canvas = PENDING_CANVASES.with(|pending| pending.borrow_mut().remove(&id));
        let canvas = pending_canvas.map(Element::from).or_else(|| {
            if canvas_id.is_empty() {
                document.query_selector("canvas").ok().flatten()
            } else {
                document
                    .get_element_by_id(canvas_id)
                    .or_else(|| document.query_selector("canvas").ok().flatten())
            }
        });

        let container = document.create_element("div").ok()?;
        let container_label = canvas
            .as_ref()
            .and_then(|c| c.get_attribute("aria-label"))
            .filter(|s| !s.is_empty());
        let _ = container.set_attribute("data-egui-accesskit", "true");
        let _ = container.set_attribute("role", "application");
        let _ = container.set_attribute(
            "aria-label",
            container_label.as_deref().unwrap_or("Application"),
        );
        if let Some(html) = container.dyn_ref::<HtmlElement>() {
            let style = html.style();
            let _ = style.set_property("position", "fixed");
            let _ = style.set_property("opacity", "0");
            let _ = style.set_property("pointer-events", "none");
            let _ = style.set_property("z-index", "1");
            // Mirrored bounds are in egui's physical pixels; one `transform` on the overlay
            // maps them to CSS pixels, so a zoom or resize rewrites one style, not every node.
            let _ = style.set_property("transform-origin", "0 0");
            if canvas.is_some() {
                let _ = style.set_property("overflow", "hidden");
                let _ = style.set_property("contain", "strict");
            } else {
                let _ = style.set_property("left", "0px");
                let _ = style.set_property("top", "0px");
                let _ = style.set_property("width", "100%");
                let _ = style.set_property("height", "100%");
                let _ = style.set_property("contain", "layout style");
            }
        }

        let mounted = if let Some(parent) = canvas.as_ref().and_then(|c| c.parent_node()) {
            parent.append_child(&container).is_ok()
        } else if let Some(body) = document.body() {
            body.append_child(&container).is_ok()
        } else {
            false
        };

        if !mounted {
            return None;
        }

        let activate_button = if lazy {
            let btn = document.create_element("button").ok()?;
            let _ = btn.set_attribute("type", "button");
            let _ = btn.set_attribute("data-egui-accesskit-activate", "true");
            let _ = btn.set_attribute("aria-label", "Enable screen reader accessibility");
            btn.set_text_content(Some("Enable screen reader accessibility"));
            if let Some(html) = btn.dyn_ref::<HtmlElement>() {
                let style = html.style();
                let _ = style.set_property("position", "absolute");
                let _ = style.set_property("left", "0px");
                let _ = style.set_property("top", "0px");
                let _ = style.set_property("width", "1px");
                let _ = style.set_property("height", "1px");
                let _ = style.set_property("margin", "0");
                let _ = style.set_property("padding", "0");
                let _ = style.set_property("border", "0");
                let _ = style.set_property("pointer-events", "none");
            }
            let _ = container.append_child(&btn);
            Some(btn)
        } else {
            None
        };

        let mut bridge = Self {
            bridge_id: id,
            window,
            document,
            canvas,
            container,
            activated: !lazy,
            activate_button,
            activate_cb: lazy.then_some(activate),
            tree: TreeBridge::new(),
            elements: HashMap::new(),
            hoisted_children: HashMap::new(),
            viewport_listeners: Vec::new(),
            resize_observer: None,
            move_observer: None,
            modal_nodes: HashSet::new(),
            modal_dirty: false,
            focus_machine: FocusMachine::default(),
            lost_focus,
            inert_elements: Vec::new(),
            queue,
            repaint_wakeup: Rc::new(RefCell::new(Some(wakeup))),
            syncing_focus: Rc::new(Cell::new(false)),
            syncing_selection: Rc::new(Cell::new(false)),
            dom_owned_selection: Rc::new(RefCell::new(HashSet::new())),
            focus_owned_selection: HashMap::new(),
            placeholder_marked: Rc::new(Cell::new(false)),
            composing_nodes: Rc::new(RefCell::new(HashSet::new())),
            password_prev: Rc::new(RefCell::new(HashMap::new())),
            pending_reconcile: HashSet::new(),
            dom_action_in_flight: false,
            deferred_focus_target: None,
            viewport_dirty: Rc::new(Cell::new(true)),
            last_dpr: 0.0,
            last_buf_size: (0, 0),
            last_canvas_rect: None,
            last_scale: None,
            overlay_written: None,
            bounds_buf: String::with_capacity(32),
        };
        if bridge.activated {
            bridge.sync_viewport();
        }
        Some(bridge)
    }

    fn take_activation(
        &mut self,
        from_dom: bool,
        button_focused: bool,
    ) -> Option<ActivateCallback> {
        if let Some(btn) = self.activate_button.take() {
            // A keyboard user was on the button: bring focus into the mirror once it is built,
            // wherever focus went meanwhile (the body, or eframe's canvas).
            if button_focused {
                self.focus_machine.activation_button_removed();
            }
            btn.remove();
        }
        if self.activated {
            return None;
        }
        self.activated = true;
        self.viewport_dirty.set(true);
        if from_dom {
            self.dom_action_in_flight = true;
        }
        self.activate_cb.take()
    }

    fn install_viewport_listeners(&mut self, id: u64) {
        self.viewport_listeners.clear();
        self.resize_observer = None;
        self.move_observer = None;

        // Viewport listeners mark the viewport dirty without borrowing the bridge, then try to
        // realign right away; if the bridge is busy, the next update realigns instead.
        let realign = {
            let dirty = Rc::clone(&self.viewport_dirty);
            move || {
                dirty.set(true);
                try_with_bridge_mut(id, Self::realign_viewport);
            }
        };
        let window_target: web_sys::EventTarget = self.window.clone().into();
        let on_scroll = realign.clone();
        if let Some(l) =
            add_listener_with_options(&window_target, "scroll", true, true, move |_| on_scroll())
        {
            self.viewport_listeners.push(l);
        }
        let on_resize = realign.clone();
        if let Some(l) =
            add_listener_with_options(&window_target, "resize", false, true, move |_| on_resize())
        {
            self.viewport_listeners.push(l);
        }

        if let Some(canvas) = &self.canvas {
            let closure = Closure::wrap(Box::new(realign) as Box<dyn FnMut()>);
            if let Ok(observer) = ResizeObserver::new(closure.as_ref().unchecked_ref()) {
                observer.observe(canvas);
                // Content inserted or removed above the canvas moves it without resizing it;
                // that usually resizes the document, so watch that too.
                if let Some(root) = self.document.document_element() {
                    observer.observe(&root);
                }
                let mut observers = vec![observer];
                // Padding or a border moves the content box without resizing it under
                // `box-sizing: content-box`, but it still resizes the border box.
                if let Ok(border) = ResizeObserver::new(closure.as_ref().unchecked_ref()) {
                    let options = web_sys::ResizeObserverOptions::new();
                    options.set_box(web_sys::ResizeObserverBoxOptions::BorderBox);
                    border.observe_with_options(canvas, &options);
                    observers.push(border);
                }
                // Moving padding or border from one side to the other moves the content box
                // without resizing or moving either box. shortcut: catches changes to the
                // canvas's own `style` or `class` only, not an ancestor rule that does the same.
                let style_observer =
                    web_sys::MutationObserver::new(closure.as_ref().unchecked_ref())
                        .ok()
                        .filter(|observer| {
                            let options = web_sys::MutationObserverInit::new();
                            options.set_attributes(true);
                            let filter = js_sys::Array::of2(&"style".into(), &"class".into());
                            options.set_attribute_filter(&filter);
                            observer.observe_with_options(canvas, &options).is_ok()
                        });
                self.resize_observer = Some(ActiveResizeObserver {
                    observers,
                    style_observer,
                    _closure: closure,
                });
            }

            let state = Rc::new(MoveState {
                current: RefCell::new(None),
                threshold: Cell::new(1.0),
                first: Cell::new(true),
                armed_rect: Cell::new(None),
            });
            let callback_state = Rc::clone(&state);
            let dirty = Rc::clone(&self.viewport_dirty);
            let closure = Closure::wrap(Box::new(
                move |entries: js_sys::Array, observer: IntersectionObserver| {
                    let state = &callback_state;
                    // A disconnected observer can still deliver a queued callback.
                    let current = state
                        .current
                        .borrow()
                        .as_ref()
                        .is_some_and(|c| js_sys::Object::is(c, &observer));
                    let entry = entries
                        .get(entries.length().saturating_sub(1))
                        .dyn_into::<IntersectionObserverEntry>();
                    let (true, Ok(entry)) = (current, entry) else {
                        return;
                    };
                    let ratio = entry.intersection_ratio();
                    let first = state.first.replace(false);
                    if (ratio - state.threshold.get()).abs() < 1e-5 {
                        return;
                    }
                    if first {
                        // Armed while partly clipped: re-arm at the ratio it really has. A
                        // hidden canvas is left to the scroll and resize listeners.
                        if ratio <= 0.0 {
                            return;
                        }
                        state.threshold.set(ratio);
                    }
                    dirty.set(true);
                    try_with_bridge_mut(id, Self::realign_viewport);
                },
            )
                as Box<dyn FnMut(js_sys::Array, IntersectionObserver)>);
            self.move_observer = Some(MoveObserver { state, closure });
        }

        // The container listeners below never borrow the bridge: they read what they need from
        // the element (`data-ak-kind`, `type`, `readonly`) and shared state, and queue events.
        // Decisions that need the tree are made when the queue is drained.
        let container_target: web_sys::EventTarget = self.container.clone().into();

        // 1. Focus (capture phase because focus does not bubble).
        let syncing_focus = Rc::clone(&self.syncing_focus);
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        let passwords = Rc::clone(&self.password_prev);
        if let Some(l) =
            add_listener_with_options(&container_target, "focus", true, true, move |event| {
                if syncing_focus.get() {
                    return;
                }
                let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                    return;
                };
                if target.has_attribute("data-egui-accesskit-activate") {
                    push_events(
                        &queue,
                        &wakeup,
                        [PendingDomEvent::Activate {
                            button_focused: true,
                        }],
                    );
                    return;
                }
                let Some(node_id) = parse_node_id(&target) else {
                    return;
                };
                if element_is_editable_text(&target)
                    && element_is_password(&target)
                    && let Some(value) = read_text_value(&target)
                {
                    passwords
                        .borrow_mut()
                        .insert(node_id, PasswordBefore::value(value));
                }
                push_events(&queue, &wakeup, [PendingDomEvent::DomFocus(node_id)]);
            })
        {
            self.viewport_listeners.push(l);
        }

        // 2. Click delegation.
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        if let Some(l) = add_listener(&container_target, "click", move |event| {
            let Some(target) = event.target().and_then(|t| t.dyn_into::<Element>().ok()) else {
                return;
            };
            if target.has_attribute("data-egui-accesskit-activate") {
                event.prevent_default();
                event.stop_propagation();
                let button_focused = target
                    .owner_document()
                    .and_then(|doc| active_element_for(target.as_ref(), &doc))
                    .is_some_and(|active| active == target);
                push_events(
                    &queue,
                    &wakeup,
                    [PendingDomEvent::Activate { button_focused }],
                );
                return;
            }
            let Some(node_id) = parse_node_id(&target) else {
                return;
            };
            if element_kind(&target) != InteractionKind::Click {
                return;
            }
            if target.tag_name().eq_ignore_ascii_case("A") {
                event.prevent_default();
            }
            event.stop_propagation();
            push_action(&queue, &wakeup, click_action(node_id));
        }) {
            self.viewport_listeners.push(l);
        }

        // 3. BeforeInput delegation: snapshot a password field's value and selection, so the
        // `input` that follows can be forwarded as the exact edit instead of a value diff.
        let passwords = Rc::clone(&self.password_prev);
        if let Some(l) = add_listener_with_options(
            &container_target,
            "beforeinput",
            false,
            true,
            move |event| {
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                let input = event.dyn_ref::<InputEvent>();
                // Mid-composition values are not a baseline; compositionend commits from the last.
                if input.is_some_and(InputEvent::is_composing) {
                    return;
                }
                if element_is_editable_text(&target)
                    && element_is_password(&target)
                    && let Some(value) = read_text_value(&target)
                {
                    let selection = read_dom_selection(&target).map(|(a, f)| (a.min(f), a.max(f)));
                    let data = input
                        .filter(|ie| ie.input_type().starts_with("insert"))
                        .and_then(InputEvent::data);
                    passwords.borrow_mut().insert(
                        node_id,
                        PasswordBefore {
                            value,
                            selection,
                            data,
                        },
                    );
                }
            },
        ) {
            self.viewport_listeners.push(l);
        }

        // 4. CompositionStart delegation.
        let passwords = Rc::clone(&self.password_prev);
        let composing = Rc::clone(&self.composing_nodes);
        if let Some(l) = add_listener_with_options(
            &container_target,
            "compositionstart",
            false,
            true,
            move |event| {
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                if !element_is_editable_text(&target) {
                    return;
                }
                // The selection now is exactly what the composition will replace.
                if element_is_password(&target)
                    && let Some(value) = read_text_value(&target)
                {
                    let selection = read_dom_selection(&target).map(|(a, f)| (a.min(f), a.max(f)));
                    passwords.borrow_mut().insert(
                        node_id,
                        PasswordBefore {
                            value,
                            selection,
                            data: None,
                        },
                    );
                }
                composing.borrow_mut().insert(node_id);
                event.stop_propagation();
            },
        ) {
            self.viewport_listeners.push(l);
        }

        // 5. Input delegation (text + numeric sliders/spinbuttons).
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        let dom_owned = Rc::clone(&self.dom_owned_selection);
        let composing = Rc::clone(&self.composing_nodes);
        let passwords = Rc::clone(&self.password_prev);
        if let Some(l) =
            add_listener_with_options(&container_target, "input", false, true, move |event| {
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                if element_is_editable_text(&target) {
                    event.stop_propagation();
                    let is_composing = event
                        .dyn_ref::<InputEvent>()
                        .is_some_and(|ie| ie.is_composing());
                    if is_composing {
                        composing.borrow_mut().insert(node_id);
                        return;
                    }
                    composing.borrow_mut().remove(&node_id);
                    commit_from_dom(&target, node_id, &passwords, &dom_owned, &queue, &wakeup);
                } else if let InteractionKind::Numeric { .. } = element_kind(&target)
                    && let Some(val) = target
                        .dyn_ref::<HtmlInputElement>()
                        .and_then(|input| input.value().parse::<f64>().ok())
                {
                    event.stop_propagation();
                    push_action(&queue, &wakeup, set_numeric_value_action(node_id, val));
                }
            })
        {
            self.viewport_listeners.push(l);
        }

        // 6. CompositionEnd delegation.
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        let dom_owned = Rc::clone(&self.dom_owned_selection);
        let composing = Rc::clone(&self.composing_nodes);
        let passwords = Rc::clone(&self.password_prev);
        if let Some(l) = add_listener_with_options(
            &container_target,
            "compositionend",
            false,
            true,
            move |event| {
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                if element_is_editable_text(&target) {
                    event.stop_propagation();
                    composing.borrow_mut().remove(&node_id);
                    commit_from_dom(&target, node_id, &passwords, &dom_owned, &queue, &wakeup);
                }
            },
        ) {
            self.viewport_listeners.push(l);
        }

        // 7. Select delegation (capture catches non-bubbling synthetic events too).
        let syncing_selection = Rc::clone(&self.syncing_selection);
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        if let Some(l) =
            add_listener_with_options(&container_target, "select", true, true, move |event| {
                if syncing_selection.get() {
                    return;
                }
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                if element_kind(&target) == InteractionKind::Text
                    && element_supports_selection(&target)
                {
                    emit_dom_selection(&target, node_id, &syncing_selection, &queue, &wakeup);
                }
            })
        {
            self.viewport_listeners.push(l);
        }

        // 8. Keyup delegation (cursor movement selection sync).
        let syncing_selection = Rc::clone(&self.syncing_selection);
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        if let Some(l) =
            add_listener_with_options(&container_target, "keyup", false, true, move |event| {
                let Some(kb) = event.dyn_ref::<KeyboardEvent>() else {
                    return;
                };
                if kb.is_composing()
                    || !matches!(
                        kb.key().as_str(),
                        "ArrowLeft" | "ArrowRight" | "ArrowUp" | "ArrowDown" | "Home" | "End"
                    )
                {
                    return;
                }
                let Some((target, node_id)) = event_node_target(&event) else {
                    return;
                };
                if element_kind(&target) == InteractionKind::Text
                    && element_supports_selection(&target)
                {
                    emit_dom_selection(&target, node_id, &syncing_selection, &queue, &wakeup);
                }
            })
        {
            self.viewport_listeners.push(l);
        }

        // 9. Keydown delegation (Escape/Enter forwarding, Tab trap, PageUp/PageDown scrolling,
        // slider stepping, click keys).
        let queue = Arc::clone(&self.queue);
        let wakeup = Rc::clone(&self.repaint_wakeup);
        let container = self.container.clone();
        let placeholder_marked = Rc::clone(&self.placeholder_marked);
        if let Some(l) = add_listener(&container_target, "keydown", move |event| {
            let Some(kb) = event.dyn_ref::<KeyboardEvent>() else {
                return;
            };
            let key = kb.key();
            if key == "Escape" && !kb.is_composing() {
                event.stop_propagation();
                push_events(
                    &queue,
                    &wakeup,
                    [PendingDomEvent::KeyPress(egui::Key::Escape)],
                );
                return;
            }
            if key == "Tab"
                && !kb.is_composing()
                && let Some(current) = event.target().and_then(|t| t.dyn_into::<Element>().ok())
                && let Some(next) =
                    tab_trap_target(&container, &current, kb.shift_key(), &placeholder_marked)
                        .or_else(|| placeholder_shift_tab_target(&current, kb.shift_key()))
            {
                event.prevent_default();
                event.stop_propagation();
                // The focus listener reports the change to egui.
                if let Some(html) = next.dyn_ref::<HtmlElement>() {
                    let options = FocusOptions::new();
                    options.set_prevent_scroll(true);
                    let _ = html.focus_with_options(&options);
                }
            }
            let Some((target, node_id)) = event_node_target(&event) else {
                return;
            };
            if matches!(key.as_str(), "PageDown" | "PageUp")
                && !target.tag_name().eq_ignore_ascii_case("TEXTAREA")
            {
                event.prevent_default();
                event.stop_propagation();
                let action = if key == "PageDown" {
                    Action::ScrollDown
                } else {
                    Action::ScrollUp
                };
                push_action(&queue, &wakeup, scroll_action(node_id, action));
                return;
            }
            let tag = target.tag_name().to_ascii_uppercase();
            match element_kind(&target) {
                InteractionKind::Click => {
                    if !matches!(tag.as_str(), "BUTTON" | "A" | "INPUT")
                        && matches!(key.as_str(), "Enter" | " ")
                    {
                        event.prevent_default();
                        event.stop_propagation();
                        push_action(&queue, &wakeup, click_action(node_id));
                    }
                }
                InteractionKind::Text => {
                    if key == "Enter"
                        && tag == "INPUT"
                        && !kb.is_composing()
                        && !kb.shift_key()
                        && !kb.ctrl_key()
                        && !kb.alt_key()
                        && !kb.meta_key()
                    {
                        event.stop_propagation();
                        push_events(
                            &queue,
                            &wakeup,
                            [PendingDomEvent::KeyPress(egui::Key::Enter)],
                        );
                    } else if kb.is_composing() || key != "Tab" {
                        event.stop_propagation();
                    }
                }
                InteractionKind::Numeric { unstepped } => {
                    if unstepped {
                        match key.as_str() {
                            "ArrowRight" | "ArrowUp" => {
                                event.prevent_default();
                                event.stop_propagation();
                                push_action(&queue, &wakeup, increment_action(node_id));
                                return;
                            }
                            "ArrowLeft" | "ArrowDown" => {
                                event.prevent_default();
                                event.stop_propagation();
                                push_action(&queue, &wakeup, decrement_action(node_id));
                                return;
                            }
                            _ => {}
                        }
                    }
                    if key.starts_with("Arrow") || key == "Home" || key == "End" {
                        event.stop_propagation();
                    }
                }
                InteractionKind::None => {}
            }
        }) {
            self.viewport_listeners.push(l);
        }
    }

    pub(crate) fn has_dom_focus(&self) -> bool {
        active_element_for(self.container.as_ref(), &self.document)
            .is_some_and(|active| self.container.contains(Some(active.as_ref())))
    }

    pub(crate) fn apply_update(&mut self, update: egui::accesskit::TreeUpdate) {
        if !self.activated {
            return;
        }
        let prev_focused_id = active_element_for(self.container.as_ref(), &self.document)
            .filter(|active| self.container.contains(Some(active.as_ref())))
            .and_then(|el| parse_node_id(&el));
        let had_modal = !self.modal_nodes.is_empty();
        self.run_focus(|machine, env| machine.before_update(env));

        self.sync_viewport();
        let TreeDelta {
            upserts,
            children_ops,
            removals,
            focus_change,
        } = self.tree.apply_update_diff(update);

        // The focused control is removed or disabled: egui drops its focus either way.
        let losing_focus = |id: NodeId| {
            removals.contains(&id) || upserts.iter().any(|(_, s)| s.id == id && s.disabled)
        };
        // Where that control sat among the controls that stay, measured before this update
        // changes the DOM. A position, not the next element: egui's automatic ids shift,
        // recreating the controls after a removed one.
        let lost_index = match prev_focused_id {
            Some(id) if self.lost_focus == LostFocus::NextControl && losing_focus(id) => {
                self.elements.get(&id).map(|el| {
                    let removed: HashSet<NodeId> = removals.iter().copied().collect();
                    keyboard_focusables(&self.container)
                        .iter()
                        .filter(|other| {
                            el.compare_document_position(other)
                                & web_sys::Node::DOCUMENT_POSITION_PRECEDING
                                != 0
                                && parse_node_id(other).is_none_or(|id| !removed.contains(&id))
                        })
                        .count()
                })
            }
            _ => None,
        };
        for (old, spec) in upserts {
            self.upsert_node(old.as_ref(), spec);
        }
        for (parent, children) in children_ops {
            self.set_children(parent, &children);
        }
        for id in removals {
            self.remove_node(id);
        }
        let saw_focus_op = focus_change.is_some();
        if let Some(target) = focus_change
            && (self.has_dom_focus() || self.dom_action_in_flight)
        {
            self.set_focus(target);
        }

        // Reparenting a focused element into a newly created ancestor <div> blurs it in
        // Blink without changing AccessKit's focused NodeId; restore focus & selection.
        if !saw_focus_op
            && let Some(focused_id) = prev_focused_id
            && self.tree.spec(focused_id).is_some_and(|s| !s.disabled)
            && let Some(el) = self.elements.get(&focused_id)
            && active_element_for(self.container.as_ref(), &self.document).as_ref() != Some(el)
        {
            let saved_sel = selection_fields(el);
            self.set_focus(Some(focused_id));
            if let Some((Some(start), Some(end), dir)) = saved_sel {
                let direction = dir.as_deref().unwrap_or("none");
                self.syncing_selection.set(true);
                if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
                    let _ = input.set_selection_range_with_direction(start, end, direction);
                } else if let Some(ta) = el.dyn_ref::<HtmlTextAreaElement>() {
                    let _ = ta.set_selection_range_with_direction(start, end, direction);
                }
                self.syncing_selection.set(false);
            }
        }

        self.reconcile_inputs();
        self.sync_modal_inert();

        // `sync_modal_inert` marks the opener `inert`, which makes the browser drop DOM focus to
        // `document.body`. Keyboard users must therefore be moved into the dialog, and back out
        // to the opener when it closes (WAI-ARIA dialog pattern).
        let has_modal = !self.modal_nodes.is_empty();
        let dom_action = self.dom_action_in_flight;
        self.run_focus(|machine, env| {
            machine.after_update(env, had_modal, has_modal, prev_focused_id, dom_action)
        });
        // The focused control was removed or disabled and nothing else took focus. A removed
        // control drops focus to the body at once; a disabled one only at the browser's next
        // focus fixup, so it may still hold focus here.
        let lost_control =
            prev_focused_id.filter(|&id| match (self.elements.get(&id), self.tree.spec(id)) {
                (Some(el), Some(spec)) if spec.disabled => {
                    let active = active_element_for(self.container.as_ref(), &self.document);
                    active.as_ref() == Some(el)
                        || (DomFocusEnv { bridge: self }).focus_at() == FocusAt::Body
                }
                (None, _) => (DomFocusEnv { bridge: self }).focus_at() == FocusAt::Body,
                _ => false,
            });
        if lost_control.is_some() {
            self.refocus_lost_control(lost_index);
        }
        if self.focus_machine.idle() {
            self.release_placeholder_focus();
        } else if let Some(wakeup) = self.repaint_wakeup.borrow().as_ref() {
            // A pending focus move (waiting for controls to be mirrored) needs another update;
            // do not rely on egui happening to repaint.
            wakeup();
        }

        self.focus_owned_selection.retain(|_, left| {
            *left -= 1;
            *left > 0
        });
        self.dom_action_in_flight = false;
    }

    /// Runs a focus decision against the live page and carries out the move it returns.
    fn run_focus(
        &mut self,
        decide: impl FnOnce(&mut FocusMachine, &DomFocusEnv<'_>) -> Option<FocusAction>,
    ) {
        let mut machine = std::mem::take(&mut self.focus_machine);
        let action = decide(&mut machine, &DomFocusEnv { bridge: self });
        self.focus_machine = machine;
        let Some(action) = action else {
            return;
        };
        let (target, announce) = match action {
            FocusAction::OverlayControl => (first_focusable_within(&self.container), true),
            FocusAction::RootPlaceholder => {
                let root = self
                    .tree
                    .root_id()
                    .and_then(|id| self.elements.get(&id).cloned());
                if let Some(root) = &root {
                    mark_placeholder(root, &self.placeholder_marked);
                }
                (root, true)
            }
            FocusAction::DialogControl => (
                self.find_top_modal_element()
                    .and_then(|dialog| first_focusable_within(&dialog)),
                true,
            ),
            FocusAction::DialogPlaceholder => {
                let dialog = self.find_top_modal_element();
                if let Some(dialog) = &dialog {
                    mark_placeholder(dialog, &self.placeholder_marked);
                }
                (dialog, false)
            }
            FocusAction::Opener(id) => (self.elements.get(&id).cloned(), true),
        };
        let Some(target) = target else {
            return;
        };
        self.focus_element(&target);
        // Tell egui, which does not see focus the bridge moves itself.
        if announce && let Some(id) = parse_node_id(&target) {
            push_action(&self.queue, &self.repaint_wakeup, focus_action(id));
        }
    }

    /// Moves focus that fell to the body when its control was removed or disabled, per
    /// [`LostFocus`]: inside
    /// an open dialog, the dialog stands in for the root.
    /// `lost_index` is how many controls that stay preceded the removed one, so the control
    /// now at that index followed it.
    fn refocus_lost_control(&mut self, lost_index: Option<usize>) {
        if self.lost_focus == LostFocus::Body {
            return;
        }
        let next = lost_index.and_then(|index| {
            let mut controls = keyboard_focusables(&self.container);
            let el = if index < controls.len() {
                controls.swap_remove(index)
            } else {
                controls.pop()?
            };
            parse_node_id(&el).map(|id| (el, id))
        });
        if let Some((el, id)) = next {
            self.focus_element(&el);
            // Tell egui, which does not see focus the bridge moves itself.
            push_action(&self.queue, &self.repaint_wakeup, focus_action(id));
        } else if self.find_top_modal_element().is_some() {
            // The root contains the open dialog; focus on it would leave the dialog.
            self.run_focus(|_, _| Some(FocusAction::DialogPlaceholder));
        } else {
            self.run_focus(|_, _| Some(FocusAction::RootPlaceholder));
        }
    }

    /// Restores the `tabindex` of placeholders that no longer hold focus.
    fn release_placeholder_focus(&mut self) {
        if !self.placeholder_marked.replace(false) {
            return;
        }
        let Ok(marked) = self.container.query_selector_all("[data-ak-placeholder]") else {
            return;
        };
        let active = active_element_for(self.container.as_ref(), &self.document);
        for el in (0..marked.length()).filter_map(|i| marked.item(i)?.dyn_into::<Element>().ok()) {
            if active.as_ref() == Some(&el) {
                self.placeholder_marked.set(true);
                continue;
            }
            let _ = el.remove_attribute("data-ak-placeholder");
            let own = parse_node_id(&el)
                .and_then(|id| self.tree.spec(id))
                .is_some_and(|s| s.focusable && !s.disabled && !natively_focusable(s.tag));
            if own {
                let _ = el.set_attribute("tabindex", "0");
            } else {
                let _ = el.remove_attribute("tabindex");
            }
        }
    }

    pub(crate) fn realign_viewport(&mut self) {
        self.viewport_dirty.set(true);
        self.sync_viewport();
    }

    pub(crate) fn destroy(&mut self) {
        self.activate_cb = None;
        if let Some(btn) = self.activate_button.take() {
            btn.remove();
        }
        *self.repaint_wakeup.borrow_mut() = None;
        self.resize_observer = None;
        self.move_observer = None;
        self.viewport_listeners.clear();
        self.clear_modal_inert();
        self.modal_nodes.clear();
        self.modal_dirty = false;
        self.focus_machine = FocusMachine::default();
        self.dom_owned_selection.borrow_mut().clear();
        self.composing_nodes.borrow_mut().clear();
        self.password_prev.borrow_mut().clear();
        self.pending_reconcile.clear();
        self.hoisted_children.clear();
        self.elements.clear();
        self.tree = TreeBridge::new();
        self.container.remove();
    }

    fn has_pending_text_event(&self, id: NodeId) -> bool {
        self.queue
            .lock()
            .is_ok_and(|q| q.iter().any(|ev| ev.targets_text_state(id)))
    }

    fn reconcile_inputs(&mut self) {
        if self.pending_reconcile.is_empty() {
            return;
        }
        let ids: Vec<NodeId> = self.pending_reconcile.drain().collect();
        for id in ids {
            if self.composing_nodes.borrow().contains(&id) || self.has_pending_text_event(id) {
                self.pending_reconcile.insert(id);
                continue;
            }
            if let (Some(el), Some(spec)) = (self.elements.get(&id), self.tree.spec(id)) {
                sync_text_element_value(el, spec);
                if let Some(input) = el.dyn_ref::<HtmlInputElement>() {
                    sync_checked(input, spec.toggled);
                }
                if spec.input_type == Some("password")
                    && let Some(value) = read_text_value(el)
                {
                    // The DOM value may have just been re-masked: it is the next edit's baseline.
                    self.password_prev
                        .borrow_mut()
                        .insert(id, PasswordBefore::value(value));
                }
            }
        }
    }

    fn clear_modal_inert(&mut self) {
        for el in self.inert_elements.drain(..) {
            let _ = el.remove_attribute("inert");
        }
    }

    fn sync_modal_inert(&mut self) {
        if !self.modal_dirty {
            return;
        }
        self.modal_dirty = false;
        self.clear_modal_inert();
        if let Ok(Some(old)) = self.container.query_selector("[data-ak-top-modal]") {
            let _ = old.remove_attribute("data-ak-top-modal");
        }
        let Some(modal_el) = self.find_top_modal_element() else {
            return;
        };
        // Marked for the keydown listener's Tab trap, which reads the DOM, not the bridge.
        let _ = modal_el.set_attribute("data-ak-top-modal", "");

        let container_el = self.container.clone();
        let mut current = modal_el;
        while let Some(parent) = current.parent_element() {
            let mut sib = parent.first_element_child();
            while let Some(child) = sib {
                sib = child.next_element_sibling();
                if child != current && !child.has_attribute("inert") {
                    let _ = child.set_attribute("inert", "");
                    self.inert_elements.push(child);
                }
            }
            if parent == container_el {
                break;
            }
            current = parent;
        }
    }

    fn find_top_modal_element(&self) -> Option<Element> {
        if self.modal_nodes.is_empty() {
            return None;
        }
        if self.modal_nodes.len() == 1 {
            let modal_id = *self.modal_nodes.iter().next()?;
            return self
                .elements
                .get(&modal_id)
                .filter(|el| self.container.contains(Some(el.as_ref())))
                .cloned();
        }
        // Last in document order wins: a later sibling or a dialog nested inside another
        // dialog is the one on top.
        let list = self
            .container
            .query_selector_all("[aria-modal='true']")
            .ok()?;
        (0..list.length())
            .rev()
            .filter_map(|i| list.item(i)?.dyn_into::<Element>().ok())
            .find(|el| parse_node_id(el).is_some_and(|id| self.modal_nodes.contains(&id)))
    }

    /// Positions the overlay over the canvas's content box and scales it from egui's physical
    /// pixels (the canvas backing buffer) to CSS pixels with a single `transform`.
    fn sync_viewport(&mut self) {
        if !self.activated {
            return;
        }
        let raw_dpr = self.window.device_pixel_ratio();
        let dpr = if raw_dpr > 0.0 && raw_dpr.is_finite() {
            raw_dpr
        } else {
            1.0
        };
        let buf_size = self
            .canvas
            .as_ref()
            .and_then(|c| c.dyn_ref::<HtmlCanvasElement>())
            .map_or((0, 0), |c| (c.width(), c.height()));

        if !self.viewport_dirty.get()
            && self.last_dpr == dpr
            && self.last_buf_size == buf_size
            && self.last_scale.is_some()
            && !self.clipped_canvas_moved()
        {
            return;
        }
        self.viewport_dirty.set(false);
        self.last_dpr = dpr;
        self.last_buf_size = buf_size;
        let Some(style) = self
            .container
            .dyn_ref::<HtmlElement>()
            .map(HtmlElement::style)
        else {
            return;
        };

        let next_scale = if let Some(canvas) = &self.canvas {
            let rect = canvas.get_bounding_client_rect();
            self.arm_move_observer(canvas, &rect);
            let client_left = f64::from(canvas.client_left());
            let client_top = f64::from(canvas.client_top());
            let client_w = f64::from(canvas.client_width());
            let client_h = f64::from(canvas.client_height());
            let (offset_w, offset_h) = canvas
                .dyn_ref::<HtmlElement>()
                .map(|h| (f64::from(h.offset_width()), f64::from(h.offset_height())))
                .unwrap_or((0.0, 0.0));
            let ratio_x = if offset_w > 0.0 && rect.width() > 0.0 {
                rect.width() / offset_w
            } else {
                1.0
            };
            let ratio_y = if offset_h > 0.0 && rect.height() > 0.0 {
                rect.height() / offset_h
            } else {
                1.0
            };

            // egui draws into the content box, after border and padding; `client*` covers only
            // the border, so the padding comes from the computed style.
            let style_px = |style: &web_sys::CssStyleDeclaration, name: &str| {
                style
                    .get_property_value(name)
                    .ok()
                    .and_then(|v| v.trim_end_matches("px").parse::<f64>().ok())
                    .filter(|v| v.is_finite())
                    .unwrap_or(0.0)
            };
            let [pad_l, pad_t, pad_r, pad_b] = match self.window.get_computed_style(canvas) {
                Ok(Some(cs)) => [
                    style_px(&cs, "padding-left"),
                    style_px(&cs, "padding-top"),
                    style_px(&cs, "padding-right"),
                    style_px(&cs, "padding-bottom"),
                ],
                _ => [0.0; 4],
            };
            let origin_x = rect.left() + (client_left + pad_l) * ratio_x;
            let origin_y = rect.top() + (client_top + pad_t) * ratio_y;
            let content_w = if client_w > 0.0 {
                (client_w - pad_l - pad_r).max(0.0) * ratio_x
            } else {
                rect.width()
            };
            let content_h = if client_h > 0.0 {
                (client_h - pad_t - pad_b).max(0.0) * ratio_y
            } else {
                rect.height()
            };

            // eframe maps a pointer to `(clientX - content left) / zoom` points, and egui reports
            // bounds as `points * zoom * devicePixelRatio`, so 1 / dpr is the exact inverse. The
            // canvas buffer ratio is only close to it: it is rounded and can differ from the DPR.
            let (scale_x, scale_y) = (1.0 / dpr, 1.0 / dpr);

            // The overlay's own box is in physical pixels; the transform brings it back to
            // the canvas's content size in CSS pixels.
            let prev = self.last_canvas_rect;
            let next_rect = (origin_x, origin_y, content_w / scale_x, content_h / scale_y);
            if prev != Some(next_rect) {
                self.last_canvas_rect = Some(next_rect);
                if prev.is_none_or(|p| p.2 != next_rect.2 || p.3 != next_rect.3) {
                    let _ = set_px(&style, &mut self.bounds_buf, "width", next_rect.2);
                    let _ = set_px(&style, &mut self.bounds_buf, "height", next_rect.3);
                }
            }
            self.place_overlay(&style, next_rect, (scale_x, scale_y));
            (scale_x, scale_y)
        } else {
            (1.0 / dpr, 1.0 / dpr)
        };

        if self.last_scale != Some(next_scale) {
            self.last_scale = Some(next_scale);
            if self.canvas.is_none() {
                // Fill the viewport: its size in physical pixels, scaled back by the transform.
                let _ = style.set_property("width", &format!("{}%", 100.0 / next_scale.0));
                let _ = style.set_property("height", &format!("{}%", 100.0 / next_scale.1));
                let _ = style.set_property(
                    "transform",
                    &format!("scale({}, {})", next_scale.0, next_scale.1),
                );
            }
        }
    }

    /// Puts the overlay's on-screen box at `(left, top)` with its CSS size `(width, height)`
    /// scaled by `scale`. An ancestor's CSS `zoom` or scaling transform multiplies the overlay's
    /// own `left`, `top` and transform, and a transformed, filtered or contained ancestor
    /// becomes its containing block, so measure where it landed and solve for both.
    fn place_overlay(
        &mut self,
        style: &web_sys::CssStyleDeclaration,
        (left, top, width, height): (f64, f64, f64, f64),
        (scale_x, scale_y): (f64, f64),
    ) {
        let written = match self.overlay_written {
            Some(w) => w,
            None => {
                let first = [left, top, scale_x, scale_y];
                self.write_overlay_placement(style, None, first);
                first
            }
        };
        let [lx, ly, tx, ty] = written;
        let placed = self.container.get_bounding_client_rect();
        let factor = |on_screen: f64, css: f64| {
            let f = on_screen / css;
            if css > 0.0 && on_screen > 0.0 && f.is_finite() {
                f
            } else {
                1.0
            }
        };
        let ex = factor(placed.width(), width * tx);
        let ey = factor(placed.height(), height * ty);
        // The containing block's origin on screen, then the values that land on target.
        let (cb_x, cb_y) = (placed.left() - ex * lx, placed.top() - ey * ly);
        let next = [
            (left - cb_x) / ex,
            (top - cb_y) / ey,
            scale_x / ex,
            scale_y / ey,
        ];
        self.write_overlay_placement(style, Some(written), next);
    }

    fn write_overlay_placement(
        &mut self,
        style: &web_sys::CssStyleDeclaration,
        old: Option<[f64; 4]>,
        next: [f64; 4],
    ) {
        let changed =
            |i: usize| old.is_none_or(|o| (o[i] - next[i]).abs() > 1e-4 * o[i].abs().max(1.0));
        if changed(0) {
            let _ = set_px(style, &mut self.bounds_buf, "left", next[0]);
        }
        if changed(1) {
            let _ = set_px(style, &mut self.bounds_buf, "top", next[1]);
        }
        if changed(2) || changed(3) {
            let _ = style.set_property("transform", &format!("scale({}, {})", next[2], next[3]));
        }
        self.overlay_written = Some(match old {
            // Keep what is really written for values that did not change enough to rewrite.
            Some(o) => [
                if changed(0) { next[0] } else { o[0] },
                if changed(1) { next[1] } else { o[1] },
                if changed(2) || changed(3) {
                    next[2]
                } else {
                    o[2]
                },
                if changed(2) || changed(3) {
                    next[3]
                } else {
                    o[3]
                },
            ],
            None => next,
        });
    }

    /// While an ancestor clips the canvas the move observer has blind spots: a move back toward
    /// the hidden side can leave the visible ratio unchanged. Compare the rect on each update
    /// then. shortcut: such a move while egui is idle is caught at the next update only.
    fn clipped_canvas_moved(&self) -> bool {
        let (Some(mo), Some(canvas)) = (&self.move_observer, &self.canvas) else {
            return false;
        };
        if mo.state.threshold.get() >= 1.0 {
            return false;
        }
        let r = canvas.get_bounding_client_rect();
        mo.state.armed_rect.get() != Some((r.left(), r.top(), r.width(), r.height()))
    }

    fn arm_move_observer(&self, canvas: &Element, rect: &web_sys::DomRect) {
        let Some(mo) = &self.move_observer else {
            return;
        };
        if let Some(old) = mo.state.current.borrow_mut().take() {
            old.disconnect();
        }
        let Some(root) = self.document.document_element() else {
            return;
        };
        if !(rect.width() > 0.0 && rect.height() > 0.0) {
            return;
        }
        let (vw, vh) = (
            f64::from(root.client_width()),
            f64::from(root.client_height()),
        );
        let margin = format!(
            "{}px {}px {}px {}px",
            -rect.top().floor(),
            -(vw - rect.right()).floor(),
            -(vh - rect.bottom()).floor(),
            -rect.left().floor()
        );
        let init = IntersectionObserverInit::new();
        init.set_root_margin(&margin);
        // Just under a clipped ratio, so a browser that computes the ratio fractionally lower
        // still starts above the threshold and fires when a move lowers it.
        let expected = mo.state.threshold.get().clamp(f64::MIN_POSITIVE, 1.0);
        let threshold = if expected < 1.0 {
            (expected - 1e-4).max(f64::MIN_POSITIVE)
        } else {
            1.0
        };
        init.set_threshold_f64(threshold);
        mo.state
            .armed_rect
            .set(Some((rect.left(), rect.top(), rect.width(), rect.height())));
        // The document's own viewport, so the margin also applies inside an iframe.
        let _ = js_sys::Reflect::set(&init, &"root".into(), &self.document);
        if let Ok(observer) =
            IntersectionObserver::new_with_options(mo.closure.as_ref().unchecked_ref(), &init)
        {
            mo.state.first.set(true);
            observer.observe(canvas);
            *mo.state.current.borrow_mut() = Some(observer);
        }
    }

    fn upsert_node(&mut self, old_spec: Option<&DomNodeSpec>, spec: DomNodeSpec) {
        let id = spec.id;
        let is_active_modal = spec.modal && !spec.disabled;
        if is_active_modal {
            if self.modal_nodes.insert(id) {
                self.modal_dirty = true;
            }
        } else if self.modal_nodes.remove(&id) {
            self.modal_dirty = true;
        }
        if spec.input_type != Some("password") {
            self.password_prev.borrow_mut().remove(&id);
        }

        let desired_tag = element_tag_name(&spec);
        let tag_changed = old_spec.is_some_and(|old| element_tag_name(old) != desired_tag);

        let created = tag_changed || !self.elements.contains_key(&id);
        if tag_changed && !self.modal_nodes.is_empty() {
            // The replacement element does not inherit `inert`; recompute the modal background.
            self.modal_dirty = true;
        }
        let element = if created {
            let Ok(new_el) = self.document.create_element(desired_tag) else {
                return;
            };
            let _ = new_el.set_attribute("id", &dom_element_id(self.bridge_id, id));
            let _ = new_el.set_attribute("data-accesskit-id", &id.0.to_string());
            if let Some(html) = new_el.dyn_ref::<HtmlElement>() {
                let style = html.style();
                let _ = style.set_property("margin", "0");
                let _ = style.set_property("padding", "0");
                let _ = style.set_property("border", "0");
                let _ = style.set_property("box-sizing", "border-box");
                let _ = style.set_property("pointer-events", "none");
            }
            if let Some(old_el) = self.elements.insert(id, new_el.clone()) {
                if let Some(parent) = old_el.parent_node() {
                    let _ = parent.replace_child(&new_el, &old_el);
                }
                // Move only mirrored child elements: the old element's text belongs to its old
                // tag, and a non-text tag would never overwrite it.
                while let Some(child) = old_el.first_element_child() {
                    let _ = new_el.append_child(&child);
                }
            }
            new_el
        } else {
            self.elements.get(&id).unwrap().clone()
        };

        let is_composing = self.composing_nodes.borrow().contains(&id);
        let skip_text_sync = is_composing || self.has_pending_text_event(id);
        let attr_old = if created { None } else { old_spec };
        apply_dom_attributes(
            &element,
            attr_old,
            &spec,
            skip_text_sync,
            self.hoisted_children.get(&id).map(Vec::as_slice),
            self.bridge_id,
        );
        if !skip_text_sync
            && spec.input_type == Some("password")
            && let Some(value) = read_text_value(&element)
        {
            // The DOM value may have just been re-masked: it is the next edit's baseline.
            self.password_prev
                .borrow_mut()
                .insert(id, PasswordBefore::value(value));
        }
        if attr_old.is_none_or(|o| o.bounds != spec.bounds) {
            apply_bounds(
                &element,
                attr_old.and_then(|o| o.bounds),
                spec.bounds,
                &mut self.bounds_buf,
            );
        }

        let dom_owned = if !skip_text_sync {
            // `|` (not `||`): both flags are consumed.
            self.dom_owned_selection.borrow_mut().remove(&id)
                | self.focus_owned_selection.remove(&id).is_some()
        } else {
            false
        };
        if !skip_text_sync
            && supports_dom_selection(&spec)
            && active_element_for(self.container.as_ref(), &self.document)
                .is_some_and(|active| active == element)
        {
            if dom_owned {
                if let Some((anchor_utf16, focus_utf16)) = read_dom_selection(&element)
                    && spec.text_selection != Some((anchor_utf16, focus_utf16))
                {
                    queue_text_selection(
                        &self.queue,
                        &self.repaint_wakeup,
                        id,
                        anchor_utf16,
                        focus_utf16,
                    );
                }
            } else if let Some((anchor, focus)) = spec.text_selection {
                write_dom_selection(&element, anchor, focus, &self.syncing_selection);
            }
        }

        if Some(id) == self.tree.root_id() && element.parent_node().is_none() {
            let _ = self.container.append_child(&element);
        }
    }

    fn set_children(&mut self, parent: NodeId, children: &[NodeId]) {
        if !self.modal_nodes.is_empty() {
            self.modal_dirty = true;
        }
        let Some(parent_el) = self.elements.get(&parent).cloned() else {
            return;
        };
        if Some(parent) == self.tree.root_id() && parent_el.parent_node().is_none() {
            let _ = self.container.append_child(&parent_el);
        }
        if let Some(parent_spec) = self.tree.spec(parent).cloned()
            && is_leaf_tag(parent_spec.tag)
        {
            // Hoist popups/children attached to leaf elements (<button>, <input>, etc.)
            // out to the overlay root to avoid invalid nested interactive HTML.
            let valid_children: Vec<NodeId> = children
                .iter()
                .copied()
                .filter(|child_id| self.elements.contains_key(child_id))
                .collect();
            if let Some(prev_hoisted) = self.hoisted_children.get(&parent) {
                let container_node: &web_sys::Node = self.container.as_ref();
                for old_id in prev_hoisted {
                    if !valid_children.contains(old_id)
                        && let Some(old_el) = self.elements.get(old_id)
                        && old_el.parent_node().as_ref() == Some(container_node)
                    {
                        let _ = self.container.remove_child(old_el);
                    }
                }
            }
            let container_node: &web_sys::Node = self.container.as_ref();
            for child_id in &valid_children {
                if let Some(child_el) = self.elements.get(child_id)
                    && child_el.parent_node().as_ref() != Some(container_node)
                {
                    let _ = self.container.append_child(child_el);
                }
            }
            if valid_children.is_empty() {
                self.hoisted_children.remove(&parent);
            } else {
                self.hoisted_children.insert(parent, valid_children);
            }
            sync_disclosure_attrs(
                &parent_el,
                &parent_spec,
                self.hoisted_children.get(&parent).map(Vec::as_slice),
                self.bridge_id,
            );
            return;
        }

        // Parent switched from a leaf tag: its children now nest normally (moved below).
        if self.hoisted_children.remove(&parent).is_some()
            && let Some(parent_spec) = self.tree.spec(parent)
        {
            sync_disclosure_attrs(&parent_el, parent_spec, None, self.bridge_id);
        }

        let parent_node: &web_sys::Node = parent_el.as_ref();
        let expected: Vec<&web_sys::Node> = children
            .iter()
            .filter_map(|id| self.elements.get(id).map(AsRef::as_ref))
            .collect();

        // Remove stale children first so surviving siblings stay attached without losing focus.
        let mut scan = parent_node.first_child();
        while let Some(node) = scan {
            scan = node.next_sibling();
            if !expected.contains(&&node) {
                let _ = parent_node.remove_child(&node);
            }
        }

        let mut cursor = parent_node.first_child();
        for child_node in expected {
            if cursor.as_ref() == Some(child_node) {
                cursor = cursor.and_then(|node| node.next_sibling());
            } else {
                let _ = parent_node.insert_before(child_node, cursor.as_ref());
            }
        }
    }

    fn remove_node(&mut self, id: NodeId) {
        if self.modal_nodes.remove(&id) {
            self.modal_dirty = true;
        }
        self.password_prev.borrow_mut().remove(&id);
        self.dom_owned_selection.borrow_mut().remove(&id);
        self.composing_nodes.borrow_mut().remove(&id);
        self.pending_reconcile.remove(&id);
        if self.deferred_focus_target == Some(id) {
            self.deferred_focus_target = None;
        }
        self.focus_machine.forget(id);
        if let Some(old_hoisted) = self.hoisted_children.remove(&id) {
            let container_node: &web_sys::Node = self.container.as_ref();
            for child_id in old_hoisted {
                if let Some(child_el) = self.elements.get(&child_id)
                    && child_el.parent_node().as_ref() == Some(container_node)
                {
                    let _ = self.container.remove_child(child_el);
                }
            }
        }
        let mut emptied_parents = Vec::new();
        let mut touched_parents = Vec::new();
        for (&parent_id, list) in &mut self.hoisted_children {
            let before = list.len();
            list.retain(|&child_id| child_id != id);
            if list.len() != before {
                touched_parents.push(parent_id);
                if list.is_empty() {
                    emptied_parents.push(parent_id);
                }
            }
        }
        for parent_id in emptied_parents {
            self.hoisted_children.remove(&parent_id);
        }
        for parent_id in touched_parents {
            if let Some(parent_el) = self.elements.get(&parent_id)
                && let Some(parent_spec) = self.tree.spec(parent_id)
            {
                sync_disclosure_attrs(
                    parent_el,
                    parent_spec,
                    self.hoisted_children.get(&parent_id).map(Vec::as_slice),
                    self.bridge_id,
                );
            }
        }
        if let Some(el) = self.elements.remove(&id) {
            el.remove();
        }
    }

    fn set_focus(&self, target: Option<NodeId>) {
        let Some(target_id) = target else {
            return;
        };
        if Some(target_id) == self.tree.root_id() {
            return;
        }
        let Some(el) = self.elements.get(&target_id).cloned() else {
            return;
        };
        self.focus_element(&el);
    }

    /// Focuses `el` without echoing a redundant `Action::Focus` back to `egui`.
    fn focus_element(&self, el: &Element) {
        if active_element_for(self.container.as_ref(), &self.document)
            .is_some_and(|active| active == *el)
        {
            return;
        }
        if let Some(html) = el.dyn_ref::<HtmlElement>() {
            let options = FocusOptions::new();
            options.set_prevent_scroll(true);
            self.syncing_focus.set(true);
            let _ = html.focus_with_options(&options);
            self.syncing_focus.set(false);
        }
    }
}

/// Updates a DOM-focused text field keeps its DOM selection against egui's focus-gain reset.
/// egui 0.37 / 0.35 reset the cursor in the first update after focus, egui 0.36 in the second.
const FOCUS_SELECTION_UPDATES: u8 = 3;

/// [`FocusEnv`] backed by the live page.
struct DomFocusEnv<'a> {
    bridge: &'a WebDomBridge,
}

impl FocusEnv for DomFocusEnv<'_> {
    fn focus_at(&self) -> FocusAt {
        let bridge = self.bridge;
        let Some(active) = active_element_for(bridge.container.as_ref(), &bridge.document)
            .filter(|a| !a.tag_name().eq_ignore_ascii_case("BODY"))
        else {
            return FocusAt::Body;
        };
        if !bridge.container.contains(Some(active.as_ref())) {
            return FocusAt::Outside;
        }
        if let Some(dialog) = bridge.find_top_modal_element() {
            if active == dialog {
                return FocusAt::OnDialog;
            }
            if dialog.contains(Some(active.as_ref())) {
                return FocusAt::InDialog;
            }
        }
        FocusAt::Overlay {
            inert: active.closest("[inert]").ok().flatten().is_some(),
        }
    }

    fn has_dialog(&self) -> bool {
        self.bridge.find_top_modal_element().is_some()
    }

    fn dialog_has_control(&self) -> bool {
        self.bridge
            .find_top_modal_element()
            .and_then(|dialog| first_focusable_within(&dialog))
            .is_some()
    }

    fn overlay_has_control(&self) -> bool {
        first_focusable_within(&self.bridge.container).is_some()
    }

    fn has_root(&self) -> bool {
        self.bridge
            .tree
            .root_id()
            .is_some_and(|id| self.bridge.elements.contains_key(&id))
    }

    fn can_focus(&self, node: NodeId) -> bool {
        self.bridge.elements.contains_key(&node)
            && self
                .bridge
                .tree
                .spec(node)
                .is_some_and(|s| s.focusable && !s.disabled)
    }
}

/// How the element's node is operated, from the `data-ak-kind` stamp.
fn element_kind(element: &Element) -> InteractionKind {
    InteractionKind::from_attr(element.get_attribute("data-ak-kind").as_deref())
}

/// An editable text field (a read-only one is left alone).
fn element_is_editable_text(element: &Element) -> bool {
    element_kind(element) == InteractionKind::Text && !element.has_attribute("readonly")
}

fn element_is_password(element: &Element) -> bool {
    element.get_attribute("type").as_deref() == Some("password")
}

/// The element supports the selection API (`email` and `number` inputs throw).
fn element_supports_selection(element: &Element) -> bool {
    element.tag_name().eq_ignore_ascii_case("TEXTAREA")
        || (element.tag_name().eq_ignore_ascii_case("INPUT")
            && matches!(
                element.get_attribute("type").as_deref(),
                None | Some("text" | "search" | "url" | "password")
            ))
}

/// Commits a text field's DOM value to egui and stores the next password baseline.
fn commit_from_dom(
    target: &Element,
    node_id: NodeId,
    passwords: &RefCell<HashMap<NodeId, PasswordBefore>>,
    dom_owned: &RefCell<HashSet<NodeId>>,
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
) {
    let prev = element_is_password(target).then(|| {
        passwords
            .borrow()
            .get(&node_id)
            .cloned()
            .unwrap_or_default()
    });
    if let Some(next) = commit_text_value(target, node_id, prev.as_ref(), dom_owned, queue, wakeup)
    {
        passwords
            .borrow_mut()
            .insert(node_id, PasswordBefore::value(next));
    }
}

/// Lets a normally unfocusable dialog or root element hold focus until a real control can.
fn mark_placeholder(element: &Element, marked: &Cell<bool>) {
    let _ = element.set_attribute("tabindex", "-1");
    let _ = element.set_attribute("data-ak-placeholder", "");
    marked.set(true);
}

/// While a modal is open, keeps Tab / Shift+Tab focus inside it (focus trap).
///
/// Returns the element that should take focus when `current` sits at the edge of the top
/// dialog. `None` leaves the browser's native Tab movement alone.
fn tab_trap_target(
    container: &Element,
    current: &Element,
    backwards: bool,
    marked: &Cell<bool>,
) -> Option<Element> {
    let modal = container
        .query_selector("[data-ak-top-modal]")
        .ok()
        .flatten()?;
    let focusables: Vec<Element> = match modal.query_selector_all(FOCUSABLE_SELECTOR) {
        Ok(list) => (0..list.length())
            .filter_map(|i| list.item(i)?.dyn_into::<Element>().ok())
            .collect(),
        Err(_) => Vec::new(),
    };
    let (Some(first), Some(last)) = (focusables.first(), focusables.last()) else {
        // Nothing inside the dialog can take focus; keep it on the dialog itself.
        mark_placeholder(&modal, marked);
        return Some(modal);
    };
    let index = focusables.iter().position(|el| el == current);
    if backwards {
        (index.is_none_or(|i| i == 0)).then(|| last.clone())
    } else {
        (index.is_none_or(|i| i + 1 == focusables.len())).then(|| first.clone())
    }
}

/// Shift+Tab from a focus placeholder (the root region holding focus that egui gave up) goes to
/// its last control, as egui gives Shift+Tab with nothing focused to its last widget. Tab already
/// reaches the first control natively, since the placeholder contains them all.
fn placeholder_shift_tab_target(current: &Element, backwards: bool) -> Option<Element> {
    if !backwards || !current.has_attribute("data-ak-placeholder") {
        return None;
    }
    keyboard_focusables(current).pop()
}

/// Selector for keyboard-focusable mirrored controls, used for dialog focus entry and trapping.
const FOCUSABLE_SELECTOR: &str = "button:not([disabled]):not([aria-disabled='true']), \
     input:not([disabled]):not([type='hidden']):not([aria-disabled='true']), \
     select:not([disabled]), textarea:not([disabled]), a[href], \
     [tabindex]:not([tabindex='-1']):not([aria-disabled='true'])";

/// The keyboard-focusable elements of `container` outside `inert` subtrees, in document order.
fn keyboard_focusables(container: &Element) -> Vec<Element> {
    let Ok(list) = container.query_selector_all(FOCUSABLE_SELECTOR) else {
        return Vec::new();
    };
    (0..list.length())
        .filter_map(|i| list.item(i)?.dyn_into::<Element>().ok())
        .filter(|el| el.closest("[inert]").ok().flatten().is_none())
        .collect()
}

/// First keyboard-focusable descendant of a dialog, in document order.
fn first_focusable_within(root: &Element) -> Option<Element> {
    root.query_selector(FOCUSABLE_SELECTOR).ok().flatten()
}

/// Queues the DOM text of `target` for egui. Returns the new DOM value for password fields,
/// which the caller stores as the next diff baseline.
fn commit_text_value(
    target: &Element,
    id: NodeId,
    prev_pw: Option<&PasswordBefore>,
    owned_selection: &RefCell<HashSet<NodeId>>,
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
) -> Option<String> {
    let new_val = read_text_value(target)?;
    if let Some(prev) = prev_pw
        && new_val.chars().any(is_password_mask_char)
    {
        let caret = read_dom_selection(target).map(|(anchor, focus)| anchor.max(focus));
        // The exact edit from `beforeinput`'s selection; the value diff is only a fallback
        // (IME, drag and drop, or a missing snapshot).
        let (anchor_utf16, focus_utf16, inserted) = prev
            .selection
            .zip(caret)
            .and_then(|(before, caret)| {
                exact_edit_utf16(&prev.value, &new_val, before, caret, prev.data.as_deref())
            })
            .unwrap_or_else(|| password_diff_utf16(&prev.value, &new_val, caret));
        push_text_event(
            queue,
            wakeup,
            id,
            PendingDomEvent::ReplaceRange {
                target_node: id,
                anchor_utf16,
                focus_utf16,
                text: inserted,
            },
            false,
        );
        return Some(new_val);
    }
    owned_selection.borrow_mut().insert(id);
    let next_prev = prev_pw.map(|_| new_val.clone());
    push_text_event(
        queue,
        wakeup,
        id,
        PendingDomEvent::SetValue {
            target_node: id,
            value: new_val,
        },
        true,
    );
    next_prev
}

fn parse_node_id(element: &Element) -> Option<NodeId> {
    element
        .get_attribute("data-accesskit-id")
        .and_then(|raw| raw.parse::<u64>().ok())
        .map(NodeId)
}

fn event_node_target(event: &Event) -> Option<(Element, NodeId)> {
    let target = event.target()?.dyn_into::<Element>().ok()?;
    let node_id = parse_node_id(&target)?;
    Some((target, node_id))
}

fn set_px(
    style: &web_sys::CssStyleDeclaration,
    buf: &mut String,
    prop: &str,
    val: f64,
) -> Result<(), wasm_bindgen::JsValue> {
    buf.clear();
    let _ = write!(buf, "{val}px");
    style.set_property(prop, buf)
}

fn active_element_for(node: &web_sys::Node, document: &Document) -> Option<Element> {
    let root = node.get_root_node();
    if let Some(doc) = root.dyn_ref::<Document>() {
        doc.active_element()
    } else if let Some(shadow) = root.dyn_ref::<ShadowRoot>() {
        shadow.active_element()
    } else {
        document.active_element()
    }
}

fn element_tag_name(spec: &DomNodeSpec) -> &'static str {
    if spec.tag == DomTag::Heading {
        match spec.heading_level {
            Some(1) => "h1",
            Some(2) | None => "h2",
            Some(3) => "h3",
            Some(4) => "h4",
            Some(5) => "h5",
            Some(6) => "h6",
            Some(_) => "div",
        }
    } else {
        spec.tag.as_str()
    }
}

fn supports_dom_selection(spec: &DomNodeSpec) -> bool {
    matches!(spec.tag, DomTag::TextArea)
        || (spec.tag == DomTag::Input
            && matches!(
                spec.input_type,
                None | Some("text" | "search" | "url" | "password")
            ))
}

fn read_text_value(element: &Element) -> Option<String> {
    if let Some(input) = element.dyn_ref::<HtmlInputElement>() {
        Some(input.value())
    } else {
        element
            .dyn_ref::<HtmlTextAreaElement>()
            .map(|ta| ta.value())
    }
}

fn selection_fields(element: &Element) -> Option<(Option<u32>, Option<u32>, Option<String>)> {
    if let Some(input) = element.dyn_ref::<HtmlInputElement>() {
        Some((
            input.selection_start().ok()?,
            input.selection_end().ok()?,
            input.selection_direction().ok()?,
        ))
    } else if let Some(ta) = element.dyn_ref::<HtmlTextAreaElement>() {
        Some((
            ta.selection_start().ok()?,
            ta.selection_end().ok()?,
            ta.selection_direction().ok()?,
        ))
    } else {
        None
    }
}

fn read_dom_selection(element: &Element) -> Option<(usize, usize)> {
    let (Some(start), Some(end), dir) = selection_fields(element)? else {
        return None;
    };
    if dir.as_deref() == Some("backward") {
        Some((end as usize, start as usize))
    } else {
        Some((start as usize, end as usize))
    }
}

fn write_dom_selection(
    element: &Element,
    anchor: usize,
    focus: usize,
    syncing_selection: &Cell<bool>,
) {
    let (Ok(anchor_u32), Ok(focus_u32)) = (u32::try_from(anchor), u32::try_from(focus)) else {
        return;
    };
    let backward = anchor_u32 > focus_u32;
    let (start, end, dir) = if backward {
        (focus_u32, anchor_u32, "backward")
    } else {
        (anchor_u32, focus_u32, "forward")
    };

    if let Some((Some(cur_start), Some(cur_end), cur_dir)) = selection_fields(element)
        && cur_start == start
        && cur_end == end
        && cur_dir
            .as_deref()
            .is_some_and(|d| (d == "backward") == backward)
    {
        return;
    }

    syncing_selection.set(true);
    if let Some(input) = element.dyn_ref::<HtmlInputElement>() {
        let _ = input.set_selection_range_with_direction(start, end, dir);
    } else if let Some(ta) = element.dyn_ref::<HtmlTextAreaElement>() {
        let _ = ta.set_selection_range_with_direction(start, end, dir);
    }
    syncing_selection.set(false);
}

fn emit_dom_selection(
    element: &Element,
    id: NodeId,
    syncing_selection: &Cell<bool>,
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
) {
    if syncing_selection.get() {
        return;
    }
    if let Some((anchor_utf16, focus_utf16)) = read_dom_selection(element) {
        queue_text_selection(queue, wakeup, id, anchor_utf16, focus_utf16);
    }
}

fn queue_text_selection(
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
    id: NodeId,
    anchor_utf16: usize,
    focus_utf16: usize,
) {
    let pushed = if let Ok(mut guard) = queue.lock() {
        if guard
            .iter()
            .any(|ev| ev.target_node() == Some(id) && ev.is_text_mutation())
        {
            false
        } else {
            guard.retain(|ev| {
                !(ev.target_node() == Some(id)
                    && matches!(ev, PendingDomEvent::TextSelection { .. }))
            });
            guard.push(PendingDomEvent::TextSelection {
                target_node: id,
                anchor_utf16,
                focus_utf16,
            });
            true
        }
    } else {
        false
    };
    if pushed && let Some(cb) = wakeup.borrow().as_ref() {
        cb();
    }
}

fn push_text_event(
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
    id: NodeId,
    event: PendingDomEvent,
    replace_all: bool,
) {
    if let Ok(mut guard) = queue.lock() {
        if replace_all {
            guard.retain(|ev| !ev.targets_text_state(id));
        } else {
            guard.retain(|ev| {
                !(ev.target_node() == Some(id)
                    && matches!(ev, PendingDomEvent::TextSelection { .. }))
            });
        }
        guard.push(event);
    }
    if let Some(cb) = wakeup.borrow().as_ref() {
        cb();
    }
}

/// Single-byte glyph used for masked characters inside the DOM `<input type="password">`.
const DOM_PASSWORD_MASK: char = '*';

/// Characters egui uses to mask password text (`•` from `epaint`, plus `●` for compatibility).
fn is_egui_password_mask_char(c: char) -> bool {
    matches!(c, '\u{25CF}' | '\u{2022}')
}

/// True for characters that belong to the masked DOM representation of a password value.
fn is_password_mask_char(c: char) -> bool {
    c == DOM_PASSWORD_MASK || is_egui_password_mask_char(c)
}

/// Converts egui's masked password text into the DOM mask. Both representations are single
/// UTF-16 code units, so UTF-16 selection offsets are identical on either side.
fn dom_password_mask(val: &str) -> String {
    val.chars()
        .map(|c| {
            if is_egui_password_mask_char(c) {
                DOM_PASSWORD_MASK
            } else {
                c
            }
        })
        .collect()
}

/// The exact edit `(start, end, inserted)` in UTF-16 units, from the selection `before` the
/// edit and the caret after it.
///
/// Typing, pasting, replacing a selection and deleting all keep the text before the earlier
/// of the selection start and the new caret, and the text after the new caret. What lies
/// between in the new value replaced the rest of the old one. Returns `None` when the values
/// contradict that (IME, drag and drop), or the inserted text disagrees with `data`.
fn exact_edit_utf16(
    old: &str,
    new: &str,
    before: (usize, usize),
    caret: usize,
    data: Option<&str>,
) -> Option<(usize, usize, String)> {
    let old_u16: Vec<u16> = old.encode_utf16().collect();
    let new_u16: Vec<u16> = new.encode_utf16().collect();
    let (sel_start, sel_end) = before;
    if sel_start > sel_end || sel_end > old_u16.len() || caret > new_u16.len() {
        return None;
    }
    let prefix = sel_start.min(caret);
    let suffix = new_u16.len() - caret;
    let old_end = old_u16.len().checked_sub(suffix)?;
    if old_end < prefix
        || old_u16[..prefix] != new_u16[..prefix]
        || old_u16[old_end..] != new_u16[caret..]
    {
        return None;
    }
    let inserted = String::from_utf16(&new_u16[prefix..caret]).ok()?;
    if data.is_some_and(|d| d != inserted) {
        return None;
    }
    Some((prefix, old_end, inserted))
}

/// Diffs two masked password values into `(start, end, inserted)` UTF-16 replacement data.
///
/// `caret` is the DOM caret after the edit. Typing, pasting and deleting leave the text after
/// the caret untouched, which pins where the edit ends; without it a run of identical mask
/// glyphs (e.g. typing `*` between `*`s) would be misread as an edit at the end.
fn password_diff_utf16(old: &str, new: &str, caret: Option<usize>) -> (usize, usize, String) {
    let old_u16: Vec<u16> = old.encode_utf16().collect();
    let new_u16: Vec<u16> = new.encode_utf16().collect();
    let min_len = old_u16.len().min(new_u16.len());
    let caret_suffix = caret
        .and_then(|c| new_u16.len().checked_sub(c))
        .filter(|&s| s <= min_len && old_u16[old_u16.len() - s..] == new_u16[new_u16.len() - s..]);
    let prefix_limit = min_len - caret_suffix.unwrap_or(0);
    let mut prefix = 0;
    while prefix < prefix_limit && old_u16[prefix] == new_u16[prefix] {
        prefix += 1;
    }
    // Never end the shared prefix or suffix inside a surrogate pair: emoji that share a high
    // surrogate (e.g. U+1F600 and U+1F601) would otherwise leave a lone half to insert.
    let is_high = |u: u16| (0xD800..=0xDBFF).contains(&u);
    let is_low = |u: u16| (0xDC00..=0xDFFF).contains(&u);
    if prefix > 0 && is_high(new_u16[prefix - 1]) {
        prefix -= 1;
    }
    let mut suffix = caret_suffix.unwrap_or_else(|| {
        let mut suffix = 0;
        while prefix + suffix < min_len
            && old_u16[old_u16.len() - 1 - suffix] == new_u16[new_u16.len() - 1 - suffix]
        {
            suffix += 1;
        }
        suffix
    });
    if suffix > 0 && is_low(new_u16[new_u16.len() - suffix]) {
        suffix -= 1;
    }
    let inserted = String::from_utf16_lossy(&new_u16[prefix..new_u16.len() - suffix]);
    (prefix, old_u16.len() - suffix, inserted)
}

fn is_leaf_tag(tag: DomTag) -> bool {
    matches!(
        tag,
        DomTag::Button | DomTag::Input | DomTag::TextArea | DomTag::Anchor
    )
}

fn sync_disclosure_attrs(
    element: &Element,
    spec: &DomNodeSpec,
    hoisted: Option<&[NodeId]>,
    bridge_id: u64,
) {
    for (name, value) in disclosure(spec, hoisted, bridge_id) {
        set_optional_attr(element, name, value.as_deref());
    }
}

fn sync_text_element_value(element: &Element, spec: &DomNodeSpec) {
    if let Some(input_el) = element.dyn_ref::<HtmlInputElement>() {
        if !matches!(spec.input_type, Some("checkbox" | "radio" | "range"))
            && spec.aria_role != Some("spinbutton")
        {
            let val = spec.value.as_deref().unwrap_or("");
            if spec.input_type == Some("password") {
                // Chromium exposes a password field's value to assistive tech as one mask glyph
                // per UTF-8 byte, so egui's 3-byte bullets would be read as three glyphs each.
                let masked = dom_password_mask(val);
                let current = input_el.value();
                if current != masked {
                    // Re-mask typed characters, which would otherwise stay in the DOM as
                    // plaintext while the character count matches. Setting the value moves the
                    // caret to the end, so restore the selection by character index: a raw
                    // emoji is two UTF-16 units but its mask is one.
                    // Only a focused field's selection needs restoring, and WebKit focuses a
                    // field when `setSelectionRange` is called with nothing else focused.
                    let focused = element
                        .owner_document()
                        .and_then(|doc| active_element_for(element.as_ref(), &doc))
                        .is_some_and(|active| active == *element);
                    let selection = focused.then(|| selection_fields(element)).flatten();
                    input_el.set_value(&masked);
                    if let Some((Some(start), Some(end), dir)) = selection {
                        let to_mask = |offset: u32| {
                            let mut units = 0;
                            let index = current
                                .chars()
                                .take_while(|c| {
                                    units += c.len_utf16();
                                    units <= offset as usize
                                })
                                .count();
                            u32::try_from(index).unwrap_or(u32::MAX)
                        };
                        let _ = input_el.set_selection_range_with_direction(
                            to_mask(start),
                            to_mask(end),
                            dir.as_deref().unwrap_or("none"),
                        );
                    }
                }
            } else if input_el.value() != val {
                input_el.set_value(val);
            }
        }
    } else if let Some(textarea_el) = element.dyn_ref::<HtmlTextAreaElement>() {
        let val = spec.value.as_deref().unwrap_or("");
        if textarea_el.value() != val {
            textarea_el.set_value(val);
        }
    }
}

fn sync_checked(input: &HtmlInputElement, toggled: Option<Toggled>) {
    let mixed = toggled == Some(Toggled::Mixed);
    let checked = toggled == Some(Toggled::True);
    if input.indeterminate() != mixed {
        input.set_indeterminate(mixed);
    }
    if input.checked() != checked {
        input.set_checked(checked);
    }
}

fn apply_dom_attributes(
    element: &Element,
    old: Option<&DomNodeSpec>,
    spec: &DomNodeSpec,
    skip_value_sync: bool,
    hoisted: Option<&[NodeId]>,
    bridge_id: u64,
) {
    // Attributes: compute the full managed set for the old and new spec and write the
    // difference, so no attribute depends on a hand-written list of what it reads.
    let new_attrs = dom_attributes(spec, hoisted, bridge_id);
    let old_attrs = old.map(|o| dom_attributes(o, hoisted, bridge_id));
    for (name, value) in attribute_changes(old_attrs.as_ref(), &new_attrs) {
        set_optional_attr(element, name, value);
    }

    // Live DOM state that is not a plain attribute.
    if let Some(input_el) = element.dyn_ref::<HtmlInputElement>() {
        if old.is_none_or(|o| o.toggled != spec.toggled) {
            sync_checked(input_el, spec.toggled);
        }
        if is_stepper(spec) {
            if let Some(val) = spec.numeric_value {
                let s = val.to_string();
                if input_el.value() != s {
                    input_el.set_value(&s);
                }
            }
        } else if !skip_value_sync {
            sync_text_element_value(element, spec);
        }
    } else if element.has_type::<HtmlTextAreaElement>() {
        if !skip_value_sync {
            sync_text_element_value(element, spec);
        }
    } else if let Some(text) = text_content(spec) {
        // `set_text_content` would detach mirrored child elements, and `set_children`
        // only re-inserts them when the child list itself changes.
        if element.first_element_child().is_none()
            && element.text_content().as_deref() != Some(text)
        {
            element.set_text_content(Some(text));
        }
    } else if old.and_then(text_content).is_some() {
        // No longer text-bearing (a combobox turned plain button keeps its tag): drop the old
        // text, which nothing else would overwrite.
        let mut child = element.first_child();
        while let Some(node) = child {
            child = node.next_sibling();
            if node.node_type() == web_sys::Node::TEXT_NODE {
                let _ = element.remove_child(&node);
            }
        }
    }
}

fn apply_bounds(
    element: &Element,
    old_bounds: Option<Rect>,
    bounds: Option<Rect>,
    buf: &mut String,
) {
    let Some(html) = element.dyn_ref::<HtmlElement>() else {
        return;
    };
    let style = html.style();
    if let Some(bounds) = bounds {
        if old_bounds.is_none() {
            // Bounds are canvas-relative physical pixels. `fixed` resolves against the overlay
            // (its `contain` and `transform` make it the containing block) instead of a
            // bounded ancestor such as an `egui::Window` region, which `absolute` would add a
            // second time.
            let _ = style.set_property("position", "fixed");
        }
        if old_bounds.is_none_or(|o| o.x0 != bounds.x0 || o.y0 != bounds.y0) {
            let _ = set_px(&style, buf, "left", bounds.x0);
            let _ = set_px(&style, buf, "top", bounds.y0);
        }
        let w = bounds.x1 - bounds.x0;
        let h = bounds.y1 - bounds.y0;
        if old_bounds.is_none_or(|o| (o.x1 - o.x0) != w || (o.y1 - o.y0) != h) {
            let _ = set_px(&style, buf, "width", w.max(0.0));
            let _ = set_px(&style, buf, "height", h.max(0.0));
        }
    } else {
        let _ = style.remove_property("position");
        let _ = style.remove_property("left");
        let _ = style.remove_property("top");
        let _ = style.remove_property("width");
        let _ = style.remove_property("height");
    }
}

fn set_optional_attr(element: &Element, name: &str, value: Option<&str>) {
    match value {
        Some(val) => {
            let _ = element.set_attribute(name, val);
        }
        None => {
            let _ = element.remove_attribute(name);
        }
    }
}

fn add_listener(
    target: &web_sys::EventTarget,
    event_type: &'static str,
    handler: impl FnMut(Event) + 'static,
) -> Option<AttachedListener> {
    add_listener_with_options(target, event_type, false, false, handler)
}

fn add_listener_with_options(
    target: &web_sys::EventTarget,
    event_type: &'static str,
    capture: bool,
    passive: bool,
    handler: impl FnMut(Event) + 'static,
) -> Option<AttachedListener> {
    let options = AddEventListenerOptions::new();
    options.set_capture(capture);
    options.set_passive(passive);
    let closure = Closure::wrap(Box::new(handler) as Box<dyn FnMut(Event)>);
    target
        .add_event_listener_with_callback_and_add_event_listener_options(
            event_type,
            closure.as_ref().unchecked_ref(),
            &options,
        )
        .ok()?;
    Some(AttachedListener {
        target: target.clone(),
        event_type,
        capture,
        closure,
    })
}

fn push_action(queue: &ActionQueue, wakeup: &RepaintWakeup, request: ActionRequest) {
    push_events(queue, wakeup, [PendingDomEvent::Action(request)]);
}

fn push_events(
    queue: &ActionQueue,
    wakeup: &RepaintWakeup,
    events: impl IntoIterator<Item = PendingDomEvent>,
) {
    if let Ok(mut guard) = queue.lock() {
        guard.extend(events);
    }
    if let Some(cb) = wakeup.borrow().as_ref() {
        cb();
    }
}

#[cfg(all(test, target_arch = "wasm32"))]
mod tests {
    use super::*;
    use crate::attrs::accessible_name;
    use egui::accesskit::NodeId;
    use wasm_bindgen_test::wasm_bindgen_test;

    /// A minimal node spec: every optional field empty, the caller sets what a test needs.
    fn spec(
        aria_role: Option<&'static str>,
        label: Option<&str>,
        value: Option<&str>,
    ) -> DomNodeSpec {
        DomNodeSpec {
            id: NodeId(1),
            tag: DomTag::Div,
            aria_role,
            input_type: None,
            label: label.map(str::to_owned),
            description: None,
            value: value.map(str::to_owned),
            placeholder: None,
            url: None,
            toggled: None,
            expanded: None,
            clickable: false,
            disabled: false,
            read_only: false,
            focusable: false,
            heading_level: None,
            modal: false,
            live: None,
            numeric_value: None,
            numeric_min: None,
            numeric_max: None,
            numeric_step: None,
            text_selection: None,
            bounds: None,
            required: false,
            invalid: None,
            error_message: None,
            described_by: Vec::new(),
            active_descendant: None,
            orientation: None,
            position_in_set: None,
            size_of_set: None,
            row_count: None,
            column_count: None,
            row_index: None,
            column_index: None,
            auto_complete: None,
        }
    }

    #[wasm_bindgen_test]
    fn password_mask_turns_each_egui_bullet_into_one_ascii_glyph() {
        assert_eq!(dom_password_mask("•••"), "***");
        assert_eq!(dom_password_mask("●a●"), "*a*");
        assert_eq!(dom_password_mask(""), "");
    }

    #[wasm_bindgen_test]
    fn mask_detection_accepts_both_egui_bullets_and_the_dom_glyph() {
        assert!(is_password_mask_char('*'));
        assert!(is_password_mask_char('•'));
        assert!(is_password_mask_char('●'));
        assert!(!is_password_mask_char('a'));
    }

    #[wasm_bindgen_test]
    fn password_diff_reports_insertions_replacements_and_deletions_in_utf16() {
        // Typed at the end: insert "x" at offset 3, nothing replaced.
        assert_eq!(
            password_diff_utf16("***", "***x", None),
            (3, 3, "x".to_owned())
        );
        // Last character replaced.
        assert_eq!(
            password_diff_utf16("**a", "**b", None),
            (2, 3, "b".to_owned())
        );
        // Backspace: the trailing mask is removed.
        assert_eq!(
            password_diff_utf16("***", "**", None),
            (2, 3, String::new())
        );
    }

    /// For a real edit (insert, replace a selection, Backspace, Delete), the exact edit derived
    /// from the selection before and the caret after must be that same edit, not merely one
    /// that rebuilds the value.
    #[wasm_bindgen_test]
    fn exact_edit_recovers_the_edit_that_was_made() {
        let alphabet = ['*', '*', 'a', '\u{2022}', '\u{1F600}', '\u{1F601}'];
        let mut seed: u64 = 0x5DEE_CE66_D1A4_F87B;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        let utf16_len = |s: &[char]| s.iter().map(|c| c.len_utf16()).sum::<usize>();
        for _ in 0..20_000 {
            let old: Vec<char> = (0..next(7))
                .map(|_| alphabet[next(alphabet.len())])
                .collect();
            // A selection on character boundaries, like a browser's.
            let (mut a, mut b) = (next(old.len() + 1), next(old.len() + 1));
            if a > b {
                std::mem::swap(&mut a, &mut b);
            }
            let (start, end, inserted): (usize, usize, Vec<char>) = match next(4) {
                // Type or paste over the selection.
                0 | 1 => (
                    a,
                    b,
                    (0..1 + next(3))
                        .map(|_| alphabet[next(alphabet.len())])
                        .collect(),
                ),
                // Backspace: the selection, or the character before a collapsed caret.
                2 => (if a == b { a.saturating_sub(1) } else { a }, b, Vec::new()),
                // Delete: the selection, or the character after a collapsed caret.
                _ => (
                    a,
                    if a == b { (b + 1).min(old.len()) } else { b },
                    Vec::new(),
                ),
            };
            let new: Vec<char> = old[..start]
                .iter()
                .chain(&inserted)
                .chain(&old[end..])
                .copied()
                .collect();
            let caret = utf16_len(&new[..start + inserted.len()]);
            let before = (utf16_len(&old[..a]), utf16_len(&old[..b]));
            let (old_s, new_s): (String, String) = (old.iter().collect(), new.iter().collect());
            let inserted_s: String = inserted.iter().collect();
            let data = (!inserted.is_empty()).then_some(inserted_s.as_str());
            let got = exact_edit_utf16(&old_s, &new_s, before, caret, data);
            // A no-op edit (deleting at an edge) may be reported at either neighbour.
            if old == new {
                continue;
            }
            assert_eq!(
                got,
                Some((
                    utf16_len(&old[..start]),
                    utf16_len(&old[..end]),
                    inserted_s.clone()
                )),
                "{old_s:?} -> {new_s:?} sel {before:?} caret {caret}"
            );
        }
        // `data` that disagrees with the values means the snapshot is not for this edit.
        assert_eq!(exact_edit_utf16("**", "**x", (2, 2), 3, Some("y")), None);
        // A caret that contradicts the values falls back too.
        assert_eq!(exact_edit_utf16("ab", "xyz", (2, 2), 0, None), None);
    }

    /// Applying the reported edit to `old` must give back `new`, for any values and caret.
    #[wasm_bindgen_test]
    fn password_diff_edit_always_reproduces_the_new_value() {
        let alphabet = [
            '*',
            '*',
            '*',
            'a',
            'b',
            '\u{2022}',
            '\u{1F600}',
            '\u{1F601}',
        ];
        let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        for _ in 0..20_000 {
            let word = |next: &mut dyn FnMut(usize) -> usize| -> String {
                let len = next(7);
                (0..len).map(|_| alphabet[next(alphabet.len())]).collect()
            };
            let old = word(&mut next);
            let new = word(&mut next);
            let new_len = new.encode_utf16().count();
            let caret = match next(3) {
                0 => None,
                _ => Some(next(new_len + 2)),
            };
            let (start, end, inserted) = password_diff_utf16(&old, &new, caret);
            let old_u16: Vec<u16> = old.encode_utf16().collect();
            assert!(
                start <= end && end <= old_u16.len(),
                "{old:?} -> {new:?} @ {caret:?}"
            );
            let mut rebuilt = old_u16[..start].to_vec();
            rebuilt.extend(inserted.encode_utf16());
            rebuilt.extend_from_slice(&old_u16[end..]);
            assert_eq!(
                String::from_utf16(&rebuilt).ok().as_deref(),
                Some(new.as_str()),
                "{old:?} -> {new:?} @ {caret:?} gave ({start}, {end}, {inserted:?})"
            );
        }
    }

    #[wasm_bindgen_test]
    fn password_diff_uses_the_caret_to_place_edits_inside_mask_runs() {
        // `*` typed after the first character: without the caret this reads as an append.
        assert_eq!(
            password_diff_utf16("***", "****", Some(2)),
            (1, 1, "*".to_owned())
        );
        // Backspace in the middle removes the character before the caret.
        assert_eq!(
            password_diff_utf16("****", "***", Some(1)),
            (1, 2, String::new())
        );
        // A caret that contradicts the values falls back to the plain diff.
        assert_eq!(
            password_diff_utf16("***", "***x", Some(0)),
            (3, 3, "x".to_owned())
        );
    }

    #[wasm_bindgen_test]
    fn accessible_name_prefers_the_explicit_label() {
        assert_eq!(
            accessible_name(&spec(None, Some("Name"), None)),
            Some("Name")
        );
    }

    #[wasm_bindgen_test]
    fn accessible_name_falls_back_by_role_and_combobox_value() {
        assert_eq!(
            accessible_name(&spec(Some("dialog"), None, None)),
            Some("Dialog")
        );
        assert_eq!(
            accessible_name(&spec(Some("combobox"), None, Some("Dark"))),
            Some("Dark")
        );
        assert_eq!(
            accessible_name(&spec(Some("combobox"), None, Some(""))),
            Some("Select")
        );
        assert_eq!(accessible_name(&spec(None, None, None)), None);
    }
}
