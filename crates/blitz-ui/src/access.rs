//! Accessibility tree built from the same regions used for hit testing and keyboard focus.

use std::hash::{DefaultHasher, Hash, Hasher};

use accesskit::{
    Action, Live, Node, NodeId, Rect as AccessRect, Role, Toggled, TreeId, TreeInfo, TreeUpdate,
};

use crate::agent::{StepState, TaskStatus};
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
const PILL: NodeId = NodeId(10);
/// Task progress nodes use even ids from here upward so they never collide with control ids.
const FIRST_PROGRESS: u64 = 12;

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
    // Non-live agent and step progress, before interactive controls so nothing is occluded.
    if let (Some(ai), Some(task)) = (&ui.scene().ai, ui.state.tasks.last())
        && let Some(view) = ai.tasks.last()
    {
        let mut next_id = FIRST_PROGRESS;
        let paused = task.status() == TaskStatus::Paused;
        let mut push_label = |label: String, rect: Rect| {
            let id = NodeId(next_id);
            next_id += 2;
            let mut node = Node::new(Role::Label);
            node.set_label(label);
            if let Some(clipped) = clip_rect(rect, ai.conversation) {
                node.set_bounds(bounds(clipped, scale));
            }
            children.push(id);
            nodes.push((id, node));
        };
        for (rect, agent) in view.agents.iter().zip(&task.agents) {
            let activity = if paused {
                "Paused"
            } else if agent.activity.is_empty() {
                "Waiting"
            } else {
                agent.activity.as_str()
            };
            push_label(format!("{}: {activity}", agent.name), *rect);
        }
        for (rect, step) in view.steps.iter().zip(&task.steps) {
            let state = match step.state {
                StepState::Waiting => "waiting",
                StepState::Running if paused => "paused",
                StepState::Running => "running",
                StepState::Done => "done",
                StepState::Flagged => "flagged",
            };
            push_label(format!("{}, {state}", step.label), *rect);
        }
    }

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
            None if target == Target::PagePause => {
                if let Some(pill) = &ui.scene().page_pill {
                    let mut node = Node::new(Role::Status);
                    node.set_label(pill.status_label.clone());
                    node.set_bounds(bounds(pill.rect, scale));
                    node.set_children(vec![id]);
                    children.push(PILL);
                    nodes.push((PILL, node));
                } else {
                    children.push(id);
                }
            }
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

fn clip_rect(rect: Rect, clip: Rect) -> Option<Rect> {
    let x0 = rect.x.max(clip.x);
    let y0 = rect.y.max(clip.y);
    let x1 = rect.right().min(clip.right());
    let y1 = rect.bottom().min(clip.bottom());
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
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
