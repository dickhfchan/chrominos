//! Selectors Level 4 (subset): parsing, specificity and matching.
//!
//! Matching is written against the [`Element`] trait rather than a concrete
//! DOM so this crate has no dependency on `chrominos-dom` (dependency
//! inversion — the same design Servo's `selectors` crate uses).
//!
//! Supported:
//! * type, universal, `#id`, `.class`
//! * attribute selectors `[a]`, `[a=v]`, `[a~=v]`, `[a|=v]`, `[a^=v]`, `[a$=v]`, `[a*=v]`, with ` i` flag
//! * combinators: descendant, `>`, `+`, `~`
//! * pseudo-classes: `:root`, `:first-child`, `:last-child`, `:only-child`,
//!   `:first-of-type`, `:last-of-type`, `:nth-child()`, `:nth-last-child()`,
//!   `:empty`, `:link`, `:any-link`, `:not()`, `:is()`, `:where()`, `:has()`;
//!   dynamic states (`:hover`, `:focus`, `:visited`, …) parse but never match,
//!   which equals the state of a freshly loaded, un-hovered page.
//! * pseudo-elements are parsed and exposed so the cascade can skip them.

use crate::tokenizer::Token;
use std::sync::Arc;

/// What the matcher needs to know about an element.
///
/// Implemented by `chrominos-style` for DOM elements; tests implement it on
/// toy trees.
pub trait Element: Copy {
    /// The parent element, if any (the document node is not an element).
    fn parent_element(&self) -> Option<Self>;
    /// The previous sibling that is an element.
    fn prev_sibling_element(&self) -> Option<Self>;
    /// The next sibling that is an element.
    fn next_sibling_element(&self) -> Option<Self>;
    /// The first child that is an element (in the element's own tree).
    fn first_child_element(&self) -> Option<Self>;
    /// Whether `other` is this element.
    fn is_same(&self, other: &Self) -> bool;
    /// Whether the elements below this one (with `beside`: below its
    /// parent) can have, between them, all that `needs` names (see
    /// [`AncestorFilter`]): `false` only when they cannot.
    fn may_contain(&self, _needs: &NamedParts, _beside: bool) -> bool {
        true
    }
    /// What an earlier test of the `:has()` argument at address `list`
    /// gave for this element, if the implementation keeps them (a pass
    /// over an unchanging tree asks the same of an ancestor many times).
    fn known_has(&self, _list: usize) -> Option<bool> {
        None
    }
    /// Keeps the answer for [`Element::known_has`].
    fn keep_has(&self, _list: usize, _holds: bool) {}
    /// The element's 1-based position among its element siblings and
    /// their number, if the implementation keeps count (else the matcher
    /// walks the siblings).
    fn sibling_position(&self) -> Option<(u32, u32)> {
        None
    }
    /// Lower-cased local name.
    fn local_name(&self) -> &str;
    /// Attribute value by (lower-cased) name.
    fn attr(&self, name: &str) -> Option<&str>;
    /// Whether the element has no element or non-empty text children.
    fn is_empty(&self) -> bool;
    /// Whether this is the document element.
    fn is_root(&self) -> bool {
        self.parent_element().is_none()
    }
    /// Whether this is the `:scope` element: the one a DOM query
    /// (`querySelectorAll`, `matches`) was called on, or the root.
    fn is_scope(&self) -> bool {
        self.is_root()
    }
    /// Whether the `class` attribute contains `class`.
    fn has_class(&self, class: &str) -> bool {
        self.attr("class").is_some_and(|c| c.split_ascii_whitespace().any(|t| t == class))
    }
    /// Whether this is a hyperlink (`<a href>`, `<area href>`).
    fn is_link(&self) -> bool {
        matches!(self.local_name(), "a" | "area") && self.attr("href").is_some()
    }
    /// `:checked`: a checked checkbox or radio button, or a selected
    /// `<option>` (HTML §4.16.3, from the content attributes).
    fn is_checked(&self) -> bool {
        match self.local_name() {
            "input" => {
                self.attr("checked").is_some()
                    && self.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("checkbox") || t.eq_ignore_ascii_case("radio"))
            }
            "option" => self.attr("selected").is_some(),
            _ => false,
        }
    }
    /// `:disabled`: a form control with the `disabled` attribute or inside
    /// a disabled `<fieldset>` (the first-legend exception is ignored).
    fn is_disabled(&self) -> bool {
        if !matches!(self.local_name(), "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset") {
            return false;
        }
        if self.attr("disabled").is_some() {
            return true;
        }
        let mut p = self.parent_element();
        while let Some(e) = p {
            if e.local_name() == "fieldset" && e.attr("disabled").is_some() {
                return true;
            }
            p = e.parent_element();
        }
        false
    }
    /// `:enabled`: a form control that is not disabled.
    fn is_enabled(&self) -> bool {
        matches!(self.local_name(), "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset") && !self.is_disabled()
    }
    /// `:placeholder-shown`: an `<input>` or `<textarea>` showing its
    /// placeholder because its value is empty.
    fn is_placeholder_shown(&self) -> bool {
        let empty_value = match self.local_name() {
            "input" => self.attr("value").is_none_or(str::is_empty),
            "textarea" => self.is_empty(),
            _ => return false,
        };
        empty_value && self.attr("placeholder").is_some_and(|p| !p.is_empty())
    }
    /// Whether this is a shadow host seen from inside its shadow tree
    /// (CSS Scoping 1 §3.1.1): it is featureless, matching only `:host`,
    /// `:host()` and `:host-context()` (and `*`).
    fn is_featureless(&self) -> bool {
        false
    }
    /// The same element in its own tree (not featureless), for the
    /// arguments of `:host()` and `:host-context()`.
    #[must_use]
    fn in_own_tree(&self) -> Self {
        *self
    }
    /// The parent in the shadow-including tree (a shadow root's host),
    /// for `:host-context()`.
    fn composed_parent_element(&self) -> Option<Self> {
        self.parent_element()
    }
    /// `:defined` (HTML §4.16.3): not a custom element name, or one that
    /// `customElements.define` registered.
    fn is_defined(&self) -> bool {
        true
    }
    /// The [`state`] bits that hold for the element (`:hover`, `:focus`,
    /// …): none on a tree nobody interacts with.
    fn state(&self) -> u8 {
        0
    }
    /// `:popover-open` (HTML §6.12): a popover that is showing.
    fn is_popover_open(&self) -> bool {
        false
    }
}

/// Selector specificity `(ids, classes, types)`, compared lexicographically.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Specificity(pub u32, pub u32, pub u32);

impl std::ops::Add for Specificity {
    type Output = Self;
    fn add(self, o: Self) -> Self {
        Self(self.0 + o.0, self.1 + o.1, self.2 + o.2)
    }
}

/// How two compound selectors relate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    /// Whitespace: any ancestor.
    Descendant,
    /// `>`: parent.
    Child,
    /// `+`: immediately preceding sibling.
    NextSibling,
    /// `~`: any preceding sibling.
    SubsequentSibling,
}

/// Attribute selector operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrOp {
    /// `[a]`
    Exists,
    /// `[a=v]`
    Equals,
    /// `[a~=v]`
    Includes,
    /// `[a|=v]`
    DashMatch,
    /// `[a^=v]`
    Prefix,
    /// `[a$=v]`
    Suffix,
    /// `[a*=v]`
    Substring,
}

impl AttrOp {
    /// Whether an attribute with the value `actual` passes the test.
    fn holds(self, actual: &str, value: &str, case_insensitive: bool) -> bool {
        let lowered = case_insensitive.then(|| (actual.to_ascii_lowercase(), value.to_ascii_lowercase()));
        let (actual, value) = lowered.as_ref().map_or((actual, value), |(a, v)| (a.as_str(), v.as_str()));
        match self {
            Self::Exists => true,
            Self::Equals => actual == value,
            Self::Includes => actual.split_ascii_whitespace().any(|w| w == value),
            Self::DashMatch => actual.strip_prefix(value).is_some_and(|rest| rest.is_empty() || rest.starts_with('-')),
            Self::Prefix => !value.is_empty() && actual.starts_with(value),
            Self::Suffix => !value.is_empty() && actual.ends_with(value),
            Self::Substring => !value.is_empty() && actual.contains(value),
        }
    }
}

/// Pseudo-classes.
#[derive(Clone, Debug, PartialEq)]
pub enum PseudoClass {
    /// `:root`
    Root,
    /// `:scope` (Selectors 4 §8.3): the element a DOM query starts from;
    /// in a stylesheet, the root.
    Scope,
    /// `:empty`
    Empty,
    /// `:link`, `:any-link`
    Link,
    /// `:nth-child(an+b)`; `:first-child` is `NthChild(0, 1)`.
    NthChild(i32, i32),
    /// `:nth-last-child(an+b)`; `:last-child` is `NthLastChild(0, 1)`.
    NthLastChild(i32, i32),
    /// `:first-of-type`
    FirstOfType,
    /// `:last-of-type`
    LastOfType,
    /// `:only-child`
    OnlyChild,
    /// `:nth-of-type(an+b)`
    NthOfType(i32, i32),
    /// `:nth-last-of-type(an+b)`
    NthLastOfType(i32, i32),
    /// `:only-of-type`
    OnlyOfType,
    /// `:nth-child(an+b of S)` (Selectors 4 §14.4.1): counted among the
    /// siblings `S` matches, which the element must match too.
    NthChildOf(i32, i32, Vec<Selector>),
    /// `:nth-last-child(an+b of S)`
    NthLastChildOf(i32, i32, Vec<Selector>),
    /// `:not(list)`
    Not(Vec<Selector>),
    /// `:is(list)` / `:-webkit-any()`
    Is(Vec<Selector>),
    /// `:where(list)` — like `:is` but zero specificity.
    Where(Vec<Selector>),
    /// `:has(list)` (Selectors 4 §4.5): each selector is relative, its
    /// leftmost part the [`PseudoClass::HasAnchor`] it is tested from.
    /// Shared, so that its address names it in a pass's memo.
    Has(Arc<Vec<Selector>>),
    /// The element a `:has()` is tested on, inside its argument.
    HasAnchor,
    /// `:checked`
    Checked,
    /// `:disabled`
    Disabled,
    /// `:enabled`
    Enabled,
    /// `:placeholder-shown`
    PlaceholderShown,
    /// `:host` / `:host(compound)` (CSS Scoping 1 §3.2.1)
    Host(Option<Vec<Selector>>),
    /// `:host-context(compound)`
    HostContext(Vec<Selector>),
    /// `:defined`
    Defined,
    /// `:popover-open`
    PopoverOpen,
    /// A state the user's actions give an element (Selectors 4 §9): one
    /// of the [`state`] bits, matched against [`Element::state`].
    State(u8),
    /// A form or media state that is never true here.
    Never,
}

/// The bits of [`PseudoClass::State`] and [`Element::state`].
pub mod state {
    /// `:hover`: the pointer is over the element or a descendant.
    pub const HOVER: u8 = 1;
    /// `:active`: the primary button is down on it or a descendant.
    pub const ACTIVE: u8 = 2;
    /// `:focus`: it has the keyboard focus.
    pub const FOCUS: u8 = 4;
    /// `:focus-visible`: it has the focus and shows it (text entry).
    pub const FOCUS_VISIBLE: u8 = 8;
    /// `:focus-within`: it or a descendant has the focus.
    pub const FOCUS_WITHIN: u8 = 16;
    /// `:target`: the URL's fragment names it.
    pub const TARGET: u8 = 32;
}

/// A simple selector.
#[derive(Clone, Debug, PartialEq)]
pub enum SimpleSelector {
    /// `*`
    Universal,
    /// `div` (lower-cased).
    Type(String),
    /// `#id`
    Id(String),
    /// `.class`
    Class(String),
    /// `[name op value i]`
    Attribute {
        /// Lower-cased attribute name.
        name: String,
        /// Operator.
        op: AttrOp,
        /// Comparison value.
        value: String,
        /// The ` i` flag.
        case_insensitive: bool,
    },
    /// `:something`
    PseudoClass(PseudoClass),
}

/// Pseudo-elements. Rules targeting these are kept but not yet applied.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PseudoElement {
    /// `::before`
    Before,
    /// `::after`
    After,
    /// `::marker`
    Marker,
    /// `::placeholder` (also `::-webkit-input-placeholder`)
    Placeholder,
    /// `::slotted(compound)`; the argument is [`Selector::slotted`].
    Slotted,
    /// Anything else (`::placeholder`, `::selection`, …).
    Other,
}

/// The pseudo-elements Chrome knows besides those with their own variant
/// (as `@supports selector()` answers in Chrome 159).
const KNOWN_PSEUDO_ELEMENTS: &[&str] = &[
    "selection",
    "first-line",
    "first-letter",
    "backdrop",
    "file-selector-button",
    "cue",
    "grammar-error",
    "spelling-error",
    "target-text",
    "search-text",
    "column",
    "scroll-marker",
    "scroll-marker-group",
    "details-content",
    "picker-icon",
    "checkmark",
    "view-transition",
    "-webkit-scrollbar",
    "-webkit-scrollbar-button",
    "-webkit-scrollbar-corner",
    "-webkit-scrollbar-thumb",
    "-webkit-scrollbar-track",
    "-webkit-scrollbar-track-piece",
    "-webkit-resizer",
    "-webkit-file-upload-button",
    "-webkit-search-cancel-button",
    "-webkit-search-decoration",
    "-webkit-search-results-button",
    "-webkit-search-results-decoration",
    "-webkit-inner-spin-button",
    "-webkit-outer-spin-button",
    "-webkit-calendar-picker-indicator",
    "-webkit-clear-button",
    "-webkit-color-swatch",
    "-webkit-color-swatch-wrapper",
    "-webkit-datetime-edit",
    "-webkit-datetime-edit-fields-wrapper",
    "-webkit-datetime-edit-text",
    "-webkit-datetime-edit-year-field",
    "-webkit-datetime-edit-month-field",
    "-webkit-datetime-edit-day-field",
    "-webkit-datetime-edit-hour-field",
    "-webkit-datetime-edit-minute-field",
    "-webkit-datetime-edit-second-field",
    "-webkit-datetime-edit-millisecond-field",
    "-webkit-datetime-edit-ampm-field",
    "-webkit-datetime-edit-week-field",
    "-webkit-meter-bar",
    "-webkit-meter-optimum-value",
    "-webkit-meter-suboptimum-value",
    "-webkit-meter-even-less-good-value",
    "-webkit-meter-inner-element",
    "-webkit-progress-bar",
    "-webkit-progress-value",
    "-webkit-progress-inner-element",
    "-webkit-slider-runnable-track",
    "-webkit-slider-thumb",
    "-webkit-slider-container",
    "-webkit-textfield-decoration-container",
    "-webkit-media-controls",
    "-webkit-media-controls-panel",
    "-webkit-media-controls-play-button",
    "-webkit-media-controls-timeline",
    "-webkit-media-controls-current-time-display",
    "-webkit-media-controls-time-remaining-display",
    "-webkit-media-controls-mute-button",
    "-webkit-media-controls-volume-slider",
    "-webkit-media-controls-fullscreen-button",
    "-webkit-media-controls-enclosure",
    "-webkit-media-controls-overlay-play-button",
    "-webkit-media-text-track-container",
    "-webkit-media-text-track-display",
    "-webkit-media-slider-container",
    "-webkit-media-slider-thumb",
    "-webkit-full-page-media",
    "-webkit-credentials-auto-fill-button",
    "-webkit-caps-lock-indicator",
    "-webkit-contacts-auto-fill-button",
    "-webkit-input-speech-button",
];

/// The functional pseudo-elements Chrome knows besides `::slotted()`.
const KNOWN_PSEUDO_FUNCTIONS: &[&str] =
    &["part", "highlight", "cue", "picker", "scroll-button", "view-transition-group", "view-transition-image-pair", "view-transition-old", "view-transition-new"];

/// Whether `::name` is a pseudo-element Chrome knows, which `@supports
/// selector()` requires (a custom `::-webkit-` one parses in a stylesheet
/// but is not supported).
#[must_use]
pub fn known_pseudo_element(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    matches!(n.as_str(), "before" | "after" | "marker" | "placeholder" | "-webkit-input-placeholder" | "slotted")
        || KNOWN_PSEUDO_ELEMENTS.contains(&n.as_str())
        || KNOWN_PSEUDO_FUNCTIONS.contains(&n.as_str())
}

/// A complex selector, e.g. `ul > li.item a`.
#[derive(Clone, Debug, PartialEq)]
pub struct Selector {
    /// Compound selectors from right (subject) to left; each one except the
    /// first carries the combinator linking it to the one before in this list.
    parts: Vec<(Combinator, Vec<SimpleSelector>)>,
    /// Pseudo-element on the subject, if any.
    pub pseudo_element: Option<PseudoElement>,
    /// The argument of `::slotted()`: what the slotted element must match.
    slotted: Vec<Selector>,
    /// What some ancestor of a matching element must have: the hashes of
    /// the type, id and class selectors in the compounds a child or
    /// descendant combinator leads to (see [`AncestorFilter`]).
    ancestor_hashes: Vec<u32>,
    /// Of a relative selector in a `:has()`.
    named: NamedParts,
}

/// The types, ids, classes, attributes and states a relative selector of
/// a `:has()` names: all are on elements between the one it is tested on
/// and the one it finds.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NamedParts(Vec<u32>);

/// A Bloom filter of what [`NamedParts`] can name, for all the elements
/// below one: larger than an [`AncestorFilter`], for whole subtrees.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NamesBelow([u64; 64]);

impl Default for NamesBelow {
    fn default() -> Self {
        Self([0; 64])
    }
}

impl NamesBelow {
    fn bits(h: u32) -> [(usize, u64); 2] {
        [((h & 63) as usize, 1 << ((h >> 6) & 63)), (((h >> 12) & 63) as usize, 1 << ((h >> 18) & 63))]
    }

    fn insert(&mut self, h: u32) {
        for (word, bit) in Self::bits(h) {
            self.0[word] |= bit;
        }
    }

    /// Adds an element: its tag name and the [`state`] bits that hold.
    pub fn add(&mut self, local_name: &str, state: u8) {
        self.insert(AncestorFilter::hash(1, local_name));
        for bit in (0..8).map(|i| 1u8 << i).filter(|b| state & b != 0) {
            self.insert(Self::state_hash(bit));
        }
    }

    /// Adds one of its attributes.
    pub fn add_attr(&mut self, name: &str, value: &str) {
        let lower = name.bytes().any(|b| b.is_ascii_uppercase()).then(|| name.to_ascii_lowercase());
        let name = lower.as_deref().unwrap_or(name);
        self.insert(AncestorFilter::hash(4, name));
        // As written, and lower-cased for quirks mode.
        let mut both = |kind: u8, v: &str| {
            self.insert(AncestorFilter::hash(kind, v));
            if v.bytes().any(|b| b.is_ascii_uppercase()) {
                self.insert(AncestorFilter::hash(kind, &v.to_ascii_lowercase()));
            }
        };
        match name {
            "id" => both(2, value),
            "class" => value.split_ascii_whitespace().for_each(|c| both(3, c)),
            _ => {
                if let Some(h) = Self::value_hash(name, value) {
                    self.insert(h);
                }
            }
        }
    }

    /// Of an attribute (its name lower-cased) with its whole value, but
    /// for those that are long or that other parts stand for.
    fn value_hash(name: &str, value: &str) -> Option<u32> {
        (value.len() <= 32 && !matches!(name, "id" | "class" | "style"))
            .then(|| AncestorFilter::hash(6, name).rotate_left(5) ^ AncestorFilter::hash(7, value))
    }

    fn state_hash(bit: u8) -> u32 {
        AncestorFilter::hash(5, ["0", "1", "2", "3", "4", "5", "6", "7"][bit.trailing_zeros() as usize & 7])
    }

    /// Adds all that `other` has.
    pub fn merge(&mut self, other: &Self) {
        for (a, b) in self.0.iter_mut().zip(other.0) {
            *a |= b;
        }
    }

    /// Whether all of `needs` can be in the filter.
    #[must_use]
    pub fn may_have_all(&self, needs: &NamedParts) -> bool {
        needs.0.iter().all(|&h| Self::bits(h).iter().all(|&(word, bit)| self.0[word] & bit != 0))
    }
}

/// A Bloom filter of the tag names, ids and classes of an element's
/// ancestors (Blink's `SelectorFilter`): most selectors with a descendant
/// combinator name something none of them has, and are rejected by a few
/// bit tests instead of a walk up the tree for each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AncestorFilter([u64; 4]);

impl AncestorFilter {
    fn hash(kind: u8, text: &str) -> u32 {
        let mut h: u32 = 0x811c_9dc5 ^ u32::from(kind);
        for b in text.bytes() {
            h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
        }
        h
    }

    fn bits(h: u32) -> [(usize, u64); 2] {
        [((h & 3) as usize, 1 << ((h >> 2) & 63)), (((h >> 8) & 3) as usize, 1 << ((h >> 10) & 63))]
    }

    fn insert(&mut self, h: u32) {
        for (word, bit) in Self::bits(h) {
            self.0[word] |= bit;
        }
    }

    fn may_have(&self, h: u32) -> bool {
        Self::bits(h).iter().all(|&(word, bit)| self.0[word] & bit != 0)
    }

    /// Adds an ancestor: its tag name, id and classes, as they are written.
    pub fn add(&mut self, local_name: &str, id: Option<&str>, class: Option<&str>) {
        self.insert(Self::hash(1, local_name));
        if let Some(id) = id {
            self.insert(Self::hash(2, id));
        }
        for c in class.unwrap_or("").split_ascii_whitespace() {
            self.insert(Self::hash(3, c));
        }
    }
}

/// What a match can depend on outside the matched element's own
/// attributes: the features of the elements around it that some selector
/// reads (Blink keeps invalidation sets for the same purpose). An element
/// that changes none of them changes no other element's style.
#[derive(Clone, Debug, Default)]
pub struct ContextFeatures {
    /// Class names tested on an ancestor or sibling of the subject.
    pub classes: crate::hash::FastSet<String>,
    /// Ids tested there.
    pub ids: crate::hash::FastSet<String>,
    /// Attribute names (lower case) tested there.
    pub attrs: crate::hash::FastSet<String>,
    /// A sibling combinator is used.
    pub siblings: bool,
    /// Something counts the siblings before an element (`:nth-child()`
    /// other than `:first-child`, `:first-of-type`).
    pub nth_forward: bool,
    /// Something counts the siblings after an element.
    pub nth_backward: bool,
    /// `:empty` (or `:placeholder-shown`) is tested on an ancestor or
    /// sibling.
    pub empty: bool,
    /// A [`state`] (`:hover`, …) is tested on an ancestor or sibling.
    pub states: bool,
    /// Which [`state`] bits are tested there, by what else the compound
    /// asks of the element: `.menu:hover .item` reads the hover of
    /// elements with class `menu` only, so the pointer moving over the
    /// page (every ancestor's hover) disturbs no other element's
    /// subtree. `state_any` is for compounds with no id, class or type.
    pub state_any: u8,
    /// The states read on elements with an id.
    pub state_ids: crate::hash::FastMap<String, u8>,
    /// The states read on elements with a class.
    pub state_classes: crate::hash::FastMap<String, u8>,
    /// The states read on elements of a type.
    pub state_types: crate::hash::FastMap<String, u8>,
    /// The selectors that read an element's place among its siblings for
    /// the style of elements below it.
    pub places: PlaceFeatures,
    /// The [`state`] bits tested anywhere: a change of the others
    /// changes no style.
    pub dynamic: u8,
    /// `:defined` is tested on an element other than the one styled (an
    /// ancestor or sibling): defining a custom element can then change
    /// the style of others.
    pub defined: bool,
    /// The `:has()` arguments tested, by the compound they are in.
    pub has: HasFeatures,
}

/// Where a set of rules reads an element's place among its siblings (a
/// sibling combinator, `:first-child`, `:nth-child()`, …) on an ancestor
/// of some subject: `li:first-child a`, `.a + .b .c`. Each test is the
/// selector from that compound leftward. A selector reaches past an
/// element, from one below it, only through these, so while they give
/// what they gave, a change of place restyles the element alone and not
/// its subtree: an item appended to a list disturbs at most the item that
/// was last, where a rule asks for `:last-child`.
#[derive(Clone, Debug, Default)]
pub struct PlaceFeatures {
    tests: Vec<Vec<(Combinator, Vec<SimpleSelector>)>>,
    ids: crate::hash::FastMap<String, Vec<usize>>,
    classes: crate::hash::FastMap<String, Vec<usize>>,
    types: crate::hash::FastMap<String, Vec<usize>>,
    attrs: crate::hash::FastMap<String, Vec<usize>>,
    any: Vec<usize>,
}

impl PlaceFeatures {
    /// Whether what `parts` gives depends on the place of the element its
    /// first compound is tested on.
    fn reads_place(parts: &[(Combinator, Vec<SimpleSelector>)]) -> bool {
        matches!(parts.get(1), Some((Combinator::NextSibling | Combinator::SubsequentSibling, _)))
            || parts.first().is_some_and(|(_, simple)| {
                simple.iter().any(|s| match s {
                    SimpleSelector::PseudoClass(
                        PseudoClass::NthChild(..)
                        | PseudoClass::NthLastChild(..)
                        | PseudoClass::OnlyChild
                        | PseudoClass::FirstOfType
                        | PseudoClass::LastOfType
                        | PseudoClass::NthOfType(..)
                        | PseudoClass::NthLastOfType(..)
                        | PseudoClass::OnlyOfType
                        | PseudoClass::NthChildOf(..)
                        | PseudoClass::NthLastChildOf(..),
                    ) => true,
                    SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) => {
                        l.iter().any(|s| Self::reads_place(&s.parts))
                    }
                    _ => false,
                })
            })
    }

    /// Files the tests of a selector and of those in its lists. Its first
    /// compound is the subject's (or, in a list, part of the compound
    /// the list is in): its place is read for that element alone.
    fn add(&mut self, parts: &[(Combinator, Vec<SimpleSelector>)]) {
        for (i, (_, simple)) in parts.iter().enumerate() {
            if i > 0 && Self::reads_place(&parts[i..]) {
                self.file(&parts[i..]);
            }
            for s in simple {
                if let SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) = s {
                    for s in l {
                        self.add(&s.parts);
                    }
                }
            }
        }
    }

    fn file(&mut self, parts: &[(Combinator, Vec<SimpleSelector>)]) {
        let at = match compound_key(&parts[0].1) {
            BucketKey::Id(v) => self.ids.entry(v.to_owned()).or_default(),
            BucketKey::Class(v) => self.classes.entry(v.to_owned()).or_default(),
            BucketKey::Attribute(v) => self.attrs.entry(v.to_ascii_lowercase()).or_default(),
            BucketKey::Type(v) => self.types.entry(v.to_ascii_lowercase()).or_default(),
            BucketKey::Universal => &mut self.any,
        };
        // How the first compound joins the one before it does not matter.
        let same = |t: &[(Combinator, Vec<SimpleSelector>)]| t[0].1 == parts[0].1 && t[1..] == parts[1..];
        if !at.iter().any(|&i| same(&self.tests[i])) {
            at.push(self.tests.len());
            self.tests.push(parts.to_vec());
        }
    }

    /// Calls `f` with the number of each test that could hold for `el` by
    /// its id, classes, attributes (`attrs`: their names) and type, until
    /// it returns true; whether it did.
    fn find<'n, E: Element>(&self, el: E, mut attrs: impl Iterator<Item = &'n str>, mut f: impl FnMut(usize) -> bool) -> bool {
        if self.tests.is_empty() {
            return false;
        }
        let mut run = |l: &Vec<usize>| l.iter().any(|&i| f(i));
        run(&self.any)
            || (!self.types.is_empty()
                && (self.types.get(el.local_name()).is_some_and(&mut run)
                    || (el.local_name().bytes().any(|b| b.is_ascii_uppercase())
                        && self.types.get(&el.local_name().to_ascii_lowercase()).is_some_and(&mut run))))
            || (!self.ids.is_empty() && el.attr("id").and_then(|id| self.ids.get(id)).is_some_and(&mut run))
            || (!self.classes.is_empty()
                && el.attr("class").is_some_and(|c| c.split_ascii_whitespace().filter_map(|c| self.classes.get(c)).any(&mut run)))
            || (!self.attrs.is_empty()
                && attrs.any(|a| {
                    self.attrs.get(a).is_some_and(&mut run)
                        || (a.bytes().any(|b| b.is_ascii_uppercase()) && self.attrs.get(&a.to_ascii_lowercase()).is_some_and(&mut run))
                }))
    }

    /// Whether the place of `el` may be read for the elements below it.
    pub fn read_on<'n, E: Element>(&self, el: E, attrs: impl Iterator<Item = &'n str>) -> bool {
        self.find(el, attrs, |_| true)
    }

    /// Calls `f` with the number of each test that holds for `el`. The
    /// numbers are this set of rules' own.
    pub fn holding<'n, E: Element>(&self, el: E, attrs: impl Iterator<Item = &'n str>, mut f: impl FnMut(usize)) {
        self.find(el, attrs, |i| {
            if match_from(&self.tests[i], 0, el, None) {
                f(i);
            }
            false
        });
    }
}

/// The `:has()` arguments of a set of rules, filed by what else the
/// compound they are in asks of its element. What one gives depends on
/// the element's descendants and later siblings, which no fingerprint of
/// the element covers: a style pass tests it and prints the answer.
#[derive(Clone, Debug, Default)]
pub struct HasFeatures {
    /// Each argument, whether it is tested on an element other than the
    /// one styled (an ancestor or sibling), and what else an element must
    /// match for the answer to matter (see [`has_gate`]).
    tests: Vec<(Arc<Vec<Selector>>, bool, Option<Gate>)>,
    ids: crate::hash::FastMap<String, Vec<usize>>,
    classes: crate::hash::FastMap<String, Vec<usize>>,
    types: crate::hash::FastMap<String, Vec<usize>>,
    attrs: crate::hash::FastMap<String, Vec<usize>>,
    any: Vec<usize>,
    /// What the selectors with a `:has()` read on any element.
    pub reads: HasReads,
}

/// The names the selectors with a `:has()` in them mention, in any of
/// their compounds: an attribute they do not mention (most inline
/// `style`s) changes none of their answers.
#[derive(Clone, Debug, Default)]
pub struct HasReads {
    /// Something is read that the names do not tell: every attribute
    /// counts.
    pub all: bool,
    /// Classes.
    pub classes: crate::hash::FastSet<String>,
    /// Ids.
    pub ids: crate::hash::FastSet<String>,
    /// Attributes read whole, lower-cased.
    pub attrs: crate::hash::FastSet<String>,
    /// The tests of the other attributes' values, by name: a `style` only
    /// asked for `display: none` may change in all else.
    tests: crate::hash::FastMap<String, Vec<(AttrOp, String, bool)>>,
    /// The [`state`] bits.
    pub states: u8,
}

impl HasReads {
    /// Calls `f` with the number of each test of the attribute `name` that
    /// its value passes; whether there is any test of it.
    pub fn answers(&self, name: &str, value: &str, mut f: impl FnMut(usize)) -> bool {
        let Some(tests) = self.tests.get(name) else { return false };
        for (i, (op, want, ci)) in tests.iter().enumerate() {
            if op.holds(value, want, *ci) {
                f(i);
            }
        }
        true
    }

    fn holds_has(s: &Selector) -> bool {
        s.parts.iter().flat_map(|(_, c)| c).any(|s| match s {
            SimpleSelector::PseudoClass(PseudoClass::Has(_)) => true,
            SimpleSelector::PseudoClass(
                PseudoClass::Not(l)
                | PseudoClass::Is(l)
                | PseudoClass::Where(l)
                | PseudoClass::NthChildOf(_, _, l)
                | PseudoClass::NthLastChildOf(_, _, l)
                | PseudoClass::HostContext(l)
                | PseudoClass::Host(Some(l)),
            ) => l.iter().any(Self::holds_has),
            _ => false,
        }) || s.slotted.iter().any(Self::holds_has)
    }

    fn add(&mut self, s: &Selector) {
        for s in s.parts.iter().flat_map(|(_, c)| c) {
            match s {
                // Every print has the element's type.
                SimpleSelector::Universal | SimpleSelector::Type(_) => {}
                SimpleSelector::Id(v) => {
                    self.ids.insert(v.clone());
                }
                SimpleSelector::Class(v) => {
                    self.classes.insert(v.clone());
                }
                SimpleSelector::Attribute { name, op, value, case_insensitive } => {
                    let of = self.tests.entry(name.to_ascii_lowercase()).or_default();
                    let test = (*op, value.clone(), *case_insensitive);
                    if !of.contains(&test) {
                        of.push(test);
                    }
                }
                SimpleSelector::PseudoClass(p) => match p {
                    PseudoClass::Not(l)
                    | PseudoClass::Is(l)
                    | PseudoClass::Where(l)
                    | PseudoClass::NthChildOf(_, _, l)
                    | PseudoClass::NthLastChildOf(_, _, l) => l.iter().for_each(|s| self.add(s)),
                    PseudoClass::Has(l) => l.iter().for_each(|s| self.add(s)),
                    PseudoClass::State(bit) => self.states |= bit,
                    PseudoClass::Link => {
                        self.attrs.insert("href".to_owned());
                    }
                    PseudoClass::Checked => self.attrs.extend(["checked", "selected", "type"].map(str::to_owned)),
                    // Of the tree, which the prints follow, or of nothing.
                    PseudoClass::Root
                    | PseudoClass::Scope
                    | PseudoClass::Empty
                    | PseudoClass::NthChild(..)
                    | PseudoClass::NthLastChild(..)
                    | PseudoClass::FirstOfType
                    | PseudoClass::LastOfType
                    | PseudoClass::OnlyChild
                    | PseudoClass::NthOfType(..)
                    | PseudoClass::NthLastOfType(..)
                    | PseudoClass::OnlyOfType
                    | PseudoClass::HasAnchor
                    | PseudoClass::Never => {}
                    PseudoClass::Disabled
                    | PseudoClass::Enabled
                    | PseudoClass::PlaceholderShown
                    | PseudoClass::Host(_)
                    | PseudoClass::HostContext(_)
                    | PseudoClass::Defined
                    | PseudoClass::PopoverOpen => self.all = true,
                },
            }
        }
        for s in &s.slotted {
            self.add(s);
        }
    }
}

impl HasFeatures {
    fn add(&mut self, list: &Arc<Vec<Selector>>, for_others: bool, compounds: &[&[SimpleSelector]], gate: Option<Gate>) {
        let key = |want: fn(&SimpleSelector) -> Option<&String>| compounds.iter().flat_map(|c| c.iter()).find_map(want);
        let at = if let Some(id) = key(|s| if let SimpleSelector::Id(v) = s { Some(v) } else { None }) {
            self.ids.entry(id.clone()).or_default()
        } else if let Some(c) = key(|s| if let SimpleSelector::Class(v) = s { Some(v) } else { None }) {
            self.classes.entry(c.clone()).or_default()
        } else if let Some(a) = key(|s| if let SimpleSelector::Attribute { name, .. } = s { Some(name) } else { None }) {
            self.attrs.entry(a.clone()).or_default()
        } else if let Some(t) = key(|s| if let SimpleSelector::Type(v) = s { Some(v) } else { None }) {
            self.types.entry(t.clone()).or_default()
        } else {
            &mut self.any
        };
        // Sheets repeat the same argument on the same class many times.
        if at.iter().any(|&i| self.tests[i].1 == for_others && self.tests[i].0 == *list && self.tests[i].2 == gate) {
            return;
        }
        at.push(self.tests.len());
        self.tests.push((Arc::clone(list), for_others, gate));
    }

    /// Whether no `:has()` is tested.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.tests.is_empty()
    }

    /// Calls `f` with the name (the argument's address) of each `:has()`
    /// that holds for `el`, of those that can be tested on it: those read for the styles of others, or those
    /// read for its own. `attrs`: the names of the element's attributes.
    pub fn holding<'n, E: Element>(&self, el: E, attrs: impl Iterator<Item = &'n str>, for_others: bool, mut f: impl FnMut(usize)) {
        if self.tests.is_empty() {
            return;
        }
        let mut run = |list: &[usize]| {
            for &i in list {
                let (test, others, gate) = &self.tests[i];
                if *others == for_others && gate.as_ref().is_none_or(|g| match_from(g, 0, el, None)) && has_matches(test, el) {
                    f(Arc::as_ptr(test) as usize);
                }
            }
        };
        run(&self.any);
        if let Some(l) = self.types.get(el.local_name()) {
            run(l);
        }
        if !self.ids.is_empty()
            && let Some(l) = el.attr("id").and_then(|id| self.ids.get(id))
        {
            run(l);
        }
        if !self.classes.is_empty()
            && let Some(classes) = el.attr("class")
        {
            for l in classes.split_ascii_whitespace().filter_map(|c| self.classes.get(c)) {
                run(l);
            }
        }
        if !self.attrs.is_empty() {
            for l in attrs.filter_map(|a| self.attrs.get(a)) {
                run(l);
            }
        }
    }
}

impl ContextFeatures {
    /// Files the `:has()`s of a compound, with those in its lists.
    /// `outer`: the compounds the same element also has to match.
    /// `gate`: what the element must match for the `:has()`s found to
    /// make a difference, if known.
    fn has_tests(&mut self, simple: &[SimpleSelector], outer: &[&[SimpleSelector]], own: bool, gate: Option<&Gate>) {
        for s in simple {
            let SimpleSelector::PseudoClass(p) = s else { continue };
            match p {
                PseudoClass::Has(list) => {
                    let mut compounds = vec![simple];
                    compounds.extend(outer);
                    self.has.add(list, !own, &compounds, gate.cloned());
                    for s in list.iter() {
                        self.has_states(s);
                    }
                }
                PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                    let mut around = vec![simple];
                    around.extend(outer);
                    for s in list {
                        for (i, (_, inner)) in s.parts.iter().enumerate() {
                            self.has_tests(inner, if i == 0 { &around } else { &[] }, own && i == 0, gate.filter(|_| i == 0));
                        }
                    }
                }
                PseudoClass::HostContext(list) | PseudoClass::Host(Some(list)) => {
                    for (_, inner) in list.iter().flat_map(|s| &s.parts) {
                        self.has_tests(inner, &[], false, None);
                    }
                }
                _ => {}
            }
        }
    }

    /// Notes the states tested anywhere in a `:has()` argument.
    fn has_states(&mut self, s: &Selector) {
        for simple in s.parts.iter().flat_map(|(_, c)| c) {
            match simple {
                SimpleSelector::PseudoClass(PseudoClass::State(bit)) => self.dynamic |= bit,
                SimpleSelector::PseudoClass(PseudoClass::Defined) => self.defined = true,
                SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) => {
                    for s in l {
                        self.has_states(s);
                    }
                }
                _ => {}
            }
        }
    }
    /// The [`state`] bits a compound tests on its element, with those in
    /// its `:not()`, `:is()` and `:where()` lists.
    fn state_bits(simple: &[SimpleSelector]) -> u8 {
        simple.iter().fold(0, |bits, s| match s {
            SimpleSelector::PseudoClass(PseudoClass::State(bit)) => bits | bit,
            SimpleSelector::PseudoClass(PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list)) => {
                list.iter().filter_map(|s| s.parts.first()).fold(bits, |bits, (_, inner)| bits | Self::state_bits(inner))
            }
            _ => bits,
        })
    }

    /// `nested`: the compound is the subject of a selector in a list of
    /// the compound above, which accounts for its states.
    ///
    /// `own`: the compound is tested on the element being styled (the
    /// subject, or the subject of a selector in one of its lists).
    fn compound(&mut self, simple: &[SimpleSelector], subject: bool, nested: bool, own: bool) {
        let bits = if subject || nested { 0 } else { Self::state_bits(simple) };
        if bits != 0 {
            self.states = true;
            let key = |want: fn(&SimpleSelector) -> Option<&String>| simple.iter().find_map(want);
            if let Some(id) = key(|s| if let SimpleSelector::Id(v) = s { Some(v) } else { None }) {
                *self.state_ids.entry(id.clone()).or_default() |= bits;
            } else if let Some(c) = key(|s| if let SimpleSelector::Class(v) = s { Some(v) } else { None }) {
                *self.state_classes.entry(c.clone()).or_default() |= bits;
            } else if let Some(t) = key(|s| if let SimpleSelector::Type(v) = s { Some(v) } else { None }) {
                *self.state_types.entry(t.to_ascii_lowercase()).or_default() |= bits;
                *self.state_types.entry(t.clone()).or_default() |= bits;
            } else {
                self.state_any |= bits;
            }
        }
        // An id, class or attribute tested on the styled element itself
        // (the subject, or the subject of a selector in one of its lists,
        // as in `[style]:not([style*=x])`) is in its own print; only
        // other elements' are context.
        for s in simple {
            match s {
                SimpleSelector::Universal | SimpleSelector::Type(_) => {}
                SimpleSelector::Id(id) if !own => {
                    self.ids.insert(id.clone());
                }
                SimpleSelector::Class(c) if !own => {
                    self.classes.insert(c.clone());
                }
                SimpleSelector::Attribute { name, .. } if !own => {
                    self.attrs.insert(name.to_ascii_lowercase());
                }
                SimpleSelector::Id(_) | SimpleSelector::Class(_) | SimpleSelector::Attribute { .. } => {}
                SimpleSelector::PseudoClass(p) => self.pseudo(p, subject, own),
            }
        }
    }

    fn pseudo(&mut self, p: &PseudoClass, subject: bool, own: bool) {
        if matches!(p, PseudoClass::Defined) && !own {
            self.defined = true;
        }
        let mut attrs = |names: &[&str]| self.attrs.extend(names.iter().map(|n| (*n).to_owned()));
        match p {
            PseudoClass::NthChild(0, 1) | PseudoClass::NthLastChild(0, 1) | PseudoClass::OnlyChild => {}
            PseudoClass::NthChild(..) | PseudoClass::FirstOfType | PseudoClass::NthOfType(..) | PseudoClass::NthChildOf(..) => self.nth_forward = true,
            PseudoClass::NthLastChild(..) | PseudoClass::LastOfType | PseudoClass::NthLastOfType(..) | PseudoClass::NthLastChildOf(..) => {
                self.nth_backward = true;
            }
            PseudoClass::OnlyOfType => {
                self.nth_forward = true;
                self.nth_backward = true;
            }
            // A disabled `<fieldset>` disables the controls inside it.
            PseudoClass::Disabled | PseudoClass::Enabled => attrs(&["disabled"]),
            PseudoClass::State(bit) => self.dynamic |= bit,
            PseudoClass::Empty if !subject => self.empty = true,
            PseudoClass::Checked if !subject => attrs(&["checked", "selected", "type"]),
            PseudoClass::Link if !subject => attrs(&["href"]),
            PseudoClass::PlaceholderShown if !subject => {
                attrs(&["placeholder", "value"]);
                self.empty = true;
            }
            // Nested lists: everything in them counts as context (the
            // states of their subjects are the compound's, see
            // `compound`).
            PseudoClass::Not(list) | PseudoClass::Is(list) | PseudoClass::Where(list) => {
                for s in list {
                    self.selector(s, false, true, own);
                }
            }
            PseudoClass::HostContext(list) | PseudoClass::Host(Some(list)) => {
                for s in list {
                    self.selector(s, false, false, false);
                }
            }
            _ => {}
        }
    }

    fn selector(&mut self, s: &Selector, subject: bool, nested: bool, own: bool) {
        for (i, (combinator, simple)) in s.parts.iter().enumerate() {
            self.compound(simple, subject && i == 0, nested && i == 0, own && i == 0);
            if i > 0 && matches!(combinator, Combinator::NextSibling | Combinator::SubsequentSibling) {
                self.siblings = true;
            }
        }
        for inner in &s.slotted {
            self.selector(inner, false, false, false);
        }
    }

    /// Adds what `selector` reads around the element it matches.
    pub fn add(&mut self, selector: &Selector) {
        self.selector(selector, true, false, true);
        self.places.add(&selector.parts);
        if HasReads::holds_has(selector) {
            self.has.reads.add(selector);
        }
        for (i, (_, simple)) in selector.parts.iter().enumerate() {
            let gate = has_gate(&selector.parts[i..]);
            self.has_tests(simple, &[], i == 0, gate.as_ref());
        }
        for (_, simple) in selector.slotted.iter().flat_map(|s| &s.parts) {
            self.has_tests(simple, &[], false, None);
        }
    }
}

/// A selector's compounds from one element leftward, without the simple
/// selectors that hold a `:has()`: what an element must match for a
/// `:has()` in the first compound to change whether the selector matches
/// (Blink tests a `:has()` only where the rest of its selector led).
type Gate = Arc<Vec<(Combinator, Vec<SimpleSelector>)>>;

/// The [`Gate`] of `parts`, the compounds from the one tested leftward;
/// `None` when it would test nothing or a shadow tree's host, which an
/// element is not matched against alone.
fn has_gate(parts: &[(Combinator, Vec<SimpleSelector>)]) -> Option<Gate> {
    fn holds_has(s: &SimpleSelector) -> bool {
        match s {
            SimpleSelector::PseudoClass(PseudoClass::Has(_)) => true,
            SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) => {
                l.iter().flat_map(|s| &s.parts).flat_map(|(_, c)| c).any(holds_has)
            }
            _ => false,
        }
    }
    fn hosted(s: &SimpleSelector) -> bool {
        match s {
            SimpleSelector::PseudoClass(PseudoClass::Host(_) | PseudoClass::HostContext(_)) => true,
            SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) => {
                l.iter().flat_map(|s| &s.parts).flat_map(|(_, c)| c).any(hosted)
            }
            _ => false,
        }
    }
    if parts.iter().flat_map(|(_, c)| c).any(hosted) {
        return None;
    }
    let gate: Vec<(Combinator, Vec<SimpleSelector>)> =
        parts.iter().map(|(comb, c)| (*comb, c.iter().filter(|s| !holds_has(s)).cloned().collect())).collect();
    (parts.len() > 1 || !gate[0].1.is_empty()).then(|| Arc::new(gate))
}

/// The best [`BucketKey`] of one compound: an id, else a class, else an
/// attribute, else a type.
fn compound_key(compound: &[SimpleSelector]) -> BucketKey<'_> {
    let rank = |k: &BucketKey<'_>| match k {
        BucketKey::Id(_) => 4,
        BucketKey::Class(_) => 3,
        BucketKey::Attribute(_) => 2,
        BucketKey::Type(_) => 1,
        BucketKey::Universal => 0,
    };
    let mut key = BucketKey::Universal;
    for s in compound {
        let k = match s {
            SimpleSelector::Id(id) => BucketKey::Id(id),
            SimpleSelector::Class(c) => BucketKey::Class(c),
            SimpleSelector::Attribute { name, .. } => BucketKey::Attribute(name),
            SimpleSelector::Type(t) => BucketKey::Type(t),
            SimpleSelector::PseudoClass(PseudoClass::Is(l) | PseudoClass::Where(l)) if l.len() == 1 && l[0].pseudo_element.is_none() => {
                l[0].parts.first().map_or(BucketKey::Universal, |(_, c)| compound_key(c))
            }
            _ => BucketKey::Universal,
        };
        if rank(&k) > rank(&key) {
            key = k;
        }
    }
    key
}

/// See [`Selector::ancestor_hashes`].
fn ancestor_hashes(parts: &[(Combinator, Vec<SimpleSelector>)]) -> Vec<u32> {
    let mut out = Vec::new();
    let mut above = false;
    for (combinator, compound) in parts.iter().skip(1) {
        above |= matches!(combinator, Combinator::Child | Combinator::Descendant);
        if !above {
            continue; // a sibling of the subject
        }
        for s in compound {
            match s {
                SimpleSelector::Type(t) => out.push(AncestorFilter::hash(1, t)),
                SimpleSelector::Id(id) => out.push(AncestorFilter::hash(2, id)),
                SimpleSelector::Class(c) => out.push(AncestorFilter::hash(3, c)),
                _ => {}
            }
        }
    }
    out
}

/// Where a selector's rule is filed for fast lookup: the subject
/// compound's id, else a class, else its type (all lower-cased), else
/// nowhere in particular (Blink's `RuleSet` buckets).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BucketKey<'a> {
    /// `#id` on the subject.
    Id(&'a str),
    /// `.class` on the subject.
    Class(&'a str),
    /// A type selector on the subject.
    Type(&'a str),
    /// An attribute selector on the subject: the attribute's name,
    /// lower-cased.
    Attribute(&'a str),
    /// Anything else: tested against every element.
    Universal,
}

impl Selector {
    /// The bucket this selector's rule goes in; an element can only match
    /// it if it has that id, class, attribute or type (Blink's
    /// `RuleSet::FindBestRuleSetAndAdd`: id, class, attribute, tag, also
    /// from an `:is()` or `:where()` of one selector).
    #[must_use]
    pub fn bucket_key(&self) -> BucketKey<'_> {
        self.parts.first().map_or(BucketKey::Universal, |(_, subject)| compound_key(subject))
    }

    /// Specificity per [Selectors 4 §17].
    ///
    /// [Selectors 4 §17]: https://www.w3.org/TR/selectors-4/#specificity-rules
    #[must_use]
    pub fn specificity(&self) -> Specificity {
        let mut s = self.parts.iter().flat_map(|(_, compound)| compound).map(simple_specificity).fold(Specificity::default(), |a, b| a + b);
        if self.pseudo_element.is_some() {
            s.2 += 1;
        }
        // `::slotted(x)` adds the specificity of its argument.
        s + self.slotted.iter().map(Selector::specificity).max().unwrap_or_default()
    }

    /// Whether `el` matches this selector (ignoring any pseudo-element).
    pub fn matches<E: Element>(&self, el: E) -> bool {
        self.matches_from(el, None)
    }

    /// [`Selector::matches`], inside a `:has()` tested on `anchor`.
    fn matches_from<E: Element>(&self, el: E, anchor: Option<E>) -> bool {
        match_from(&self.parts, 0, el, anchor)
    }

    /// Whether an element whose ancestors are in `filter` can match:
    /// `false` only when it cannot.
    #[must_use]
    pub fn may_match_under(&self, filter: &AncestorFilter) -> bool {
        self.ancestor_hashes.iter().all(|&h| filter.may_have(h))
    }

    /// For a `::slotted()` selector: whether `el`, an element assigned to
    /// a slot this selector matched, matches its argument.
    pub fn slotted_matches<E: Element>(&self, el: E) -> bool {
        self.slotted.iter().any(|s| s.matches(el))
    }
}

fn simple_specificity(s: &SimpleSelector) -> Specificity {
    let max_of = |list: &Vec<Selector>| list.iter().map(Selector::specificity).max().unwrap_or_default();
    match s {
        SimpleSelector::Universal => Specificity(0, 0, 0),
        SimpleSelector::Type(_) => Specificity(0, 0, 1),
        SimpleSelector::Id(_) => Specificity(1, 0, 0),
        SimpleSelector::Class(_) | SimpleSelector::Attribute { .. } => Specificity(0, 1, 0),
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Not(l) | PseudoClass::Is(l) => max_of(l),
            PseudoClass::Has(l) => max_of(l),
            PseudoClass::Where(_) | PseudoClass::HasAnchor => Specificity(0, 0, 0),
            PseudoClass::Host(Some(l)) | PseudoClass::HostContext(l) => Specificity(0, 1, 0) + max_of(l),
            PseudoClass::NthChildOf(_, _, l) | PseudoClass::NthLastChildOf(_, _, l) => Specificity(0, 1, 0) + max_of(l),
            _ => Specificity(0, 1, 0),
        },
    }
}

/// Matches `parts[i..]` with `el` as the subject of `parts[i]`.
fn match_from<E: Element>(parts: &[(Combinator, Vec<SimpleSelector>)], i: usize, el: E, anchor: Option<E>) -> bool {
    let Some((_, compound)) = parts.get(i) else { return true };
    if !compound.iter().all(|s| match_simple(s, el, anchor)) {
        return false;
    }
    let Some((combinator, _)) = parts.get(i + 1) else { return true };
    match combinator {
        Combinator::Child => el.parent_element().is_some_and(|p| match_from(parts, i + 1, p, anchor)),
        Combinator::Descendant => {
            let mut cur = el.parent_element();
            while let Some(p) = cur {
                if match_from(parts, i + 1, p, anchor) {
                    return true;
                }
                cur = p.parent_element();
            }
            false
        }
        Combinator::NextSibling => el.prev_sibling_element().is_some_and(|s| match_from(parts, i + 1, s, anchor)),
        Combinator::SubsequentSibling => {
            let mut cur = el.prev_sibling_element();
            while let Some(s) = cur {
                if match_from(parts, i + 1, s, anchor) {
                    return true;
                }
                cur = s.prev_sibling_element();
            }
            false
        }
    }
}

fn nth_matches(a: i32, b: i32, index: i32) -> bool {
    // index is 1-based; does there exist n >= 0 with a*n + b == index?
    if a == 0 {
        return index == b;
    }
    let diff = index - b;
    diff % a == 0 && diff / a >= 0
}

/// Whether `el` has an element that one of `list`, the relative selectors
/// of a `:has()`, finds from it (Selectors 4 §4.5).
fn has_matches<E: Element>(list: &Arc<Vec<Selector>>, el: E) -> bool {
    // Most are settled by what is below the element at all.
    let beside = |s: &Selector| matches!(s.parts.last(), Some((Combinator::NextSibling | Combinator::SubsequentSibling, _)));
    if !list.iter().any(|s| el.may_contain(&s.named, beside(s))) {
        return false;
    }
    let name = Arc::as_ptr(list) as usize;
    if let Some(known) = el.known_has(name) {
        return known;
    }
    let holds = list.iter().any(|s| {
        // How far down the subject can be: a level per `>`, or any.
        let steps = &s.parts[1..];
        let depth = if steps.iter().any(|(c, _)| *c == Combinator::Descendant) {
            u32::MAX
        } else {
            u32::try_from(steps.iter().filter(|(c, _)| *c == Combinator::Child).count()).unwrap_or(u32::MAX)
        };
        let leading = steps.last().map(|(c, _)| *c);
        if !el.may_contain(&s.named, beside(s)) {
            return false;
        }
        match leading {
            Some(Combinator::Child | Combinator::Descendant) => el.first_child_element().is_some_and(|c| any_from(s, c, depth - 1, el)),
            Some(_) => el.next_sibling_element().is_some_and(|n| any_from(s, n, depth, el)),
            None => false,
        }
    });
    el.keep_has(name, holds);
    holds
}

/// Whether `s` matches `first`, one of its later siblings, or one of
/// their descendants at most `depth` levels below, for `:has()` on `anchor`.
fn any_from<E: Element>(s: &Selector, first: E, depth: u32, anchor: E) -> bool {
    // The next element to look at, and the levels left below it: no
    // recursion, documents can be deep.
    let mut next = vec![(first, depth)];
    while let Some((el, below)) = next.pop() {
        if s.matches_from(el, Some(anchor)) {
            return true;
        }
        if let Some(sibling) = el.next_sibling_element() {
            next.push((sibling, below));
        }
        if below > 0
            && let Some(child) = el.first_child_element()
        {
            next.push((child, below - 1));
        }
    }
    false
}

fn match_simple<E: Element>(s: &SimpleSelector, el: E, anchor: Option<E>) -> bool {
    if el.is_featureless() {
        return match s {
            SimpleSelector::Universal => true,
            SimpleSelector::PseudoClass(PseudoClass::Host(None)) => true,
            SimpleSelector::PseudoClass(PseudoClass::Host(Some(l))) => l.iter().any(|s| s.matches(el.in_own_tree())),
            SimpleSelector::PseudoClass(PseudoClass::HostContext(l)) => {
                let mut cur = Some(el.in_own_tree());
                while let Some(e) = cur {
                    if l.iter().any(|s| s.matches(e)) {
                        return true;
                    }
                    cur = e.composed_parent_element();
                }
                false
            }
            SimpleSelector::PseudoClass(PseudoClass::Is(l) | PseudoClass::Where(l)) => l.iter().any(|s| s.matches(el)),
            SimpleSelector::PseudoClass(PseudoClass::Not(l)) => !l.iter().any(|s| s.matches(el)),
            _ => false,
        };
    }
    match s {
        SimpleSelector::Universal => true,
        SimpleSelector::Type(t) => el.local_name() == t,
        SimpleSelector::Id(id) => el.attr("id") == Some(id.as_str()),
        SimpleSelector::Class(c) => el.has_class(c),
        SimpleSelector::Attribute { name, op, value, case_insensitive } => {
            let Some(actual) = el.attr(name) else { return false };
            op.holds(actual, value, *case_insensitive)
        }
        SimpleSelector::PseudoClass(pc) => match pc {
            PseudoClass::Root => el.is_root(),
            PseudoClass::Scope => el.is_scope(),
            PseudoClass::Empty => el.is_empty(),
            PseudoClass::Link => el.is_link(),
            PseudoClass::Checked => el.is_checked(),
            PseudoClass::Disabled => el.is_disabled(),
            PseudoClass::Enabled => el.is_enabled(),
            PseudoClass::PlaceholderShown => el.is_placeholder_shown(),
            PseudoClass::NthChild(a, b) | PseudoClass::NthLastChild(a, b) if el.sibling_position().is_some() => {
                let (i, n) = el.sibling_position().unwrap_or((1, 1));
                #[allow(clippy::cast_possible_wrap)]
                let index = if matches!(pc, PseudoClass::NthChild(..)) { i as i32 } else { (n - i + 1) as i32 };
                el.parent_element().is_some() && nth_matches(*a, *b, index)
            }
            PseudoClass::NthChild(a, b) => {
                let mut index = 1;
                let mut cur = el.prev_sibling_element();
                while let Some(s) = cur {
                    index += 1;
                    cur = s.prev_sibling_element();
                }
                el.parent_element().is_some() && nth_matches(*a, *b, index)
            }
            PseudoClass::NthLastChild(a, b) => {
                let mut index = 1;
                let mut cur = el.next_sibling_element();
                while let Some(s) = cur {
                    index += 1;
                    cur = s.next_sibling_element();
                }
                el.parent_element().is_some() && nth_matches(*a, *b, index)
            }
            PseudoClass::OnlyChild => el.prev_sibling_element().is_none() && el.next_sibling_element().is_none(),
            PseudoClass::FirstOfType => {
                let mut cur = el.prev_sibling_element();
                while let Some(s) = cur {
                    if s.local_name() == el.local_name() {
                        return false;
                    }
                    cur = s.prev_sibling_element();
                }
                true
            }
            PseudoClass::LastOfType => {
                let mut cur = el.next_sibling_element();
                while let Some(s) = cur {
                    if s.local_name() == el.local_name() {
                        return false;
                    }
                    cur = s.next_sibling_element();
                }
                true
            }
            PseudoClass::NthOfType(a, b) | PseudoClass::NthLastOfType(a, b) => {
                let forward = matches!(pc, PseudoClass::NthOfType(..));
                let step = |e: &E| if forward { e.prev_sibling_element() } else { e.next_sibling_element() };
                let mut index = 1;
                let mut cur = step(&el);
                while let Some(s) = cur {
                    if s.local_name() == el.local_name() {
                        index += 1;
                    }
                    cur = step(&s);
                }
                el.parent_element().is_some() && nth_matches(*a, *b, index)
            }
            PseudoClass::OnlyOfType => {
                let same = |mut cur: Option<E>, forward: bool| {
                    while let Some(s) = cur {
                        if s.local_name() == el.local_name() {
                            return true;
                        }
                        cur = if forward { s.next_sibling_element() } else { s.prev_sibling_element() };
                    }
                    false
                };
                !same(el.prev_sibling_element(), false) && !same(el.next_sibling_element(), true)
            }
            PseudoClass::NthChildOf(a, b, list) | PseudoClass::NthLastChildOf(a, b, list) => {
                if !list.iter().any(|s| s.matches_from(el, anchor)) {
                    return false;
                }
                let forward = matches!(pc, PseudoClass::NthChildOf(..));
                let step = |e: &E| if forward { e.prev_sibling_element() } else { e.next_sibling_element() };
                let mut index = 1;
                let mut cur = step(&el);
                while let Some(s) = cur {
                    if list.iter().any(|sel| sel.matches_from(s, anchor)) {
                        index += 1;
                    }
                    cur = step(&s);
                }
                el.parent_element().is_some() && nth_matches(*a, *b, index)
            }
            PseudoClass::Not(list) => !list.iter().any(|s| s.matches_from(el, anchor)),
            PseudoClass::Is(list) | PseudoClass::Where(list) => list.iter().any(|s| s.matches_from(el, anchor)),
            PseudoClass::Has(list) => has_matches(list, el),
            PseudoClass::HasAnchor => anchor.is_some_and(|a| a.is_same(&el)),
            PseudoClass::Never | PseudoClass::Host(_) | PseudoClass::HostContext(_) => false,
            PseudoClass::State(bit) => el.state() & bit != 0,
            PseudoClass::Defined => el.is_defined(),
            PseudoClass::PopoverOpen => el.is_popover_open(),
        },
    }
}

// ---------------------------------------------------------------------------
// Parsing
// ---------------------------------------------------------------------------

/// Parses a comma-separated selector list. Returns `None` if *any* selector
/// is invalid, which per spec invalidates the whole style rule.
#[must_use]
pub fn parse_selector_list(tokens: &[Token]) -> Option<Vec<Selector>> {
    split_commas(tokens).into_iter().map(parse_selector).collect()
}

/// Like [`parse_selector_list`] but drops invalid entries; used by the
/// forgiving `:is()` / `:where()`.
fn parse_forgiving_list(tokens: &[Token]) -> Vec<Selector> {
    split_commas(tokens).into_iter().filter_map(parse_selector).collect()
}

/// The argument of `:has()`: relative selectors, each starting with an
/// optional combinator (Selectors 4 §4.5). Not forgiving; pseudo-elements
/// and a nested `:has()` are invalid.
fn parse_relative_list(tokens: &[Token]) -> Option<Vec<Selector>> {
    fn nests(s: &Selector) -> bool {
        s.parts.iter().flat_map(|(_, c)| c).any(|c| match c {
            SimpleSelector::PseudoClass(PseudoClass::Has(_)) => true,
            SimpleSelector::PseudoClass(PseudoClass::Not(l) | PseudoClass::Is(l) | PseudoClass::Where(l)) => l.iter().any(nests),
            _ => false,
        })
    }
    split_commas(tokens)
        .into_iter()
        .map(|t| {
            let start = t.iter().position(|t| !matches!(t, Token::Whitespace))?;
            let (leading, rest) = match &t[start] {
                Token::Delim('>') => (Combinator::Child, &t[start + 1..]),
                Token::Delim('+') => (Combinator::NextSibling, &t[start + 1..]),
                Token::Delim('~') => (Combinator::SubsequentSibling, &t[start + 1..]),
                _ => (Combinator::Descendant, &t[start..]),
            };
            let mut s = parse_selector(rest).filter(|s| s.pseudo_element.is_none() && !nests(s))?;
            for part in s.parts.iter().flat_map(|(_, c)| c) {
                if let SimpleSelector::Attribute { name, op: AttrOp::Equals, value, case_insensitive: false } = part {
                    s.named.0.extend(NamesBelow::value_hash(&name.to_ascii_lowercase(), value));
                }
                s.named.0.push(match part {
                    SimpleSelector::Type(t) => AncestorFilter::hash(1, t),
                    SimpleSelector::Id(id) => AncestorFilter::hash(2, id),
                    SimpleSelector::Class(c) => AncestorFilter::hash(3, c),
                    SimpleSelector::Attribute { name, .. } => AncestorFilter::hash(4, &name.to_ascii_lowercase()),
                    SimpleSelector::PseudoClass(PseudoClass::State(bit)) if bit.is_power_of_two() => NamesBelow::state_hash(*bit),
                    _ => continue,
                });
            }
            s.parts.push((leading, vec![SimpleSelector::PseudoClass(PseudoClass::HasAnchor)]));
            Some(s)
        })
        .collect()
}

fn split_commas(tokens: &[Token]) -> Vec<&[Token]> {
    let mut out = Vec::new();
    let mut depth = 0;
    let mut start = 0;
    for (i, t) in tokens.iter().enumerate() {
        match t {
            Token::Function(_) | Token::LeftParen | Token::LeftBracket => depth += 1,
            Token::RightParen | Token::RightBracket => depth -= 1,
            Token::Comma if depth == 0 => {
                out.push(&tokens[start..i]);
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(&tokens[start..]);
    out
}

fn parse_selector(tokens: &[Token]) -> Option<Selector> {
    let mut p = SelParser { t: tokens, pos: 0, slotted: None };
    p.skip_ws();
    // Built left-to-right, reversed at the end.
    let mut ltr: Vec<(Combinator, Vec<SimpleSelector>)> = Vec::new();
    let mut pseudo_element = None;
    let mut pending = Combinator::Descendant;
    loop {
        if pseudo_element.is_some() {
            // Nothing may follow a pseudo-element (except whitespace).
            p.skip_ws();
            if p.pos < tokens.len() {
                return None;
            }
            break;
        }
        let (compound, pe) = p.compound()?;
        if compound.is_empty() && pe.is_none() {
            return None;
        }
        pseudo_element = pe;
        let compound = if compound.is_empty() { vec![SimpleSelector::Universal] } else { compound };
        ltr.push((pending, compound));
        // Combinator?
        let had_ws = p.skip_ws();
        match p.peek() {
            None => break,
            Some(Token::Delim('>')) => {
                p.pos += 1;
                pending = Combinator::Child;
            }
            Some(Token::Delim('+')) => {
                p.pos += 1;
                pending = Combinator::NextSibling;
            }
            Some(Token::Delim('~')) => {
                p.pos += 1;
                pending = Combinator::SubsequentSibling;
            }
            Some(_) if had_ws => pending = Combinator::Descendant,
            Some(_) => return None,
        }
        p.skip_ws();
        p.peek()?; // a dangling combinator invalidates the selector
    }
    if ltr.is_empty() {
        return None;
    }
    // Reverse so index 0 is the subject. In `ltr`, entry j carries the
    // combinator linking it to entry j-1 (its left neighbour). `match_from`
    // walks right-to-left and reads `parts[k + 1].0` to step from `parts[k]`
    // to `parts[k + 1]`, so reversed entry j must carry `ltr[j + 1]`'s
    // combinator.
    let combinators: Vec<Combinator> = ltr.iter().map(|(c, _)| *c).collect();
    let n = ltr.len();
    let parts = ltr
        .into_iter()
        .enumerate()
        .rev()
        .map(|(j, (_, compound))| {
            let c = if j + 1 < n { combinators[j + 1] } else { Combinator::Descendant };
            (c, compound)
        })
        .collect::<Vec<_>>();
    let ancestor_hashes = ancestor_hashes(&parts);
    Some(Selector { parts, pseudo_element, slotted: p.slotted.take().unwrap_or_default(), ancestor_hashes, named: NamedParts::default() })
}

struct SelParser<'a> {
    t: &'a [Token],
    pos: usize,
    /// The argument of a `::slotted()` just parsed.
    slotted: Option<Vec<Selector>>,
}

impl<'a> SelParser<'a> {
    fn peek(&self) -> Option<&'a Token> {
        self.t.get(self.pos)
    }

    fn skip_ws(&mut self) -> bool {
        let start = self.pos;
        while matches!(self.peek(), Some(Token::Whitespace)) {
            self.pos += 1;
        }
        self.pos > start
    }

    fn function_args(&mut self) -> &'a [Token] {
        let start = self.pos;
        let mut depth = 1;
        while let Some(t) = self.peek() {
            self.pos += 1;
            match t {
                Token::Function(_) | Token::LeftParen => depth += 1,
                Token::RightParen => {
                    depth -= 1;
                    if depth == 0 {
                        return &self.t[start..self.pos - 1];
                    }
                }
                _ => {}
            }
        }
        &self.t[start..]
    }

    /// Parses one compound selector and an optional trailing pseudo-element.
    fn compound(&mut self) -> Option<(Vec<SimpleSelector>, Option<PseudoElement>)> {
        let mut out = Vec::new();
        match self.peek() {
            Some(Token::Ident(name)) => {
                self.pos += 1;
                out.push(SimpleSelector::Type(name.to_ascii_lowercase()));
            }
            Some(Token::Delim('*')) => {
                self.pos += 1;
                out.push(SimpleSelector::Universal);
            }
            _ => {}
        }
        loop {
            match self.peek() {
                Some(Token::Hash { value, is_id: true }) => {
                    self.pos += 1;
                    out.push(SimpleSelector::Id(value.clone()));
                }
                Some(Token::Delim('.')) => {
                    self.pos += 1;
                    match self.peek() {
                        Some(Token::Ident(c)) => {
                            self.pos += 1;
                            out.push(SimpleSelector::Class(c.clone()));
                        }
                        _ => return None,
                    }
                }
                Some(Token::LeftBracket) => {
                    self.pos += 1;
                    out.push(self.attribute()?);
                }
                Some(Token::Colon) => {
                    self.pos += 1;
                    if matches!(self.peek(), Some(Token::Colon)) {
                        self.pos += 1;
                        let name = match self.peek() {
                            Some(Token::Ident(n)) => n.to_ascii_lowercase(),
                            _ => String::new(),
                        };
                        let pe = self.pseudo_element_name()?;
                        // Scrollbar parts and `::selection` take the
                        // pseudo-classes of their states after them, as in
                        // Blink (`::-webkit-scrollbar-thumb:horizontal`).
                        let allowed: &[&str] = if name.starts_with("-webkit-scrollbar") || name == "-webkit-resizer" {
                            &[
                                "horizontal",
                                "vertical",
                                "decrement",
                                "increment",
                                "start",
                                "end",
                                "double-button",
                                "single-button",
                                "no-button",
                                "corner-present",
                                "window-inactive",
                                "hover",
                                "active",
                                "enabled",
                                "disabled",
                            ]
                        } else if name == "selection" {
                            &["window-inactive"]
                        } else {
                            &[]
                        };
                        while let (Some(Token::Colon), Some(Token::Ident(n))) = (self.peek(), self.t.get(self.pos + 1)) {
                            if !allowed.iter().any(|a| n.eq_ignore_ascii_case(a)) {
                                return None;
                            }
                            self.pos += 2;
                        }
                        return Some((out, Some(pe)));
                    }
                    match self.pseudo_class()? {
                        Ok(pc) => out.push(SimpleSelector::PseudoClass(pc)),
                        Err(legacy_pe) => return Some((out, Some(legacy_pe))),
                    }
                }
                _ => return Some((out, None)),
            }
        }
    }

    fn pseudo_element_name(&mut self) -> Option<PseudoElement> {
        match self.peek()? {
            Token::Ident(n) => {
                self.pos += 1;
                let n = n.to_ascii_lowercase();
                Some(match n.as_str() {
                    "before" => PseudoElement::Before,
                    "after" => PseudoElement::After,
                    "marker" => PseudoElement::Marker,
                    "placeholder" | "-webkit-input-placeholder" => PseudoElement::Placeholder,
                    _ if KNOWN_PSEUDO_ELEMENTS.contains(&n.as_str()) => PseudoElement::Other,
                    // Blink keeps any other `::-webkit-` name as a custom
                    // pseudo-element that matches nothing (`@supports`
                    // still says no: [`known_pseudo_element`]); every other
                    // unknown name makes the selector invalid, so
                    // `::-moz-placeholder, ::placeholder { … }` is dropped
                    // whole, as in Chrome.
                    _ if n.starts_with("-webkit-") => PseudoElement::Other,
                    _ => return None,
                })
            }
            Token::Function(f) => {
                let slotted = f.eq_ignore_ascii_case("slotted");
                self.pos += 1;
                let args = self.function_args();
                if slotted {
                    self.slotted = Some(parse_selector_list(args)?);
                    return Some(PseudoElement::Slotted);
                }
                KNOWN_PSEUDO_FUNCTIONS.contains(&f.to_ascii_lowercase().as_str()).then_some(PseudoElement::Other)
            }
            _ => None,
        }
    }

    /// `Ok(pseudo-class)` or `Err(pseudo-element)` for legacy `:before` etc.
    fn pseudo_class(&mut self) -> Option<Result<PseudoClass, PseudoElement>> {
        match self.peek()? {
            Token::Ident(name) => {
                self.pos += 1;
                let pc = match name.to_ascii_lowercase().as_str() {
                    "root" => PseudoClass::Root,
                    "empty" => PseudoClass::Empty,
                    "link" | "any-link" | "-webkit-any-link" => PseudoClass::Link,
                    "first-child" => PseudoClass::NthChild(0, 1),
                    "last-child" => PseudoClass::NthLastChild(0, 1),
                    "only-child" => PseudoClass::OnlyChild,
                    "first-of-type" => PseudoClass::FirstOfType,
                    "last-of-type" => PseudoClass::LastOfType,
                    "only-of-type" => PseudoClass::OnlyOfType,
                    "before" => return Some(Err(PseudoElement::Before)),
                    "after" => return Some(Err(PseudoElement::After)),
                    "first-line" | "first-letter" => return Some(Err(PseudoElement::Other)),
                    "checked" => PseudoClass::Checked,
                    "disabled" => PseudoClass::Disabled,
                    "enabled" => PseudoClass::Enabled,
                    "placeholder-shown" => PseudoClass::PlaceholderShown,
                    "hover" => PseudoClass::State(state::HOVER),
                    "active" => PseudoClass::State(state::ACTIVE),
                    "focus" => PseudoClass::State(state::FOCUS),
                    "focus-visible" => PseudoClass::State(state::FOCUS_VISIBLE),
                    "focus-within" => PseudoClass::State(state::FOCUS_WITHIN),
                    "target" => PseudoClass::State(state::TARGET),
                    "visited" | "indeterminate" | "invalid" | "autofill" | "-webkit-autofill" | "default" | "required" | "read-only"
                    | "fullscreen" | "modal" | "open" => PseudoClass::Never,
                    // `:host` matches only a shadow host, from inside its
                    // shadow tree: never in a document stylesheet (so
                    // `:root, :host { … }`, Tailwind 4's theme, still
                    // applies to the root).
                    "host" => PseudoClass::Host(None),
                    "defined" => PseudoClass::Defined,
                    "popover-open" => PseudoClass::PopoverOpen,
                    "user-invalid"
                    | "user-valid"
                    | "out-of-range"
                    | "playing"
                    | "paused"
                    | "picture-in-picture"
                    | "-webkit-full-screen"
                    // Media states, WebVTT cue times, scrollbar parts and
                    // the rest Chrome knows but that match nothing here.
                    | "seeking"
                    | "buffering"
                    | "stalled"
                    | "muted"
                    | "volume-locked"
                    | "current"
                    | "past"
                    | "future"
                    | "window-inactive"
                    | "horizontal"
                    | "vertical"
                    | "decrement"
                    | "increment"
                    | "start"
                    | "end"
                    | "double-button"
                    | "single-button"
                    | "no-button"
                    | "corner-present"
                    | "-webkit-drag"
                    | "xr-overlay"
                    | "active-view-transition"
                    | "target-current" => PseudoClass::Never,
                    "in-range" => PseudoClass::Is(Vec::new()).negate(),
                    "scope" => PseudoClass::Scope,
                    "read-write" | "optional" | "valid" => {
                        // Approximations that hold for typical static content.
                        PseudoClass::Is(Vec::new()).negate()
                    }
                    _ => return None,
                };
                Some(Ok(pc))
            }
            Token::Function(f) => {
                let f = f.clone();
                self.pos += 1;
                let args = self.function_args();
                let pc = match f.as_str() {
                    "not" => PseudoClass::Not(parse_selector_list(args)?),
                    "is" | "-webkit-any" => PseudoClass::Is(parse_forgiving_list(args)),
                    "where" => PseudoClass::Where(parse_forgiving_list(args)),
                    "nth-child" | "nth-last-child" => {
                        let last = f.as_str() == "nth-last-child";
                        // `an+b of S` (Selectors 4 §14.4.1).
                        let of = args.iter().position(|t| matches!(t, Token::Ident(i) if i.eq_ignore_ascii_case("of")));
                        let (ab, list) = match of {
                            Some(i) => (&args[..i], Some(parse_selector_list(&args[i + 1..])?)),
                            None => (args, None),
                        };
                        let (a, b) = parse_an_plus_b(ab)?;
                        match (list, last) {
                            (None, false) => PseudoClass::NthChild(a, b),
                            (None, true) => PseudoClass::NthLastChild(a, b),
                            (Some(l), false) => PseudoClass::NthChildOf(a, b, l),
                            (Some(l), true) => PseudoClass::NthLastChildOf(a, b, l),
                        }
                    }
                    "nth-of-type" => {
                        let (a, b) = parse_an_plus_b(args)?;
                        PseudoClass::NthOfType(a, b)
                    }
                    "nth-last-of-type" => {
                        let (a, b) = parse_an_plus_b(args)?;
                        PseudoClass::NthLastOfType(a, b)
                    }
                    "state" | "active-view-transition-type" => PseudoClass::Never,
                    "host" => PseudoClass::Host(Some(parse_selector_list(args)?)),
                    "host-context" => PseudoClass::HostContext(parse_selector_list(args)?),
                    "has" => PseudoClass::Has(Arc::new(parse_relative_list(args)?)),
                    "lang" | "dir" => PseudoClass::Never,
                    _ => return None,
                };
                Some(Ok(pc))
            }
            _ => None,
        }
    }

    fn attribute(&mut self) -> Option<SimpleSelector> {
        self.skip_ws();
        let name = match self.peek()? {
            Token::Ident(n) => n.to_ascii_lowercase(),
            _ => return None,
        };
        self.pos += 1;
        self.skip_ws();
        let op = match self.peek()? {
            Token::RightBracket => {
                self.pos += 1;
                return Some(SimpleSelector::Attribute { name, op: AttrOp::Exists, value: String::new(), case_insensitive: false });
            }
            Token::Delim('=') => {
                self.pos += 1;
                AttrOp::Equals
            }
            Token::Delim(c @ ('~' | '|' | '^' | '$' | '*')) => {
                let c = *c;
                self.pos += 1;
                if !matches!(self.peek(), Some(Token::Delim('='))) {
                    return None;
                }
                self.pos += 1;
                match c {
                    '~' => AttrOp::Includes,
                    '|' => AttrOp::DashMatch,
                    '^' => AttrOp::Prefix,
                    '$' => AttrOp::Suffix,
                    _ => AttrOp::Substring,
                }
            }
            _ => return None,
        };
        self.skip_ws();
        let value = match self.peek()? {
            Token::Ident(v) | Token::String(v) => v.clone(),
            Token::Number { value, .. } => value.to_string(),
            _ => return None,
        };
        self.pos += 1;
        self.skip_ws();
        let mut case_insensitive = false;
        if let Some(Token::Ident(flag)) = self.peek() {
            case_insensitive = flag.eq_ignore_ascii_case("i");
            self.pos += 1;
            self.skip_ws();
        }
        if !matches!(self.peek(), Some(Token::RightBracket)) {
            return None;
        }
        self.pos += 1;
        Some(SimpleSelector::Attribute { name, op, value, case_insensitive })
    }
}

impl PseudoClass {
    /// `:not(:is())` — matches everything. Used for "always true" states.
    fn negate(self) -> PseudoClass {
        PseudoClass::Not(vec![Selector {
            parts: vec![(Combinator::Descendant, vec![SimpleSelector::PseudoClass(self)])],
            pseudo_element: None,
            slotted: Vec::new(),
            ancestor_hashes: Vec::new(),
            named: NamedParts::default(),
        }])
    }
}

/// Parses the `An+B` microsyntax by re-serialising the tokens, which side-steps
/// the awkward way `2n-1` tokenizes (`Dimension(2, "n-1")`).
fn parse_an_plus_b(tokens: &[Token]) -> Option<(i32, i32)> {
    let mut s = String::new();
    for t in tokens {
        match t {
            Token::Whitespace => {}
            Token::Ident(i) => s.push_str(&i.to_ascii_lowercase()),
            Token::Number { value, .. } => {
                if *value >= 0.0 && !s.is_empty() {
                    s.push('+');
                }
                s.push_str(&value.to_string());
            }
            Token::Dimension { value, unit } => {
                if *value >= 0.0 && !s.is_empty() {
                    s.push('+');
                }
                s.push_str(&value.to_string());
                s.push_str(unit);
            }
            Token::Delim(c) => s.push(*c),
            _ => return None,
        }
    }
    let s = s.replace("+-", "-").replace("++", "+");
    match s.as_str() {
        "odd" => return Some((2, 1)),
        "even" => return Some((2, 0)),
        _ => {}
    }
    let Some(npos) = s.find('n') else { return s.parse().ok().map(|b| (0, b)) };
    let a = match &s[..npos] {
        "" | "+" => 1,
        "-" => -1,
        x => x.parse().ok()?,
    };
    let rest = &s[npos + 1..];
    let b = if rest.is_empty() { 0 } else { rest.trim_start_matches('+').parse().ok()? };
    Some((a, b))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tokenizer::tokenize;

    /// A toy element: (name, attributes, parent index).
    type ToyNode = (&'static str, Vec<(&'static str, &'static str)>, Option<usize>);
    /// A toy tree of elements in document order.
    struct Tree(Vec<ToyNode>);

    #[derive(Clone, Copy)]
    struct El<'a>(&'a Tree, usize);

    impl Element for El<'_> {
        fn parent_element(&self) -> Option<Self> {
            self.0.0[self.1].2.map(|p| El(self.0, p))
        }
        fn prev_sibling_element(&self) -> Option<Self> {
            let parent = self.0.0[self.1].2;
            (0..self.1).rev().find(|&i| self.0.0[i].2 == parent).map(|i| El(self.0, i))
        }
        fn next_sibling_element(&self) -> Option<Self> {
            let parent = self.0.0[self.1].2;
            (self.1 + 1..self.0.0.len()).find(|&i| self.0.0[i].2 == parent).map(|i| El(self.0, i))
        }
        fn first_child_element(&self) -> Option<Self> {
            (0..self.0.0.len()).find(|&i| self.0.0[i].2 == Some(self.1)).map(|i| El(self.0, i))
        }
        fn is_same(&self, other: &Self) -> bool {
            self.1 == other.1
        }
        fn local_name(&self) -> &str {
            self.0.0[self.1].0
        }
        fn attr(&self, name: &str) -> Option<&str> {
            self.0.0[self.1].1.iter().find(|(n, _)| *n == name).map(|(_, v)| *v)
        }
        fn is_empty(&self) -> bool {
            !self.0.0.iter().any(|e| e.2 == Some(self.1))
        }
    }

    fn tree() -> Tree {
        Tree(vec![
            ("html", vec![], None),                                  // 0
            ("body", vec![("class", "page dark")], Some(0)),         // 1
            ("ul", vec![("id", "nav")], Some(1)),                    // 2
            ("li", vec![], Some(2)),                                 // 3
            ("li", vec![("class", "active")], Some(2)),              // 4
            ("a", vec![("href", "/x"), ("lang", "en-US")], Some(4)), // 5
            ("li", vec![], Some(2)),                                 // 6
        ])
    }

    #[test]
    fn the_ancestor_filter_rejects_only_what_cannot_match() {
        // NFR-PERF: a selector names what its subject's ancestors must
        // have; siblings and the subject itself are not ancestors.
        let mut under = AncestorFilter::default();
        under.add("div", Some("main"), Some("card  wide"));
        under.add("body", None, None);
        for ok in [
            "div a",
            ".card > a",
            "#main .card a",
            "body div.wide a",
            "a",
            ".x + a",
            ".zzz ~ a",
            "div .q + a",
            ":not(.zzz) a",
            "[data-x] a",
        ] {
            assert!(sel(ok).may_match_under(&under), "{ok}");
        }
        for no in ["#main .x a", "span a", ".zzz a", "#other > a", "div .zzz a", ".zzz .q + a", "body.zzz a"] {
            assert!(!sel(no).may_match_under(&under), "{no}");
        }
    }

    fn sel(s: &str) -> Selector {
        let mut l = parse_selector_list(&tokenize(s)).unwrap_or_else(|| panic!("parse {s}"));
        l.remove(0)
    }

    #[test]
    fn has_looks_down_and_ahead() {
        // html > body > ul#nav > (li, li.active > a, li)
        for (s, i) in [
            ("body:has(a)", 1),
            ("ul:has(> li)", 2),
            ("ul:has(> .active > a)", 2),
            ("ul:has(> :nth-child(3))", 2),
            ("ul:not(:has(> :nth-child(4)))", 2),
            ("li:has(+ .active)", 3),
            ("li:has(~ li:last-child)", 3),
            ("li:has(+ li > a)", 3),
            ("html:has(.zzz, ul a[href])", 0),
            ("body:has(#nav) li", 6),
            ("li:has(a) + li", 6),
            ("ul:has(:is(.dark li) a)", 2),
        ] {
            assert!(m(s, i), "{s}");
        }
        for (s, i) in [
            ("body:has(> a)", 1),
            ("ul:has(> :nth-child(4))", 2),
            ("ul:has(body a)", 2),
            ("li:has(+ .active)", 4),
            ("li:has(a)", 3),
            ("li:has(+ li)", 6),
            ("a:has(*)", 5),
            ("ul:has(ul)", 2),
        ] {
            assert!(!m(s, i), "{s}");
        }
        assert_eq!(sel("li:has(#x, .y)").specificity(), Specificity(1, 0, 1), "its most specific argument's");
        for bad in ["a:has()", "a:has(:has(b))", "a:has(::before)", "a:has(b, :nope)", "a:has(>)"] {
            assert!(parse_selector_list(&tokenize(bad)).is_none(), "{bad}");
        }
    }

    fn m(s: &str, i: usize) -> bool {
        let t = tree();
        sel(s).matches(El(&t, i))
    }

    #[test]
    fn form_state_pseudo_classes() {
        let t = Tree(vec![
            ("form", vec![], None),                                              // 0
            ("input", vec![("type", "checkbox"), ("checked", "")], Some(0)),     // 1
            ("input", vec![("type", "text"), ("checked", "")], Some(0)),         // 2
            ("fieldset", vec![("disabled", "")], Some(0)),                       // 3
            ("button", vec![], Some(3)),                                         // 4
            ("input", vec![("placeholder", "Search")], Some(0)),                 // 5
            ("input", vec![("placeholder", "Search"), ("value", "x")], Some(0)), // 6
            ("option", vec![("selected", "")], Some(0)),                         // 7
        ]);
        let m = |s: &str, i: usize| sel(s).matches(El(&t, i));
        assert!(m(":checked", 1));
        assert!(!m(":checked", 2), "only checkboxes and radios are checked");
        assert!(m("option:checked", 7));
        assert!(m(":disabled", 4), "inside a disabled fieldset");
        assert!(!m(":enabled", 4));
        assert!(m(":enabled", 1));
        assert!(!m(":enabled", 0), "a form is not a control");
        assert!(m(":placeholder-shown", 5));
        // `:host` parses and matches nothing outside a shadow tree, so a
        // list with it still applies through its other selectors.
        assert!(parse_selector_list(&crate::tokenizer::tokenize(":root, :host")).is_some());
        assert!(!m(":host", 5));
        assert!(!m(":placeholder-shown", 6));
        assert_eq!(sel("input::placeholder").pseudo_element, Some(PseudoElement::Placeholder));
        assert_eq!(sel("input::-webkit-input-placeholder").pseudo_element, Some(PseudoElement::Placeholder));
    }

    #[test]
    fn simple_and_compound() {
        assert!(m("li", 3));
        assert!(m("li.active", 4));
        assert!(!m("li.active", 3));
        assert!(m("#nav", 2));
        assert!(m("*", 0));
        assert!(m("[href]", 5));
        assert!(m("[lang|=en]", 5));
        assert!(m("[href^='/']", 5));
        assert!(m("[lang='EN-us' i]", 5));
    }

    #[test]
    fn combinators() {
        assert!(m("body li a", 5));
        assert!(m(".page > #nav > li > a", 5));
        assert!(!m("body > li", 3));
        assert!(m("li + li", 4));
        assert!(!m("li + li", 3));
        assert!(m("li ~ li", 6));
        assert!(m("html .dark ul li.active > a[href]", 5));
    }

    #[test]
    fn pseudo_classes() {
        assert!(m("li:first-child", 3));
        assert!(m("li:last-child", 6));
        assert!(m("li:nth-child(2n+1)", 6));
        assert!(m("li:nth-child(even)", 4));
        assert!(m("li:nth-child(-n+2)", 4));
        assert!(!m("li:nth-child(-n+2)", 6));
        assert!(m(":root", 0));
        assert!(m("li:not(.active)", 3));
        assert!(m(":is(ul, ol) > li", 3));
        assert!(m("a:link", 5));
        assert!(!m("a:hover", 5));
        assert!(m("li:empty", 3));
    }

    #[test]
    fn specificity() {
        assert_eq!(sel("ul#nav li.active > a").specificity(), Specificity(1, 1, 3));
        assert_eq!(sel(":where(#a) p").specificity(), Specificity(0, 0, 1));
        assert_eq!(sel(":not(#a, .b) p").specificity(), Specificity(1, 0, 1));
        assert_eq!(sel("a::before").specificity(), Specificity(0, 0, 2));
    }

    #[test]
    fn invalid_selectors_reject_list() {
        assert!(parse_selector_list(&tokenize("a, b >")).is_none());
        assert!(parse_selector_list(&tokenize("a:unknown-thing")).is_none());
        assert!(parse_selector_list(&tokenize("a::before b")).is_none());
    }

    #[test]
    fn pseudo_elements_detected() {
        assert_eq!(sel("p::after").pseudo_element, Some(PseudoElement::After));
        assert_eq!(sel("p:before").pseudo_element, Some(PseudoElement::Before));
    }

    #[test]
    fn an_plus_b() {
        let ab = |s: &str| parse_an_plus_b(&tokenize(s));
        assert_eq!(ab("2n+1"), Some((2, 1)));
        assert_eq!(ab("2n-1"), Some((2, -1)));
        assert_eq!(ab("-n + 3"), Some((-1, 3)));
        assert_eq!(ab("n"), Some((1, 0)));
        assert_eq!(ab("5"), Some((0, 5)));
        assert_eq!(ab("odd"), Some((2, 1)));
    }
}
