//! Locale handling for `Name[xx]` style localized desktop entry values.

use std::collections::HashSet;

/// The ordered list of locale names to try when resolving a localized value.
///
/// Mirrors what GLib's `g_get_language_names()` produces for a typical
/// `LANG=zh_CN.UTF-8`: `["zh_CN", "zh"]`, with `@modifier` variants inserted
/// before their plain counterparts.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LocaleChain {
    candidates: Vec<String>,
}

impl LocaleChain {
    /// Resolve the chain from the process environment.
    ///
    /// Priority: `LANGUAGE` (colon separated) > `LC_ALL` > `LC_MESSAGES` > `LANG`.
    pub fn from_env() -> Self {
        let lookup = |key: &str| std::env::var(key).ok().filter(|v| !v.is_empty());

        if let Some(language) = lookup("LANGUAGE") {
            let mut chain = Self::default();
            for part in language.split(':') {
                chain.extend_from_locale(part);
            }
            if !chain.candidates.is_empty() {
                return chain;
            }
        }

        let raw = lookup("LC_ALL")
            .or_else(|| lookup("LC_MESSAGES"))
            .or_else(|| lookup("LANG"))
            .unwrap_or_default();
        Self::from_locale(&raw)
    }

    /// Build a chain from a single POSIX locale string such as `zh_CN.UTF-8@euro`.
    pub fn from_locale(value: &str) -> Self {
        let mut chain = Self::default();
        // Accept `LANGUAGE` style colon separated lists here as well; the
        // single locale case is by far the common one.
        for part in value.split(':') {
            chain.extend_from_locale(part);
        }
        chain
    }

    fn extend_from_locale(&mut self, value: &str) {
        let Some(parsed) = parse_locale(value) else {
            return;
        };

        let mut push = |candidate: String| {
            if !self.candidates.contains(&candidate) {
                self.candidates.push(candidate);
            }
        };

        match (&parsed.modifier, parsed.country.is_empty()) {
            (Some(modifier), false) => {
                push(format!("{}_{}@{}", parsed.lang, parsed.country, modifier));
                push(format!("{}_{}", parsed.lang, parsed.country));
                push(format!("{}@{}", parsed.lang, modifier));
            }
            (Some(modifier), true) => {
                push(format!("{}@{}", parsed.lang, modifier));
            }
            (None, false) => {
                push(format!("{}_{}", parsed.lang, parsed.country));
            }
            (None, true) => {}
        }
        push(parsed.lang.to_owned());
    }

    /// Candidate locale suffixes, most specific first.
    pub fn candidates(&self) -> &[String] {
        &self.candidates
    }

    /// True when no localization should be applied (`C`/`POSIX` or unset).
    pub fn is_c(&self) -> bool {
        self.candidates.is_empty()
    }

    /// Locale names are only used as map keys; dedupe them for set lookups.
    pub fn to_set(&self) -> HashSet<&str> {
        self.candidates.iter().map(String::as_str).collect()
    }
}

#[derive(Debug, PartialEq, Eq)]
struct ParsedLocale<'a> {
    lang: &'a str,
    country: &'a str,
    modifier: Option<&'a str>,
}

fn parse_locale(value: &str) -> Option<ParsedLocale<'_>> {
    // Strip the modifier first, then the encoding; `sr_RS.UTF-8@latin` must
    // keep its modifier.
    let (body, modifier) = match value.split_once('@') {
        Some((body, modifier)) if !modifier.is_empty() => (body, Some(modifier)),
        _ => (value, None),
    };
    // Encoding is irrelevant for desktop entry matching.
    let body = body.split('.').next().unwrap_or(body);

    let (lang, country) = match body.split_once('_') {
        Some((lang, country)) => (lang, country),
        None => (body, ""),
    };

    if lang.is_empty() || lang.eq_ignore_ascii_case("c") || lang.eq_ignore_ascii_case("posix") {
        return None;
    }
    if !lang.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }
    if !country.chars().all(|c| c.is_ascii_alphanumeric()) {
        return None;
    }

    Some(ParsedLocale {
        lang,
        country,
        modifier,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_chinese_locale() {
        let chain = LocaleChain::from_locale("zh_CN.UTF-8");
        assert_eq!(chain.candidates(), ["zh_CN", "zh"]);
    }

    #[test]
    fn parses_language_only() {
        let chain = LocaleChain::from_locale("de");
        assert_eq!(chain.candidates(), ["de"]);
    }

    #[test]
    fn parses_modifier() {
        let chain = LocaleChain::from_locale("sr_RS.UTF-8@latin");
        assert_eq!(
            chain.candidates(),
            ["sr_RS@latin", "sr_RS", "sr@latin", "sr"]
        );
    }

    #[test]
    fn c_locale_has_no_candidates() {
        assert!(LocaleChain::from_locale("C").is_c());
        assert!(LocaleChain::from_locale("POSIX").is_c());
        assert!(LocaleChain::from_locale("C.UTF-8").is_c());
        assert!(LocaleChain::from_locale("").is_c());
    }

    #[test]
    fn language_list_is_prioritized() {
        let chain = LocaleChain::from_locale("zh_CN:en_US");
        assert_eq!(chain.candidates(), ["zh_CN", "zh", "en_US", "en"]);
    }
}
