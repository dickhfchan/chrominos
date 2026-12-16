//! Emoji presentation of grapheme clusters, for font fallback (UTS #51
//! §4; Blink's `FontFallbackPriority` from its emoji segmentation).
//!
//! A cluster is drawn with the emoji font first when it asks for emoji
//! presentation: an emoji with `Emoji_Presentation`, or any emoji followed
//! by VS16 (U+FE0F), a keycap sequence, a flag (a pair of regional
//! indicators), a skin-tone modifier sequence or a ZWJ sequence of
//! emoji. VS15 (U+FE0E) asks for text presentation. Other emoji (`❤`,
//! `☺`, `©`) are text: the primary font, then the fallback fonts, and the
//! emoji font only if no text font has them — except emoji modifier bases
//! (`☝`, `✌`), which Chrome draws from the emoji font whenever the primary
//! font lacks them.

use unicode_properties::{EmojiStatus, UnicodeEmoji};

/// How a cluster asks to be presented.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Presentation {
    /// Not an emoji.
    None,
    /// An emoji drawn as text unless no text font has it.
    Text,
    /// An emoji modifier base: the primary font, else the emoji font.
    ModifierBase,
    /// The emoji font first.
    Emoji,
}

/// Whether `c` is invisible in a cluster's coverage check: joiners,
/// variation selectors, tags and the keycap mark are drawn by the font as
/// part of the sequence, or not at all.
pub(crate) fn is_sequence_mark(c: char) -> bool {
    matches!(c, '\u{200C}' | '\u{200D}' | '\u{FE00}'..='\u{FE0F}' | '\u{E0020}'..='\u{E007F}' | '\u{E0100}'..='\u{E01EF}' | '\u{20E3}')
}

fn is_modifier(c: char) -> bool {
    matches!(c, '\u{1F3FB}'..='\u{1F3FF}')
}

fn is_regional_indicator(c: char) -> bool {
    matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

/// The presentation `cluster` (one grapheme cluster) asks for.
pub(crate) fn presentation(cluster: &str) -> Presentation {
    let mut chars = cluster.chars();
    let Some(base) = chars.next() else { return Presentation::None };
    let status = base.emoji_status();
    let emoji = !matches!(status, EmojiStatus::NonEmoji | EmojiStatus::NonEmojiButEmojiComponent);
    if !emoji && !is_regional_indicator(base) {
        return Presentation::None;
    }
    if cluster.contains('\u{FE0E}') {
        return Presentation::Text;
    }
    // Digits, `#` and `*` are emoji only as keycaps.
    let keycap_base = base.is_ascii_digit() || base == '#' || base == '*';
    if cluster.contains('\u{FE0F}') || cluster.contains('\u{20E3}') {
        return Presentation::Emoji;
    }
    if keycap_base {
        return Presentation::None;
    }
    let presented = matches!(
        status,
        EmojiStatus::EmojiPresentation
            | EmojiStatus::EmojiPresentationAndModifierBase
            | EmojiStatus::EmojiPresentationAndEmojiComponent
            | EmojiStatus::EmojiPresentationAndModifierAndEmojiComponent
    );
    let rest = &cluster[base.len_utf8()..];
    // A flag is a pair; a lone regional indicator is a letter in a box,
    // which Chrome draws from a text font.
    if is_regional_indicator(base) {
        return if rest.chars().next().is_some_and(is_regional_indicator) { Presentation::Emoji } else { Presentation::Text };
    }
    if presented || rest.chars().any(is_modifier) || rest.contains('\u{200D}') {
        return Presentation::Emoji;
    }
    if matches!(status, EmojiStatus::EmojiModifierBase) {
        return Presentation::ModifierBase;
    }
    Presentation::Text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clusters_ask_for_the_presentation_chrome_gives_them() {
        use Presentation::{Emoji, ModifierBase, None, Text};
        for (s, want) in [
            ("a", None),
            ("日", None),
            ("1", None),
            ("#", None),
            ("\u{1F64F}", Emoji),                                   // 🙏
            ("\u{2764}", Text),                                     // ❤
            ("\u{2764}\u{FE0F}", Emoji),                            // ❤️
            ("\u{1F600}\u{FE0E}", Text),                            // 😀︎
            ("\u{270C}", ModifierBase),                             // ✌
            ("\u{00A9}", Text),                                     // ©
            ("1\u{FE0F}\u{20E3}", Emoji),                           // 1️⃣
            ("\u{1F1FA}\u{1F1F8}", Emoji),                          // 🇺🇸
            ("\u{1F1FA}", Text),                                    // a lone regional indicator
            ("\u{1F44D}\u{1F3FD}", Emoji),                          // 👍🏽
            ("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", Emoji), // 👨‍👩‍👧
            ("\u{1F3F3}\u{FE0F}\u{200D}\u{1F308}", Emoji),          // 🏳️‍🌈
            ("\u{1F321}", Text),                                    // 🌡 (text by default)
        ] {
            assert_eq!(presentation(s), want, "{s:?}");
        }
    }
}
