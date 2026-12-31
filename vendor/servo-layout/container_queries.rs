/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

//! Blitz: sizes for CSS container queries, which Servo doesn't measure.
//!
//! Styles inside a container depend on its size, which only layout knows. So layout measures all
//! containers when it is done. If a size changed, [`measure_containers`] marks what is inside for
//! styling, and the caller styles and lays out again.

#![expect(unsafe_code)]

use app_units::Au;
use euclid::default::Size2D;
use layout_api::{DangerousStyleElement, LayoutElement};
use rustc_hash::FxHashSet;
use script::layout_dom::ServoDangerousStyleElement;
use style::data::ElementData;
use style::dom::{TElement, TNode};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::ComputedValues;
use style::selector_parser::RestyleDamage;

use crate::context::LayoutContext;
use crate::dom::NodeExt;
use crate::style_ext::ComputedValuesExt;

/// How often to style and lay out again without getting further down in nested containers, before
/// leaving the page as it is.
pub(crate) const CONTAINER_PATIENCE: usize = 10;

/// Note the sizes of all size containers, and mark the contents of those that changed for styling.
/// Returns in how many containers the outermost changed one is, or `None` if nothing changed.
///
/// What got its first styles in this very layout is styled as if for the first time again. Nobody
/// has seen those styles, so no transition may start from them, and no animation may stay that only
/// they asked for.
///
/// Must only be called while no layout workers run.
pub(crate) fn measure_containers(
    root: ServoDangerousStyleElement<'_>,
    context: &LayoutContext<'_>,
) -> Option<usize> {
    let mut outermost = None;
    let mut starting_over = FxHashSet::default();
    let mut pseudos_starting_over = FxHashSet::default();
    let mut unvisited = vec![(root, 0, false)];
    while let Some((element, mut level, mut in_changed)) = unvisited.pop() {
        let Some(style_data) = element.layout_element().style_data() else {
            // Nothing below has styles either.
            continue;
        };
        let is_new = style_data.element_data.first_styled_in() == context.layout_number;
        let old_size = style_data.element_data.container_size();
        let new_size = {
            let data = style_data.element_data.borrow();
            data.styles
                .get_primary()
                .filter(|style| style.get_container_type().is_size_container_type())
                .map(|style| contained_size(element, style))
        };
        if new_size.unwrap_or_default() != old_size {
            style_data
                .element_data
                .set_container_size(new_size.unwrap_or_default());
        }
        if in_changed && is_new {
            // The size stays: it most likely is right already, which saves a round.
            let mut data = element.mutate_data().expect("It has styles");
            *data = ElementData::default();
            data.damage = RestyleDamage::reconstruct();
            starting_over.insert(element.as_node().opaque());
        }
        if let Some(new_size) = new_size {
            if new_size != old_size && !in_changed {
                in_changed = true;
                outermost = Some(outermost.map_or(level, |outermost: usize| outermost.min(level)));
                style_contents_again(element, is_new);
                if is_new {
                    pseudos_starting_over.insert(element.as_node().opaque());
                }
            }
            level += 1;
        }
        unvisited.extend(
            element
                .traversal_children()
                .filter_map(|child| child.as_element())
                .map(|child| (child, level, in_changed)),
        );
    }

    if !starting_over.is_empty() || !pseudos_starting_over.is_empty() {
        context
            .style_context
            .animations
            .sets
            .write()
            .retain(|key, set| {
                let starts_over = starting_over.contains(&key.node) ||
                    key.pseudo_element.is_some() && pseudos_starting_over.contains(&key.node);
                if !starts_over {
                    return true;
                }
                set.animations.retain(|animation| !animation.is_new);
                set.transitions.retain(|transition| !transition.is_new);
                !set.animations.is_empty() || !set.transitions.is_empty()
            });
    }
    outermost
}

/// The size of the content box, on the sides that are contained.
fn contained_size(
    element: ServoDangerousStyleElement<'_>,
    style: &ComputedValues,
) -> Size2D<Option<Au>> {
    let size = element
        .layout_element()
        .as_node()
        .with_fragments(|fragments| {
            let fragment = fragments
                .iter()
                .find_map(|fragment| fragment.retrieve_box_fragment())?;
            let flags = fragment.base.flags;
            let size = fragment.content_rect().size;
            style
                .contains_inline_size(flags)
                .then_some((size, style.contains_block_size(flags)))
        })
        .flatten();
    let Some((size, both_sides)) = size else {
        return Size2D::default();
    };
    let is_horizontal = style.writing_mode.is_horizontal();
    Size2D::new(
        (both_sides || is_horizontal).then_some(size.width),
        (both_sides || !is_horizontal).then_some(size.height),
    )
}

/// Mark the contents of a container for styling.
fn style_contents_again(element: ServoDangerousStyleElement<'_>, is_new: bool) {
    {
        let mut data = element
            .mutate_data()
            .expect("Containers that were measured have styles");
        if is_new {
            data.styles.pseudos = Default::default();
            data.damage.insert(RestyleDamage::reconstruct());
        }
        data.hint.insert(RestyleHint::restyle_subtree());
    }
    let mut ancestor = Some(element);
    while let Some(element) = ancestor {
        unsafe { element.set_dirty_descendants() };
        ancestor = element.traversal_parent();
    }
}
