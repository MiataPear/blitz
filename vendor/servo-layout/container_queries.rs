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
use script::layout_dom::ServoDangerousStyleElement;
use style::data::ElementData;
use style::dom::{TElement, TNode};
use style::invalidation::element::restyle_hints::RestyleHint;
use style::properties::ComputedValues;
use style::selector_parser::RestyleDamage;

use crate::dom::NodeExt;
use crate::style_ext::ComputedValuesExt;

/// How often to style and lay out again without getting further down in nested containers, before
/// leaving the page as it is.
pub(crate) const CONTAINER_PATIENCE: usize = 10;

/// What has to happen with the contents of an outer container.
#[derive(Clone, Copy, PartialEq)]
enum Contents {
    Stay,
    /// Styled again, from their current styles.
    Restyle,
    /// Styled as if for the first time.
    StartOver,
}

/// Note the sizes of all size containers, and mark the contents of those that changed for styling.
/// Returns in how many containers the outermost changed one is, or `None` if nothing changed.
///
/// Must only be called while no layout workers run.
pub(crate) fn measure_containers(root: ServoDangerousStyleElement<'_>) -> Option<usize> {
    let mut outermost = None;
    let mut unvisited = vec![(root, 0, Contents::Stay)];
    while let Some((element, mut level, mut contents)) = unvisited.pop() {
        let Some(style_data) = element.layout_element().style_data() else {
            // Nothing below has styles either.
            continue;
        };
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
        if contents == Contents::StartOver {
            // The size stays: it most likely is right already, which saves a round.
            let mut data = element.mutate_data().expect("It has styles");
            *data = ElementData::default();
            data.damage = RestyleDamage::reconstruct();
        }
        if let Some(new_size) = new_size {
            if new_size != old_size && contents != Contents::StartOver {
                outermost = Some(outermost.map_or(level, |outermost: usize| outermost.min(level)));
                // Styles that were made without knowing the size were never seen by anybody. If
                // they stayed, transitions would start from them.
                let start_over = old_size == Size2D::default();
                if start_over || contents == Contents::Stay {
                    style_contents_again(element, start_over);
                    contents = if start_over {
                        Contents::StartOver
                    } else {
                        Contents::Restyle
                    };
                }
            }
            level += 1;
        }
        unvisited.extend(
            element
                .traversal_children()
                .filter_map(|child| child.as_element())
                .map(|child| (child, level, contents)),
        );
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
fn style_contents_again(element: ServoDangerousStyleElement<'_>, start_over: bool) {
    {
        let mut data = element
            .mutate_data()
            .expect("Containers that were measured have styles");
        if start_over {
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
