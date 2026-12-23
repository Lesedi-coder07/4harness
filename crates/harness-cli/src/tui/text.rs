//! Styled text: sanitising, width-aware wrapping and a small Markdown renderer.

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

pub const RESET: &str = "\x1b[0m";
pub const PLAIN: &str = "";
pub const BOLD: &str = "\x1b[1m";
pub const DIM: &str = "\x1b[2m";
pub const ITALIC: &str = "\x1b[2;3m";
/// Hi-vis lime, darkened where it is text so it stays legible on light themes.
pub const ACCENT: &str = "\x1b[38;5;106m";
pub const ACCENT_BOLD: &str = "\x1b[1;38;5;106m";
pub const FILL: &str = "\x1b[1;38;5;16;48;5;191m";
pub const FILL_WARN: &str = "\x1b[1;38;5;16;48;5;214m";
pub const STRIP: &str = "\x1b[38;5;253;48;5;237m";
pub const STRIP_DIM: &str = "\x1b[38;5;248;48;5;237m";
pub const CODE: &str = "\x1b[38;5;110m";
pub const GREEN: &str = "\x1b[32m";
pub const YELLOW: &str = "\x1b[33m";
pub const RED: &str = "\x1b[31m";

/// A run of text sharing one ANSI style.
pub type Span = (String, &'static str);

pub fn span(text: impl Into<String>, style: &'static str) -> Span {
    (text.into(), style)
}

/// Strip control characters so model or tool output can never drive the terminal.
pub fn sanitize(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push_str("    "),
            c if c.is_control() => {}
            // Bidirectional overrides can visually disguise a command.
            '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {}
            c => out.push(c),
        }
    }
    out
}

pub fn width(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

fn char_width(c: char) -> usize {
    UnicodeWidthChar::width(c).unwrap_or(0)
}

/// Cut `s` to at most `max` columns, marking truncation with an ellipsis.
pub fn truncate(s: &str, max: usize) -> String {
    if width(s) <= max {
        return s.to_string();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        if used + char_width(c) + 1 > max {
            break;
        }
        used += char_width(c);
        out.push(c);
    }
    if max > 0 {
        out.push('…');
    }
    out
}

/// Render spans as one ANSI string (no wrapping).
pub fn paint(spans: &[Span]) -> String {
    let mut out = String::new();
    for (text, style) in spans {
        if style.is_empty() {
            out.push_str(text);
        } else {
            out.push_str(style);
            out.push_str(text);
            out.push_str(RESET);
        }
    }
    out
}

/// Word-wrap spans to `max` columns. The first row starts with `first`,
/// every following row with `rest`.
pub fn wrap(spans: &[Span], max: usize, first: &[Span], rest: &[Span]) -> Vec<String> {
    let chars: Vec<(char, &'static str)> = spans
        .iter()
        .flat_map(|(t, s)| t.chars().map(move |c| (c, *s)))
        .collect();
    let mut rows = Vec::new();
    let mut start = 0;
    loop {
        let prefix = if rows.is_empty() { first } else { rest };
        let used: usize = prefix.iter().map(|(t, _)| width(t)).sum();
        let room = max.saturating_sub(used).max(1);

        let mut end = start;
        let mut cols = 0;
        while end < chars.len() && cols + char_width(chars[end].0) <= room {
            cols += char_width(chars[end].0);
            end += 1;
        }
        let mut next = end;
        if end < chars.len() {
            // Prefer breaking at the last space on this row.
            if let Some(space) = (start + 1..=end).rev().find(|&i| chars[i].0 == ' ') {
                end = space;
                next = space + 1;
            } else if end == start {
                end = start + 1;
                next = end;
            }
        }

        let mut row = prefix.to_vec();
        for &(c, style) in &chars[start..end] {
            match row.last_mut() {
                Some((text, s)) if *s == style => text.push(c),
                _ => row.push((c.to_string(), style)),
            }
        }
        rows.push(paint(&row));
        start = next;
        if start >= chars.len() {
            return rows;
        }
    }
}

/// Line-at-a-time Markdown renderer, so streamed output can be committed as it arrives.
#[derive(Default)]
pub struct Markdown {
    in_code: bool,
}

impl Markdown {
    pub fn line(&mut self, raw: &str, max: usize, first: &[Span], rest: &[Span]) -> Vec<String> {
        let line = sanitize(raw);
        let trimmed = line.trim_start();
        let indent = line.len() - trimmed.len();

        if let Some(lang) = trimmed.strip_prefix("```") {
            self.in_code = !self.in_code;
            let label = if self.in_code {
                format!("┄┄ {lang}")
            } else {
                "┄┄".to_string()
            };
            return wrap(&[span(label, DIM)], max, first, rest);
        }
        if self.in_code {
            let mut f = first.to_vec();
            f.push(span("  ", PLAIN));
            let mut r = rest.to_vec();
            r.push(span("  ", PLAIN));
            return wrap(&[span(line, CODE)], max, &f, &r);
        }

        let hashes = trimmed.chars().take_while(|&c| c == '#').count();
        if (1..=6).contains(&hashes) && trimmed[hashes..].starts_with(' ') {
            let title = trimmed[hashes..].trim().replace("**", "");
            return wrap(&[span(title, ACCENT_BOLD)], max, first, rest);
        }

        let mut f = first.to_vec();
        let mut r = rest.to_vec();
        let body = if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            f.push(span(format!("{}▪ ", " ".repeat(indent)), ACCENT));
            r.push(span(" ".repeat(indent + 2), PLAIN));
            item
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            f.push(span("▎ ", DIM));
            r.push(span("▎ ", DIM));
            quote
        } else {
            f.push(span(" ".repeat(indent), PLAIN));
            r.push(span(" ".repeat(indent), PLAIN));
            trimmed
        };
        wrap(&inline(body), max, &f, &r)
    }
}

/// Inline `code` and **bold**.
fn inline(text: &str) -> Vec<Span> {
    let mut spans = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let next = [("`", CODE), ("**", BOLD)]
            .iter()
            .filter_map(|&(mark, style)| {
                let open = rest.find(mark)?;
                let close = rest[open + mark.len()..].find(mark)?;
                (close > 0).then_some((open, close, mark, style))
            })
            .min_by_key(|m| m.0);
        let Some((open, close, mark, style)) = next else {
            spans.push(span(rest, PLAIN));
            break;
        };
        if open > 0 {
            spans.push(span(&rest[..open], PLAIN));
        }
        let from = open + mark.len();
        spans.push(span(&rest[from..from + close], style));
        rest = &rest[from + close + mark.len()..];
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_strips_escape_sequences() {
        assert_eq!(sanitize("a\x1b]52;c;x\x07b\r\u{202e}c"), "a]52;c;xbc");
    }

    #[test]
    fn wrap_breaks_on_words_and_long_tokens() {
        let rows = wrap(&[span("hello world abcdefghij", PLAIN)], 8, &[], &[]);
        assert_eq!(rows, ["hello", "world", "abcdefgh", "ij"]);
        assert_eq!(wrap(&[], 8, &[], &[]), [""]);
    }

    #[test]
    fn inline_markup_is_removed_and_unmatched_marks_kept() {
        let plain: String = inline("a **b** `c` 2 ** 3")
            .iter()
            .map(|s| s.0.as_str())
            .collect();
        assert_eq!(plain, "a b c 2 ** 3");
    }
}
