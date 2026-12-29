//! Accessibility tree built from the same regions used for hit testing and keyboard focus.

use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{
    Action, Node, NodeId, Rect as AccessRect, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};

use crate::model::UiModel;
use crate::scene::{Region, Target};
use crate::state::Ui;

const ROOT: NodeId = NodeId(0);
/// Even, so it can never match a control's id.
const CLOCK: NodeId = NodeId(2);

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
    for region in &ui.scene().regions {
        let Some(target) = region.target else {
            continue;
        };
        let id = node_id(target);
        children.push(id);
        nodes.push((id, describe(ui, region, target, scale)));
    }

    // The clock is drawn as character art, so its time is spelled out here.
    if ui.scene().start.is_some() && !model.clock.is_empty() {
        let mut clock = Node::new(Role::Label);
        clock.set_value(model.clock.clone());
        children.push(CLOCK);
        nodes.push((CLOCK, clock));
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

fn describe(ui: &Ui, region: &Region, target: Target, scale: f64) -> Node {
    let mut node = Node::new(region.role);
    node.set_label(region.label.clone());
    let edge = |value: f32| f64::from(value) * scale;
    node.set_bounds(AccessRect {
        x0: edge(region.rect.x),
        y0: edge(region.rect.y),
        x1: edge(region.rect.right()),
        y1: edge(region.rect.bottom()),
    });
    if region.enabled {
        node.add_action(Action::Click);
        node.add_action(Action::Focus);
    } else {
        node.set_disabled();
    }
    if target.is_field() {
        node.set_value(ui.field(target).text().to_string());
    }
    if let Some(selected) = region.selected {
        if region.role == Role::Tab {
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
