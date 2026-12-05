//! How the omnibox shows a URL when not editing (≈ Chromium's
//! `components/url_formatter` with the omnibox's "elide scheme" behaviour).

/// A URL split for display.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayUrl {
    /// Text of the chip before the URL (`"File"` for local files), if any.
    pub chip: Option<&'static str>,
    /// The URL text shown after the chip.
    pub text: String,
}

/// Formats `url` for the unfocused omnibox:
///
/// * `file:///a/b.html` → chip "File" + `/a/b.html` (percent-decoded spaces)
/// * `https://host/` → `host`; `https://host/path` → `host/path`
/// * anything else unchanged.
#[must_use]
pub fn display_url(url: &str) -> DisplayUrl {
    if let Some(path) = url.strip_prefix("file://") {
        return DisplayUrl { chip: Some("File"), text: path.replace("%20", " ") };
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let rest = rest.strip_prefix("www.").unwrap_or(rest);
        let text = match rest.split_once('/') {
            Some((host, "")) => host.to_owned(),
            _ => rest.to_owned(),
        };
        return DisplayUrl { chip: None, text };
    }
    DisplayUrl { chip: None, text: url.to_owned() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_get_a_chip() {
        let d = display_url("file:///Users/me/My%20Page.html");
        assert_eq!(d, DisplayUrl { chip: Some("File"), text: "/Users/me/My Page.html".into() });
    }

    #[test]
    fn https_scheme_and_root_slash_elided() {
        assert_eq!(display_url("https://example.com/").text, "example.com");
        assert_eq!(display_url("https://www.example.com/a/b").text, "example.com/a/b");
        assert_eq!(display_url("http://example.com/").text, "http://example.com/");
    }
}
