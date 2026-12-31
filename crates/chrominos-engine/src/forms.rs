//! Form interaction (FR-FORM-4): focusing and editing text controls,
//! checking checkboxes and radio buttons, and submitting forms
//! (HTML §4.10.21) — without script.
//!
//! Edits are stored in the DOM, where rendering already looks: a text
//! field's `value` attribute, a textarea's text, the `checked` attribute.
//! (HTML separates an input's *value* from its `value` attribute; with no
//! script able to observe the difference, one store suffices.) Every edit
//! re-runs style, layout and paint, so `:placeholder-shown`, `:checked`
//! and the rendering stay consistent.
//!
//! When the page has scripts, input first goes to its listeners as trusted
//! DOM events (UI Events; SRS FR-JS-9): `click`/`keydown` listeners can
//! cancel the default action above, and `input` follows each edit. What
//! script asks for in return — a navigation, a form submission, moving
//! the focus — is carried out here.
//!
//! The focused text control gets a caret (a 1 px bar in the text colour,
//! as tall as the font's ascent plus descent, not blinking) and its text
//! scrolls horizontally to keep the caret visible.

use crate::{Page, find_fragment, hit_test, resolve};
use chrominos_dom::{NodeData, NodeId};
use chrominos_gfx::{Color, DisplayItem, RectF};
use chrominos_js::{Key, Navigation, UserInput};
use chrominos_layout::{BoxFragment, Fragment, TextFragment};
use chrominos_net::Url;

/// A key that edits the focused text control.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EditKey {
    /// Text to insert at the caret.
    Text(String),
    /// Delete the character before the caret.
    Backspace,
    /// Delete the character after the caret.
    Delete,
    /// Move the caret one character left.
    Left,
    /// Move the caret one character right.
    Right,
    /// Move the caret to the start.
    Home,
    /// Move the caret to the end.
    End,
    /// Submit the form (a text field) or insert a line break (a textarea).
    Enter,
    /// Another key, by its `KeyboardEvent.key` name (`ArrowUp`, `Escape`,
    /// `Tab`, `PageDown`): the page's scripts see it; a form field does
    /// nothing with it.
    Key(String),
}

/// What the embedder should do after an input event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PageAction {
    /// The page did not handle the event.
    Ignored,
    /// The page changed: draw it again.
    Repaint,
    /// A form was submitted with GET: navigate to this URL.
    Navigate(Url),
    /// A form was submitted with POST: load `url` with this
    /// `application/x-www-form-urlencoded` body.
    Post {
        /// The form's action URL.
        url: Url,
        /// The encoded form data set.
        body: String,
    },
    /// A link with a `download` attribute was followed (HTML §4.6.5):
    /// download `url`, named `name` if the attribute gave one.
    Download {
        /// The link's URL.
        url: Url,
        /// The `download` attribute's value, if not empty.
        name: Option<String>,
    },
    /// `window.print()`: show the print preview (ADR-0049).
    Print,
    /// A link with `target=_blank`, or naming no frame: open `url` in a
    /// new tab (HTML §7.3.1.7, as Chrome does).
    OpenTab(Url),
    /// From inside a frame, a navigation for the page above it
    /// (`target=_parent`) or for the tab (`_top`): each embedding page
    /// unwraps it on the way up.
    Leave {
        /// The navigation.
        action: Box<PageAction>,
        /// For the tab rather than the frame's parent.
        top: bool,
    },
}

impl PageAction {
    /// Whether the action leaves or loads a page (a navigation, a
    /// submission, a download, a new tab): it wins over repaints.
    pub(crate) fn navigates(&self) -> bool {
        matches!(self, Self::Navigate(_) | Self::Post { .. } | Self::Download { .. } | Self::OpenTab(_) | Self::Leave { .. })
    }
}

/// The focused text control and its caret (a character index).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Focus {
    pub node: NodeId,
    pub caret: usize,
}

/// What a form control element does when clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlType {
    Text,
    TextArea,
    Checkbox,
    Radio,
    Submit,
    Other,
}

/// How often the window looks whether its script task is done.
pub(crate) const TASK_CHECK: std::time::Duration = std::time::Duration::from_millis(4);

impl Page {
    /// Handles a primary click at document position `(x, y)`: focuses a
    /// text control (placing the caret under the pointer), toggles a
    /// checkbox, checks a radio button, submits a form or follows a link
    /// (as [`PageAction::Navigate`]). Clicking elsewhere removes the focus.
    /// Page scripts see the click first and can cancel all of this. A
    /// press and release at one point ([`Page::pointer_down`],
    /// [`Page::pointer_up`]).
    pub fn click(&mut self, x: f32, y: f32) -> PageAction {
        self.settle_scripts();
        let down = self.pointer_down(x, y);
        if down.navigates() {
            return down;
        }
        self.pointer_up(x, y)
    }

    /// The text field the press focused (its `mousedown`'s default
    /// action, UI Events §3.5; the scripts' side moved the focus) takes
    /// the keyboard, when the click's own default action does not run:
    /// cancelled, or a drag off it. Returns whether it did.
    pub(crate) fn take_pressed_focus(&mut self, x: f32, y: f32) -> bool {
        let Some(n) = self.document.interaction.focus else { return false };
        if self.focus.is_some_and(|f| f.node == n) || self.is_disabled(n) {
            return false;
        }
        if !self.control_ancestor(n).is_some_and(|(c, ty)| c == n && matches!(ty, ControlType::Text | ControlType::TextArea)) {
            return false;
        }
        let caret = self.caret_at(n, x, y);
        self.focus = Some(Focus { node: n, caret });
        self.repaint();
        true
    }

    /// A click's default action at `target` (FR-FORM-4): what
    /// [`Page::click`] describes, after the scripts allowed it.
    pub(crate) fn click_default(&mut self, target: Option<NodeId>, x: f32, y: f32) -> PageAction {
        let control = target.and_then(|n| self.control_ancestor(n));
        let had_focus = self.focus.take().is_some();
        if self.script.is_none() {
            // Scripts move the focus themselves (`focusState`).
            let to = control.filter(|&(n, _)| !self.is_disabled(n)).map(|(n, _)| n);
            self.interact(|i| i.focus = to);
        }
        let Some((node, ty)) = control.filter(|&(n, _)| !self.is_disabled(n)) else {
            if let Some((url, download, target)) = self.link_target_at(x, y) {
                return match download {
                    Some(name) => PageAction::Download { url, name },
                    None => self.navigate_to_target(PageAction::Navigate(url), target.as_deref(), true),
                };
            }
            if had_focus {
                self.repaint();
                return PageAction::Repaint;
            }
            return PageAction::Ignored;
        };
        match ty {
            ControlType::Text | ControlType::TextArea => {
                let caret = self.caret_at(node, x, y);
                self.focus = Some(Focus { node, caret });
                self.repaint();
                PageAction::Repaint
            }
            ControlType::Checkbox => {
                let checked = self.element(node).attr("checked").is_some();
                self.set_attr(node, "checked", (!checked).then_some(""));
                self.note_user_edit(node);
                self.update_rendering();
                PageAction::Repaint
            }
            ControlType::Radio => {
                for other in self.radio_group(node) {
                    self.set_attr(other, "checked", None);
                }
                self.set_attr(node, "checked", Some(""));
                self.note_user_edit(node);
                self.update_rendering();
                PageAction::Repaint
            }
            ControlType::Submit => self.user_submit(node, Some(node)).unwrap_or(PageAction::Repaint),
            ControlType::Other => {
                self.repaint();
                PageAction::Repaint
            }
        }
    }

    /// The focused text control, if any.
    #[must_use]
    pub fn focused_control(&self) -> Option<NodeId> {
        if self.frame_has_text_focus() {
            return self.focused_frame; // typing goes to the frame
        }
        self.focus.map(|f| f.node)
    }

    /// Removes the focus. Returns whether a control had it.
    pub fn blur(&mut self) -> bool {
        self.settle_scripts();
        let had = self.focus.take().is_some();
        if had {
            self.repaint();
        }
        had
    }

    /// Whether `node` is in an enabled text field or textarea.
    pub(crate) fn is_text_control_node(&self, node: NodeId) -> bool {
        self.control_ancestor(node).is_some_and(|(n, ty)| matches!(ty, ControlType::Text | ControlType::TextArea) && !self.is_disabled(n))
    }

    /// [`Page::edit`] with Shift held: arrows, Home and End move the caret
    /// and extend the field's selection from where it was.
    pub fn edit_extending(&mut self, key: EditKey) -> PageAction {
        if let Some(f) = self.focus
            && matches!(key, EditKey::Left | EditKey::Right | EditKey::Home | EditKey::End)
        {
            if self.field_anchor.is_none_or(|(n, _)| n != f.node) {
                self.field_anchor = Some((f.node, f.caret));
            }
            self.extending = true;
            let action = self.edit(key);
            self.extending = false;
            return action;
        }
        self.edit(key)
    }

    /// Whether document position `(x, y)` is over an enabled text control
    /// (for the I-beam pointer).
    #[must_use]
    pub fn is_text_control_at(&self, x: f32, y: f32) -> bool {
        if let Some(in_frame) = self.frame_text_control_at(x, y) {
            return in_frame;
        }
        let target = self.layout.root.as_ref().and_then(|r| hit_test(r, x, y, self.viewport_scroll, self.view_size(), &self.scroll_offsets));
        target
            .and_then(|n| self.control_ancestor(n))
            .is_some_and(|(n, ty)| matches!(ty, ControlType::Text | ControlType::TextArea) && !self.is_disabled(n))
    }

    /// Applies an editing key to the focused text control.
    pub fn edit(&mut self, key: EditKey) -> PageAction {
        self.settle_scripts();
        if let Some(action) = self.edit_frame(key.clone()) {
            return action;
        }
        if self.focus.is_none() {
            return self.page_key(&key);
        }
        let dom_key = self.with_modifiers(dom_key(&key));
        let r = self.script_input(UserInput::KeyDown(dom_key.clone()));
        if let Some(action) = r.action {
            return action;
        }
        let action = if r.allowed { self.edit_default(key) } else { PageAction::Repaint };
        if action.navigates() {
            return action;
        }
        self.script_input(UserInput::KeyUp(dom_key)).action.unwrap_or(action)
    }

    /// Whether keys go to editable content (`contenteditable`) that has
    /// the focus: its scripts' editing, not a form control's.
    #[must_use]
    pub fn in_editor(&self) -> bool {
        if self.script.is_none() || self.focused_control().is_some() {
            return false;
        }
        let mut n = self.document.interaction.focus;
        while let Some(m) = n {
            if let Some(v) = self.document.node(m).as_element().and_then(|e| e.attr("contenteditable")) {
                return v.is_empty() || v.eq_ignore_ascii_case("true") || v.eq_ignore_ascii_case("plaintext-only");
            }
            n = self.document.node(m).parent();
        }
        false
    }

    /// Cut, after the browser copied the selection: in editable content
    /// with the focus, `cut` and then the selection's removal.
    pub fn cut(&mut self) -> PageAction {
        self.settle_scripts();
        if self.script.is_none() || self.focused_control().is_some() {
            return PageAction::Ignored;
        }
        let r = self.script_input(UserInput::Cut);
        r.action.unwrap_or(if r.allowed { PageAction::Ignored } else { PageAction::Repaint })
    }

    /// Pastes `text`: into the focused form field (replacing its
    /// selection), or, with none, to the page's scripts (`paste`, then
    /// into the editable content with the focus).
    pub fn paste(&mut self, text: String) -> PageAction {
        self.settle_scripts();
        if self.focused_control().is_some() {
            return self.edit(EditKey::Text(text));
        }
        if self.script.is_none() {
            return PageAction::Ignored;
        }
        let r = self.script_input(UserInput::Paste(text));
        r.action.unwrap_or(if r.allowed { PageAction::Ignored } else { PageAction::Repaint })
    }

    /// Sets the modifier keys held for the keys that follow (Shift,
    /// Control, Alt/Option, Meta/Command), for their `KeyboardEvent`s.
    pub fn set_key_modifiers(&mut self, shift: bool, ctrl: bool, alt: bool, meta: bool) {
        self.key_modifiers = [shift, ctrl, alt, meta];
    }

    fn with_modifiers(&self, mut k: chrominos_js::Key) -> chrominos_js::Key {
        let [shift, ctrl, alt, meta] = self.key_modifiers;
        k.shift |= shift;
        k.ctrl = ctrl;
        k.alt = alt;
        k.meta = meta;
        k
    }

    /// A key pressed with no form field focused (UI Events §5): `keydown`
    /// (and `keypress`) at the focused element or the body, then `keyup`.
    /// The scripts' default action edits editable content
    /// (`contenteditable`) with the focus. [`PageAction::Ignored`] when
    /// the key's default action was left to the browser (Space and the
    /// arrows scroll the page); [`PageAction::Repaint`] when it was
    /// cancelled or used.
    fn page_key(&mut self, key: &EditKey) -> PageAction {
        if self.script.is_none() {
            return PageAction::Ignored;
        }
        let k = self.with_modifiers(dom_key(key));
        let down = self.script_input(UserInput::KeyDown(k.clone()));
        if let Some(action) = down.action {
            return action;
        }
        let up = self.script_input(UserInput::KeyUp(k));
        if let Some(action) = up.action {
            return action;
        }
        if down.allowed { PageAction::Ignored } else { PageAction::Repaint }
    }

    /// The default action of an editing key (after `keydown` was not
    /// cancelled): edit the value, then fire `input`.
    fn edit_default(&mut self, key: EditKey) -> PageAction {
        let Some(Focus { node, caret }) = self.focus else { return PageAction::Repaint };
        let textarea = self.element(node).local_name == "textarea";
        let mut value: Vec<char> = self.control_value(node).chars().collect();
        let mut caret = caret.min(value.len());
        let before = value.clone();
        // A selection in the field (FR-UI-28): typing and deleting replace
        // it; an arrow without Shift collapses it to its edge.
        let selected = self.field_selection().map(|(lo, hi)| (lo.min(value.len()), hi.min(value.len())));
        if !self.extending {
            self.field_anchor = None;
        }
        if let Some((lo, hi)) = selected
            && !self.extending
        {
            match &key {
                EditKey::Text(_) | EditKey::Backspace | EditKey::Delete | EditKey::Enter if !matches!(key, EditKey::Enter) || textarea => {
                    value.drain(lo..hi);
                    caret = lo;
                    if matches!(key, EditKey::Backspace | EditKey::Delete) {
                        return self.finish_edit(node, caret, &before, value, key);
                    }
                }
                EditKey::Left | EditKey::Home => {
                    if matches!(key, EditKey::Left) {
                        self.focus = Some(Focus { node, caret: lo });
                        self.repaint();
                        return PageAction::Repaint;
                    }
                }
                EditKey::Right | EditKey::End => {
                    if matches!(key, EditKey::Right) {
                        self.focus = Some(Focus { node, caret: hi });
                        self.repaint();
                        return PageAction::Repaint;
                    }
                }
                _ => {}
            }
        }
        match &key {
            EditKey::Text(t) => {
                let t: Vec<char> = t.chars().filter(|c| textarea || (*c != '\n' && *c != '\r')).collect();
                let max = self.element(node).attr("maxlength").and_then(|m| m.trim().parse::<usize>().ok()).unwrap_or(usize::MAX);
                let room = max.saturating_sub(value.len());
                let t = &t[..t.len().min(room)];
                value.splice(caret..caret, t.iter().copied());
                caret += t.len();
            }
            EditKey::Backspace if caret > 0 => {
                value.remove(caret - 1);
                caret -= 1;
            }
            EditKey::Delete if caret < value.len() => {
                value.remove(caret);
            }
            EditKey::Left => caret = caret.saturating_sub(1),
            EditKey::Right => caret = (caret + 1).min(value.len()),
            EditKey::Home => caret = 0,
            EditKey::End => caret = value.len(),
            EditKey::Enter if textarea => {
                value.insert(caret, '\n');
                caret += 1;
            }
            EditKey::Enter => {
                // Implicit submission (HTML §4.10.21.2): the form's first
                // submit button is the submitter.
                let submitter = self.form_of(node).and_then(|f| self.first_submit_button(f));
                return self.user_submit(node, submitter).unwrap_or(PageAction::Ignored);
            }
            EditKey::Backspace | EditKey::Delete | EditKey::Key(_) => {}
        }
        self.finish_edit(node, caret, &before, value, key)
    }

    /// Ends an edit: the caret, and if the value changed, the new value
    /// and its `input` event.
    fn finish_edit(&mut self, node: NodeId, caret: usize, before: &[char], value: Vec<char>, key: EditKey) -> PageAction {
        self.focus = Some(Focus { node, caret });
        if value == before {
            self.repaint();
            return PageAction::Repaint;
        }
        self.set_control_value(node, &value.into_iter().collect::<String>());
        self.note_user_edit(node);
        self.update_rendering();
        let (data, input_type) = match key {
            EditKey::Text(t) => (Some(t), "insertText"),
            EditKey::Enter => (None, "insertLineBreak"),
            EditKey::Backspace => (None, "deleteContentBackward"),
            _ => (None, "deleteContentForward"),
        };
        self.script_input(UserInput::Input { target: node, data, input_type }).action.unwrap_or(PageAction::Repaint)
    }

    fn note_user_edit(&mut self, node: NodeId) {
        if !self.user_edited.contains(&node) {
            self.user_edited.push(node);
        }
    }

    /// Carries what the user did in `preview` (this page's progressive
    /// first paint, a separate document) over to this finished page:
    /// edited values and checkedness, and the focused field with its
    /// caret. In Chrome the preview and the finished page are one
    /// document, so typing before the load ends is kept; here each control
    /// is found again by `id`, else by name, else by position among its
    /// kind. The page's scripts then see `focus` and an `input` per edited
    /// field, as if the user had acted on the finished page.
    pub fn adopt_user_state(&mut self, preview: &Page) {
        self.settle_scripts();
        let mut changed = false;
        for &n in &preview.user_edited {
            let Some(m) = locate(&preview.document, n, &self.document) else { continue };
            let src = preview.element(n);
            if src.local_name == "input" && matches!(src.attr("type").map(str::to_ascii_lowercase).as_deref(), Some("checkbox" | "radio")) {
                let on = src.attr("checked").is_some();
                if on && src.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("radio")) {
                    for other in self.radio_group(m) {
                        self.set_attr(other, "checked", None);
                    }
                }
                self.set_attr(m, "checked", on.then_some(""));
            } else {
                let value = preview.control_value(n);
                self.set_control_value(m, &value);
            }
            self.note_user_edit(m);
            changed = true;
        }
        if let Some(f) = preview.focus
            && let Some(m) = locate(&preview.document, f.node, &self.document)
        {
            let len = self.control_value(m).chars().count();
            self.focus = Some(Focus { node: m, caret: f.caret.min(len) });
            changed = true;
            self.script_input(UserInput::Focus { target: m });
        }
        if !changed {
            return;
        }
        self.update_rendering();
        for m in self.user_edited.clone() {
            let text = self.element(m).local_name != "input"
                || !matches!(self.element(m).attr("type").map(str::to_ascii_lowercase).as_deref(), Some("checkbox" | "radio"));
            let input = if text {
                UserInput::Input { target: m, data: None, input_type: "insertReplacementText" }
            } else {
                UserInput::Change { target: m }
            };
            self.script_input(input);
        }
    }

    /// Delivers `input` to the page's scripts and applies what they asked
    /// for. Without scripts, the default action is allowed.
    pub(crate) fn script_input(&mut self, input: UserInput) -> ScriptResult {
        self.settle_scripts();
        self.share_layout_inputs();
        if self.script.is_none() {
            return ScriptResult { allowed: true, changed: false, action: None };
        }
        self.lend_frames(false);
        let Some(session) = &self.script else { return ScriptResult { allowed: true, changed: false, action: None } };
        let outcome = session.dispatch(&mut self.document, input);
        self.apply_script_outcome(outcome)
    }

    /// When the page's scripts next need [`Page::poll_scripts`]: a timer is
    /// due or a response is on its way. `None` when nothing is scheduled.
    #[must_use]
    pub fn script_wake(&self) -> Option<std::time::Instant> {
        // Messages to hand over, or mail from another context (a worker, a
        // frame posting on a transferred port) waiting for this one.
        let mail = self.script.as_ref().is_some_and(chrominos_js::ScriptSession::has_mail);
        // Due already: a caller compares with an `Instant` it took before
        // calling, which a fresh `Instant::now()` would always be after.
        let due = || std::time::Instant::now().checked_sub(std::time::Duration::from_millis(1)).unwrap_or_else(std::time::Instant::now);
        let messages = (!self.outbox.is_empty() || mail || self.deferred_action.is_some()).then(due);
        // A task under way is looked at again shortly.
        let task = self.script_task.as_ref().map(|_| self.task_check);
        [task, self.script_wake, self.frames_wake(), messages, self.media_wake(), self.animation_wake()].into_iter().flatten().min()
    }

    /// Runs the page's timers that have come due and the handlers of
    /// responses that have arrived (the event loop between user inputs).
    /// Returns [`PageAction::Repaint`] if the page changed, or the
    /// navigation script asked for.
    pub fn poll_scripts(&mut self) -> PageAction {
        if let Some(action) = self.deferred_action.take() {
            self.script_wake.get_or_insert_with(std::time::Instant::now);
            return action;
        }
        if self.script_task.is_some() {
            let Some(action) = self.take_task(false) else {
                // Still running: frames, media and images go on meanwhile.
                let mut frames = self.take_late() | self.take_new_fonts() | self.poll_frames() | self.poll_media() | self.tick_animations() | self.take_svg_images();
                if self.images.take_css() {
                    self.repaint();
                    frames = true;
                }
                return if frames { PageAction::Repaint } else { PageAction::Ignored };
            };
            if let Some((x, y, buttons)) = self.deferred_move.take() {
                return crate::pointer::merge(action, self.pointer_move(x, y, buttons));
            }
            return action;
        }
        let mut frames_changed = self.take_late() | self.take_new_fonts();
        frames_changed |= self.poll_frames();
        // Video frames and sizes the players produced.
        if self.poll_media() {
            frames_changed = true;
        }
        // CSS animations' next frame.
        if self.tick_animations() {
            frames_changed = true;
        }
        // Inline SVG `<image>` files that arrived.
        if self.take_svg_images() {
            frames_changed = true;
        }
        // CSS images that finished loading.
        if self.images.take_css() {
            self.repaint();
            frames_changed = true;
        }
        let due = self.script_wake.is_some_and(|t| t <= std::time::Instant::now())
            || self.script.as_ref().is_some_and(chrominos_js::ScriptSession::has_mail);
        if self.script.is_none() || !due {
            if self.script.is_none() {
                self.script_wake = None;
            }
            return if frames_changed { PageAction::Repaint } else { PageAction::Ignored };
        };
        self.share_layout_inputs();
        if crate::script::interactive_loads() && self.start_task() {
            return if frames_changed { PageAction::Repaint } else { PageAction::Ignored };
        }
        self.lend_frames(false);
        let Some(session) = self.script.as_ref() else { return PageAction::Ignored };
        let outcome = session.poll(&mut self.document);
        self.finish_task(outcome, frames_changed)
    }

    /// Starts the due script task without waiting for it (the window,
    /// NFR-PERF-12): the script thread takes the document, a copy stays
    /// here to show, scroll and hit-test until [`Page::poll_scripts`]
    /// finds the task done. False when the script thread has gone.
    pub(crate) fn start_task(&mut self) -> bool {
        if self.script.is_none() {
            return false;
        }
        self.lend_frames(true);
        let Some(session) = self.script.as_ref() else { return false };
        let copy = self.document.clone();
        self.script_task = session.poll_start(&mut self.document);
        if self.script_task.is_some() {
            self.document = copy;
            self.script_wake = None; // the task's outcome says when next
            self.task_check = std::time::Instant::now() + TASK_CHECK;
        }
        self.script_task.is_some()
    }

    fn finish_task(&mut self, outcome: chrominos_js::InputOutcome, frames_changed: bool) -> PageAction {
        let changed = outcome.dom_changed
            || outcome.focus.is_some()
            || !outcome.scrolls.is_empty()
            || frames_changed
            || self.document.interaction.focus != self.styled_focus;
        match self.apply_script_outcome(outcome).action {
            Some(action) => action,
            None if changed => PageAction::Repaint,
            None => PageAction::Ignored,
        }
    }

    /// Takes the result of the script task under way, if it is there (or,
    /// with `wait`, when it is): the document comes back as the scripts
    /// left it. `None` while it still runs or when there is none.
    fn take_task(&mut self, wait: bool) -> Option<PageAction> {
        let task = self.script_task.as_ref()?;
        let done = if wait { task.recv().map_err(|_| std::sync::mpsc::TryRecvError::Disconnected) } else { task.try_recv() };
        match done {
            Ok((document, outcome)) => {
                self.script_task = None;
                // The pointer is the page's; the focus is the scripts'.
                let shown = self.document.interaction;
                self.document = document;
                self.document.interaction = chrominos_dom::Interaction { focus: self.document.interaction.focus, ..shown };
                Some(self.finish_task(outcome, false))
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                self.task_check = std::time::Instant::now() + TASK_CHECK;
                None
            }
            // The script thread is gone, and the document with it: the
            // copy stays.
            Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                self.script_task = None;
                self.take_back_frames(Vec::new());
                Some(PageAction::Ignored)
            }
        }
    }

    /// Before the page changes its document or sends its scripts an input:
    /// waits for the script task under way, whose document is the one to
    /// change. What that task asked of the embedder is kept for the next
    /// [`Page::poll_scripts`].
    pub(crate) fn settle_scripts(&mut self) {
        if let Some(action) = self.take_task(true)
            && !matches!(action, PageAction::Ignored)
            && !self.deferred_action.as_ref().is_some_and(PageAction::navigates)
        {
            self.deferred_action = Some(action);
        }
    }

    fn apply_script_outcome(&mut self, mut outcome: chrominos_js::InputOutcome) -> ScriptResult {
        // A frame the scripts changed is shown changed: repaint.
        let frames_changed = self.take_back_frames(std::mem::take(&mut outcome.lent));
        if let Some(tx) = &self.devtools {
            for m in &outcome.devtools {
                let _ = tx.send(m.clone());
            }
        }
        self.script_wake = outcome.wake_in.map(|d| std::time::Instant::now() + d);
        let mut scrolled = !outcome.scrolls.is_empty() || frames_changed;
        self.outbox.extend(outcome.messages.iter().cloned());
        if let Some(u) = outcome.url.clone() {
            self.url = Some(u); // history.pushState(): same document, new URL
        }
        if outcome.dom_changed {
            // Script may have removed the focused control.
            if self.focus.is_some_and(|f| !self.is_connected(f.node)) {
                self.focus = None;
            }
            self.refresh_stylesheets();
            self.update_rendering();
            self.sync_frames();
            self.dump_if_framing();
        } else if self.document.interaction.focus != self.styled_focus {
            // The scripts moved the focus (`:focus`, `:focus-within`).
            use chrominos_css::selectors::state;
            if self.style_cache.dynamic_states() & (state::FOCUS | state::FOCUS_VISIBLE | state::FOCUS_WITHIN) != 0 {
                self.update_rendering();
                scrolled = true; // what is shown changed: repaint
            }
        }
        if outcome.fragment_scroll {
            self.scroll_to_fragment();
        }
        // After the relayout, so the new content's scroll ranges apply.
        for &(node, x, y) in &outcome.scrolls {
            self.set_scroll_offset(node, x, y);
        }
        match outcome.focus {
            Some(Some(n))
                if self.control_ancestor(n).is_some_and(|(c, ty)| c == n && matches!(ty, ControlType::Text | ControlType::TextArea)) =>
            {
                let caret = self.control_value(n).chars().count();
                self.focus = Some(Focus { node: n, caret });
                self.repaint();
            }
            Some(None) => {
                self.focus = None;
                self.repaint();
            }
            _ => {}
        }
        let action = match outcome.navigation {
            Some(Navigation::Url(u)) => Some(PageAction::Navigate(u)),
            Some(Navigation::Download(url, name)) => Some(PageAction::Download { url, name }),
            Some(Navigation::Print) => Some(PageAction::Print),
            Some(Navigation::SubmitForm(form, submitter)) => Some(self.submit(form, submitter).unwrap_or(PageAction::Repaint)),
            None => (outcome.dom_changed || scrolled).then_some(PageAction::Repaint),
        };
        ScriptResult {
            allowed: outcome.default_allowed,
            changed: outcome.dom_changed || scrolled,
            action: action.filter(|a| !matches!(a, PageAction::Repaint)),
        }
    }

    fn is_connected(&self, node: NodeId) -> bool {
        let mut n = Some(node);
        while let Some(id) = n {
            if id == self.document.root() {
                return true;
            }
            n = self.document.node(id).parent();
        }
        false
    }

    /// Paints the caret of the focused control after the display list is
    /// built, scrolling a single-line field's text so that the caret stays
    /// inside it. Returns `true` if that scroll offset changed (the caller
    /// then paints again).
    pub(crate) fn paint_caret(&mut self) -> bool {
        let Some(Focus { node, caret }) = self.focus else {
            self.paint_editing_caret();
            return false;
        };
        let Some(root) = &self.layout.root else { return false };
        let Some(control) = find_fragment(root, node) else { return false };
        let Some(inner) = inner_editor(control) else { return false };
        let value = self.control_value(node);
        let Some((x, top, bottom, color)) = caret_geometry(inner, &value, caret) else { return false };
        let old = self.scroll_offsets.get(&node).copied();
        let textarea = self.element(node).local_name == "textarea";
        let (left, right) = (inner.border_box.x, inner.border_box.right());
        let mut sx = self.scroll_offsets.get(&node).map_or(0.0, |o| o.0);
        if !textarea {
            // Keep the caret inside the field, as Blink scrolls its inner
            // editor.
            if x - sx > right - 1.0 {
                sx = x - right + 1.0;
            } else if x - sx < left {
                sx = (x - left).max(0.0);
            }
            if sx > 0.0 {
                self.scroll_offsets.insert(node, (sx, 0.0));
            } else {
                self.scroll_offsets.remove(&node);
            }
            if self.scroll_offsets.get(&node).copied() != old {
                return true;
            }
        }
        let sy = self.scroll_offsets.get(&node).map_or(0.0, |o| o.1);
        let caret_x = (x - sx).floor();
        let (top, bottom) = (top - sy, bottom - sy);
        let clip = control.border_box;
        if caret_x < clip.x || caret_x >= clip.right() || bottom <= clip.y || top >= clip.bottom() {
            return false;
        }
        let (top, bottom) = (top.max(clip.y), bottom.min(clip.bottom()));
        // A selection in the field (FR-UI-28): highlighted under its text,
        // and no caret, as Chrome draws it.
        if let Some((lo, hi)) = self.field_selection() {
            let x_of = |i: usize| caret_geometry(inner, &value, i).map(|g| g.0 - sx);
            if let (Some(x0), Some(x1)) = (x_of(lo), x_of(hi)) {
                let (x0, x1) = (x0.max(clip.x), x1.min(clip.right()));
                let mark = DisplayItem::FillRect { rect: RectF::new(x0, top, (x1 - x0).max(0.0), bottom - top), color: crate::selection::HIGHLIGHT };
                let list = std::sync::Arc::make_mut(&mut self.display_list);
                // Before the first glyphs drawn inside the field.
                let at = list.items.iter().position(|i| match i {
                    DisplayItem::Glyphs { glyphs, .. } => glyphs.first().is_some_and(|g| g.x >= clip.x - 1.0 && g.x <= clip.right() && g.y >= clip.y && g.y <= clip.bottom()),
                    _ => false,
                });
                match at {
                    Some(at) => list.items.insert(at, mark),
                    None => list.push(mark),
                }
            }
            return false;
        }
        std::sync::Arc::make_mut(&mut self.display_list).push(DisplayItem::FillRect { rect: RectF::new(caret_x, top, 1.0, bottom - top), color });
        false
    }

    /// Paints the caret in editable content (`contenteditable`), where the
    /// page's selection has it: one pixel wide, in the text's colour, moved
    /// with the scroll containers around it.
    fn paint_editing_caret(&mut self) {
        // A selection is highlighted instead (`selection_marks`).
        if self.document.interaction.caret_anchor.is_some() {
            return;
        }
        let Some((node, offset)) = self.document.interaction.caret else { return };
        let Some(root) = &self.layout.root else { return };
        let Some((x, top, bottom, color)) = crate::selection::caret_rect(root, &self.document, node, offset) else { return };
        // Where its text is drawn: moved by the scroll containers and the
        // sticky boxes around it (a sticky composer stuck to the bottom of
        // a scrolled chat was drawn with its caret below the window).
        #[allow(clippy::cast_precision_loss)]
        let view = RectF::new(self.viewport_scroll.0, self.viewport_scroll.1, self.viewport.width as f32, self.viewport.height as f32);
        let ((dx, dy), fixed) = crate::selection::drawn_shift(root, &self.document, node, view, &self.scroll_offsets);
        let (dx, dy) = if fixed { (dx + self.viewport_scroll.0, dy + self.viewport_scroll.1) } else { (dx, dy) };
        let rect = RectF::new((x + dx).floor(), top + dy, 1.0, bottom - top);
        std::sync::Arc::make_mut(&mut self.display_list).push(DisplayItem::FillRect { rect, color });
    }

    fn element(&self, node: NodeId) -> &chrominos_dom::ElementData {
        self.document.node(node).as_element().expect("form controls are elements")
    }

    pub(crate) fn set_attr(&mut self, node: NodeId, name: &str, value: Option<&str>) {
        if let NodeData::Element(e) = self.document.data_mut(node) {
            match value {
                Some(v) => e.set_attr(name, v),
                None => e.remove_attr(name),
            }
        }
    }

    /// The nearest form control at or above `node`.
    fn control_ancestor(&self, node: NodeId) -> Option<(NodeId, ControlType)> {
        let mut n = Some(node);
        while let Some(id) = n {
            if let Some(el) = self.document.node(id).as_element() {
                let ty = match el.local_name.as_str() {
                    "input" => match el.attr("type").unwrap_or("text").trim().to_ascii_lowercase().as_str() {
                        "checkbox" => ControlType::Checkbox,
                        "radio" => ControlType::Radio,
                        "submit" | "image" => ControlType::Submit,
                        "button" | "reset" | "hidden" | "file" | "range" | "color" => ControlType::Other,
                        _ => ControlType::Text,
                    },
                    "textarea" => ControlType::TextArea,
                    "button" => match el.attr("type").map(|t| t.trim().to_ascii_lowercase()) {
                        Some(t) if t == "button" || t == "reset" => ControlType::Other,
                        _ => ControlType::Submit,
                    },
                    "select" => ControlType::Other,
                    _ => {
                        n = self.document.node(id).parent();
                        continue;
                    }
                };
                return Some((id, ty));
            }
            n = self.document.node(id).parent();
        }
        None
    }

    /// `:disabled` for a control, including a disabled ancestor fieldset.
    fn is_disabled(&self, node: NodeId) -> bool {
        let mut n = Some(node);
        while let Some(id) = n {
            if let Some(el) = self.document.node(id).as_element()
                && el.attr("disabled").is_some()
                && (id == node || el.local_name == "fieldset")
            {
                return true;
            }
            n = self.document.node(id).parent();
        }
        false
    }

    /// The current value of a text field or textarea.
    pub(crate) fn control_value(&self, node: NodeId) -> String {
        let el = self.element(node);
        if el.local_name == "textarea" { self.document.text_content(node) } else { el.attr("value").unwrap_or_default().to_owned() }
    }

    fn set_control_value(&mut self, node: NodeId, value: &str) {
        if self.element(node).local_name == "textarea" {
            let children: Vec<NodeId> = self.document.children(node).collect();
            for c in children {
                self.document.detach(c);
            }
            if !value.is_empty() {
                self.document.append_text(node, value);
            }
        } else {
            self.set_attr(node, "value", Some(value));
        }
    }

    /// The caret index nearest to document position `(x, y)`.
    fn caret_at(&self, node: NodeId, x: f32, y: f32) -> usize {
        let value = self.control_value(node);
        let len = value.chars().count();
        let Some(root) = &self.layout.root else { return len };
        let Some(inner) = find_fragment(root, node).and_then(inner_editor) else { return len };
        if value.is_empty() {
            return 0;
        }
        let (sx, sy) = self.scroll_offsets.get(&node).copied().unwrap_or((0.0, 0.0));
        let (x, y) = (x + sx, y + sy);
        // The line under the pointer (or the nearest one), then the
        // nearest character boundary on it.
        let mut best: Option<(f32, usize)> = None;
        for (frag, start) in text_runs(inner, &value) {
            let (top, bottom) = (frag.origin.1 - frag.metrics.ascent, frag.origin.1 + frag.metrics.descent);
            let dy = if y < top {
                top - y
            } else if y > bottom {
                y - bottom
            } else {
                0.0
            };
            for (i, bx) in boundaries(frag) {
                let d = dy * 1000.0 + (bx - x).abs();
                if best.is_none_or(|(bd, _)| d < bd) {
                    best = Some((d, start + i));
                }
            }
        }
        best.map_or(len, |(_, i)| i.min(len))
    }

    /// Radio buttons in the same group as `node`: same `name`, same form
    /// owner (HTML §4.10.5.1.15), excluding `node`.
    fn radio_group(&self, node: NodeId) -> Vec<NodeId> {
        let Some(name) = self.element(node).attr("name").filter(|n| !n.is_empty()) else { return Vec::new() };
        let form = self.form_of(node);
        let scope = form.unwrap_or_else(|| self.document.root());
        self.document
            .descendants(scope)
            .filter(|&n| n != node && self.form_of(n) == form)
            .filter(|&n| {
                self.document.node(n).as_element().is_some_and(|e| {
                    e.local_name == "input"
                        && e.attr("type").is_some_and(|t| t.eq_ignore_ascii_case("radio"))
                        && e.attr("name") == Some(name)
                })
            })
            .collect()
    }

    /// The form owner: the nearest ancestor `<form>`.
    /// The form `node` is in, or `node` itself if it is a form.
    fn form_of(&self, node: NodeId) -> Option<NodeId> {
        let mut n = Some(node);
        while let Some(id) = n {
            if self.document.node(id).as_element().is_some_and(|e| e.local_name == "form") {
                return Some(id);
            }
            n = self.document.node(id).parent();
        }
        None
    }

    fn first_submit_button(&self, form: NodeId) -> Option<NodeId> {
        self.document
            .descendants(form)
            .find(|&n| self.control_ancestor(n).is_some_and(|(c, ty)| c == n && ty == ControlType::Submit) && self.form_of(n) == Some(form))
    }

    /// Submits the form owning `control` (HTML §4.10.21.3): builds the
    /// entry list, encoded as `application/x-www-form-urlencoded` into the
    /// action URL's query (GET, also the default for unknown methods) or
    /// into a POST body. `method=dialog` does nothing without script.
    /// A submission the user started (a submit button or Enter): with
    /// scripts, they validate and see a cancelable `submit` event first, and
    /// submit only if nothing canceled it (HTML §4.10.21.3 steps 6.2–6.3).
    fn user_submit(&mut self, control: NodeId, submitter: Option<NodeId>) -> Option<PageAction> {
        if self.script.is_none() {
            return self.submit(control, submitter);
        }
        let form = self.form_of(control)?;
        let r = self.script_input(UserInput::Submit { form, submitter });
        Some(r.action.unwrap_or(PageAction::Repaint))
    }

    pub(crate) fn submit(&mut self, control: NodeId, submitter: Option<NodeId>) -> Option<PageAction> {
        let form = self.form_of(control)?;
        let fel = self.element(form);
        let method = submitter
            .and_then(|s| self.element(s).attr("formmethod"))
            .or_else(|| fel.attr("method"))
            .unwrap_or("get")
            .trim()
            .to_ascii_lowercase();
        if method == "dialog" {
            return None;
        }
        let action = submitter.and_then(|s| self.element(s).attr("formaction")).or_else(|| fel.attr("action")).unwrap_or_default();
        let mut url = if action.trim().is_empty() {
            self.url.clone()?
        } else {
            resolve(crate::doc_base(&self.document, self.url.as_ref()).as_ref(), action.trim())?
        };
        if !matches!(url.scheme(), "http" | "https" | "file") {
            return None;
        }
        let entries = self.entry_list(form, submitter);
        let action = if method == "post" && url.scheme() != "file" {
            let body = url::form_urlencoded::Serializer::new(String::new())
                .extend_pairs(entries.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .finish();
            PageAction::Post { url, body }
        } else {
            url.query_pairs_mut().clear().extend_pairs(entries.iter().map(|(k, v)| (k.as_str(), v.as_str())));
            if entries.is_empty() {
                url.set_query(Some(""));
            }
            PageAction::Navigate(url)
        };
        // The submitter's `formtarget`, else the form's `target`, else
        // `<base target>` (HTML §4.10.21.3 step 21). Google's account
        // menu posts into its `<iframe name>`. A new tab is not opened
        // for a form here: `_blank` and other names stay in this page.
        let target = submitter
            .and_then(|s| self.element(s).attr("formtarget"))
            .or_else(|| self.element(form).attr("target"))
            .map(str::to_owned)
            .or_else(|| self.base_target());
        Some(self.navigate_to_target(action, target.as_deref(), false))
    }

    /// `<base target>`, if the document has one.
    pub(crate) fn base_target(&self) -> Option<String> {
        let doc = &self.document;
        doc.descendants(doc.root())
            .filter_map(|n| doc.node(n).as_element())
            .find(|e| e.local_name == "base" && e.attr("target").is_some())
            .and_then(|e| e.attr("target"))
            .map(str::to_owned)
    }

    /// Where a link's or form's navigation goes by its target (HTML
    /// §7.3.1.7, "the rules for choosing a navigable"): this page for
    /// none or `_self`; the page above for `_parent` and the tab for
    /// `_top` from inside a frame; one of this document's `<iframe name>`s;
    /// else (`_blank`, another name) a new tab when `new_tab`, otherwise
    /// this page.
    pub(crate) fn navigate_to_target(&mut self, action: PageAction, target: Option<&str>, new_tab: bool) -> PageAction {
        let target = target.map(str::trim).unwrap_or("");
        let lower = target.to_ascii_lowercase();
        match lower.as_str() {
            "" | "_self" => action,
            "_parent" | "_top" if self.frame_depth == 0 => action,
            "_parent" | "_top" => PageAction::Leave { action: Box::new(action), top: lower == "_top" },
            _ => {
                let doc = &self.document;
                let frame = (!target.starts_with('_')).then(|| {
                    doc.descendants(doc.root())
                        .find(|&n| doc.node(n).as_element().is_some_and(|e| e.local_name == "iframe" && e.attr("name") == Some(target)))
                });
                match (frame.flatten(), action) {
                    (Some(f), action) => self.load_in_frame(f, action, true),
                    (None, PageAction::Navigate(url)) if new_tab => PageAction::OpenTab(url),
                    (None, action) => action,
                }
            }
        }
    }

    /// The form data set: `(name, value)` of every successful control in
    /// tree order.
    pub(crate) fn entry_list(&self, form: NodeId, submitter: Option<NodeId>) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for n in self.document.descendants(form) {
            let Some(el) = self.document.node(n).as_element() else { continue };
            if !matches!(el.local_name.as_str(), "input" | "button" | "select" | "textarea")
                || self.form_of(n) != Some(form)
                || self.is_disabled(n)
            {
                continue;
            }
            let Some(name) = el.attr("name").filter(|n| !n.is_empty()) else { continue };
            let ty = el.attr("type").unwrap_or("").trim().to_ascii_lowercase();
            match el.local_name.as_str() {
                "input" => match ty.as_str() {
                    "checkbox" | "radio" => {
                        if el.attr("checked").is_some() {
                            out.push((name.to_owned(), el.attr("value").unwrap_or("on").to_owned()));
                        }
                    }
                    "submit" | "image" | "button" | "reset" => {
                        if submitter == Some(n) && ty == "submit" {
                            out.push((name.to_owned(), el.attr("value").unwrap_or_default().to_owned()));
                        }
                    }
                    "file" => {}
                    _ => out.push((name.to_owned(), el.attr("value").unwrap_or_default().to_owned())),
                },
                "button" => {
                    if submitter == Some(n) {
                        out.push((name.to_owned(), el.attr("value").unwrap_or_default().to_owned()));
                    }
                }
                "textarea" => out.push((name.to_owned(), self.document.text_content(n).replace("\r\n", "\n").replace('\n', "\r\n"))),
                _ => {
                    // A select: each selected option that is not disabled.
                    for o in self.document.selected_options(n) {
                        if self.element(o).attr("disabled").is_some() {
                            continue;
                        }
                        let oe = self.element(o);
                        let v = oe.attr("value").map_or_else(
                            || self.document.text_content(o).split_ascii_whitespace().collect::<Vec<_>>().join(" "),
                            str::to_owned,
                        );
                        out.push((name.to_owned(), v));
                    }
                }
            }
        }
        out
    }
}

/// A control fragment's anonymous inner-editor block.
fn inner_editor(control: &BoxFragment) -> Option<&BoxFragment> {
    control.children.iter().find_map(|c| match c {
        Fragment::Box(b) if b.node.is_none() => Some(b),
        _ => None,
    })
}

/// The text fragments of an inner editor, each with the character index
/// in `value` where it starts (found by matching the fragment text in
/// order, since line breaks and wrapped spaces are not in fragments).
fn text_runs<'a>(inner: &'a BoxFragment, value: &str) -> Vec<(&'a TextFragment, usize)> {
    fn collect<'a>(b: &'a BoxFragment, out: &mut Vec<&'a TextFragment>) {
        for c in &b.children {
            match c {
                Fragment::Text(t) => out.push(t),
                Fragment::Box(cb) => collect(cb, out),
                Fragment::Marker(_) => {}
            }
        }
    }
    let mut frags = Vec::new();
    collect(inner, &mut frags);
    let mut out = Vec::new();
    let mut byte = 0;
    for t in frags {
        let start = value[byte..].find(t.text.as_str()).map_or(byte, |i| byte + i);
        out.push((t, value[..start].chars().count()));
        byte = (start + t.text.len()).min(value.len());
    }
    out
}

/// Caret x positions after each character boundary of a text fragment:
/// `(character index within the fragment, x)`, including both ends.
fn boundaries(t: &TextFragment) -> Vec<(usize, f32)> {
    let mut out = vec![(0, t.origin.0)];
    let chars: Vec<(usize, char)> = t.text.char_indices().collect();
    for (ci, &(byte, ch)) in chars.iter().enumerate() {
        let end_byte = byte + ch.len_utf8();
        // The glyphs of this character's cluster end where the next
        // cluster's glyphs begin.
        let x = t.run.glyphs.iter().find(|g| g.cluster as usize >= end_byte).map_or(t.origin.0 + t.run.width, |g| t.origin.0 + g.x);
        out.push((ci + 1, x));
    }
    out
}

/// Where the caret goes for character index `caret` of `value`:
/// `(x, top, bottom, colour)` in document coordinates.
fn caret_geometry(inner: &BoxFragment, value: &str, caret: usize) -> Option<(f32, f32, f32, Color)> {
    let col = |t: &TextFragment| {
        let c = t.style.color;
        Color { r: c.r, g: c.g, b: c.b, a: c.a }
    };
    let runs = text_runs(inner, value);
    if value.is_empty() || runs.is_empty() {
        // Empty field (possibly showing its placeholder): the caret is at
        // the start of the first line.
        let style = &inner.style;
        let c = style.color;
        let color = Color { r: c.r, g: c.g, b: c.b, a: c.a };
        return Some(match runs.first() {
            Some((t, _)) => (t.origin.0, t.origin.1 - t.metrics.ascent, t.origin.1 + t.metrics.descent, color),
            None => (inner.border_box.x, inner.border_box.y, inner.border_box.bottom(), color),
        });
    }
    // The last run starting at or before the caret.
    let (t, start) = runs.iter().rev().find(|(_, s)| *s <= caret).copied().unwrap_or(runs[0]);
    let within = caret - start;
    let n = t.text.chars().count();
    let x = if within > n {
        // After a line break that ends this run: start of the next line.
        let next_line = value.chars().take(caret).collect::<String>().ends_with('\n');
        if next_line {
            let lh = t.metrics.ascent + t.metrics.descent;
            return Some((inner.border_box.x, t.origin.1 - t.metrics.ascent + lh, t.origin.1 + t.metrics.descent + lh, col(t)));
        }
        t.origin.0 + t.run.width
    } else {
        boundaries(t).get(within).map_or(t.origin.0 + t.run.width, |&(_, x)| x)
    };
    Some((x, t.origin.1 - t.metrics.ascent, t.origin.1 + t.metrics.descent, col(t)))
}

/// The part of a [`chrominos_js::InputOutcome`] the input handlers act on.
pub(crate) struct ScriptResult {
    /// The default action may run.
    pub(crate) allowed: bool,
    /// The scripts changed the document.
    pub(crate) changed: bool,
    /// Something to do instead: a navigation or form submission.
    pub(crate) action: Option<PageAction>,
}

/// The `KeyboardEvent` key and code for an editing key (UI Events
/// KeyboardEvent key/code values, US layout).
fn dom_key(key: &EditKey) -> Key {
    let named = |k: &str| Key { key: k.to_owned(), code: k.to_owned(), ..Key::default() };
    match key {
        EditKey::Text(t) => {
            let mut chars = t.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                // Several characters at once: pasted or composed text.
                return Key { key: "Process".to_owned(), text: t.clone(), ..Key::default() };
            };
            let code = match c {
                'a'..='z' | 'A'..='Z' => format!("Key{}", c.to_ascii_uppercase()),
                '0'..='9' => format!("Digit{c}"),
                ' ' => "Space".to_owned(),
                _ => String::new(),
            };
            Key { key: c.to_string(), code, shift: c.is_uppercase(), text: c.to_string(), ..Key::default() }
        }
        EditKey::Backspace => named("Backspace"),
        EditKey::Delete => named("Delete"),
        EditKey::Left => named("ArrowLeft"),
        EditKey::Right => named("ArrowRight"),
        EditKey::Home => named("Home"),
        EditKey::End => named("End"),
        EditKey::Enter => Key { text: "\r".to_owned(), ..named("Enter") },
        // A letter with a modifier (⌘B): its key.
        EditKey::Key(k) if k.len() == 1 && k.as_bytes()[0].is_ascii_alphabetic() => Key { key: k.clone(), code: format!("Key{}", k.to_ascii_uppercase()), ..Key::default() },
        EditKey::Key(k) => named(k),
    }
}

/// The element of `dst` that corresponds to `node` of `src` (the same
/// document before and after its scripts ran): the element with the same
/// `id`; else, among elements with the same tag and `name`, those whose
/// ancestors look the same (tags, ids, classes, form `action`s), matched
/// by position, so that elements scripts inserted elsewhere do not shift
/// the match.
fn locate(src: &chrominos_dom::Document, node: NodeId, dst: &chrominos_dom::Document) -> Option<NodeId> {
    let el = src.node(node).as_element()?;
    let tag = el.local_name.as_str();
    let elements = |d: &chrominos_dom::Document| -> Vec<NodeId> {
        d.descendants(d.root()).filter(|&n| d.node(n).as_element().is_some_and(|e| e.local_name == tag)).collect()
    };
    if let Some(id) = el.attr("id").filter(|id| !id.is_empty()) {
        return elements(dst).into_iter().find(|&n| dst.node(n).as_element().and_then(|e| e.attr("id")) == Some(id));
    }
    let name = el.attr("name");
    let ancestry = |d: &chrominos_dom::Document, n: NodeId| -> Vec<String> {
        let mut out = Vec::new();
        let mut p = d.node(n).parent();
        while let Some(a) = p {
            if let Some(e) = d.node(a).as_element() {
                let attr = |k| e.attr(k).unwrap_or("");
                out.push(format!("{}#{}.{}@{}", e.local_name, attr("id"), attr("class"), attr("action")));
            }
            p = d.node(a).parent();
        }
        out
    };
    let key = ancestry(src, node);
    let similar = |d: &chrominos_dom::Document| -> Vec<NodeId> {
        elements(d).into_iter().filter(|&n| d.node(n).as_element().and_then(|e| e.attr("name")) == name && ancestry(d, n) == key).collect()
    };
    let k = similar(src).iter().position(|&n| n == node)?;
    similar(dst).get(k).copied()
}
