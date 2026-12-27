use serde::Serialize;
use std::collections::HashMap;
use std::sync::LazyLock;

type Table = HashMap<String, String>;

const FALLBACK: &str = "en";

static TABLES: LazyLock<HashMap<String, Table>> =
    LazyLock::new(|| serde_json::from_str(include_str!("strings.json")).expect("strings.json is valid"));

static CURRENT: LazyLock<Translation> = LazyLock::new(|| {
    let language = language(|name| std::env::var(name).ok());
    Translation { language, text: &TABLES[language] }
});

#[derive(Serialize)]
pub struct Translation {
    pub language: &'static str,
    pub text: &'static Table,
}

pub fn current() -> &'static Translation {
    &CURRENT
}

pub fn text(key: &str) -> &'static str {
    CURRENT.text.get(key).map_or("", String::as_str)
}

/// Picks the language the way gettext does: `LANGUAGE` lists preferences, unless the locale is plain C.
fn language(variable: impl Fn(&str) -> Option<String>) -> &'static str {
    let present = |name: &str| variable(name).filter(|value| !value.is_empty());
    let locale = present("LC_ALL").or_else(|| present("LC_MESSAGES")).or_else(|| present("LANG"));
    if locale.as_deref().is_none_or(|locale| matches!(locale, "C" | "POSIX" | "C.UTF-8" | "C.utf8")) {
        return FALLBACK;
    }
    let preferences = present("LANGUAGE").unwrap_or_default();
    preferences
        .split(':')
        .chain(locale.as_deref())
        .filter_map(|preference| preference.split(['_', '.', '@', '-']).next())
        .find_map(|code| TABLES.get_key_value(code).map(|(code, _)| code.as_str()))
        .unwrap_or(FALLBACK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn language_for(variables: &[(&str, &str)]) -> &'static str {
        language(|name| variables.iter().find(|(key, _)| *key == name).map(|(_, value)| value.to_string()))
    }

    #[test]
    fn every_language_translates_every_string() {
        let keys = |language: &str| TABLES[language].keys().cloned().collect::<HashSet<_>>();
        for language in ["de", "pl"] {
            assert_eq!(keys(language), keys(FALLBACK), "{language}");
        }
        assert!(TABLES.values().flat_map(HashMap::values).all(|text| !text.is_empty()));
    }

    #[test]
    fn follows_the_locale() {
        assert_eq!(language_for(&[("LANG", "de_DE.UTF-8")]), "de");
        assert_eq!(language_for(&[("LANG", "pl_PL.UTF-8")]), "pl");
        assert_eq!(language_for(&[("LANG", "de_AT@euro")]), "de");
        assert_eq!(language_for(&[("LANG", "en_US.UTF-8"), ("LC_MESSAGES", "pl_PL.UTF-8")]), "pl");
        assert_eq!(language_for(&[("LANG", "pl_PL.UTF-8"), ("LC_ALL", "de_DE.UTF-8")]), "de");
    }

    #[test]
    fn language_list_comes_first_and_skips_what_is_missing() {
        assert_eq!(language_for(&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "fr:de:en")]), "de");
    }

    #[test]
    fn falls_back_to_english() {
        assert_eq!(language_for(&[]), "en");
        assert_eq!(language_for(&[("LANG", "fr_FR.UTF-8")]), "en");
        assert_eq!(language_for(&[("LANG", "C.UTF-8"), ("LANGUAGE", "de")]), "en");
    }
}
