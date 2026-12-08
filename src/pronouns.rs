//! Pure logic: the PronounDB v2 lookup URL, response parsing and the text
//! shown for a set of pronouns. No host calls here, so it is all unit-tested
//! on the host.

use serde_json::Value;

/// Host allowed in `plugin.toml` (`network_hosts`).
pub const HOST: &str = "pronoundb.org";

/// Most ids PronounDB's v2 lookup accepts in one request.
pub const MAX_IDS_PER_REQUEST: usize = 50;

/// Longest decoration text the host accepts (characters).
pub const MAX_TEXT_CHARS: usize = 100;

/// The pronoun ids PronounDB v2 defines. Anything else is ignored, so a new
/// id added upstream never shows up as raw text.
const STANDARD: [&str; 4] = ["he", "it", "she", "they"];
const SPECIAL: [&str; 4] = ["any", "ask", "avoid", "other"];

/// `GET` URL that looks up `ids` (at most [`MAX_IDS_PER_REQUEST`] are used).
pub fn lookup_url(ids: &[u64]) -> String {
    let list: Vec<String> = ids
        .iter()
        .take(MAX_IDS_PER_REQUEST)
        .map(u64::to_string)
        .collect();
    format!(
        "https://{HOST}/api/v2/lookup?platform=discord&ids={}",
        list.join(",")
    )
}

/// A response that is not a JSON object keyed by user id.
#[derive(Debug, PartialEq, Eq)]
pub struct BadResponse;

/// Parses a lookup response for the users in `requested`.
///
/// Returns one entry per requested id, in order: `Some(raw)` with the
/// canonical comma-separated pronoun ids (e.g. `"he,they"`), or `None` for a
/// user PronounDB has nothing for (absent, empty, malformed or only unknown
/// pronouns). Unknown fields are ignored.
pub fn parse_response(
    body: &[u8],
    requested: &[u64],
) -> Result<Vec<(u64, Option<String>)>, BadResponse> {
    let v: Value = serde_json::from_slice(body).map_err(|_| BadResponse)?;
    let obj = v.as_object().ok_or(BadResponse)?;
    Ok(requested
        .iter()
        .map(|id| (*id, obj.get(&id.to_string()).and_then(user_sets)))
        .collect())
}

/// The pronoun ids of one user entry: the `en` set when present, else the
/// first locale that has any.
fn user_sets(user: &Value) -> Option<String> {
    let sets = user.get("sets")?.as_object()?;
    let pick = |locale: &Value| clean(locale.as_array()?);
    sets.get("en")
        .and_then(pick)
        .or_else(|| sets.values().find_map(pick))
}

/// Keeps the known, distinct ids of one set, in order. `None` when nothing
/// is left.
fn clean(set: &[Value]) -> Option<String> {
    let mut out: Vec<&str> = Vec::new();
    for id in set.iter().filter_map(Value::as_str) {
        let known = STANDARD.iter().chain(SPECIAL.iter()).find(|k| **k == id);
        if let Some(k) = known
            && !out.contains(k)
        {
            out.push(k);
        }
    }
    (!out.is_empty()).then(|| out.join(","))
}

/// How pronouns are written (the `format` setting).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Lowercase,
    Capitalized,
}

impl Style {
    pub fn parse(s: &str) -> Self {
        if s == "capitalized" {
            Self::Capitalized
        } else {
            Self::Lowercase
        }
    }
}

/// The language of the texts the plugin writes (the app's UI language).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Lang {
    #[default]
    En,
    Es,
}

impl Lang {
    /// From `LoadInfo.locale`; anything but Spanish (or empty) is English.
    pub fn parse(locale: &str) -> Self {
        if locale.eq_ignore_ascii_case("es") || locale.to_ascii_lowercase().starts_with("es-") {
            Self::Es
        } else {
            Self::En
        }
    }

    /// Tooltip of every badge.
    pub fn tooltip(self) -> &'static str {
        match self {
            Self::En => "Pronouns from PronounDB",
            Self::Es => "Pronombres de PronounDB",
        }
    }
}

fn special_text(id: &str, lang: Lang) -> Option<&'static str> {
    Some(match (id, lang) {
        ("any", Lang::En) => "any pronouns",
        ("ask", Lang::En) => "ask me my pronouns",
        ("avoid", Lang::En) => "avoid pronouns, use my name",
        ("other", Lang::En) => "other pronouns",
        ("any", Lang::Es) => "cualquier pronombre",
        ("ask", Lang::Es) => "pregúntame mis pronombres",
        ("avoid", Lang::Es) => "evita pronombres, usa mi nombre",
        ("other", Lang::Es) => "otros pronombres",
        _ => return None,
    })
}

/// A lone standard id (`he` -> `he/him`).
fn pair(id: &str, lang: Lang) -> &'static str {
    match (id, lang) {
        ("he", Lang::En) => "he/him",
        ("she", Lang::En) => "she/her",
        ("they", Lang::En) => "they/them",
        ("he", Lang::Es) => "él",
        ("she", Lang::Es) => "ella",
        ("they", Lang::Es) => "elle",
        // Spanish has no counterpart of "it/its" for people: kept as is.
        _ => "it/its",
    }
}

/// One id inside a list (`he/they`).
fn short(id: &str, lang: Lang) -> &str {
    match (id, lang) {
        ("he", Lang::Es) => "él",
        ("she", Lang::Es) => "ella",
        ("they", Lang::Es) => "elle",
        _ => id,
    }
}

fn upper_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

/// The text for canonical `raw` pronouns (see [`parse_response`]).
///
/// - one standard id gives the full pair (`he/him`, `she/her`, `they/them`,
///   `it/its`); several give the short list (`he/they`). In Spanish the
///   common ids become `él`, `ella` and `elle` (`it` stays `it/its`);
/// - a special id (`any`, `ask`, `avoid`, `other`) is a statement about the
///   pronouns themselves, so it wins over any listed ones and is shown as
///   words ("ask me my pronouns").
///
/// The result is at most [`MAX_TEXT_CHARS`] characters, `None` when `raw`
/// holds nothing usable.
pub fn format(raw: &str, style: Style, lang: Lang) -> Option<String> {
    let ids: Vec<&str> = raw.split(',').filter(|s| !s.is_empty()).collect();
    let text = if let Some(t) = ids.iter().find_map(|id| special_text(id, lang)) {
        match style {
            Style::Lowercase => t.to_owned(),
            Style::Capitalized => upper_first(t),
        }
    } else {
        let std_ids: Vec<&str> = ids
            .iter()
            .copied()
            .filter(|id| STANDARD.contains(id))
            .collect();
        let joined = match std_ids.as_slice() {
            [] => return None,
            [one] => pair(one, lang).to_owned(),
            many => many
                .iter()
                .map(|id| short(id, lang))
                .collect::<Vec<_>>()
                .join("/"),
        };
        match style {
            Style::Lowercase => joined,
            Style::Capitalized => joined
                .split('/')
                .map(upper_first)
                .collect::<Vec<_>>()
                .join("/"),
        }
    };
    Some(text.chars().take(MAX_TEXT_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(body: &str, ids: &[u64]) -> Vec<(u64, Option<String>)> {
        parse_response(body.as_bytes(), ids).unwrap()
    }

    #[test]
    fn parses_sets_and_ignores_unknown_fields() {
        let body = r#"{
            "1": {"sets": {"en": ["he", "they"]}, "extra": {"a": 1}},
            "2": {"sets": {"en": ["she"]}, "flags": ["x"]}
        }"#;
        assert_eq!(
            parse(body, &[1, 2]),
            vec![(1, Some("he,they".into())), (2, Some("she".into()))]
        );
    }

    #[test]
    fn missing_and_empty_users_are_none() {
        let body = r#"{"1": {"sets": {}}, "2": {"sets": {"en": []}}, "3": {}, "4": null}"#;
        assert_eq!(
            parse(body, &[1, 2, 3, 4, 5]),
            vec![(1, None), (2, None), (3, None), (4, None), (5, None)]
        );
        assert_eq!(parse("{}", &[9]), vec![(9, None)]);
    }

    #[test]
    fn users_not_requested_are_ignored() {
        let body = r#"{"1": {"sets": {"en": ["he"]}}, "99": {"sets": {"en": ["she"]}}}"#;
        assert_eq!(parse(body, &[1]), vec![(1, Some("he".into()))]);
    }

    #[test]
    fn locale_prefers_en_then_first() {
        let body = r#"{"1": {"sets": {"de": ["she"], "en": ["he"]}},
                       "2": {"sets": {"de": [], "es": ["they"]}}}"#;
        assert_eq!(
            parse(body, &[1, 2]),
            vec![(1, Some("he".into())), (2, Some("they".into()))]
        );
    }

    #[test]
    fn unknown_pronoun_ids_and_junk_are_dropped() {
        let body = r#"{"1": {"sets": {"en": ["xe", "he", "he", 5, null]}},
                       "2": {"sets": {"en": ["zz"]}},
                       "3": {"sets": "nope"},
                       "4": {"sets": {"en": "he"}}}"#;
        assert_eq!(
            parse(body, &[1, 2, 3, 4]),
            vec![(1, Some("he".into())), (2, None), (3, None), (4, None)]
        );
    }

    #[test]
    fn not_an_object_is_an_error() {
        for body in ["", "[]", "null", "<html>", "\"x\""] {
            assert_eq!(parse_response(body.as_bytes(), &[1]), Err(BadResponse));
        }
    }

    #[test]
    fn formats_standard_sets() {
        let lo = |s| format(s, Style::Lowercase, Lang::En).unwrap();
        assert_eq!(lo("he"), "he/him");
        assert_eq!(lo("she"), "she/her");
        assert_eq!(lo("they"), "they/them");
        assert_eq!(lo("it"), "it/its");
        assert_eq!(lo("he,they"), "he/they");
        assert_eq!(lo("she,they,it"), "she/they/it");
    }

    #[test]
    fn formats_special_values() {
        let lo = |s| format(s, Style::Lowercase, Lang::En).unwrap();
        assert_eq!(lo("any"), "any pronouns");
        assert_eq!(lo("ask"), "ask me my pronouns");
        assert_eq!(lo("avoid"), "avoid pronouns, use my name");
        assert_eq!(lo("other"), "other pronouns");
        // A special value wins over listed pronouns.
        assert_eq!(lo("he,ask"), "ask me my pronouns");
    }

    #[test]
    fn capitalized_style() {
        let up = |s| format(s, Style::Capitalized, Lang::En).unwrap();
        assert_eq!(up("he"), "He/Him");
        assert_eq!(up("he,they"), "He/They");
        assert_eq!(up("any"), "Any pronouns");
        assert_eq!(up("avoid"), "Avoid pronouns, use my name");
    }

    #[test]
    fn spanish_texts() {
        let es = |s, st| format(s, st, Lang::Es).unwrap();
        assert_eq!(es("he", Style::Lowercase), "él");
        assert_eq!(es("she", Style::Lowercase), "ella");
        assert_eq!(es("they", Style::Capitalized), "Elle");
        assert_eq!(es("he,they", Style::Lowercase), "él/elle");
        assert_eq!(es("he,they", Style::Capitalized), "Él/Elle");
        assert_eq!(es("it", Style::Lowercase), "it/its");
        assert_eq!(es("he,it", Style::Lowercase), "él/it");
        assert_eq!(es("ask", Style::Lowercase), "pregúntame mis pronombres");
        assert_eq!(es("any", Style::Capitalized), "Cualquier pronombre");
        assert_eq!(
            es("he,avoid", Style::Lowercase),
            "evita pronombres, usa mi nombre"
        );
    }

    #[test]
    fn lang_parse() {
        assert_eq!(Lang::parse("es"), Lang::Es);
        assert_eq!(Lang::parse("es-MX"), Lang::Es);
        assert_eq!(Lang::parse("en"), Lang::En);
        assert_eq!(Lang::parse(""), Lang::En);
        assert_eq!(Lang::parse("fr"), Lang::En);
    }

    #[test]
    fn nothing_usable_formats_to_none() {
        assert_eq!(format("", Style::Lowercase, Lang::En), None);
        assert_eq!(format("xe", Style::Lowercase, Lang::En), None);
    }

    #[test]
    fn style_parse_defaults_to_lowercase() {
        assert_eq!(Style::parse("capitalized"), Style::Capitalized);
        assert_eq!(Style::parse("lowercase"), Style::Lowercase);
        assert_eq!(Style::parse("???"), Style::Lowercase);
    }

    #[test]
    fn url_lists_ids_and_caps_the_batch() {
        assert_eq!(
            lookup_url(&[1, 22, 333]),
            "https://pronoundb.org/api/v2/lookup?platform=discord&ids=1,22,333"
        );
        let many: Vec<u64> = (1..=80).collect();
        let url = lookup_url(&many);
        assert_eq!(url.rsplit('=').next().unwrap().split(',').count(), 50);
    }
}
