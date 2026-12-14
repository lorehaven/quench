//! What a browser draws itself: the list of a `<select>`, copying text that is not in a field, and keeping the focused
//! field where it can be seen.

use quench_ui::{Event, Renderer as _};

use crate::NodeId;
use crate::dom::{Dom, Kind, NativeRenderer};
use crate::input::{field_value, is_text_field};

/// How far inside the visible part of the window a revealed field is put, in CSS pixels.
const REVEAL_MARGIN: f32 = 12.0;

/// Text that can be copied, and where it is on the screen (`x, y, width, height`).
#[derive(Debug, Clone, PartialEq)]
pub struct Selectable {
    pub text: String,
    pub rect: (f32, f32, f32, f32),
}

/// The open list of a `<select>`: drawn as part of the document, over everything else.
#[derive(Debug, Clone)]
pub(crate) struct Picker {
    select: usize,
    overlay: usize,
    /// The row and the `<option>` it stands for.
    rows: Vec<(usize, usize)>,
    /// What focus was trapped in before the list took it.
    trap: Option<usize>,
}

/// The text under `id`, spaces run together unless it is preformatted.
fn text_under(dom: &Dom, id: usize, preformatted: bool) -> String {
    fn walk(dom: &Dom, id: usize, out: &mut String) {
        match &dom.nodes[id].kind {
            Kind::Text(t) => out.push_str(t),
            Kind::Element { tag, .. } if tag == "br" => out.push('\n'),
            Kind::Element { tag, .. } if matches!(tag.as_str(), "script" | "style") => {}
            _ => {
                if dom.attr(id, "hidden").is_none() {
                    dom.nodes[id]
                        .children
                        .iter()
                        .for_each(|c| walk(dom, *c, out));
                }
            }
        }
    }
    let mut out = String::new();
    walk(dom, id, &mut out);
    if preformatted {
        out.trim_end().to_string()
    } else {
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }
}

/// The `<option>`s of a select, those in an `<optgroup>` included.
fn options_of(dom: &Dom, select: usize) -> Vec<usize> {
    let mut out = Vec::new();
    for c in &dom.nodes[select].children {
        match dom.tag(*c) {
            Some("option") => out.push(*c),
            Some(_) | None => out.extend(options_of(dom, *c)),
        }
    }
    out
}

fn option_value(dom: &Dom, option: usize) -> String {
    dom.attr(option, "value")
        .map_or_else(|| text_under(dom, option, false), String::from)
}

fn option_label(dom: &Dom, option: usize) -> String {
    dom.attr(option, "label")
        .map_or_else(|| text_under(dom, option, false), String::from)
}

/// The option a select shows: the `selected` one, else the one its value names, else the first.
fn selected_option(dom: &Dom, select: usize) -> Option<usize> {
    let options = options_of(dom, select);
    options
        .iter()
        .find(|o| dom.attr(**o, "selected").is_some())
        .or_else(|| {
            let value = dom.attr(select, "value")?;
            options.iter().find(|o| option_value(dom, **o) == value)
        })
        .or_else(|| options.first())
        .copied()
}

/// What a closed select reads.
pub(crate) fn select_label(dom: &Dom, select: usize) -> String {
    selected_option(dom, select).map_or_else(String::new, |o| option_label(dom, o))
}

/// Whether `id` is a date or a time input, which a host fills with its own picker.
pub(crate) fn is_picked_field(dom: &Dom, id: usize) -> bool {
    dom.tag(id) == Some("input") && matches!(dom.attr(id, "type"), Some("date" | "time"))
}

fn ancestor(dom: &Dom, id: usize, wanted: impl Fn(&str) -> bool) -> Option<usize> {
    let mut at = Some(id);
    while let Some(n) = at {
        if dom.tag(n).is_some_and(&wanted) {
            return Some(n);
        }
        at = dom.nodes[n].parent;
    }
    None
}

impl NativeRenderer {
    /// Has the next frame drawn although the document did not change (a host that draws over it).
    pub fn invalidate(&self) {
        self.dom.borrow_mut().ui.dirty = true;
    }

    /// Gives a select, a date or a time input a new value, as the person choosing it: `input` and `change` follow.
    pub(crate) fn pick_value(&self, id: usize, value: &str) {
        let element = NodeId(id);
        self.set_attr(&element, "value", value);
        self.dispatch(id, &Event::Input(value.to_string()), true);
        self.dispatch(id, &Event::Change(value.to_string()), true);
    }

    /// Opens the list of a select.
    pub(crate) fn open_picker(&self, select: usize) {
        self.close_picker();
        let options: Vec<(usize, String, bool)> = {
            let dom = self.dom.borrow();
            if dom.attr(select, "disabled").is_some() {
                return;
            }
            let chosen = selected_option(&dom, select);
            options_of(&dom, select)
                .into_iter()
                .filter(|o| dom.attr(*o, "disabled").is_none())
                .map(|o| (o, option_label(&dom, o), Some(o) == chosen))
                .collect()
        };
        if options.is_empty() {
            return;
        }
        let element = |tag: &str, class: &str| {
            let node = self.create_element(tag);
            self.set_attr(&node, "class", class);
            node
        };
        // Divs, not buttons: a page's own style for its buttons must not reach the list.
        let overlay = element("div", "q-picker");
        let list = element("div", "q-picker-list");
        self.insert(&overlay, &list, None);
        let mut rows = Vec::new();
        for (option, label, chosen) in options {
            let row = element("div", "q-picker-option");
            self.set_attr(&row, "role", "button");
            self.set_attr(&row, "tabindex", "0");
            self.set_attr(&row, "aria-selected", if chosen { "true" } else { "false" });
            let text = self.create_text(&label);
            self.insert(&row, &text, None);
            self.insert(&list, &row, None);
            rows.push((row.0, option));
        }
        self.insert(&self.root(), &overlay, None);
        let mut dom = self.dom.borrow_mut();
        let trap = dom.ui.trap.replace(overlay.0);
        dom.ui.picker = Some(Picker {
            select,
            overlay: overlay.0,
            rows,
            trap,
        });
    }

    /// Closes the list of a select. Returns whether one was open.
    pub(crate) fn close_picker(&self) -> bool {
        let Some(picker) = self.dom.borrow_mut().ui.picker.take() else {
            return false;
        };
        self.remove(&self.root(), &NodeId(picker.overlay));
        let attached = self.dom.borrow().nodes[picker.select].parent.is_some();
        {
            let mut dom = self.dom.borrow_mut();
            dom.ui.trap = picker.trap;
            dom.ui.focused = None;
            dom.ui.touch();
        }
        if attached {
            self.focus_node(picker.select, false);
        }
        true
    }

    /// A click while a list is open: a row chooses its option, anywhere else closes the list. Returns whether the
    /// click was the list's (the page does not hear it then).
    pub(crate) fn picker_click(&self, node: usize) -> bool {
        let chosen = {
            let dom = self.dom.borrow();
            let Some(picker) = &dom.ui.picker else {
                return false;
            };
            let mut at = Some(node);
            let mut row = None;
            while let (Some(n), None) = (at, row) {
                row = picker.rows.iter().find(|(r, _)| *r == n).map(|(_, o)| *o);
                at = dom.nodes[n].parent;
            }
            row.map(|option| (picker.select, option))
        };
        self.close_picker();
        let Some((select, option)) = chosen else {
            return true;
        };
        let (value, others, changed) = {
            let dom = self.dom.borrow();
            (
                option_value(&dom, option),
                options_of(&dom, select),
                selected_option(&dom, select) != Some(option),
            )
        };
        if changed {
            for other in others {
                self.remove_attr(&NodeId(other), "selected");
            }
            self.set_attr(&NodeId(option), "selected", "");
            self.pick_value(select, &value);
        }
        true
    }

    /// The text a long press at `(x, y)` offers to copy: the paragraph, list item, heading or code block there, else
    /// the nearest element with text of its own. None on a control, which a press means something else to.
    #[must_use]
    pub fn selectable_at(&self, x: f32, y: f32) -> Option<Selectable> {
        let hit = self.element_at(x, y)?.0;
        let block = {
            let dom = self.dom.borrow();
            if ancestor(&dom, hit, |t| {
                matches!(
                    t,
                    "input" | "textarea" | "select" | "button" | "a" | "label"
                )
            })
            .is_some()
            {
                return None;
            }
            let has_text = |n: usize| {
                dom.nodes[n]
                    .children
                    .iter()
                    .any(|c| matches!(&dom.nodes[*c].kind, Kind::Text(t) if !t.trim().is_empty()))
            };
            ancestor(&dom, hit, |t| {
                matches!(
                    t,
                    "p" | "pre" | "li" | "td" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                )
            })
            .or_else(|| {
                let mut at = Some(hit);
                while let Some(n) = at {
                    if has_text(n) {
                        return Some(n);
                    }
                    at = dom.nodes[n].parent;
                }
                None
            })?
        };
        let rect = self.screen_rect(block)?;
        let dom = self.dom.borrow();
        let preformatted = ancestor(&dom, block, |t| t == "pre").is_some();
        let text = text_under(&dom, block, preformatted);
        (!text.is_empty()).then_some(Selectable { text, rect })
    }

    /// Scrolls the focused text field into the part of the window that the system bars and the keyboard leave
    /// (the safe area). A host calls this when that part changes.
    pub fn reveal_focused_field(&self) {
        self.ensure_layout();
        let Some(field) = ({
            let dom = self.dom.borrow();
            dom.ui.focused.filter(|f| is_text_field(&dom, *f))
        }) else {
            return;
        };
        let Some((_, y, _, h)) = self.screen_rect(field) else {
            return;
        };
        let by = {
            let dom = self.dom.borrow();
            let margin = REVEAL_MARGIN * dom.zoom;
            let (top, bottom) = (
                dom.safe_area[0] + margin,
                dom.viewport.1 - dom.safe_area[2] - margin,
            );
            if y + h > bottom {
                // A field taller than what is left shows its start.
                (y + h - bottom).min(y - top)
            } else if y < top {
                y - top
            } else {
                return;
            }
        };
        self.scroll_up_to(field, by);
    }

    /// What kind of value the element with this accessibility id takes, for a host to choose its keyboard or picker
    /// by: `select`, `textarea`, `date:2026-12-14` (the picked fields carry their value), its `inputmode`, or its
    /// type where that says something (`number`, `email`, `url`, `tel`, `search`).
    #[must_use]
    pub fn input_kind(&self, id: usize) -> Option<String> {
        let dom = self.dom.borrow();
        match dom.tag(id)? {
            tag @ ("select" | "textarea") => Some(tag.to_string()),
            "input" if is_picked_field(&dom, id) => Some(format!(
                "{}:{}",
                dom.attr(id, "type")?,
                field_value(&dom, id)
            )),
            "input" => dom
                .attr(id, "inputmode")
                .filter(|m| !m.is_empty())
                .or_else(|| {
                    dom.attr(id, "type")
                        .filter(|t| matches!(*t, "number" | "email" | "url" | "tel" | "search"))
                })
                .map(String::from),
            _ => None,
        }
    }
}
