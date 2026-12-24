//! The sandboxing flags of `<iframe sandbox>` (HTML §7.1.5, FR-FRAME-2).

/// What a document's sandbox keeps from it. The default is no sandbox.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)]
pub struct Sandbox {
    /// No `allow-scripts`: no script runs in the document.
    pub no_scripts: bool,
    /// No `allow-same-origin`: the document has an opaque origin.
    pub opaque_origin: bool,
    /// No `allow-forms`: forms do not submit.
    pub no_forms: bool,
    /// No `allow-popups`: no new windows.
    pub no_popups: bool,
    /// No `allow-top-navigation`: the document cannot navigate the tab.
    pub no_top_navigation: bool,
    /// `allow-top-navigation-by-user-activation`: it can when the user
    /// has just used it.
    pub top_navigation_by_user: bool,
}

impl Sandbox {
    /// The flags an `<iframe>`'s `sandbox` attribute sets (HTML §7.1.5
    /// "parse a sandboxing directive"): `None` is no attribute, so none.
    #[must_use]
    pub fn parse(attr: Option<&str>) -> Self {
        let Some(tokens) = attr else { return Self::default() };
        let allows = |t: &str| tokens.split_ascii_whitespace().any(|x| x.eq_ignore_ascii_case(t));
        let top = allows("allow-top-navigation");
        Self {
            no_scripts: !allows("allow-scripts"),
            opaque_origin: !allows("allow-same-origin"),
            no_forms: !allows("allow-forms"),
            no_popups: !allows("allow-popups"),
            no_top_navigation: !top,
            top_navigation_by_user: !top && allows("allow-top-navigation-by-user-activation"),
        }
    }

    /// The flags of a document in a frame with these, embedded by a
    /// document with `parent`'s: a frame is never freer than its parent.
    #[must_use]
    pub fn within(self, parent: Self) -> Self {
        let by_user = |s: Self| !s.no_top_navigation || s.top_navigation_by_user;
        let no_top_navigation = self.no_top_navigation || parent.no_top_navigation;
        Self {
            no_scripts: self.no_scripts || parent.no_scripts,
            opaque_origin: self.opaque_origin || parent.opaque_origin,
            no_forms: self.no_forms || parent.no_forms,
            no_popups: self.no_popups || parent.no_popups,
            no_top_navigation,
            top_navigation_by_user: no_top_navigation && by_user(self) && by_user(parent),
        }
    }

    /// Whether the document may navigate the tab, `activated` when the
    /// user has just used it.
    #[must_use]
    pub fn allows_top_navigation(self, activated: bool) -> bool {
        !self.no_top_navigation || (self.top_navigation_by_user && activated)
    }
}

#[cfg(test)]
mod tests {
    use super::Sandbox;

    #[test]
    fn tokens_lift_restrictions() {
        assert_eq!(Sandbox::parse(None), Sandbox::default());
        let all = Sandbox::parse(Some(""));
        assert!(all.no_scripts && all.opaque_origin && all.no_forms && all.no_popups && !all.allows_top_navigation(true));
        let s = Sandbox::parse(Some(" ALLOW-scripts\tallow-forms unknown"));
        assert!(!s.no_scripts && !s.no_forms && s.opaque_origin);
        let t = Sandbox::parse(Some("allow-top-navigation-by-user-activation"));
        assert!(t.allows_top_navigation(true) && !t.allows_top_navigation(false));
    }

    #[test]
    fn a_frame_is_no_freer_than_its_parent() {
        let parent = Sandbox::parse(Some("allow-scripts"));
        assert_eq!(Sandbox::default().within(parent), parent);
        assert_eq!(parent.within(Sandbox::default()), parent);
        let user = Sandbox::parse(Some("allow-top-navigation-by-user-activation"));
        assert!(Sandbox::default().within(user).allows_top_navigation(true));
        assert!(!parent.within(user).allows_top_navigation(true));
    }
}
