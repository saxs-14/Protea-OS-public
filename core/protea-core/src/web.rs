//! Address-bar handling for the Browser app.

/// Search page used when the address bar holds words rather than an
/// address.
pub const SEARCH_URL: &str = "https://duckduckgo.com/?q=";

/// Turns what the user typed into a URL to load:
///
/// - anything with a scheme (`https://`, `about:`, `file:`, `data:`) is
///   used as-is
/// - an absolute path becomes a `file://` URL
/// - a single word containing a dot, or `localhost[:port]`, gets `https://`
///   (`http://` for localhost)
/// - anything else is treated as a web search
///
/// Returns None for empty input.
pub fn normalize_url(input: &str) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if lower.contains("://")
        || lower.starts_with("about:")
        || lower.starts_with("data:")
        || lower.starts_with("file:")
    {
        return Some(text.to_string());
    }
    if text.starts_with('/') {
        return Some(format!("file://{text}"));
    }
    let single_word = !text.chars().any(char::is_whitespace);
    if single_word
        && (lower == "localhost"
            || lower.starts_with("localhost:")
            || lower.starts_with("localhost/"))
    {
        return Some(format!("http://{text}"));
    }
    if single_word && looks_like_host(text) {
        return Some(format!("https://{text}"));
    }
    Some(format!("{SEARCH_URL}{}", encode_query(text)))
}

/// `example.org`, `sub.example.co.za/path`, `10.0.0.1:8080` - a dot that
/// isn't at either end of the host part, and only host characters.
fn looks_like_host(text: &str) -> bool {
    let host = text.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once(':').map_or(host, |(name, port)| {
        if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    host.contains('.')
        && !host.starts_with('.')
        && !host.ends_with('.')
        && host
            .chars()
            .all(|c| c.is_alphanumeric() || c == '.' || c == '-')
}

/// application/x-www-form-urlencoded encoding of a search query.
pub fn encode_query(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn full_urls_are_kept() {
        assert_eq!(
            normalize_url("https://example.org/a?b=c").as_deref(),
            Some("https://example.org/a?b=c")
        );
        assert_eq!(
            normalize_url("  about:blank ").as_deref(),
            Some("about:blank")
        );
        assert_eq!(
            normalize_url("file:///tmp/x.html").as_deref(),
            Some("file:///tmp/x.html")
        );
    }

    #[test]
    fn bare_hosts_get_https() {
        assert_eq!(
            normalize_url("example.org").as_deref(),
            Some("https://example.org")
        );
        assert_eq!(
            normalize_url("news.example.co.za/today").as_deref(),
            Some("https://news.example.co.za/today")
        );
        assert_eq!(
            normalize_url("10.0.0.1:8080").as_deref(),
            Some("https://10.0.0.1:8080")
        );
        assert_eq!(
            normalize_url("localhost:3000").as_deref(),
            Some("http://localhost:3000")
        );
    }

    #[test]
    fn paths_become_file_urls() {
        assert_eq!(
            normalize_url("/home/protea/page.html").as_deref(),
            Some("file:///home/protea/page.html")
        );
    }

    #[test]
    fn words_become_searches() {
        assert_eq!(
            normalize_url("rust gtk4").as_deref(),
            Some("https://duckduckgo.com/?q=rust+gtk4")
        );
        assert_eq!(
            normalize_url("weather").as_deref(),
            Some("https://duckduckgo.com/?q=weather")
        );
        assert_eq!(
            normalize_url("a&b=c").as_deref(),
            Some("https://duckduckgo.com/?q=a%26b%3Dc")
        );
        assert_eq!(
            normalize_url(".hidden").as_deref(),
            Some("https://duckduckgo.com/?q=.hidden")
        );
    }

    #[test]
    fn empty_is_none() {
        assert_eq!(normalize_url("   "), None);
    }

    #[test]
    fn encoding_handles_utf8() {
        assert_eq!(encode_query("ñ"), "%C3%B1");
    }
}
