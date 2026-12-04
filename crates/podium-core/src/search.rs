//! Name matching for the search field.
//!
//! The score ladder mirrors what a launcher user expects: an exact name wins,
//! then a prefix, then a word prefix, then an acronym, then a subsequence, and
//! finally a plain substring. Pinyin transliteration is a follow-up; the API is
//! shaped so it can be added without changing callers.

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
