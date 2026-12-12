//! Platform-independent mapping from a [`DomNodeSpec`] to the DOM attributes the bridge manages.
//!
//! The DOM layer computes the full attribute list for a node's old and new spec and writes only
//! the entries that differ, so no attribute can go stale because a hand-written "did this
//! change?" check forgot one of the spec fields it depends on.
#![cfg_attr(not(target_arch = "wasm32"), allow(dead_code))]

use egui::accesskit::{Invalid, Live, NodeId, Orientation, Toggled};

use crate::mapper::{DomNodeSpec, DomTag};

/// Every attribute the bridge manages, in write order (`type` before `min` / `max` / `step`),
/// with `None` meaning "absent".
pub(crate) type Attributes = Vec<(&'static str, Option<String>)>;

/// The DOM `id` of a mirrored node, used for `aria-controls` and other id references.
pub(crate) fn dom_element_id(bridge_id: u64, node_id: NodeId) -> String {
    format!("egui-ak-{bridge_id}-{}", node_id.0)
}

/// Returns `url` if it uses an allow-listed scheme (`http`, `https`, `mailto`, or a `#`
/// fragment), otherwise `"#"`, so `javascript:` and other active schemes never reach `href`.
pub(crate) fn safe_href(url: Option<&str>) -> &str {
    // Compare bytes: slicing the `&str` at a fixed index panics on non-ASCII URLs.
    let has_scheme = |u: &str, scheme: &str| {
        u.as_bytes()
            .get(..scheme.len())
            .is_some_and(|b| b.eq_ignore_ascii_case(scheme.as_bytes()))
    };
    match url {
        Some(u)
            if ["https://", "http://", "mailto:"]
                .iter()
                .any(|s| has_scheme(u, s))
                || u.starts_with('#') =>
        {
            u
        }
        _ => "#",
    }
}

/// Tags the browser makes focusable without a `tabindex`.
pub(crate) fn natively_focusable(tag: DomTag) -> bool {
    matches!(
        tag,
        DomTag::Button | DomTag::Input | DomTag::TextArea | DomTag::Anchor
    )
}

/// The `role` attribute: the spec's role, adjusted where the element would otherwise be
/// unnamed or invalid.
pub(crate) fn effective_role_for(spec: &DomNodeSpec) -> Option<&'static str> {
    let base_role = match spec.aria_role {
        Some("meter" | "scrollbar") if spec.numeric_value.is_none() => None,
        other => other,
    };
    if base_role.is_none()
        && spec.tag == DomTag::Div
        && (spec.label.is_some() || spec.description.is_some())
    {
        Some("group")
    } else {
        base_role
    }
}

/// Accessible name written to `aria-label`: the explicit label, else a role-based fallback.
pub(crate) fn accessible_name(spec: &DomNodeSpec) -> Option<&str> {
    spec.label
        .as_deref()
        .or_else(|| match effective_role_for(spec) {
            Some("dialog") => Some("Dialog"),
            Some("alertdialog") => Some("Alert dialog"),
            Some("progressbar") => Some("Progress"),
            Some("listbox") => Some("Options"),
            Some("combobox") => spec
                .value
                .as_deref()
                .filter(|s| !s.is_empty())
                .or(Some("Select")),
            Some("spinbutton") => Some("Numeric input"),
            _ => None,
        })
}

/// `aria-expanded` and `aria-controls`, which also depend on the children hoisted out of a
/// leaf element (popups attached to a button, for example).
pub(crate) fn disclosure(
    spec: &DomNodeSpec,
    hoisted: Option<&[NodeId]>,
    bridge_id: u64,
) -> [(&'static str, Option<String>); 2] {
    let hoisted = hoisted.filter(|children| !children.is_empty());
    let expanded = if hoisted.is_some() {
        Some(true)
    } else if spec.expanded.is_some() {
        spec.expanded
    } else if effective_role_for(spec) == Some("combobox") {
        Some(false)
    } else {
        None
    };
    let controls = hoisted.map(|children| {
        children
            .iter()
            .map(|child_id| dom_element_id(bridge_id, *child_id))
            .collect::<Vec<_>>()
            .join(" ")
    });
    [
        ("aria-expanded", expanded.map(|e| e.to_string())),
        ("aria-controls", controls),
    ]
}

/// Text written as the element's content, for tags and roles that carry their name as text.
/// The DOM layer only writes it while the element has no mirrored child elements.
pub(crate) fn text_content(spec: &DomNodeSpec) -> Option<&str> {
    let role = effective_role_for(spec);
    let text_bearing = matches!(
        spec.tag,
        DomTag::Span | DomTag::Heading | DomTag::Anchor | DomTag::ListItem
    ) || (spec.tag == DomTag::Button && role == Some("combobox"))
        || (spec.tag == DomTag::Div
            && matches!(
                role,
                Some(
                    "option"
                        | "listitem"
                        | "treeitem"
                        | "cell"
                        | "gridcell"
                        | "columnheader"
                        | "rowheader"
                        | "tooltip"
                )
            ));
    text_bearing.then(|| {
        spec.value
            .as_deref()
            .or(spec.label.as_deref())
            .unwrap_or("")
    })
}

/// How a mirrored element is operated, stamped on it as `data-ak-kind` so DOM event listeners
/// can classify an event without reaching into the bridge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum InteractionKind {
    None,
    Click,
    Text,
    Numeric { unstepped: bool },
}

impl InteractionKind {
    pub(crate) fn from_spec(spec: &DomNodeSpec) -> Self {
        if spec.disabled {
            return Self::None;
        }
        match spec.tag {
            DomTag::Input => match spec.input_type {
                Some("checkbox" | "radio") => Self::Click,
                Some("range") => Self::Numeric {
                    unstepped: spec.numeric_step.is_none(),
                },
                Some("number") if spec.aria_role == Some("spinbutton") => Self::Numeric {
                    unstepped: spec.numeric_step.is_none(),
                },
                _ => Self::Text,
            },
            DomTag::TextArea => Self::Text,
            DomTag::Button | DomTag::Anchor => Self::Click,
            _ if spec.clickable => Self::Click,
            _ => Self::None,
        }
    }

    /// The `data-ak-kind` value.
    pub(crate) fn attr(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Click => Some("click"),
            Self::Text => Some("text"),
            Self::Numeric { unstepped: false } => Some("numeric"),
            Self::Numeric { unstepped: true } => Some("numeric-any"),
        }
    }

    /// Reads back a `data-ak-kind` value.
    pub(crate) fn from_attr(value: Option<&str>) -> Self {
        match value {
            Some("click") => Self::Click,
            Some("text") => Self::Text,
            Some("numeric") => Self::Numeric { unstepped: false },
            Some("numeric-any") => Self::Numeric { unstepped: true },
            _ => Self::None,
        }
    }
}

/// Whether the node is an `<input>` whose numeric value, `min`, `max` and `step` are mirrored.
pub(crate) fn is_stepper(spec: &DomNodeSpec) -> bool {
    spec.input_type == Some("range") || spec.aria_role == Some("spinbutton")
}

/// The full set of attributes the bridge manages for `spec`.
pub(crate) fn dom_attributes(
    spec: &DomNodeSpec,
    hoisted: Option<&[NodeId]>,
    bridge_id: u64,
) -> Attributes {
    let role = effective_role_for(spec);
    let range_aria = matches!(
        role,
        Some("slider" | "spinbutton" | "progressbar" | "scrollbar" | "meter" | "separator")
    ) || matches!(spec.input_type, Some("range" | "number"));
    let flag = |on: bool, value: &str| on.then(|| value.to_owned());
    let range_number = |n: Option<f64>| range_aria.then_some(n).flatten().map(|v| v.to_string());
    let stepper = is_stepper(spec);
    let stepper_number = |n: Option<f64>| stepper.then_some(n).flatten().map(|v| v.to_string());
    let one_based = |n: Option<usize>| n.and_then(|v| v.checked_add(1)).map(|v| v.to_string());
    let count = |n: Option<usize>| n.map(|v| v.to_string());

    let toggled = spec.toggled.map(|t| match t {
        Toggled::True => "true",
        Toggled::False => "false",
        Toggled::Mixed => "mixed",
    });
    let (pressed, selected, checked) =
        if spec.tag == DomTag::Button && matches!(role, None | Some("button")) {
            (toggled, None, None)
        } else if matches!(
            role,
            Some("option" | "tab" | "treeitem" | "gridcell" | "row")
        ) {
            let selected = spec
                .toggled
                .map(|t| if t == Toggled::True { "true" } else { "false" });
            (None, selected, None)
        } else if matches!(
            role,
            Some("checkbox" | "radio" | "switch" | "menuitemcheckbox" | "menuitemradio")
        ) || matches!(spec.input_type, Some("checkbox" | "radio"))
        {
            (None, None, toggled)
        } else {
            (None, None, None)
        };
    let [(_, expanded), (_, controls)] = disclosure(spec, hoisted, bridge_id);

    vec![
        ("role", role.map(str::to_owned)),
        // Compared by value, so a value change (a keystroke) never rewrites an unchanged
        // name, which screen readers would announce again.
        ("aria-label", accessible_name(spec).map(str::to_owned)),
        ("aria-description", spec.description.clone()),
        ("placeholder", spec.placeholder.clone()),
        (
            "aria-valuetext",
            (range_aria && spec.numeric_value.is_some())
                .then(|| spec.value.clone())
                .flatten(),
        ),
        ("aria-level", count(spec.heading_level)),
        ("aria-modal", flag(spec.modal, "true")),
        (
            "aria-live",
            match spec.live {
                Some(Live::Polite) => Some("polite".to_owned()),
                Some(Live::Assertive) => Some("assertive".to_owned()),
                _ => None,
            },
        ),
        ("aria-multiline", flag(spec.tag == DomTag::TextArea, "true")),
        ("aria-required", flag(spec.required, "true")),
        (
            "aria-invalid",
            spec.invalid.map(|inv| {
                match inv {
                    Invalid::True => "true",
                    Invalid::Grammar => "grammar",
                    Invalid::Spelling => "spelling",
                }
                .to_owned()
            }),
        ),
        (
            // Only emitted when the application explicitly sets an AccessKit autocomplete mode.
            "aria-autocomplete",
            matches!(spec.tag, DomTag::Input | DomTag::TextArea)
                .then_some(spec.auto_complete)
                .flatten()
                .map(str::to_owned),
        ),
        (
            "aria-errormessage",
            spec.error_message.map(|id| dom_element_id(bridge_id, id)),
        ),
        (
            "aria-describedby",
            (!spec.described_by.is_empty()).then(|| {
                spec.described_by
                    .iter()
                    .map(|id| dom_element_id(bridge_id, *id))
                    .collect::<Vec<_>>()
                    .join(" ")
            }),
        ),
        (
            "aria-activedescendant",
            spec.active_descendant
                .map(|id| dom_element_id(bridge_id, id)),
        ),
        (
            "aria-orientation",
            spec.orientation.map(|o| {
                match o {
                    Orientation::Horizontal => "horizontal",
                    Orientation::Vertical => "vertical",
                }
                .to_owned()
            }),
        ),
        ("aria-posinset", one_based(spec.position_in_set)),
        ("aria-setsize", count(spec.size_of_set)),
        ("aria-rowcount", count(spec.row_count)),
        ("aria-colcount", count(spec.column_count)),
        ("aria-rowindex", one_based(spec.row_index)),
        ("aria-colindex", one_based(spec.column_index)),
        (
            "type",
            spec.input_type
                .map(str::to_owned)
                .or_else(|| (spec.tag == DomTag::Button).then(|| "button".to_owned())),
        ),
        (
            "href",
            (spec.tag == DomTag::Anchor && !spec.disabled)
                .then(|| safe_href(spec.url.as_deref()).to_owned()),
        ),
        (
            "disabled",
            flag(
                spec.disabled
                    && matches!(spec.tag, DomTag::Button | DomTag::Input | DomTag::TextArea),
                "",
            ),
        ),
        ("aria-disabled", flag(spec.disabled, "true")),
        ("readonly", flag(spec.read_only, "")),
        ("aria-readonly", flag(spec.read_only, "true")),
        ("aria-expanded", expanded),
        ("aria-controls", controls),
        ("aria-pressed", pressed.map(str::to_owned)),
        ("aria-selected", selected.map(str::to_owned)),
        ("aria-checked", checked.map(str::to_owned)),
        (
            "tabindex",
            flag(
                spec.focusable && !spec.disabled && !natively_focusable(spec.tag),
                "0",
            ),
        ),
        ("aria-valuemin", range_number(spec.numeric_min)),
        ("aria-valuemax", range_number(spec.numeric_max)),
        ("aria-valuenow", range_number(spec.numeric_value)),
        ("min", stepper_number(spec.numeric_min)),
        ("max", stepper_number(spec.numeric_max)),
        (
            "step",
            stepper.then(|| {
                spec.numeric_step
                    .map_or_else(|| "any".to_owned(), |s| s.to_string())
            }),
        ),
        (
            "data-ak-kind",
            InteractionKind::from_spec(spec).attr().map(str::to_owned),
        ),
    ]
}

/// The attribute writes that turn `old` (`None`: a fresh element) into `new`.
pub(crate) fn attribute_changes<'a>(
    old: Option<&'a Attributes>,
    new: &'a Attributes,
) -> impl Iterator<Item = (&'static str, Option<&'a str>)> {
    new.iter()
        .enumerate()
        .filter_map(move |(i, (name, value))| {
            let changed = match old {
                Some(old) => old[i].1 != *value,
                None => value.is_some(),
            };
            changed.then_some((*name, value.as_deref()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(tag: DomTag, aria_role: Option<&'static str>) -> DomNodeSpec {
        DomNodeSpec {
            id: NodeId(1),
            tag,
            aria_role,
            input_type: None,
            label: None,
            description: None,
            value: None,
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

    fn get<'a>(attrs: &'a Attributes, name: &str) -> Option<&'a str> {
        attrs
            .iter()
            .find(|(n, _)| *n == name)
            .and_then(|(_, v)| v.as_deref())
    }

    /// Applies `changes` to a model element, as the DOM layer does.
    fn apply(
        model: &mut std::collections::HashMap<&'static str, String>,
        old: Option<&Attributes>,
        new: &Attributes,
    ) {
        for (name, value) in attribute_changes(old, new) {
            match value {
                Some(v) => model.insert(name, v.to_owned()),
                None => model.remove(name),
            };
        }
    }

    #[test]
    fn safe_href_allows_listed_schemes_and_never_panics_on_non_ascii() {
        assert_eq!(
            safe_href(Some("HTTPS://example.com")),
            "HTTPS://example.com"
        );
        assert_eq!(safe_href(Some("mailto:a@b.c")), "mailto:a@b.c");
        assert_eq!(safe_href(Some("#top")), "#top");
        assert_eq!(safe_href(Some("javascript:alert(1)")), "#");
        assert_eq!(safe_href(None), "#");
        // Byte 7 / 8 falls inside a 3-byte char; `&u[..8]` used to panic here.
        assert_eq!(safe_href(Some("日本語のページ")), "#");

        // Random strings: never panics, and only ever passes an allowed scheme through.
        let pieces = [
            "https://",
            "HTTP://",
            "mailto:",
            "#",
            "javascript:",
            "日",
            "é",
            "😀",
            "a",
            ":",
        ];
        let mut seed: u64 = 0xD1B5_4A32_D192_ED03;
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for _ in 0..20_000 {
            let url: String = (0..next() % 5)
                .map(|_| pieces[(next() % pieces.len() as u64) as usize])
                .collect();
            let lower = url.to_ascii_lowercase();
            let allowed = ["https://", "http://", "mailto:", "#"]
                .iter()
                .any(|s| lower.starts_with(s));
            let expected = if allowed { url.as_str() } else { "#" };
            assert_eq!(safe_href(Some(&url)), expected, "{url:?}");
        }
    }

    #[test]
    fn toggle_state_uses_the_one_attribute_the_role_supports() {
        let mut button = spec(DomTag::Button, None);
        button.toggled = Some(Toggled::True);
        let attrs = dom_attributes(&button, None, 1);
        assert_eq!(get(&attrs, "aria-pressed"), Some("true"));
        assert_eq!(get(&attrs, "aria-checked"), None);

        let mut option = spec(DomTag::Div, Some("option"));
        option.toggled = Some(Toggled::Mixed);
        let attrs = dom_attributes(&option, None, 1);
        assert_eq!(get(&attrs, "aria-selected"), Some("false"));
        assert_eq!(get(&attrs, "aria-pressed"), None);

        let mut checkbox = spec(DomTag::Input, Some("checkbox"));
        checkbox.input_type = Some("checkbox");
        checkbox.toggled = Some(Toggled::Mixed);
        assert_eq!(
            get(&dom_attributes(&checkbox, None, 1), "aria-checked"),
            Some("mixed")
        );
    }

    #[test]
    fn hoisted_children_expand_and_control() {
        let attrs = dom_attributes(
            &spec(DomTag::Button, Some("combobox")),
            Some(&[NodeId(7), NodeId(9)]),
            3,
        );
        assert_eq!(get(&attrs, "aria-expanded"), Some("true"));
        assert_eq!(
            get(&attrs, "aria-controls"),
            Some("egui-ak-3-7 egui-ak-3-9")
        );
        let closed = dom_attributes(&spec(DomTag::Button, Some("combobox")), None, 3);
        assert_eq!(get(&closed, "aria-expanded"), Some("false"));
        assert_eq!(get(&closed, "aria-controls"), None);
    }

    #[test]
    fn a_value_change_does_not_rewrite_an_unchanged_name() {
        let mut before = spec(DomTag::Input, None);
        before.input_type = Some("text");
        before.label = Some("Note:".to_owned());
        before.value = Some("abc".to_owned());
        let mut after = before.clone();
        after.value = Some("ab".to_owned());
        let (old, new) = (
            dom_attributes(&before, None, 1),
            dom_attributes(&after, None, 1),
        );
        assert_eq!(attribute_changes(Some(&old), &new).count(), 0);
    }

    #[test]
    fn a_range_input_turned_text_drops_its_min_max_and_step() {
        let mut range = spec(DomTag::Input, Some("slider"));
        range.input_type = Some("range");
        range.numeric_min = Some(0.0);
        range.numeric_max = Some(10.0);
        let mut text = spec(DomTag::Input, None);
        text.input_type = Some("text");
        let (old, new) = (
            dom_attributes(&range, None, 1),
            dom_attributes(&text, None, 1),
        );
        let changes: Vec<_> = attribute_changes(Some(&old), &new).collect();
        for name in ["min", "max", "step"] {
            assert!(changes.contains(&(name, None)), "{name} must be removed");
        }
    }

    #[test]
    fn a_resize_handle_states_its_value_and_range() {
        // ARIA requires a value on a focusable separator, and egui gives panel handles one.
        let mut handle = spec(DomTag::Div, Some("separator"));
        handle.focusable = true;
        handle.numeric_value = Some(0.25);
        handle.numeric_min = Some(0.0);
        handle.numeric_max = Some(1.0);
        let attributes = dom_attributes(&handle, None, 1);
        let changes: Vec<_> = attribute_changes(None, &attributes).collect();
        for (name, value) in [
            ("aria-valuenow", "0.25"),
            ("aria-valuemin", "0"),
            ("aria-valuemax", "1"),
        ] {
            assert!(
                changes.contains(&(name, Some(value))),
                "{name} must be {value}: {changes:?}"
            );
        }
    }

    #[test]
    fn interaction_kind_round_trips_through_its_attribute() {
        for kind in [
            InteractionKind::None,
            InteractionKind::Click,
            InteractionKind::Text,
            InteractionKind::Numeric { unstepped: false },
            InteractionKind::Numeric { unstepped: true },
        ] {
            assert_eq!(InteractionKind::from_attr(kind.attr()), kind);
        }
        let mut disabled = spec(DomTag::Button, None);
        disabled.disabled = true;
        assert_eq!(
            get(&dom_attributes(&disabled, None, 1), "data-ak-kind"),
            None
        );
    }

    /// Diff-applying a random sequence of specs must leave the element exactly as writing the
    /// last spec onto a fresh element would.
    #[test]
    fn incremental_attribute_writes_match_a_fresh_element() {
        const TAGS: [DomTag; 6] = [
            DomTag::Div,
            DomTag::Button,
            DomTag::Input,
            DomTag::Anchor,
            DomTag::Span,
            DomTag::TextArea,
        ];
        const ROLES: [Option<&str>; 8] = [
            None,
            Some("checkbox"),
            Some("option"),
            Some("slider"),
            Some("spinbutton"),
            Some("combobox"),
            Some("dialog"),
            Some("tab"),
        ];
        let mut seed: u64 = 0xA076_1D64_78BD_642F;
        let mut next = |bound: usize| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed % bound as u64) as usize
        };
        for _ in 0..300 {
            let mut model = std::collections::HashMap::new();
            let mut old: Option<Attributes> = None;
            for _ in 0..20 {
                let mut s = spec(TAGS[next(TAGS.len())], ROLES[next(ROLES.len())]);
                s.input_type = [None, Some("text"), Some("range"), Some("checkbox")][next(4)];
                s.label = (next(2) == 0).then(|| format!("L{}", next(3)));
                s.value = (next(2) == 0).then(|| format!("V{}", next(3)));
                s.toggled = [None, Some(Toggled::True), Some(Toggled::Mixed)][next(3)];
                s.disabled = next(3) == 0;
                s.focusable = next(2) == 0;
                s.numeric_value = (next(2) == 0).then(|| next(5) as f64);
                s.numeric_min = (next(2) == 0).then_some(0.0);
                s.url = (next(2) == 0).then(|| "https://x".to_owned());
                let hoisted = [NodeId(4)];
                let hoisted = (next(3) == 0).then_some(&hoisted[..]);
                let new = dom_attributes(&s, hoisted, 1);
                apply(&mut model, old.as_ref(), &new);
                let mut fresh = std::collections::HashMap::new();
                apply(&mut fresh, None, &new);
                assert_eq!(model, fresh);
                old = Some(new);
            }
        }
    }
}
