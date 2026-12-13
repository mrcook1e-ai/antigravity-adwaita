use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

use super::inline::{ReferenceMap, extract_refs_from_parser};
use super::md_options;

const MAX_SMOOTH_CHARS_PER_FRAME: usize = 4096;
const SMOOTH_CHAR_SCAN_CAP: usize = MAX_SMOOTH_CHARS_PER_FRAME * 4 + 1;

/// Byte span of a top-level Markdown block within a slice, used for incremental streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopBlockSpan {
    pub start: usize,
    pub end: usize,
    pub is_code_block: bool,
    pub is_table: bool,
}

/// Metadata for an unclosed top-level fenced code block (` ``` ` or `~~~`) at column 0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct OpenFenceHeader {
    pub(super) fence_char: u8,
    pub(super) fence_len: usize,
    pub(super) body_rel_start: usize,
}

/// Splits `src` into top-level Markdown block byte ranges via `pulldown-cmark`, keeping
/// multi-paragraph `<details>...</details>` blocks grouped as a single top-level span.
pub fn split_top_level_blocks(src: &str) -> Vec<TopBlockSpan> {
    split_top_level_blocks_with_refs(src, None)
}

pub(super) fn split_top_level_blocks_with_refs(
    src: &str,
    refs_out: Option<&mut ReferenceMap>,
) -> Vec<TopBlockSpan> {
    let parser = Parser::new_ext(src, md_options());
    if let Some(out) = refs_out {
        extract_refs_from_parser(&parser, out);
    }

    let mut spans = Vec::new();
    let mut depth: usize = 0;
    let mut current_start: usize = 0;
    let mut current_is_code = false;
    let mut current_is_table = false;
    let mut details_depth: usize = 0;
    let mut details_start: usize = 0;

    for (event, range) in parser.into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 && details_depth == 0 {
                    current_start = range.start;
                    current_is_code = matches!(tag, Tag::CodeBlock(_));
                    current_is_table = matches!(tag, Tag::Table(_));
                }
                depth += 1;
            }
            Event::End(_) => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 && details_depth == 0 {
                        spans.push(TopBlockSpan {
                            start: current_start,
                            end: range.end,
                            is_code_block: current_is_code,
                            is_table: current_is_table,
                        });
                    }
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                let opens = count_details_tag(html.as_ref(), "<details");
                let closes = count_details_tag(html.as_ref(), "</details>");
                if opens > 0 || closes > 0 {
                    if details_depth == 0 && opens > 0 {
                        details_start = if depth == 0 {
                            range.start
                        } else {
                            current_start
                        };
                    }
                    details_depth = (details_depth + opens).saturating_sub(closes);
                    if details_depth == 0 && depth == 0 {
                        spans.push(TopBlockSpan {
                            start: details_start,
                            end: range.end,
                            is_code_block: false,
                            is_table: false,
                        });
                    }
                } else if depth == 0 && details_depth == 0 {
                    spans.push(TopBlockSpan {
                        start: range.start,
                        end: range.end,
                        is_code_block: false,
                        is_table: false,
                    });
                }
            }
            Event::Rule | Event::Text(_) if depth == 0 && details_depth == 0 => {
                spans.push(TopBlockSpan {
                    start: range.start,
                    end: range.end,
                    is_code_block: false,
                    is_table: false,
                });
            }
            _ => {}
        }
    }

    if details_depth > 0 {
        spans.push(TopBlockSpan {
            start: details_start,
            end: src.len(),
            is_code_block: false,
            is_table: false,
        });
    }

    spans
}

pub(super) fn count_details_tag(haystack: &str, needle: &str) -> usize {
    let h_bytes = haystack.as_bytes();
    let n_bytes = needle.as_bytes();
    if n_bytes.is_empty() || h_bytes.len() < n_bytes.len() {
        return 0;
    }
    let check_boundary = needle != "</details>";
    let mut count = 0usize;
    let mut pos = 0usize;
    while pos + n_bytes.len() <= h_bytes.len() {
        if h_bytes[pos..pos + n_bytes.len()].eq_ignore_ascii_case(n_bytes) {
            let after = pos + n_bytes.len();
            let valid = if !check_boundary {
                true
            } else {
                haystack[after..]
                    .chars()
                    .next()
                    .is_none_or(|c| c == '>' || c.is_ascii_whitespace())
            };
            if valid {
                count += 1;
            }
            pos = after;
        } else {
            pos += 1;
        }
    }
    count
}

/// Detects an unclosed top-level fenced code block header starting at byte 0 of `src`.
/// Returns `None` if indented, missing the header newline, or already containing a closing fence.
pub(super) fn detect_open_fenced_code(src: &str) -> Option<OpenFenceHeader> {
    let bytes = src.as_bytes();
    let first = *bytes.first()?;
    if first != b'`' && first != b'~' {
        return None;
    }
    let fence_len = bytes.iter().take_while(|&&b| b == first).count();
    if fence_len < 3 {
        return None;
    }
    let nl_pos = bytes[fence_len..].iter().position(|&b| b == b'\n')? + fence_len;
    let info_slice = &src[fence_len..nl_pos];
    if first == b'`' && info_slice.contains('`') {
        return None;
    }
    let body_rel_start = nl_pos + 1;
    let body = &src[body_rel_start..];
    if body.contains('\r') || has_potential_closing_fence(body, first, fence_len) {
        return None;
    }
    Some(OpenFenceHeader {
        fence_char: first,
        fence_len,
        body_rel_start,
    })
}

/// Returns `true` if any line in `slice` could be a CommonMark closing code fence for
/// `(fence_char, fence_len)`.
pub(super) fn has_potential_closing_fence(slice: &str, fence_char: u8, fence_len: usize) -> bool {
    for line in slice.split('\n') {
        let bytes = line.as_bytes();
        let mut spaces = 0usize;
        while spaces < 3 && bytes.get(spaces) == Some(&b' ') {
            spaces += 1;
        }
        let rest = &bytes[spaces..];
        let count = rest.iter().take_while(|&&b| b == fence_char).count();
        if count >= fence_len
            && rest[count..]
                .iter()
                .all(|b| matches!(b, b' ' | b'\t' | b'\r'))
        {
            return true;
        }
    }
    false
}

/// Computes how many leading blocks in `blocks` are safe to permanently commit during streaming.
///
/// A GFM table is never committed while the immediately following trailing text still sits on
/// the next line without a blank-line separator (`\n\n`), because a partial next row (e.g.
/// before its first `|` arrives) can temporarily parse as a trailing paragraph and otherwise
/// split the table into a frozen 1-row table plus raw pipe text.
pub fn streaming_commit_count(
    tail_slice: &str,
    blocks: &[TopBlockSpan],
    finished: bool,
) -> usize {
    if finished {
        return blocks.len();
    }
    let mut commit = blocks.len().saturating_sub(1);
    while commit > 0 && blocks[commit - 1].is_table {
        let after_table = tail_slice.get(blocks[commit - 1].end..).unwrap_or("");
        let has_blank_line = after_table.contains("\n\n") || after_table.contains("\r\n\r\n");
        let has_completed_following_block = commit + 1 < blocks.len();
        if has_blank_line || has_completed_following_block {
            break;
        }
        commit -= 1;
    }
    commit
}

/// Extracts `(info_string, code_body)` if `block_src` parses as a single top-level code block.
pub fn parse_single_code_block(block_src: &str) -> Option<(String, String)> {
    let mut info: Option<String> = None;
    let mut code = String::new();
    for event in Parser::new_ext(block_src, md_options()) {
        match event {
            Event::Start(Tag::CodeBlock(kind)) if info.is_none() => {
                info = Some(match kind {
                    CodeBlockKind::Fenced(s) => s.into_string(),
                    CodeBlockKind::Indented => String::new(),
                });
            }
            Event::Text(t) if info.is_some() => code.push_str(&t),
            Event::End(TagEnd::CodeBlock) => return info.map(|i| (i, code)),
            _ => {}
        }
    }
    info.map(|i| (i, code))
}

fn next_smooth_end(rem: &str) -> usize {
    if rem.is_empty() {
        return 0;
    }

    let char_count = rem.chars().take(SMOOTH_CHAR_SCAN_CAP).count();
    let target_chars = match char_count {
        0..=24 => 3,
        25..=120 => (char_count / 7).max(4),
        121..=400 => (char_count / 5).max(18),
        _ => (char_count / 4).clamp(80, MAX_SMOOTH_CHARS_PER_FRAME),
    };

    if char_count < SMOOTH_CHAR_SCAN_CAP && target_chars >= char_count {
        return rem.len();
    }

    let mut iter = rem.char_indices().peekable();
    let mut last_char = '\0';
    let mut byte_end = rem.len();

    for _ in 0..target_chars {
        if let Some((_, ch)) = iter.next() {
            last_char = ch;
        }
    }

    if let Some(&(next_idx, next_ch)) = iter.peek() {
        byte_end = next_idx;
        // Avoid splitting `**`, `~~`, or ``` mid-delimiter across frames
        if (last_char == '*' && next_ch == '*') || (last_char == '~' && next_ch == '~') {
            iter.next();
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(rem.len());
        } else if last_char == '`' && next_ch == '`' {
            while let Some(&(_, ch)) = iter.peek() {
                if ch != '`' {
                    break;
                }
                iter.next();
            }
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(rem.len());
        }
    }

    byte_end
}

/// Zero-copy smooth prefix advance from `pending[*offset..]`, avoiding O(M²) `drain` shifts.
pub(super) fn take_smooth_slice<'a>(pending: &'a str, offset: &mut usize) -> &'a str {
    let rem = pending.get(*offset..).unwrap_or("");
    let rel_end = next_smooth_end(rem);
    if rel_end == 0 {
        return "";
    }
    let start = *offset;
    let end = start + rel_end;
    *offset = end;
    &pending[start..end]
}

/// Pops an adaptive smooth chunk from `pending` for ~60 FPS streaming.
///
/// Small tails drain gently (~3 chars/frame) while large bursts accelerate proportionally
/// so the display never falls noticeably behind fast models. Avoids splitting `**` or `` ``` ``
/// syntax delimiters mid-frame to prevent Markdown flicker.
#[allow(dead_code)]
pub fn take_smooth_prefix(pending: &mut String) -> String {
    let byte_end = next_smooth_end(pending);
    if byte_end == 0 {
        return String::new();
    }
    if byte_end >= pending.len() {
        return std::mem::take(pending);
    }
    pending.drain(..byte_end).collect()
}

#[cfg(test)]
mod tests {
    use super::{
        parse_single_code_block, split_top_level_blocks, streaming_commit_count, take_smooth_prefix,
    };

    #[test]
    fn streaming_table_never_commits_prematurely_mid_row() {
        let full = "Введение:\n\n\
Сценарий | `raw` | Сейчас (`raw * 0.1`) | Реальность\n\
--- | ---: | ---: | ---\n\
Закрыл шторы | 6 | `0.6 lux` | ~5–10 люкс\n\
Включил свет | 200 | `20.0 lux` | ~200–300 люкс\n\
Фонарик | 1200 | `120.0 lux` | ~1200 люкс\n\n\
Готово.";

        let mut committed = 0usize;
        let mut committed_table_slices: Vec<String> = Vec::new();

        for (byte_end, _) in full.char_indices().skip(1) {
            let partial = &full[..byte_end];
            let tail = &partial[committed..];
            let blocks = split_top_level_blocks(tail);
            if blocks.is_empty() {
                continue;
            }
            let cc = streaming_commit_count(tail, &blocks, false);
            if cc > 0 {
                for b in &blocks[..cc] {
                    if b.is_table {
                        committed_table_slices.push(tail[b.start..b.end].to_string());
                    }
                }
                committed += blocks[cc - 1].end;
            }
        }

        // Final flush
        let tail = &full[committed..];
        let blocks = split_top_level_blocks(tail);
        for b in &blocks {
            if b.is_table {
                committed_table_slices.push(tail[b.start..b.end].to_string());
            }
        }

        assert_eq!(
            committed_table_slices.len(),
            1,
            "table must commit as one complete block, got: {committed_table_slices:?}"
        );
        assert!(committed_table_slices[0].contains("Закрыл шторы"));
        assert!(committed_table_slices[0].contains("Включил свет"));
        assert!(committed_table_slices[0].contains("Фонарик"));

        // Also verify leading-pipe tables streamed character-by-character without blank lines
        let piped = "| Сценарий | `raw` | Сейчас (`raw * 0.1`) | Реальность |\n\
| --- | ---: | ---: | --- |\n\
| Закрыл шторы | 6 | `0.6 lux` | ~5–10 люкс (полумрак за шторами; `0.6` — это лунная ночь) |\n\
| Включил свет | 200 | `20.0 lux` | ~200–300 люкс |\n\
| Фонарик | 1200 | `120.0 lux` | ~1200 люкс |\n\
Итог без пустой строки.";

        let mut committed2 = 0usize;
        let mut table_count2 = 0usize;
        let mut table_src2 = String::new();
        for (byte_end, _) in piped.char_indices().skip(1) {
            let partial = &piped[..byte_end];
            let tail = &partial[committed2..];
            let blocks = split_top_level_blocks(tail);
            if blocks.is_empty() {
                continue;
            }
            let cc = streaming_commit_count(tail, &blocks, false);
            if cc > 0 {
                for b in &blocks[..cc] {
                    if b.is_table {
                        table_count2 += 1;
                        table_src2.push_str(&tail[b.start..b.end]);
                    }
                }
                committed2 += blocks[cc - 1].end;
            }
        }
        let tail = &piped[committed2..];
        for b in split_top_level_blocks(tail) {
            if b.is_table {
                table_count2 += 1;
                table_src2.push_str(&tail[b.start..b.end]);
            }
        }
        assert_eq!(table_count2, 1);
        assert!(table_src2.contains("Закрыл шторы"));
        assert!(table_src2.contains("Включил свет"));
        assert!(table_src2.contains("Фонарик"));
    }

    #[test]
    fn splits_top_level_blocks_with_utf8_and_unclosed_code_fence() {
        let md = "Привет мир!\n\n```rust\nfn main() {\n    println!(\"ок\");";
        let spans = split_top_level_blocks(md);
        assert_eq!(spans.len(), 2);
        assert!(!spans[0].is_code_block);
        assert!(spans[1].is_code_block);
        assert!(md.is_char_boundary(spans[0].end));

        let code_slice = &md[spans[1].start..spans[1].end];
        let (info, body) = parse_single_code_block(code_slice).expect("unclosed fence parses");
        assert_eq!(info, "rust");
        assert!(body.contains("println!(\"ок\");"));
    }

    #[test]
    fn streaming_code_fence_info_evolves_cleanly() {
        for partial in ["```", "```r", "```rust\nlet x = 1;", "```rust\nlet x = 1;\n```"] {
            let spans = split_top_level_blocks(partial);
            assert_eq!(spans.len(), 1);
            assert!(spans[0].is_code_block);
            let parsed = parse_single_code_block(partial);
            assert!(parsed.is_some());
        }
    }

    #[test]
    fn smooth_pacer_drains_utf8_cleanly_and_avoids_splitting_markdown_delimiters() {
        // Short buffer (<=24 chars -> target 3 chars) where char 3 splits `**`: must emit `ab**` together
        let mut short = "ab**жирный**".to_string();
        let first = take_smooth_prefix(&mut short);
        assert_eq!(first, "ab**");

        // Full UTF-8 string with Cyrillic, emoji, and fenced code block reassembles losslessly
        let original = "ab**жирный** 🚀 и ```rust\nfn x() {}\n```";
        let mut buf = original.to_string();
        let mut reassembled = String::new();
        while !buf.is_empty() {
            let piece = take_smooth_prefix(&mut buf);
            assert!(!piece.is_empty());
            reassembled.push_str(&piece);
        }
        assert_eq!(reassembled, original);

        // Large burst drains faster proportionally so UI never lags behind fast models
        let mut huge = "а".repeat(600);
        let burst_step = take_smooth_prefix(&mut huge);
        assert!(burst_step.chars().count() >= 100);
    }

    #[test]
    fn details_with_blank_lines_groups_into_single_top_level_span() {
        let md = "Введение.\n\n<details>\n<summary>Лог сборки</summary>\n\nПервый абзац.\n\n```rust\nfn x() {}\n```\n\n</details>\n\nИтог.";
        let spans = split_top_level_blocks(md);
        assert_eq!(spans.len(), 3, "expected Intro + Details + Outro, got {spans:?}");
        let details_slice = &md[spans[1].start..spans[1].end];
        assert!(details_slice.contains("<details>"));
        assert!(details_slice.contains("Первый абзац."));
        assert!(details_slice.contains("fn x() {}"));
        assert!(details_slice.contains("</details>"));
    }

    #[test]
    fn unclosed_details_during_streaming_is_never_committed_early() {
        let partial = "Введение.\n\n<details>\n<summary>Секция</summary>\n\nПервый абзац.\n\nВторой абзац.";
        let spans = split_top_level_blocks(partial);
        assert_eq!(spans.len(), 2);
        let commit = streaming_commit_count(partial, &spans, false);
        assert_eq!(commit, 1, "only intro should commit while <details> is open");
    }

    #[test]
    fn cursor_smooth_slice_matches_drain_pacer_and_handles_large_bursts_quickly() {
        let original = "Привет **мир** ~~тест~~ ```rust\nfn main() {}\n``` 🚀 ".repeat(1500);
        let mut cursor_out = String::with_capacity(original.len());
        let mut offset = 0usize;
        let t0 = std::time::Instant::now();
        while offset < original.len() {
            let piece = super::take_smooth_slice(&original, &mut offset);
            assert!(!piece.is_empty());
            cursor_out.push_str(piece);
        }
        let elapsed = t0.elapsed();
        assert_eq!(cursor_out, original);
        assert!(
            elapsed.as_millis() < 200,
            "100KB smooth slice drain took {elapsed:?}"
        );
    }

    #[test]
    fn detects_open_fenced_code_and_closing_fences_accurately() {
        assert!(super::detect_open_fenced_code("```rust").is_none());
        let h = super::detect_open_fenced_code("```rust\nlet a = 1;\n").expect("open fence");
        assert_eq!(h.fence_char, b'`');
        assert_eq!(h.fence_len, 3);
        assert!(!super::has_potential_closing_fence("    ```\nlet x = 2;", b'`', 3));
        assert!(!super::has_potential_closing_fence("```nested_info\n", b'`', 3));
        assert!(super::has_potential_closing_fence("  ```   \n", b'`', 3));
        assert!(super::has_potential_closing_fence("````", b'`', 3));
        assert!(super::detect_open_fenced_code("```rust\nlet x = 1;\n```").is_none());
    }
}
