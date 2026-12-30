//! Accessibility tree built from the same regions used for hit testing and keyboard focus.

use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{
    Action, Live, Node, NodeId, Rect as AccessRect, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};

use crate::geometry::Rect;
use crate::model::UiModel;
use crate::scene::{Region, Target};
use crate::state::Ui;

const ROOT: NodeId = NodeId(0);
/// Control ids are always odd, so this never collides with one.
const STATUS: NodeId = NodeId(2);
const CLOCK: NodeId = NodeId(4);
const MENU: NodeId = NodeId(6);
const DIALOG: NodeId = NodeId(8);

/// Stable node id for a target, so screen readers can track a control across frames.
fn node_id(target: Target) -> NodeId {
    let mut hasher = DefaultHasher::new();
    target.hash(&mut hasher);
    NodeId(hasher.finish() | 1)
}

/// Find the control a screen reader is referring to.
#[must_use]
pub fn target_for_node(ui: &Ui, id: NodeId) -> Option<Target> {
    ui.scene()
        .regions
        .iter()
        .filter(|region| region.enabled)
        .filter_map(|region| region.target)
        .find(|target| node_id(*target) == id)
}

/// Describe the current frame to assistive technology. Bounds are in physical pixels.
#[must_use]
pub fn access_tree(ui: &Ui, model: &UiModel, scale: f64) -> TreeUpdate {
    let mut nodes = Vec::new();
    let mut children = Vec::new();
    // A right-click menu or a dropdown's list is on top, so everything after it is one of its rows.
    let mut menu: Option<(&Region, Vec<NodeId>)> = None;
    let mut in_dialog = Vec::new();
    for region in &ui.scene().regions {
        let Some(target) = region.target else {
            if matches!(region.role, Role::Menu | Role::ListBox) {
                menu = Some((region, Vec::new()));
            }
            continue;
        };
        if let (Target::Search, Some(start)) = (target, &ui.scene().start) {
            // The clock is drawn from characters, so give its time as plain text.
            let mut clock = Node::new(Role::Label);
            clock.set_label("Time");
            clock.set_value(model.clock.clone());
            clock.set_bounds(bounds(start.clock, scale));
            children.push(CLOCK);
            nodes.push((CLOCK, clock));
        }
        let id = node_id(target);
        match &mut menu {
            Some((_, rows)) => rows.push(id),
            None if target.is_in_dialog() => in_dialog.push(id),
            None => children.push(id),
        }
        nodes.push((id, describe(ui, region, target, scale)));
    }
    if let (Some(view), Some(dialog)) = (&ui.scene().dialog, &ui.state.dialog) {
        let mut node = Node::new(Role::AlertDialog);
        node.set_label(view.heading.clone());
        node.set_description(dialog.message().to_string());
        node.set_live(Live::Polite);
        node.set_bounds(bounds(view.rect, scale));
        node.set_children(in_dialog);
        children.push(DIALOG);
        nodes.push((DIALOG, node));
    }
    if let Some((region, rows)) = menu {
        let mut node = Node::new(region.role);
        node.set_label(region.label.clone());
        node.set_bounds(bounds(region.rect, scale));
        node.set_children(rows);
        children.push(MENU);
        nodes.push((MENU, node));
    }

    if let Some(text) = ui.state.announcement() {
        let mut status = Node::new(Role::Status);
        status.set_label("Bolt");
        status.set_value(text);
        status.set_live(Live::Polite);
        children.push(STATUS);
        nodes.push((STATUS, status));
    }

    let mut root = Node::new(Role::Window);
    let page = model.active().map_or("New tab", crate::model::tab_title);
    root.set_label(format!("{page} – Blitz"));
    root.set_children(children);
    nodes.push((ROOT, root));

    TreeUpdate {
        nodes,
        tree: Some(TreeInfo::new(ROOT)),
        tree_id: TreeId::ROOT,
        focus: ui.focused().map_or(ROOT, node_id),
    }
}

fn bounds(rect: Rect, scale: f64) -> AccessRect {
    let edge = |value: f32| f64::from(value) * scale;
    AccessRect {
        x0: edge(rect.x),
        y0: edge(rect.y),
        x1: edge(rect.right()),
        y1: edge(rect.bottom()),
    }
}

fn describe(ui: &Ui, region: &Region, target: Target, scale: f64) -> Node {
    let mut node = Node::new(region.role);
    node.set_label(region.label.clone());
    // The panel itself only holds the focus. With bounds, it would cover its own controls for
    // anyone who explores by touch or pointer.
    let is_panel = target == Target::AiPanel;
    if !is_panel {
        node.set_bounds(bounds(region.rect, scale));
    }
    if region.enabled {
        if !is_panel {
            node.add_action(Action::Click);
        }
        node.add_action(Action::Focus);
    } else {
        node.set_disabled();
    }
    if target.is_field() {
        node.set_value(ui.shown_field(target).text().to_string());
    }
    if let Some(selected) = region.selected {
        if matches!(region.role, Role::Tab | Role::ListBoxOption) {
            node.set_selected(selected);
        } else {
            node.set_toggled(if selected {
                Toggled::True
            } else {
                Toggled::False
            });
        }
    }
    node
}
