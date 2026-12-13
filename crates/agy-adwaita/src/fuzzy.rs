//! Lightweight zero-dependency fuzzy subsequence matcher with path/word-boundary bonuses
//! for `@file` mentions and `/` slash-command autocomplete.

use std::cmp::Ordering;

fn prepare_query_chars(query: &str) -> Vec<char> {
    query
        .trim()
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect()
}

fn score_candidate_prelowered(q: &[char], q_ascii: Option<&[u8]>, candidate: &str) -> Option<i32> {
    if q.is_empty() {
        return Some(0);
    }

    if let Some(qb) = q_ascii
        && candidate.is_ascii()
    {
        return score_ascii_bytes(qb, candidate.as_bytes());
    }

    score_unicode_chars(q, candidate)
}

fn score_ascii_bytes(q: &[u8], bytes: &[u8]) -> Option<i32> {
    let q_len = q.len();
    if bytes.len() < q_len {
        return None;
    }
    let last_slash = bytes.iter().rposition(|&b| b == b'/');
    let mut score: i32 = 0;
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut is_prefix = true;

    for (ci, &raw_b) in bytes.iter().enumerate() {
        let lower_b = raw_b.to_ascii_lowercase();
        if ci < q_len && lower_b != q[ci] {
            is_prefix = false;
        }
        if qi < q_len && lower_b == q[qi] {
            score += 10;

            if let Some(pm) = prev_match {
                if ci == pm + 1 {
                    score += 18;
                } else {
                    score -= ((ci - pm) as i32).min(8);
                }
            }

            let is_boundary = ci == 0
                || matches!(
                    bytes[ci - 1],
                    b'/' | b'\\' | b'_' | b'-' | b'.' | b' ' | b':'
                )
                || (raw_b.is_ascii_uppercase() && bytes[ci - 1].is_ascii_lowercase());
            if is_boundary {
                score += 16;
            }

            if last_slash.is_none_or(|slash_idx| ci > slash_idx) {
                score += 12;
            }

            prev_match = Some(ci);
            qi += 1;
        }
    }

    if qi == q_len {
        if bytes.len() == q_len && is_prefix {
            score += 120;
        } else if is_prefix {
            score += 60;
        }
        score -= (bytes.len() as i32 / 4).min(24);
        Some(score)
    } else {
        None
    }
}

fn score_unicode_chars(q: &[char], candidate: &str) -> Option<i32> {
    let q_len = q.len();
    let last_slash_byte = candidate.rfind('/');
    let mut score: i32 = 0;
    let mut qi = 0usize;
    let mut prev_match: Option<usize> = None;
    let mut prev_raw: Option<char> = None;
    let mut is_prefix = true;
    let mut char_len = 0usize;

    for (ci, (byte_idx, raw_ch)) in candidate.char_indices().enumerate() {
        char_len = ci + 1;
        let lower_ch = raw_ch.to_lowercase().next().unwrap_or(raw_ch);
        if ci < q_len && lower_ch != q[ci] {
            is_prefix = false;
        }
        if qi < q_len && lower_ch == q[qi] {
            score += 10;

            if let Some(pm) = prev_match {
                if ci == pm + 1 {
                    score += 18;
                } else {
                    score -= ((ci - pm) as i32).min(8);
                }
            }

            let is_boundary = prev_raw.is_none_or(|prev| {
                matches!(prev, '/' | '\\' | '_' | '-' | '.' | ' ' | ':')
                    || (raw_ch.is_uppercase() && prev.is_lowercase())
            });
            if is_boundary {
                score += 16;
            }

            if last_slash_byte.is_none_or(|slash_b| byte_idx > slash_b) {
                score += 12;
            }

            prev_match = Some(ci);
            qi += 1;
        }
        prev_raw = Some(raw_ch);
    }

    if qi == q_len {
        if char_len == q_len && is_prefix {
            score += 120;
        } else if is_prefix {
            score += 60;
        }
        score -= (char_len as i32 / 4).min(24);
        Some(score)
    } else {
        None
    }
}

/// Scores `candidate` against `query`. Returns `None` if `query` is not a case-insensitive
/// subsequence of `candidate`. Higher score means better match.
#[allow(dead_code)]
pub fn fuzzy_score(query: &str, candidate: &str) -> Option<i32> {
    let q = prepare_query_chars(query);
    let q_ascii_buf: Vec<u8> = if q.iter().all(char::is_ascii) {
        q.iter().map(|&c| c as u8).collect()
    } else {
        Vec::new()
    };
    let q_ascii = (!q_ascii_buf.is_empty()).then_some(q_ascii_buf.as_slice());
    score_candidate_prelowered(&q, q_ascii, candidate)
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
    if limit == 0 {
        return Vec::new();
    }
    let q = prepare_query_chars(query);
    if q.is_empty() {
        return items.iter().take(limit).collect();
    }
    let q_ascii_buf: Vec<u8> = if q.iter().all(char::is_ascii) {
        q.iter().map(|&c| c as u8).collect()
    } else {
        Vec::new()
    };
    let q_ascii = (!q_ascii_buf.is_empty()).then_some(q_ascii_buf.as_slice());

    let mut scored: Vec<(i32, usize, &'a T)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            score_candidate_prelowered(&q, q_ascii, key_fn(item)).map(|sc| (sc, idx, item))
        })
        .collect();

    let cmp = |a: &(i32, usize, &'a T), b: &(i32, usize, &'a T)| -> Ordering {
        b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1))
    };
    if scored.len() > limit {
        scored.select_nth_unstable_by(limit - 1, cmp);
        scored.truncate(limit);
    }
    scored.sort_unstable_by(cmp);
    scored.into_iter().map(|(_, _, it)| it).collect()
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

    #[test]
    fn scores_exact_prefix_unicode_and_ten_thousand_items_deterministically() {
        assert!(
            fuzzy_score("chat", "chat").unwrap() > fuzzy_score("chat", "chat_view").unwrap()
        );
        assert!(fuzzy_score("чаТ", "документ/чат_лог.md").is_some());

        let many: Vec<String> = (0..10_000)
            .map(|i| format!("src/module_{}/component_{i}.rs", i % 50))
            .collect();
        let top = rank_matches("comp9999", &many, |s| s.as_str(), 12);
        assert_eq!(
            top.first().map(|s| s.as_str()),
            Some("src/module_49/component_9999.rs")
        );
        assert!(top.len() <= 12);
    }
}
