//! Notification body markup.
//!
//! The Desktop Notifications spec lets senders use a small HTML-like
//! subset in the body (`<b> <i> <u> <a href> <img>`) when the server
//! advertises `body-markup`. The desktop renders bodies with Pango
//! markup, which rejects anything malformed outright, so senders' text
//! is rebuilt here into markup that is always valid:
//!
//! - `<b>`, `<i>`, `<u>` are kept, properly nested and always closed
//! - `<a ...>`/`</a>` are dropped (the link text stays)
//! - `<img ... alt="x">` becomes its alt text
//! - every other `<`, `>` and stray `&` is escaped
//! - known entities (`&amp; &lt; &gt; &quot; &apos;` and numeric ones)
//!   are passed through

const KEPT_TAGS: [&str; 3] = ["b", "i", "u"];

/// Rebuilds `input` as Pango-safe markup (see the module docs).
pub fn sanitize_body(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut open: Vec<&'static str> = Vec::new();
    let mut rest = input;

    while let Some(c) = rest.chars().next() {
        match c {
            '<' => {
                if let Some(end) = rest.find('>') {
                    let tag = &rest[1..end];
                    if handle_tag(tag, &mut out, &mut open) {
                        rest = &rest[end + 1..];
                        continue;
                    }
                }
                out.push_str("&lt;");
                rest = &rest[1..];
            }
            '>' => {
                out.push_str("&gt;");
                rest = &rest[1..];
            }
            '&' => {
                match entity_len(rest) {
                    Some(len) => out.push_str(&rest[..len]),
                    None => out.push_str("&amp;"),
                }
                rest = &rest[entity_len(rest).unwrap_or(1)..];
            }
            _ => {
                out.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }

    while let Some(tag) = open.pop() {
        out.push_str("</");
        out.push_str(tag);
        out.push('>');
    }
    out
}

/// Plain text of a markup body, for places that can't render markup
/// (the toast banner): tags removed, entities decoded.
pub fn strip_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(c) = rest.chars().next() {
        if c == '<' {
            if let Some(end) = rest.find('>') {
                let tag = &rest[1..end];
                if let Some(alt) = img_alt(tag) {
                    out.push_str(&alt);
                }
                rest = &rest[end + 1..];
                continue;
            }
        }
        if c == '&' {
            if let Some(len) = entity_len(rest) {
                if let Some(decoded) = decode_entity(&rest[1..len - 1]) {
                    out.push(decoded);
                    rest = &rest[len..];
                    continue;
                }
            }
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    out
}

/// Applies one tag (the text between `<` and `>`). Returns false if it
/// isn't a tag this subset understands, so the caller escapes it.
fn handle_tag(tag: &str, out: &mut String, open: &mut Vec<&'static str>) -> bool {
    let trimmed = tag.trim();
    if let Some(name) = trimmed.strip_prefix('/') {
        let name = name.trim().to_ascii_lowercase();
        if name == "a" {
            return true;
        }
        if let Some(kept) = KEPT_TAGS.iter().find(|kept| **kept == name) {
            // Close it only if it's open; close anything opened inside it
            // first so the result stays properly nested.
            if let Some(pos) = open.iter().rposition(|t| t == kept) {
                while open.len() > pos {
                    let inner = open.pop().unwrap_or(*kept);
                    out.push_str("</");
                    out.push_str(inner);
                    out.push('>');
                }
            }
            return true;
        }
        return false;
    }

    let name: String = trimmed
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase();
    if name == "a" {
        return true;
    }
    if name == "img" {
        if let Some(alt) = img_alt(trimmed) {
            out.push_str(&escape_text(&alt));
        }
        return true;
    }
    if let Some(kept) = KEPT_TAGS.iter().find(|kept| **kept == name) {
        // Self-closing <b/> is meaningless; treat as nothing.
        if !trimmed.ends_with('/') && trimmed.len() == name.len() {
            out.push('<');
            out.push_str(kept);
            out.push('>');
            open.push(*kept);
        }
        return true;
    }
    false
}

/// The `alt` attribute of an `<img ...>` tag body, if it is one.
fn img_alt(tag: &str) -> Option<String> {
    let lower = tag.trim().to_ascii_lowercase();
    if !lower.starts_with("img") {
        return None;
    }
    let pos = lower.find("alt=")?;
    let value = &tag.trim()[pos + 4..];
    let quote = value.chars().next()?;
    if quote == '"' || quote == '\'' {
        let inner = &value[1..];
        let end = inner.find(quote)?;
        Some(strip_markup(&inner[..end]))
    } else {
        Some(
            value
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("")
                .to_string(),
        )
    }
}

/// Length (including `&` and `;`) of a recognised entity at the start
/// of `text`.
fn entity_len(text: &str) -> Option<usize> {
    let end = text.find(';')?;
    if end > 10 {
        return None;
    }
    decode_entity(&text[1..end]).map(|_| end + 1)
}

fn decode_entity(name: &str) -> Option<char> {
    match name {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            // Pango rejects control characters other than tab/newline.
            char::from_u32(code).filter(|c| !c.is_control() || *c == '\n' || *c == '\t')
        }
    }
}

fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_text_passes_through() {
        assert_eq!(sanitize_body("Hello world"), "Hello world");
        assert_eq!(sanitize_body(""), "");
    }

    #[test]
    fn supported_tags_are_kept() {
        assert_eq!(
            sanitize_body("<b>bold</b> and <i>it</i>"),
            "<b>bold</b> and <i>it</i>"
        );
        assert_eq!(sanitize_body("<U>under</U>"), "<u>under</u>");
    }

    #[test]
    fn unclosed_and_misnested_tags_are_repaired() {
        assert_eq!(sanitize_body("<b>open"), "<b>open</b>");
        assert_eq!(sanitize_body("<b><i>x</b>y</i>"), "<b><i>x</i></b>y");
        assert_eq!(sanitize_body("stray</b>"), "stray");
    }

    #[test]
    fn links_and_images_are_flattened() {
        assert_eq!(
            sanitize_body("see <a href=\"https://example.org\">the site</a>"),
            "see the site"
        );
        assert_eq!(
            sanitize_body("<img src=\"x.png\" alt=\"A & B\"/>"),
            "A &amp; B"
        );
        assert_eq!(sanitize_body("<img src=x.png>"), "");
    }

    #[test]
    fn everything_else_is_escaped() {
        assert_eq!(sanitize_body("1 < 2 > 0"), "1 &lt; 2 &gt; 0");
        assert_eq!(
            sanitize_body("<script>x</script>"),
            "&lt;script&gt;x&lt;/script&gt;"
        );
        assert_eq!(sanitize_body("Tom & Jerry"), "Tom &amp; Jerry");
        assert_eq!(
            sanitize_body("<span foreground='red'>x</span>"),
            "&lt;span foreground='red'&gt;x&lt;/span&gt;"
        );
    }

    #[test]
    fn known_entities_survive() {
        assert_eq!(
            sanitize_body("a &amp; b &lt;c&gt; &#65; &#x42;"),
            "a &amp; b &lt;c&gt; &#65; &#x42;"
        );
        assert_eq!(sanitize_body("&bogus; &#1;"), "&amp;bogus; &amp;#1;");
    }

    #[test]
    fn strip_gives_plain_text() {
        assert_eq!(strip_markup("<b>Hi</b> &amp; <i>bye</i>"), "Hi & bye");
        assert_eq!(strip_markup("<img alt=\"pic\"> x"), "pic x");
        assert_eq!(strip_markup("5 &lt; 6"), "5 < 6");
    }

    #[test]
    fn multibyte_text_is_preserved() {
        assert_eq!(
            sanitize_body("Dumelang <b>ñ</b> 🌍"),
            "Dumelang <b>ñ</b> 🌍"
        );
    }
}
