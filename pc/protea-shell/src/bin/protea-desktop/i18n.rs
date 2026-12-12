//! Translations: `tr("English text")` returns the text in the user's
//! language, or the English text when there is no translation.
//!
//! Catalogues are gettext `.po` files in `pc/protea-shell/po/`, compiled
//! into the binary, so translators can use any PO editor. Only simple
//! one-line `msgid` / `msgstr` pairs are read. Entries marked `fuzzy` are
//! still used (all current translations are drafts awaiting review by a
//! fluent speaker; see po/README.md).
//!
//! The language is chosen in Settings and stored in
//! `~/.config/protea/language` (`en`, `ve` or `zu`); otherwise it comes
//! from LANGUAGE / LC_ALL / LC_MESSAGES / LANG. It is read once at start,
//! so a change applies from the next sign-in.

use std::collections::HashMap;
use std::sync::OnceLock;

/// (code, name shown in its own language, catalogue)
pub(crate) const LANGUAGES: [(&str, &str, &str); 3] = [
    ("en", "English", ""),
    ("ve", "Tshivenḓa", include_str!("../../../po/ve.po")),
    ("zu", "isiZulu", include_str!("../../../po/zu.po")),
];

static CATALOGUE: OnceLock<HashMap<String, String>> = OnceLock::new();

pub(crate) fn language_file() -> Option<std::path::PathBuf> {
    std::env::var_os("HOME")
        .map(|home| std::path::PathBuf::from(home).join(".config/protea/language"))
}

/// The language code in use: the saved choice, else the environment.
pub(crate) fn current_language() -> &'static str {
    let saved = language_file()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .map(|text| text.trim().to_string());
    let from_env = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .find(|value| !value.is_empty());
    choose_language(saved.as_deref(), from_env.as_deref())
}

fn choose_language(saved: Option<&str>, env: Option<&str>) -> &'static str {
    for candidate in [saved, env].into_iter().flatten() {
        // "zu_ZA.UTF-8" -> "zu"; LANGUAGE may list several ("zu:en").
        for part in candidate.split(':') {
            let code = part.split(['_', '.', '@']).next().unwrap_or("");
            if let Some((known, _, _)) = LANGUAGES.iter().find(|(c, _, _)| *c == code) {
                return known;
            }
        }
    }
    "en"
}

/// Saves the language for the next sign-in.
pub(crate) fn save_language(code: &str) -> std::io::Result<()> {
    let path = language_file()
        .ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "HOME is not set"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, format!("{code}\n"))
}

/// Parses the one-line msgid/msgstr pairs of a PO file. Empty
/// translations and the header entry are skipped.
pub(crate) fn parse_po(text: &str) -> HashMap<String, String> {
    fn quoted(rest: &str) -> Option<String> {
        let inner = rest.trim().strip_prefix('"')?.strip_suffix('"')?;
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => {}
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    }

    let mut map = HashMap::new();
    let mut msgid: Option<String> = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("msgid ") {
            msgid = quoted(rest);
        } else if let Some(rest) = line.strip_prefix("msgstr ") {
            if let (Some(id), Some(value)) = (msgid.take(), quoted(rest)) {
                if !id.is_empty() && !value.is_empty() {
                    map.insert(id, value);
                }
            }
        }
    }
    map
}

/// Translates `text` into the current language.
pub(crate) fn tr(text: &str) -> String {
    let catalogue = CATALOGUE.get_or_init(|| {
        let code = current_language();
        LANGUAGES
            .iter()
            .find(|(c, _, _)| *c == code)
            .map(|(_, _, po)| parse_po(po))
            .unwrap_or_default()
    });
    catalogue
        .get(text)
        .cloned()
        .unwrap_or_else(|| text.to_string())
}

/// Like `tr`, then replaces `{}` placeholders in order.
pub(crate) fn trf(text: &str, args: &[&str]) -> String {
    let mut out = tr(text);
    for arg in args {
        if let Some(pos) = out.find("{}") {
            out.replace_range(pos..pos + 2, arg);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_saved_choice_then_environment_then_english() {
        assert_eq!(choose_language(Some("zu"), Some("ve_ZA.UTF-8")), "zu");
        assert_eq!(choose_language(None, Some("ve_ZA.UTF-8")), "ve");
        assert_eq!(choose_language(None, Some("fr:zu")), "zu");
        assert_eq!(choose_language(Some("xx"), Some("C")), "en");
        assert_eq!(choose_language(None, None), "en");
    }

    #[test]
    fn parses_po_entries() {
        let po = "msgid \"\"\nmsgstr \"Content-Type: text/plain\\n\"\n\n#, fuzzy\nmsgid \"Sign In\"\nmsgstr \"Ngena\"\n\nmsgid \"Untranslated\"\nmsgstr \"\"\n\nmsgid \"Say \\\"hi\\\"\"\nmsgstr \"Thi \\\"sawubona\\\"\"\n";
        let map = parse_po(po);
        assert_eq!(map.get("Sign In").map(String::as_str), Some("Ngena"));
        assert_eq!(
            map.get("Say \"hi\"").map(String::as_str),
            Some("Thi \"sawubona\"")
        );
        assert!(!map.contains_key("Untranslated"));
        assert!(!map.contains_key(""));
    }

    #[test]
    fn every_catalogue_parses_and_keeps_placeholders() {
        for (code, _, po) in LANGUAGES.iter().skip(1) {
            let map = parse_po(po);
            assert!(!map.is_empty(), "{code} catalogue is empty");
            for (id, value) in &map {
                assert_eq!(
                    id.matches("{}").count(),
                    value.matches("{}").count(),
                    "{code}: placeholders differ in {id:?}"
                );
            }
        }
    }
}
