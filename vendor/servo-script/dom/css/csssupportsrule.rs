/* This Source Code Form is subject to the terms of the Mozilla Public
 * License, v. 2.0. If a copy of the MPL was not distributed with this
 * file, You can obtain one at https://mozilla.org/MPL/2.0/. */

use std::cell::RefCell;

use dom_struct::dom_struct;
use js::context::JSContext;
use script_bindings::reflector::reflect_dom_object;
use servo_arc::Arc;
use style::shared_lock::{Locked, SharedRwLockReadGuard, ToCssWithGuard};
use style::stylesheets::{ContainerRule, CssRuleType, CssRules, SupportsRule};
use style_traits::ToCss;

use super::cssconditionrule::CSSConditionRule;
use super::cssrule::SpecificCSSRule;
use super::cssstylesheet::CSSStyleSheet;
use crate::dom::bindings::root::DomRoot;
use crate::dom::bindings::str::DOMString;
use crate::dom::css::cssgroupingrule::CSSGroupingRule;
use crate::dom::window::Window;

/// Blitz: the rule behind a [`CSSSupportsRule`].
#[derive(Clone)]
pub(crate) enum ConditionSource {
    Supports(Arc<SupportsRule>),
    Container(Arc<ContainerRule>),
}

impl ConditionSource {
    fn rules(&self) -> Arc<Locked<CssRules>> {
        match self {
            Self::Supports(rule) => rule.rules.clone(),
            Self::Container(rule) => rule.rules.clone(),
        }
    }
}

#[dom_struct]
pub(crate) struct CSSSupportsRule {
    css_condition_rule: CSSConditionRule,
    #[ignore_malloc_size_of = "Stylo"]
    #[no_trace]
    /// Blitz: an `@supports` or an `@container` rule. There is no `CSSContainerRule` yet, and
    /// `CSSConditionRule`, which has all that scripts commonly ask for, is abstract.
    rule: RefCell<ConditionSource>,
}

impl CSSSupportsRule {
    fn new_inherited(
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        rule: ConditionSource,
    ) -> CSSSupportsRule {
        let list = rule.rules();
        CSSSupportsRule {
            css_condition_rule: CSSConditionRule::new_inherited(
                parent_rule,
                parent_stylesheet,
                list,
            ),
            rule: RefCell::new(rule),
        }
    }

    pub(crate) fn new(
        cx: &mut JSContext,
        window: &Window,
        parent_rule: Option<&CSSGroupingRule>,
        parent_stylesheet: &CSSStyleSheet,
        rule: ConditionSource,
    ) -> DomRoot<CSSSupportsRule> {
        reflect_dom_object(
            cx,
            Box::new(CSSSupportsRule::new_inherited(
                parent_rule,
                parent_stylesheet,
                rule,
            )),
            window,
        )
    }

    /// <https://drafts.csswg.org/css-conditional-3/#the-csssupportsrule-interface>
    pub(crate) fn get_condition_text(&self) -> DOMString {
        match &*self.rule.borrow() {
            ConditionSource::Supports(rule) => rule.condition.to_css_string().into(),
            ConditionSource::Container(rule) => rule.conditions.to_css_string().into(),
        }
    }

    pub(crate) fn update_rule(&self, rule: ConditionSource, guard: &SharedRwLockReadGuard) {
        self.css_condition_rule.update_rules(rule.rules(), guard);
        *self.rule.borrow_mut() = rule;
    }
}

impl SpecificCSSRule for CSSSupportsRule {
    fn ty(&self) -> CssRuleType {
        match &*self.rule.borrow() {
            ConditionSource::Supports(_) => CssRuleType::Supports,
            ConditionSource::Container(_) => CssRuleType::Container,
        }
    }

    fn get_css(&self) -> DOMString {
        let guard = self.css_condition_rule.shared_lock().read();
        match &*self.rule.borrow() {
            ConditionSource::Supports(rule) => rule.to_css_string(&guard).into(),
            ConditionSource::Container(rule) => rule.to_css_string(&guard).into(),
        }
    }
}
