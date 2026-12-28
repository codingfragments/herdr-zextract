//! URL pattern: `(https?|ftp|file|git|ssh)://...` style URIs.
//! Captures `{url}`, `{scheme}`, `{host}` for action templates.
//!
//! # Multi-line URLs
//!
//! A long URL that the terminal soft-wrapped across two or more lines
//! is re-joined into a single match. A URL match continues onto the
//! following line(s) when all of these hold:
//!
//! - the match reaches the end of its line (ignoring trailing
//!   whitespace and box-frame bars) **and** no trailing punctuation
//!   was trimmed — a trimmed `.`/`,`/… means the sentence (and with
//!   it the URL) ended there;
//! - the next line, after leading spaces/tabs (and, for URLs wrapped
//!   inside a box-framed block, one leading frame bar plus padding),
//!   starts with a run of URL characters that contains at least one
//!   *structural* URL character (`/ . _ ~ = & ? # % + @`);
//! - that run does not itself start a new URL (`://`).
//!
//! The structural-character gate keeps prose from being glued onto a
//! URL (`…example.com` + `Also see the FAQ`), at the cost of missing
//! bare-word continuations (`…/docs` + `index`) — precision over
//! recall. Continuation lines may be indented with spaces or tabs,
//! arbitrarily deep (indented / fenced-block content).

use std::collections::HashMap;
use std::sync::OnceLock;

use regex_lite::Regex;

use super::block::BARS;
use super::trim_trailing_punct;
use super::{Match, MatchType};

fn url_regex() -> &'static Regex {
    static URL_RE: OnceLock<Regex> = OnceLock::new();
    URL_RE.get_or_init(|| {
        Regex::new(r"(?i)\b(?:https?|ftp|file|git|ssh)://[^\s<>'`\[\](){}]+")
            .expect("url regex compiles")
    })
}

/// Characters a URL match may contain (mirrors the regex's negated
/// class: everything except whitespace and the bracket/quote family).
fn is_url_char(c: char) -> bool {
    !c.is_whitespace()
        && !matches!(
            c,
            '<' | '>' | '\'' | '`' | '[' | ']' | '(' | ')' | '{' | '}'
        )
}

/// Structural URL characters — seeing one in a continuation token
/// makes it plausible the token is the rest of a wrapped URL rather
/// than an English word. `-` is deliberately excluded: hyphens are as
/// common in prose ("well-known") as in URLs, and hyphenated
/// continuations almost always carry a `.` or `/` alongside.
fn has_url_structure(c: char) -> bool {
    matches!(
        c,
        '/' | '.' | '_' | '~' | '=' | '&' | '?' | '#' | '%' | '+' | '@'
    )
}

/// Drop any box-frame bar glyphs a URL match absorbed at its right
/// edge (`│https://x│` — the bar is not in the regex's excluded
/// class). Frame bars never belong in a URL.
fn strip_trailing_bars(s: &str) -> &str {
    s.trim_end_matches(|c| BARS.contains(&c))
}

/// Does a URL match ending at byte `me` sit at the end of its line?
/// Trailing whitespace and a trailing box-frame bar (a URL wrapped
/// inside a frame, ending at the right edge) both count.
fn ends_line_like(line: &str, me: usize) -> bool {
    line[me..]
        .chars()
        .all(|c| c.is_whitespace() || BARS.contains(&c))
}

/// Strip the leading whitespace (spaces or tabs) — and, when the line
/// opens with a box-frame bar, the bar plus its padding — from a
/// possible continuation line.
fn strip_continuation_indent(line: &str) -> &str {
    let s = line.trim_start_matches([' ', '\t']);
    match s.chars().next() {
        Some(bar) if BARS.contains(&bar) => s[bar.len_utf8()..].trim_start_matches([' ', '\t']),
        _ => s,
    }
}

pub fn extract(text: &str) -> Vec<Match> {
    let re = url_regex();
    let lines: Vec<&str> = text.lines().collect();

    // Byte offset of lines[idx] within `text`.
    let mut offsets = Vec::with_capacity(lines.len());
    let mut acc = 0usize;
    for line in &lines {
        offsets.push(acc);
        acc += line.len() + 1; // +1 for the '\n' we split on
    }

    let mut out = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let line = lines[i];
        let line_start = offsets[i];
        let on_line: Vec<(usize, usize)> =
            re.find_iter(line).map(|m| (m.start(), m.end())).collect();

        // The last match of the line may continue onto the following
        // line(s) when it runs to end-of-line with no punctuation
        // trimmed off.
        let mut fold: Option<(String, usize, usize)> = None; // (joined url, span end, last line)
        if let Some(&(ms, me)) = on_line.last() {
            let stripped = strip_trailing_bars(&line[ms..me]);
            if ends_line_like(line, me)
                && !stripped.is_empty()
                && trim_trailing_punct(stripped).len() == stripped.len()
            {
                fold = fold_continuations(&lines, &offsets, i, ms, stripped);
            }
        }
        // Continuation lines folded into the URL are consumed: their
        // (scheme-less) fragments must not resurface as matches.
        let skip_to = fold.as_ref().map_or(i, |&(_, _, last)| last);

        for (idx, &(ms, me)) in on_line.iter().enumerate() {
            let stripped = strip_trailing_bars(&line[ms..me]);
            let folded = idx + 1 == on_line.len();
            let (raw, context, span) = if folded {
                match &fold {
                    Some((joined, span_end, last)) => (
                        trim_trailing_punct(joined).to_string(),
                        lines[i..=*last].join("\n"),
                        (line_start + ms, *span_end),
                    ),
                    None => (
                        trim_trailing_punct(stripped).to_string(),
                        line.to_string(),
                        (line_start + ms, line_start + ms + stripped.len()),
                    ),
                }
            } else {
                (
                    trim_trailing_punct(stripped).to_string(),
                    line.to_string(),
                    (line_start + ms, line_start + ms + stripped.len()),
                )
            };
            if raw.is_empty() {
                continue;
            }

            let mut fields = HashMap::new();
            fields.insert("url".to_string(), raw.clone());
            if let Some(scheme_end) = raw.find("://") {
                fields.insert("scheme".to_string(), raw[..scheme_end].to_string());
                let after = &raw[scheme_end + 3..];
                let host_end = after.find(['/', '?', '#']).unwrap_or(after.len());
                fields.insert("host".to_string(), after[..host_end].to_string());
            }
            out.push(Match {
                ty: MatchType::Url,
                display: raw.clone(),
                raw,
                context,
                span,
                fields,
            });
        }
        i = skip_to + 1;
    }
    out
}

/// Fold continuation lines after `start_line` into a URL whose match
/// on `lines[start_line]` starts at `match_start` and is `first`.
/// Returns `(joined url, span end in text, last folded line index)`,
/// or `None` when the URL did not continue.
fn fold_continuations(
    lines: &[&str],
    offsets: &[usize],
    start_line: usize,
    match_start: usize,
    first: &str,
) -> Option<(String, usize, usize)> {
    let mut joined = first.to_string();
    let mut span_end = offsets[start_line] + match_start + first.len();
    let mut last_folded = start_line;
    let mut j = start_line + 1;
    while j < lines.len() {
        let cont_line = lines[j];
        let cont = strip_continuation_indent(cont_line);
        if cont.is_empty() {
            break;
        }
        let token_end = cont
            .char_indices()
            .find(|(_, c)| !is_url_char(*c))
            .map(|(idx, _)| idx)
            .unwrap_or(cont.len());
        let token = &cont[..token_end];
        // A token that starts its own URL ends this one; so does
        // prose (a token without any structural URL character).
        if token.contains("://") || !token.chars().any(has_url_structure) {
            break;
        }
        let cont_start = cont_line.len() - cont.len();
        joined.push_str(token);
        span_end = offsets[j] + cont_start + token_end;
        last_folded = j;
        // Fold the next line only while this token ran to the end of
        // its line — otherwise the URL finished mid-line.
        if cont_start + token_end < cont_line.trim_end().len() {
            break;
        }
        j += 1;
    }
    if last_folded > start_line {
        Some((joined, span_end, last_folded))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_basic_https_url() {
        let m = extract("see https://example.com/foo for details");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/foo");
        assert_eq!(m[0].fields["scheme"], "https");
        assert_eq!(m[0].fields["host"], "example.com");
    }

    #[test]
    fn trims_trailing_punctuation() {
        let m = extract("more at https://example.com/foo.");
        assert_eq!(m[0].raw, "https://example.com/foo");
    }

    #[test]
    fn handles_multiple_schemes() {
        let m = extract("a http://x.example.com b git://y.example.com c ssh://z.example.com");
        let raws: Vec<_> = m.iter().map(|x| x.raw.as_str()).collect();
        assert!(raws.contains(&"http://x.example.com"));
        assert!(raws.contains(&"git://y.example.com"));
        assert!(raws.contains(&"ssh://z.example.com"));
    }

    #[test]
    fn populates_span() {
        let m = extract("see https://example.com here");
        assert_eq!(m[0].span, (4, 23));
    }

    // ── multi-line URLs ─────────────────────────────────────────────

    #[test]
    fn joins_url_wrapped_at_column_zero() {
        let m = extract("https://example.com/very/long/path/\nthat/wraps/here");
        assert_eq!(m.len(), 1);
        assert_eq!(
            m[0].raw,
            "https://example.com/very/long/path/that/wraps/here"
        );
    }

    #[test]
    fn joins_url_with_space_indented_continuation() {
        let m = extract("    download https://example.com/downloads/\n    some-tool-v1.2.tar.gz");
        assert_eq!(m.len(), 1);
        assert_eq!(
            m[0].raw,
            "https://example.com/downloads/some-tool-v1.2.tar.gz"
        );
    }

    #[test]
    fn joins_url_with_tab_indented_continuation() {
        let m = extract("\thttps://example.com/a/b/\n\tc/d/e");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/a/b/c/d/e");
    }

    #[test]
    fn joins_url_wrapped_inside_box_frame() {
        let text = "╭──────╮\n│ see https://example.com/x/ │\n│ y/z │\n╰──────╯";
        let m = extract(text);
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/x/y/z");
    }

    #[test]
    fn drops_trailing_frame_bar_on_single_line_url() {
        let m = extract("│ https://example.com/x/│");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/x/");
    }

    #[test]
    fn joins_across_three_lines() {
        let m = extract("https://example.com/one/\n  two/\n  three.html");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/one/two/three.html");
    }

    #[test]
    fn does_not_join_prose_continuation() {
        let m = extract("Docs: https://example.com\nAlso see the FAQ");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com");
    }

    #[test]
    fn does_not_join_after_trailing_punctuation() {
        let m = extract("see https://example.com/docs.\nmore/stuff");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/docs");
    }

    #[test]
    fn does_not_join_prose_after_eol_url() {
        let m = extract("see https://example.com\nfor details");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com");
    }

    #[test]
    fn does_not_join_next_urls_own_scheme() {
        let text = "https://example.com/a\nhttps://other.example/b";
        let m = extract(text);
        assert_eq!(m.len(), 2);
        assert_eq!(m[0].raw, "https://example.com/a");
        assert_eq!(m[1].raw, "https://other.example/b");
    }

    #[test]
    fn stops_folding_at_mid_line_token() {
        // The folded token ends mid-line: the URL finished there, the
        // rest of the line is prose and is not glued on.
        let m = extract("https://example.com/pre\nfix.vue and then words");
        assert_eq!(m.len(), 1);
        assert_eq!(m[0].raw, "https://example.com/prefix.vue");
        // the match spans both lines, so context does too
        assert_eq!(
            m[0].context,
            "https://example.com/pre\nfix.vue and then words"
        );
    }

    #[test]
    fn does_not_join_bare_word_or_digit_continuation() {
        let m = extract("https://example.com/docs\nindex");
        assert_eq!(m[0].raw, "https://example.com/docs");
        let m = extract("https://example.com/v\n2");
        assert_eq!(m[0].raw, "https://example.com/v");
    }

    #[test]
    fn multiline_span_covers_all_lines() {
        let text = "head\nhttps://example.com/aa/\n  b/b tail";
        let m = extract(text);
        assert_eq!(m.len(), 1);
        // span starts at the URL on line 1, ends after `b/b` on line 2
        let (s, e) = m[0].span;
        assert_eq!(&text[s..e][..5], "https");
        assert!(text[e..].starts_with(" tail"));
    }

    #[test]
    fn multiline_fields_and_context() {
        let m = extract("https://example.com/aa/\n  bb.cc");
        assert_eq!(m[0].fields["host"], "example.com");
        assert_eq!(m[0].fields["scheme"], "https");
        assert_eq!(m[0].context, "https://example.com/aa/\n  bb.cc");
    }
}
