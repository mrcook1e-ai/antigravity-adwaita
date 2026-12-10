use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag, TagEnd};

use super::md_options;

/// Byte span of a top-level Markdown block within a slice, used for incremental streaming.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TopBlockSpan {
    pub start: usize,
    pub end: usize,
    pub is_code_block: bool,
}

/// Splits `src` into top-level Markdown block byte ranges via `pulldown-cmark`.
pub fn split_top_level_blocks(src: &str) -> Vec<TopBlockSpan> {
    let mut spans = Vec::new();
    let mut depth: usize = 0;
    let mut current_start: usize = 0;
    let mut current_is_code = false;

    for (event, range) in Parser::new_ext(src, md_options()).into_offset_iter() {
        match event {
            Event::Start(tag) => {
                if depth == 0 {
                    current_start = range.start;
                    current_is_code = matches!(tag, Tag::CodeBlock(_));
                }
                depth += 1;
            }
            Event::End(_) => {
                if depth > 0 {
                    depth -= 1;
                    if depth == 0 {
                        spans.push(TopBlockSpan {
                            start: current_start,
                            end: range.end,
                            is_code_block: current_is_code,
                        });
                    }
                }
            }
            Event::Rule | Event::Html(_) | Event::InlineHtml(_) | Event::Text(_) if depth == 0 => {
                spans.push(TopBlockSpan {
                    start: range.start,
                    end: range.end,
                    is_code_block: false,
                });
            }
            _ => {}
        }
    }

    spans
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

/// Pops an adaptive smooth chunk from `pending` for ~60 FPS streaming.
///
/// Small tails drain gently (~3 chars/frame) while large bursts accelerate proportionally
/// so the display never falls noticeably behind fast models. Avoids splitting `**` or `` ``` ``
/// syntax delimiters mid-frame to prevent Markdown flicker.
pub fn take_smooth_prefix(pending: &mut String) -> String {
    if pending.is_empty() {
        return String::new();
    }

    let char_count = pending.chars().count();
    let target_chars = match char_count {
        0..=24 => 3,
        25..=120 => (char_count / 7).max(4),
        121..=400 => (char_count / 5).max(18),
        _ => (char_count / 4).max(80),
    };

    if target_chars >= char_count {
        return std::mem::take(pending);
    }

    let mut iter = pending.char_indices().peekable();
    let mut last_char = '\0';
    let mut byte_end = pending.len();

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
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(pending.len());
        } else if last_char == '`' && next_ch == '`' {
            while let Some(&(_, ch)) = iter.peek() {
                if ch != '`' {
                    break;
                }
                iter.next();
            }
            byte_end = iter.peek().map(|&(i, _)| i).unwrap_or(pending.len());
        }
    }

    pending.drain(..byte_end).collect()
}

#[cfg(test)]
mod tests {
    use super::{parse_single_code_block, split_top_level_blocks, take_smooth_prefix};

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
}
