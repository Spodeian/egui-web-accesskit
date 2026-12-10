//! Platform-independent focus decisions for keyboard-opened dialogs and lazy activation.
//!
//! [`FocusMachine`] holds the state and decides what to focus. It reads the page only through
//! [`FocusEnv`], which the DOM layer implements, and returns a [`FocusAction`] for the DOM layer
//! to carry out. The DOM layer answers only the questions asked, so an idle update costs nothing.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use egui::accesskit::NodeId;

/// Where DOM focus is, relative to the overlay and its top modal dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusAt {
    /// Nothing, or `document.body`.
    Body,
    /// Outside the overlay: the `<canvas>` or the rest of the page.
    Outside,
    /// An overlay element outside the top dialog. `inert` when it is in the dialog's background.
    Overlay { inert: bool },
    /// The top dialog element itself.
    OnDialog,
    /// An element inside the top dialog.
    InDialog,
}

/// What the machine needs to know about the page, asked only when needed.
pub(crate) trait FocusEnv {
    fn focus_at(&self) -> FocusAt;
    /// A top modal dialog is mirrored and attached.
    fn has_dialog(&self) -> bool;
    /// The top dialog contains a keyboard-focusable control.
    fn dialog_has_control(&self) -> bool;
    /// The overlay contains a keyboard-focusable control.
    fn overlay_has_control(&self) -> bool;
    /// The tree's root element is mirrored.
    fn has_root(&self) -> bool;
    /// `node` is mirrored, focusable and enabled.
    fn can_focus(&self, node: NodeId) -> bool;
}

/// A focus move for the DOM layer to carry out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FocusAction {
    /// The first keyboard-focusable control in the overlay.
    OverlayControl,
    /// The root region, made focusable as a placeholder.
    RootPlaceholder,
    /// The first keyboard-focusable control in the top dialog.
    DialogControl,
    /// The top dialog itself, made focusable as a placeholder until a control is mirrored.
    DialogPlaceholder,
    /// The control that opened the dialog that just closed.
    Opener(NodeId),
}

#[derive(Default)]
pub(crate) struct FocusMachine {
    /// The lazy activation button was removed while focused: move focus into the mirror.
    activation_pending: bool,
    /// A dialog opened from the DOM: move focus into it once it can take it.
    dialog_entry_pending: bool,
    /// The control to return focus to when the dialog closes.
    return_to: Option<NodeId>,
}

impl FocusMachine {
    /// The lazy activation button was focused when it was removed.
    pub(crate) fn activation_button_removed(&mut self) {
        self.activation_pending = true;
    }

    /// `node` left the tree, so focus can no longer return to it.
    pub(crate) fn forget(&mut self, node: NodeId) {
        if self.return_to == Some(node) {
            self.return_to = None;
        }
    }

    /// No focus move is pending, so placeholder `tabindex`es can be released.
    pub(crate) fn idle(&self) -> bool {
        !self.activation_pending && !self.dialog_entry_pending
    }

    /// Before the tree update: finish a pending activation focus move.
    pub(crate) fn before_update(&mut self, env: &impl FocusEnv) -> Option<FocusAction> {
        if !self.activation_pending {
            return None;
        }
        if matches!(
            env.focus_at(),
            FocusAt::Overlay { .. } | FocusAt::OnDialog | FocusAt::InDialog
        ) {
            self.activation_pending = false;
            return None;
        }
        let action = if env.overlay_has_control() {
            FocusAction::OverlayControl
        } else if env.has_root() {
            FocusAction::RootPlaceholder
        } else {
            // Nothing mirrored yet: retry on the next update.
            return None;
        };
        self.activation_pending = false;
        Some(action)
    }

    /// After the tree update. `opener` is the overlay node that held focus before the update,
    /// and `dom_action` says the update follows a DOM-driven action (keyboard or a focused
    /// control), as opposed to the pointer on the canvas.
    pub(crate) fn after_update(
        &mut self,
        env: &impl FocusEnv,
        had_modal: bool,
        has_modal: bool,
        opener: Option<NodeId>,
        dom_action: bool,
    ) -> Option<FocusAction> {
        if !had_modal && has_modal && (opener.is_some() || dom_action) {
            // Marking the background `inert` drops focus from the opener, so move it into the
            // dialog (WAI-ARIA dialog pattern). Pointer-opened dialogs leave focus on the canvas.
            self.return_to = opener;
            self.dialog_entry_pending = true;
        } else if had_modal && !has_modal {
            self.dialog_entry_pending = false;
            // Return focus to the opener, but only if it fell to the body: focus the user moved
            // elsewhere is never stolen.
            if let Some(opener) = self.return_to.take()
                && env.focus_at() == FocusAt::Body
                && env.can_focus(opener)
            {
                return Some(FocusAction::Opener(opener));
            }
            return None;
        }
        if !self.dialog_entry_pending {
            return None;
        }
        if !env.has_dialog() {
            self.dialog_entry_pending = false;
            return None;
        }
        let focus = env.focus_at();
        if focus == FocusAt::InDialog {
            self.dialog_entry_pending = false;
            return None;
        }
        if env.dialog_has_control() {
            self.dialog_entry_pending = false;
            return Some(FocusAction::DialogControl);
        }
        // The dialog's controls can be mirrored an update later than the dialog. Until then,
        // hold focus on the dialog, unless the user moved it elsewhere. Focus on the `inert`
        // opener was not the user's choice: the browser only moves it to the body later.
        if matches!(focus, FocusAt::Outside | FocusAt::Overlay { inert: false }) {
            self.dialog_entry_pending = false;
            return None;
        }
        Some(FocusAction::DialogPlaceholder)
    }
}

/// Whether `apply_update` should mirror a focus change from egui into the overlay DOM.
///
/// Embedded views (added in egui 0.38) own browser focus while focus is inside
/// `[data-egui-embedded-view-container]`, so DOM updates must not pull focus back out.
pub(crate) fn should_apply_focus_change(
    had_dom_focus: bool,
    has_dom_focus: bool,
    dom_action_in_flight: bool,
    in_embedded_view: bool,
) -> bool {
    !in_embedded_view && (had_dom_focus || has_dom_focus || dom_action_in_flight)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// A page whose answers the test sets directly.
    struct Page {
        focus: Cell<FocusAt>,
        dialog: Cell<bool>,
        dialog_control: Cell<bool>,
        overlay_control: Cell<bool>,
        root: Cell<bool>,
        focusable: Cell<Option<NodeId>>,
    }

    impl Default for Page {
        fn default() -> Self {
            Self {
                focus: Cell::new(FocusAt::Body),
                dialog: Cell::new(false),
                dialog_control: Cell::new(false),
                overlay_control: Cell::new(false),
                root: Cell::new(false),
                focusable: Cell::new(None),
            }
        }
    }

    impl FocusEnv for Page {
        fn focus_at(&self) -> FocusAt {
            self.focus.get()
        }
        fn has_dialog(&self) -> bool {
            self.dialog.get()
        }
        fn dialog_has_control(&self) -> bool {
            self.dialog_control.get()
        }
        fn overlay_has_control(&self) -> bool {
            self.overlay_control.get()
        }
        fn has_root(&self) -> bool {
            self.root.get()
        }
        fn can_focus(&self, node: NodeId) -> bool {
            self.focusable.get() == Some(node)
        }
    }

    const OPENER: NodeId = NodeId(5);

    #[test]
    fn keyboard_opened_dialog_takes_focus_and_returns_it_on_close() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        page.focusable.set(Some(OPENER));
        page.dialog.set(true);
        page.dialog_control.set(true);
        page.focus.set(FocusAt::Overlay { inert: true });
        assert_eq!(
            m.after_update(&page, false, true, Some(OPENER), true),
            Some(FocusAction::DialogControl)
        );
        assert!(m.idle());
        // Closing: focus fell to the body, so it returns to the opener.
        page.dialog.set(false);
        page.focus.set(FocusAt::Body);
        assert_eq!(
            m.after_update(&page, true, false, None, true),
            Some(FocusAction::Opener(OPENER))
        );
    }

    #[test]
    fn dialog_controls_mirrored_a_frame_late_get_focus_after_a_placeholder() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        page.dialog.set(true);
        // The browser still reports the now-inert opener as focused.
        page.focus.set(FocusAt::Overlay { inert: true });
        assert_eq!(
            m.after_update(&page, false, true, Some(OPENER), true),
            Some(FocusAction::DialogPlaceholder)
        );
        assert!(!m.idle(), "placeholders stay while the move is pending");
        page.focus.set(FocusAt::OnDialog);
        page.dialog_control.set(true);
        assert_eq!(
            m.after_update(&page, true, true, None, false),
            Some(FocusAction::DialogControl)
        );
        assert!(m.idle());
    }

    #[test]
    fn an_empty_dialog_stops_pulling_focus_once_the_user_moves_away() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        page.dialog.set(true);
        page.focus.set(FocusAt::Body);
        assert_eq!(
            m.after_update(&page, false, true, Some(OPENER), true),
            Some(FocusAction::DialogPlaceholder)
        );
        page.focus.set(FocusAt::Outside);
        assert_eq!(m.after_update(&page, true, true, None, false), None);
        page.focus.set(FocusAt::Body);
        assert_eq!(m.after_update(&page, true, true, None, false), None);
    }

    #[test]
    fn a_pointer_opened_dialog_leaves_focus_alone() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        page.dialog.set(true);
        page.dialog_control.set(true);
        page.focus.set(FocusAt::Outside);
        assert_eq!(m.after_update(&page, false, true, None, false), None);
        page.dialog.set(false);
        page.focus.set(FocusAt::Body);
        assert_eq!(m.after_update(&page, true, false, None, false), None);
    }

    #[test]
    fn focus_is_not_returned_when_the_user_moved_it_or_the_opener_is_gone() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        page.focusable.set(Some(OPENER));
        page.dialog.set(true);
        page.dialog_control.set(true);
        m.after_update(&page, false, true, Some(OPENER), true);
        page.focus.set(FocusAt::Outside);
        assert_eq!(m.after_update(&page, true, false, None, false), None);

        m.after_update(&page, false, true, Some(OPENER), true);
        m.forget(OPENER);
        page.focus.set(FocusAt::Body);
        assert_eq!(m.after_update(&page, true, false, None, false), None);
    }

    #[test]
    fn activation_moves_focus_into_the_mirror_once_something_is_mirrored() {
        let (mut m, page) = (FocusMachine::default(), Page::default());
        m.activation_button_removed();
        assert_eq!(m.before_update(&page), None, "nothing mirrored yet");
        assert!(!m.idle());
        page.root.set(true);
        assert_eq!(m.before_update(&page), Some(FocusAction::RootPlaceholder));
        assert!(m.idle());

        m.activation_button_removed();
        page.overlay_control.set(true);
        assert_eq!(m.before_update(&page), Some(FocusAction::OverlayControl));

        m.activation_button_removed();
        page.focus.set(FocusAt::Overlay { inert: false });
        assert_eq!(m.before_update(&page), None, "already in the mirror");
        assert!(m.idle());
    }

    #[test]
    fn focus_changes_do_not_steal_from_embedded_views() {
        assert!(!should_apply_focus_change(false, false, true, true));
        assert!(!should_apply_focus_change(true, true, true, true));
        assert!(should_apply_focus_change(false, false, true, false));
        assert!(should_apply_focus_change(true, false, false, false));
        assert!(should_apply_focus_change(false, true, false, false));
        assert!(!should_apply_focus_change(false, false, false, false));
    }
}
