//! Name matching for the search field.
//!
//! The score ladder mirrors what a launcher user expects: an exact name wins,
//! then a prefix, then a word prefix, then an acronym, then a subsequence, and
//! finally a plain substring. Chinese names are additionally matched through
//! their pinyin (full syllables and initials), slightly below direct matches.

/// Lowercase, collapse whitespace and trim.
pub fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut last_was_space = true;

    for ch in value.chars() {
        if ch.is_whitespace() {
            if !last_was_space {
                out.push(' ');
                last_was_space = true;
            }
        } else {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            last_was_space = false;
        }
    }

    if out.ends_with(' ') {
        out.pop();
    }
    out
}

/// Pinyin for a name with Chinese characters: space separated syllables, their
/// initials, and alternative readings for ambiguous characters (乐 → le/yue).
/// Returns `None` when the name has no transliterable text.
pub fn pinyin_forms(name: &str) -> Option<(String, String, Vec<String>)> {
    use pinyin::ToPinyinMulti;

    let mut choices: Vec<Vec<String>> = Vec::new();
    let mut found = false;

    for ch in name.chars() {
        if let Some(multi) = ch.to_pinyin_multi() {
            found = true;
            let readings: Vec<String> = multi
                .into_iter()
                .map(|pinyin| pinyin.plain().to_owned())
                .collect();
            choices.push(readings);
        } else if ch.is_ascii_alphanumeric() {
            choices.push(vec![ch.to_string()]);
        }
    }

    if !found {
        return None;
    }

    let base: Vec<&str> = choices
        .iter()
        .map(|readings| readings[0].as_str())
        .collect();
    let syllables = base.join(" ");
    let initials: String = base
        .iter()
        .filter_map(|token| token.chars().next())
        .collect();

    // Vary one ambiguous character at a time: enough for names like 音乐 and
    // cheap even for long names.
    let mut alternatives: Vec<String> = Vec::new();
    for (index, readings) in choices.iter().enumerate() {
        for reading in &readings[1..] {
            let mut tokens = base.clone();
            tokens[index] = reading.as_str();
            let variant = tokens.join(" ");
            if variant != syllables && !alternatives.contains(&variant) {
                alternatives.push(variant);
            }
            if alternatives.len() >= 16 {
                break;
            }
        }
        if alternatives.len() >= 16 {
            break;
        }
    }

    Some((syllables, initials, alternatives))
}

/// Like [`score`], but also tries the precomputed pinyin and initials of a
/// Chinese display name. Direct name matches rank above transliterations.
pub fn score_app(
    query: &str,
    name: &str,
    pinyin: Option<&str>,
    initials: Option<&str>,
    alternatives: &[String],
) -> Option<u32> {
    const PINYIN_PENALTY: u32 = 150;
    const INITIALS_PENALTY: u32 = 300;

    let direct = score(query, name);
    let query = normalize(query);

    let mut best = direct;
    if let Some(pinyin) = pinyin {
        best = max_score(best, pinyin_score(&query, pinyin, PINYIN_PENALTY));
    }
    for alternative in alternatives {
        best = max_score(best, pinyin_score(&query, alternative, PINYIN_PENALTY + 20));
    }
    if let Some(initials) = initials {
        let initials = normalize(initials);
        best = max_score(
            best,
            score(&query, &initials).map(|score| score.saturating_sub(INITIALS_PENALTY)),
        );
    }
    best
}

fn pinyin_score(query: &str, syllables: &str, penalty: u32) -> Option<u32> {
    let compact: String = syllables.chars().filter(|ch| !ch.is_whitespace()).collect();
    let mut best = score(query, &compact);
    if query.contains(' ') {
        best = max_score(best, score(query, syllables));
    }
    best.map(|score| score.saturating_sub(penalty))
}

fn max_score(left: Option<u32>, right: Option<u32>) -> Option<u32> {
    match (left, right) {
        (Some(left), Some(right)) => Some(left.max(right)),
        (Some(score), None) | (None, Some(score)) => Some(score),
        (None, None) => None,
    }
}

/// First character of every whitespace separated word.
pub fn acronym(value: &str) -> String {
    value
        .split_whitespace()
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_lowercase)
        .collect()
}

/// Score `name` against `query`. `None` means "does not match".
///
/// Higher is better; the absolute numbers are arbitrary but stable, which is
/// what the UI needs to sort results.
pub fn score(query: &str, name: &str) -> Option<u32> {
    let query = normalize(query);
    if query.is_empty() {
        return None;
    }
    let name = normalize(name);

    let tokens: Vec<&str> = query.split(' ').collect();
    if tokens.len() <= 1 {
        return score_single(&query, &name);
    }

    // Multi word queries require every word to match somewhere, and sum the
    // per-word scores so "gnome term" beats "gnome terminal settings".
    let mut total = 0u32;
    for token in tokens {
        total += score_single(token, &name)?;
    }
    Some(total.saturating_add(50))
}

fn score_single(query: &str, name: &str) -> Option<u32> {
    if query.is_empty() || name.is_empty() {
        return None;
    }
    if name == query {
        return Some(1000);
    }
    if let Some(rest) = name.strip_prefix(query) {
        let penalty = rest.chars().count().min(8) as u32 * 10;
        return Some(700 - penalty);
    }

    let word_prefix = name
        .split(' ')
        .position(|word| word.starts_with(query))
        .map(|index| 520 - (index.min(8) as u32 * 15));
    if let Some(score) = word_prefix {
        return Some(score);
    }

    let acronym = acronym(name);
    if let Some(rest) = acronym.strip_prefix(query) {
        let penalty = rest.chars().count().min(8) as u32 * 10;
        return Some(470 - penalty);
    }

    if let Some(score) = subsequence_score(query, name) {
        return Some(score);
    }

    if name.contains(query) {
        return Some(180);
    }

    None
}

/// Reward queries whose characters appear in order with few gaps.
fn subsequence_score(query: &str, name: &str) -> Option<u32> {
    let mut query_chars = query.chars().peekable();
    let mut last_match = 0usize;
    let mut gaps = 0usize;

    for (index, ch) in name.chars().enumerate() {
        let Some(next) = query_chars.peek() else {
            break;
        };
        if *next == ch {
            if index > last_match {
                gaps += index - last_match;
            }
            last_match = index;
            query_chars.next();
        }
    }

    if query_chars.peek().is_some() {
        return None;
    }

    Some(300u32.saturating_sub(gaps.min(60) as u32 * 3))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pinyin_forms_split_syllables_and_initials() {
        let (syllables, initials, alternatives) = pinyin_forms("微信").expect("pinyin");
        assert_eq!(syllables, "wei xin");
        assert_eq!(initials, "wx");
        // The heteronym table may still report rare readings; the base form
        // must stay exact.
        assert!(alternatives.len() <= 16);

        let (syllables, initials, alternatives) = pinyin_forms("网易云音乐").expect("pinyin");
        assert_eq!(syllables, "wang yi yun yin le");
        assert_eq!(initials, "wyyyl");
        assert!(
            alternatives
                .iter()
                .any(|variant| variant == "wang yi yun yin yue")
        );

        assert!(pinyin_forms("Firefox").is_none());
    }

    #[test]
    fn pinyin_and_initials_match_chinese_names() {
        let (syllables, initials, alternatives) = pinyin_forms("微信").expect("pinyin");
        for query in ["weixin", "wei xin", "wx"] {
            assert!(
                score_app(
                    query,
                    "微信",
                    Some(&syllables),
                    Some(&initials),
                    &alternatives
                )
                .is_some(),
                "query {query} should match"
            );
        }
        assert!(
            score_app(
                "wechat",
                "微信",
                Some(&syllables),
                Some(&initials),
                &alternatives
            )
            .is_none()
        );

        // Direct name matches outrank transliterations of other apps.
        let direct = score_app("weixin", "Weixin", None, None, &[]).expect("direct");
        let transliterated = score_app(
            "weixin",
            "微信",
            Some(&syllables),
            Some(&initials),
            &alternatives,
        )
        .expect("pinyin");
        assert!(direct > transliterated);

        // Heteronyms: 音乐 is "yinyue", not "yinle".
        let (syllables, initials, alternatives) = pinyin_forms("网易云音乐").expect("pinyin");
        assert!(
            score_app(
                "wangyiyunyinyue",
                "网易云音乐",
                Some(&syllables),
                Some(&initials),
                &alternatives
            )
            .is_some(),
            "heteronym reading should match"
        );
    }

    #[test]
    fn normalizes_case_and_spaces() {
        assert_eq!(normalize("  GNOME   Terminal "), "gnome terminal");
        assert_eq!(normalize("文件 管理器"), "文件 管理器");
    }

    #[test]
    fn exact_match_wins() {
        let exact = score("Firefox", "Firefox").unwrap();
        let prefix = score("fire", "Firefox").unwrap();
        assert!(exact > prefix);
        assert_eq!(exact, 1000);
    }

    #[test]
    fn prefix_beats_substring() {
        assert!(score("term", "Terminal").unwrap() > score("term", "XTerm Settings").unwrap());
    }

    #[test]
    fn matches_word_prefixes() {
        let score = score("settings", "GNOME Settings").unwrap();
        assert!(score > 400);
    }

    #[test]
    fn matches_acronyms() {
        assert!(score("gt", "GNOME Terminal").is_some());
        assert!(score("gt", "GNOME Terminal").unwrap() > 300);
    }

    #[test]
    fn matches_subsequences() {
        assert!(score("gntrm", "GNOME Terminal").is_some());
    }

    #[test]
    fn multi_word_queries_require_every_word() {
        assert!(score("gnome term", "GNOME Terminal").is_some());
        assert!(score("gnome zzz", "GNOME Terminal").is_none());
    }

    #[test]
    fn matches_cjk_substrings() {
        assert!(score("文件", "文件管理器").is_some());
        assert!(score("管理", "文件管理器").is_some());
        assert!(score("音乐", "文件管理器").is_none());
    }

    #[test]
    fn empty_query_never_matches() {
        assert!(score("", "Firefox").is_none());
        assert!(score("   ", "Firefox").is_none());
    }

    #[test]
    fn unrelated_query_does_not_match() {
        assert!(score("zzzz", "Firefox").is_none());
    }
}
