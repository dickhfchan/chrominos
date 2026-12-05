//! Character reference decoding (`&amp;`, `&#169;`, `&#x1F600;`).
//!
//! The full HTML named-reference table has ~2,200 entries; we ship the subset
//! that covers the overwhelming majority of real content. Unknown references
//! are left verbatim, which is also what browsers do for unknown names.
//! Extending the table is a data-only change (see `NAMED`).

/// Named references, sorted by name for binary search.
const NAMED: &[(&str, &str)] = &[
    ("AElig", "Æ"),
    ("Aacute", "Á"),
    ("Agrave", "À"),
    ("Auml", "Ä"),
    ("Ccedil", "Ç"),
    ("Eacute", "É"),
    ("Ntilde", "Ñ"),
    ("Ouml", "Ö"),
    ("Uuml", "Ü"),
    ("aacute", "á"),
    ("acute", "´"),
    ("aelig", "æ"),
    ("agrave", "à"),
    ("amp", "&"),
    ("apos", "'"),
    ("auml", "ä"),
    ("bdquo", "„"),
    ("brvbar", "¦"),
    ("bull", "•"),
    ("ccedil", "ç"),
    ("cent", "¢"),
    ("copy", "©"),
    ("curren", "¤"),
    ("dagger", "†"),
    ("darr", "↓"),
    ("deg", "°"),
    ("divide", "÷"),
    ("eacute", "é"),
    ("egrave", "è"),
    ("emsp", "\u{2003}"),
    ("ensp", "\u{2002}"),
    ("euml", "ë"),
    ("euro", "€"),
    ("frac12", "½"),
    ("frac14", "¼"),
    ("frac34", "¾"),
    ("ge", "≥"),
    ("gt", ">"),
    ("hellip", "…"),
    ("iacute", "í"),
    ("iexcl", "¡"),
    ("iquest", "¿"),
    ("laquo", "«"),
    ("larr", "←"),
    ("ldquo", "\u{201C}"),
    ("le", "≤"),
    ("lsaquo", "‹"),
    ("lsquo", "\u{2018}"),
    ("lt", "<"),
    ("macr", "¯"),
    ("mdash", "—"),
    ("micro", "µ"),
    ("middot", "·"),
    ("minus", "−"),
    ("nbsp", "\u{A0}"),
    ("ndash", "–"),
    ("ne", "≠"),
    ("not", "¬"),
    ("ntilde", "ñ"),
    ("oacute", "ó"),
    ("ouml", "ö"),
    ("para", "¶"),
    ("plusmn", "±"),
    ("pound", "£"),
    ("quot", "\""),
    ("raquo", "»"),
    ("rarr", "→"),
    ("rdquo", "\u{201D}"),
    ("reg", "®"),
    ("rsaquo", "›"),
    ("rsquo", "\u{2019}"),
    ("sbquo", "‚"),
    ("sect", "§"),
    ("shy", "\u{AD}"),
    ("sup1", "¹"),
    ("sup2", "²"),
    ("sup3", "³"),
    ("szlig", "ß"),
    ("thinsp", "\u{2009}"),
    ("times", "×"),
    ("trade", "™"),
    ("uacute", "ú"),
    ("uarr", "↑"),
    ("uuml", "ü"),
    ("yen", "¥"),
    ("zwj", "\u{200D}"),
    ("zwnj", "\u{200C}"),
];

/// Looks up a named reference (without `&` and `;`).
#[must_use]
pub fn lookup(name: &str) -> Option<&'static str> {
    NAMED.binary_search_by(|(n, _)| (*n).cmp(name)).ok().map(|i| NAMED[i].1)
}

/// Windows-1252 remapping for numeric references in 0x80..=0x9F, per spec.
fn remap_c1(cp: u32) -> u32 {
    const TABLE: [u32; 32] = [
        0x20AC, 0x81, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021, 0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x8D, 0x017D, 0x8F, 0x90,
        0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014, 0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x9D, 0x017E, 0x0178,
    ];
    if (0x80..=0x9F).contains(&cp) { TABLE[(cp - 0x80) as usize] } else { cp }
}

/// Decodes all character references in `input`.
///
/// `in_attribute` enables the attribute-value legacy rule: a named reference
/// without `;` followed by `=` or an alphanumeric is *not* decoded
/// (so `?a=1&copy=2` stays intact in URLs).
#[must_use]
pub fn decode(input: &str, in_attribute: bool) -> String {
    if !input.contains('&') {
        return input.to_owned();
    }
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        rest = &rest[amp..];
        match decode_one(rest, in_attribute) {
            Some((s, consumed)) => {
                out.push_str(&s);
                rest = &rest[consumed..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Decodes one reference at the start of `s` (which begins with `&`).
/// Returns the replacement and number of bytes consumed.
fn decode_one(s: &str, in_attribute: bool) -> Option<(String, usize)> {
    let body = &s[1..];
    if let Some(num) = body.strip_prefix('#') {
        let (digits, radix, prefix) = match num.strip_prefix(['x', 'X']) {
            Some(hex) => (hex, 16, 2),
            None => (num, 10, 1),
        };
        let len = digits.chars().take_while(|c| c.is_digit(radix)).count();
        if len == 0 {
            return None;
        }
        let cp = u32::from_str_radix(&digits[..len], radix).unwrap_or(0xFFFD);
        let cp = remap_c1(cp);
        let ch = match cp {
            0 => '\u{FFFD}',
            cp => char::from_u32(cp).unwrap_or('\u{FFFD}'),
        };
        let mut consumed = 1 + prefix + len;
        if digits[len..].starts_with(';') {
            consumed += 1;
        }
        return Some((ch.to_string(), consumed));
    }
    let len = body.chars().take_while(char::is_ascii_alphanumeric).count();
    if len == 0 {
        return None;
    }
    let name = &body[..len];
    let has_semicolon = body[len..].starts_with(';');
    if !has_semicolon && in_attribute {
        return None;
    }
    let value = lookup(name)?;
    Some((value.to_owned(), 1 + len + usize::from(has_semicolon)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_sorted() {
        assert!(NAMED.windows(2).all(|w| w[0].0 < w[1].0), "NAMED must stay sorted");
    }

    #[test]
    fn decodes_named_and_numeric() {
        assert_eq!(decode("a &amp; b &lt;&#65;&#x42;&#150;", false), "a & b <AB–");
    }

    #[test]
    fn unknown_left_alone() {
        assert_eq!(decode("&bogus; & &;", false), "&bogus; & &;");
    }

    #[test]
    fn attribute_legacy_rule() {
        assert_eq!(decode("?a=1&copy=2", true), "?a=1&copy=2");
        assert_eq!(decode("&copy;", true), "©");
    }
}
