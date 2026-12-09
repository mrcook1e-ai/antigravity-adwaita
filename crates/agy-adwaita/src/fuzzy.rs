//! Lightweight zero-dependency fuzzy subsequence matcher with path/word-boundary bonuses
//! for `@file` mentions and `/` slash-command autocomplete.

/// Scores `candidate` against `query`. Returns `None` if `query` is not a case-insensitive
/// subsequence of `candidate`. Higher score means better match.
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q: Vec<char> = query
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if q.is_empty() {
        return Some(0);
    }

    let c_chars: Vec<char> = candidate.chars().collect();
    let c_lower: Vec<char> = c_chars
        .iter()
        .map(|ch| ch.to_lowercase().next().unwrap_or(*ch))
        .collect();

    let last_slash = c_chars.iter().rposition(|&c| c == '/');
    let mut score: i32 = 0;
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;

    for (ci, &ch) in c_lower.iter().enumerate() {
        if qi < q.len() && ch == q[qi] {
            score += 10;

            // Consecutive match bonus
            if let Some(pm) = prev_match {
                if ci == pm + 1 {
                    score += 18;
                } else {
                    score -= ((ci - pm) as i32).min(8);
                }
            }

            // Start-of-string or word/path boundary bonus
            let is_boundary = ci == 0
                || matches!(
                    c_chars[ci - 1],
                    '/' | '\\' | '_' | '-' | '.' | ' ' | ':'
                )
                || (c_chars[ci].is_uppercase() && c_chars[ci - 1].is_lowercase());
            if is_boundary {
                score += 16;
            }

            // Strong bonus when matching inside the filename portion of a path
            if last_slash.is_none_or(|slash_idx| ci > slash_idx) {
                score += 12;
            }

            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q.len() {
        // Exact prefix match gets top priority
        let q_str: String = q.iter().collect();
        let c_str: String = c_lower.iter().collect();
        if c_str == q_str {
            score += 120;
        } else if c_str.starts_with(&q_str) {
            score += 60;
        }
        // Prefer slightly shorter candidates on ties
        score -= (c_chars.len() as i32 / 4).min(24);
        Some(score)
    } else {
        None
    }
}

/// Filters and ranks `items` by fuzzy score against `query`, returning up to `limit` items.
pub fn rank_matches<'a, T, F>(
    query: &str,
    items: &'a [T],
    key_fn: F,
    limit: usize,
) -> Vec<&'a T>
where
    F: Fn(&T) -> &str,
{
    if query.trim().is_empty() {
        return items.iter().take(limit).collect();
    }
    let mut scored: Vec<(i32, usize, &'a T)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| fuzzy_score(query, key_fn(item)).map(|sc| (sc, idx, item)))
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.into_iter().take(limit).map(|(_, _, it)| it).collect()
}

#[cfg(test)]
mod tests {
    use super::{fuzzy_score, rank_matches};

    #[test]
    fn prefers_filename_and_boundary_matches() {
        let files = vec![
            "crates/agy-adwaita/src/state.rs",
            "crates/agy-adwaita/src/ui/composer.rs",
            "crates/agy-adwaita/src/ui/chat_view.rs",
            "docs/ACP_PROTOCOL_MAP.md",
        ];
        let ranked = rank_matches("comp", &files, |s| s, 5);
        assert_eq!(ranked.first().copied(), Some(&"crates/agy-adwaita/src/ui/composer.rs"));

        let ranked_cv = rank_matches("cv", &files, |s| s, 5);
        assert_eq!(ranked_cv.first().copied(), Some(&"crates/agy-adwaita/src/ui/chat_view.rs"));
    }

    #[test]
    fn returns_none_when_subsequence_missing() {
        assert!(fuzzy_score("xyz", "crates/agy-adwaita/src/main.rs").is_none());
        assert!(fuzzy_score("", "anything").is_some());
    }
}
