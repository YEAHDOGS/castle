//! The castle's base page at castle.dogs.red/<castle> (accounts/): the Owner writes it in the app,
//! the box checks it here, then sends it to castle.dogs.red (`PUT /api/door/box/page`), which
//! renders it with everything escaped. Only the fields below, each bounded:
//!
//! ```json
//! { "title": "…80", "tagline": "…160", "body": "markdown subset, …8000", "accent": "#rrggbb",
//!   "theme": "auto|light|dark", "cover": "data:image/webp;base64,… (at most 300 KB)",
//!   "showSignIn": true, "showAskToJoin": false, "published": true }
//! ```
//!
//! Anything else is refused, not dropped, so a typo is seen. A field sent as null is left out.

use serde_json::{Map, Value};

/// The largest request `PUT /door/page` takes: the cover's base64 and the rest.
pub const MAX_REQUEST: usize = 512 * 1024;
const MAX_COVER_BYTES: usize = 300 * 1024;
const COVER_TYPES: [&str; 3] = ["image/webp", "image/png", "image/jpeg"];
const THEMES: [&str; 3] = ["auto", "light", "dark"];
/// Text fields and their longest, in characters.
const TEXTS: [(&str, usize); 3] = [("title", 80), ("tagline", 160), ("body", 8000)];
const SWITCHES: [&str; 3] = ["showSignIn", "showAskToJoin", "published"];

/// The page as the Owner sent it, checked: Ok(the page to send on), or why not.
pub fn check(page: &Value) -> Result<Value, String> {
    let fields = page.as_object().ok_or("the page must be an object")?;
    let mut out = Map::new();
    for (key, value) in fields {
        if value.is_null() {
            continue;
        }
        let key = key.as_str();
        if let Some((_, max)) = TEXTS.iter().find(|(k, _)| *k == key) {
            let text = value.as_str().ok_or_else(|| format!("{key} must be text"))?;
            if text.chars().count() > *max {
                return Err(format!("{key} is longer than {max} characters"));
            }
            // A line break belongs in the body only; no other control character anywhere.
            let allowed = |c: char| key == "body" && (c == '\n' || c == '\r' || c == '\t');
            if text.chars().any(|c| c.is_control() && !allowed(c)) {
                return Err(format!("{key} holds a character that cannot be shown"));
            }
        } else if key == "accent" {
            let text = value.as_str().ok_or("accent must be a colour like #c4613f")?;
            let hex = text.strip_prefix('#').filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()));
            if hex.is_none() {
                return Err("accent must be a colour like #c4613f".into());
            }
        } else if key == "theme" {
            if !value.as_str().is_some_and(|t| THEMES.contains(&t)) {
                return Err("theme must be auto, light or dark".into());
            }
        } else if key == "cover" {
            check_cover(value.as_str().ok_or("cover must be a picture")?)?;
        } else if SWITCHES.contains(&key) {
            if !value.is_boolean() {
                return Err(format!("{key} must be true or false"));
            }
        } else {
            return Err(format!("the page has no field called {:?}", key.chars().take(40).collect::<String>()));
        }
        out.insert(key.to_string(), value.clone());
    }
    Ok(Value::Object(out))
}

/// A cover is a picture inside the page itself: `data:image/<webp|png|jpeg>;base64,...`, at
/// most MAX_COVER_BYTES once decoded. Nothing is fetched from anywhere else.
fn check_cover(cover: &str) -> Result<(), String> {
    let rest = cover.strip_prefix("data:").ok_or("the cover must be a picture kept in the page (data:image/...)")?;
    let (kind, data) = rest.split_once(";base64,").ok_or("the cover must be base64")?;
    if !COVER_TYPES.contains(&kind) {
        return Err("the cover must be a WebP, PNG or JPEG picture".into());
    }
    let body = data.trim_end_matches('=');
    if data.len() - body.len() > 2 || !body.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/') {
        return Err("the cover is not good base64".into());
    }
    if body.len() * 3 / 4 > MAX_COVER_BYTES {
        return Err("the cover is larger than 300 KB".into());
    }
    Ok(())
}

/// Text made safe to put inside an HTML attribute or element.
pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_full_page_passes_as_it_is() {
        let page = json!({
            "title": "The Harbour", "tagline": "Photos from the coast", "body": "# Hello\n\nWelcome, **friends**.",
            "accent": "#C4613f", "theme": "dark", "cover": format!("data:image/webp;base64,{}", "AAAA".repeat(10)),
            "showSignIn": true, "showAskToJoin": false, "published": true,
        });
        assert_eq!(check(&page).unwrap(), page);
        assert_eq!(check(&json!({ "title": "x", "tagline": null })).unwrap(), json!({ "title": "x" }));
        assert_eq!(check(&json!({})).unwrap(), json!({}));
    }

    #[test]
    fn anything_unknown_too_long_or_unshowable_is_refused() {
        for bad in [
            json!([]),
            json!({ "script": "x" }),
            json!({ "title": "x".repeat(81) }),
            json!({ "tagline": "y".repeat(161) }),
            json!({ "body": "z".repeat(8001) }),
            json!({ "title": "two\nlines" }),
            json!({ "body": "bell\u{7}" }),
            json!({ "title": 5 }),
            json!({ "accent": "red" }),
            json!({ "accent": "#12345" }),
            json!({ "accent": "#12345g" }),
            json!({ "theme": "neon" }),
            json!({ "published": "yes" }),
            json!({ "cover": "https://example.com/a.jpg" }),
            json!({ "cover": "data:image/svg+xml;base64,PHN2Zz4=" }),
            json!({ "cover": "data:image/png;base64,<script>" }),
            json!({ "cover": format!("data:image/png;base64,{}", "A".repeat(410_000)) }),
        ] {
            assert!(check(&bad).is_err(), "{bad}");
        }
        assert!(check(&json!({ "body": "line one\nline two\ttab" })).is_ok());
        assert!(check(&json!({ "title": "é".repeat(80) })).is_ok(), "characters, not bytes");
    }

    #[test]
    fn escaping_leaves_nothing_a_page_would_run() {
        assert_eq!(escape("/apps/x?a=1&b=\"2\"<'"), "/apps/x?a=1&amp;b=&quot;2&quot;&lt;&#39;");
    }
}
