//! Shared styling for Pi edit diffs in Proposed Input and Result, including virtualized rows.

use std::ops::Range;

use similar::{ChangeTag, TextDiff};

use super::ToolSpans;
use crate::selectable::SpanStyle;
use crate::ui::ThemeColors;

#[derive(Clone, Copy)]
pub(super) enum Format {
    Numbered,
    Snippet,
}

#[derive(Clone, Copy)]
enum Side {
    Removed,
    Added,
}

#[derive(Clone, Copy)]
enum Line<'a> {
    Plain,
    Context,
    Change(Side, &'a str),
}

#[derive(Clone, Copy)]
enum Style {
    Context,
    Change(Side),
    ChangedWord(Side),
}

pub(super) struct EditHighlight {
    range: Range<usize>,
    style: Style,
}

fn parse_line(line: &str, format: Format) -> Line<'_> {
    let Some((marker, rest)) = line.split_at_checked(1) else {
        return Line::Plain;
    };
    if !matches!(marker, "+" | "-" | " ") {
        return Line::Plain;
    }
    let content = match format {
        Format::Numbered => {
            let rest = rest.trim_start_matches(' ');
            if marker == " " && rest == "..." {
                return Line::Context;
            }
            let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
            (digits > 0)
                .then(|| rest[digits..].strip_prefix(' '))
                .flatten()
        }
        Format::Snippet => rest.strip_prefix(' '),
    };
    match (marker, content) {
        ("+", Some(content)) => Line::Change(Side::Added, content),
        ("-", Some(content)) => Line::Change(Side::Removed, content),
        (" ", Some(_)) if matches!(format, Format::Numbered) => Line::Context,
        _ => Line::Plain,
    }
}

pub(super) fn is_numbered_diff(diff: &str) -> bool {
    diff.lines()
        .any(|line| matches!(parse_line(line, Format::Numbered), Line::Change(..)))
}

/// The byte ranges of the original lines, without their line endings.
pub(super) fn line_ranges(text: &str) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut offset = 0;
    text.split_inclusive('\n').map(move |line| {
        let content = line
            .strip_suffix('\n')
            .map_or(line, |line| line.strip_suffix('\r').unwrap_or(line));
        let range = offset..offset + content.len();
        offset += line.len();
        range
    })
}

pub(super) fn highlights(diff: &str, format: Format) -> Vec<EditHighlight> {
    if diff.len() > 100_000 {
        return Vec::new();
    }
    let lines: Vec<_> = line_ranges(diff).collect();
    let mut highlights = Vec::new();
    for index in 0..lines.len() {
        highlight_line(diff, &lines, index, format, &mut highlights);
    }
    highlights
}

fn highlight_line(
    diff: &str,
    lines: &[Range<usize>],
    index: usize,
    format: Format,
    highlights: &mut Vec<EditHighlight>,
) {
    let parsed = |index: usize| {
        lines.get(index).map_or(Line::Plain, |range| {
            parse_line(&diff[range.clone()], format)
        })
    };
    let range = &lines[index];
    let (side, content) = match parsed(index) {
        Line::Plain => return,
        Line::Context => {
            highlights.push(EditHighlight {
                range: range.clone(),
                style: Style::Context,
            });
            return;
        }
        Line::Change(side, content) => (side, content),
    };

    // An isolated removal followed by an isolated addition is a one-line replacement.
    let removal = match side {
        Side::Removed => Some(index),
        Side::Added => index.checked_sub(1),
    };
    if let Some(removal) = removal
        && let Line::Change(Side::Removed, old) = parsed(removal)
        && let Line::Change(Side::Added, new) = parsed(removal + 1)
        && !matches!(
            removal.checked_sub(1).map(parsed),
            Some(Line::Change(Side::Removed, _))
        )
        && !matches!(parsed(removal + 2), Line::Change(Side::Added, _))
        && old.len() + new.len() <= 8192
    {
        let tag = match side {
            Side::Removed => ChangeTag::Delete,
            Side::Added => ChangeTag::Insert,
        };
        let words = changed_words(old, new, tag);
        append_highlights(highlights, range, side, content, words);
    } else {
        highlights.push(EditHighlight {
            range: range.clone(),
            style: Style::Change(side),
        });
    }
}

// Track offsets on one side, keeping the old/new order of the diff for both sides.
fn changed_words(old: &str, new: &str, side: ChangeTag) -> Vec<Range<usize>> {
    let words = TextDiff::from_unicode_words(old, new);
    let mut offset = 0;
    let mut ranges: Vec<Range<usize>> = Vec::new();
    for change in words.iter_all_changes() {
        let bytes = change.value().len();
        if change.tag() == side {
            if let Some(last) = ranges.last_mut()
                && last.end == offset
            {
                last.end += bytes;
            } else {
                ranges.push(offset..offset + bytes);
            }
        }
        if change.tag() == side || change.tag() == ChangeTag::Equal {
            offset += bytes;
        }
    }
    ranges
}

fn append_highlights(
    highlights: &mut Vec<EditHighlight>,
    line: &Range<usize>,
    side: Side,
    content: &str,
    mut words: Vec<Range<usize>>,
) {
    if let Some(first) = words.first_mut() {
        let changed = &content[first.clone()];
        first.start += changed.len() - changed.trim_start().len();
    }
    let content_start = line.end - content.len();
    let mut offset = line.start;
    for word in words.into_iter().filter(|word| !word.is_empty()) {
        let word = content_start + word.start..content_start + word.end;
        if offset < word.start {
            highlights.push(EditHighlight {
                range: offset..word.start,
                style: Style::Change(side),
            });
        }
        offset = word.end;
        highlights.push(EditHighlight {
            range: word,
            style: Style::ChangedWord(side),
        });
    }
    if offset < line.end {
        highlights.push(EditHighlight {
            range: offset..line.end,
            style: Style::Change(side),
        });
    }
}

fn span_style(style: Style, colors: &ThemeColors) -> SpanStyle {
    let side_color = |side| match side {
        Side::Removed => colors.error,
        Side::Added => colors.success,
    };
    let (color, background) = match style {
        Style::Context => (colors.text_muted, None),
        Style::Change(side) => (side_color(side), None),
        Style::ChangedWord(side) => (colors.editor_background, Some(side_color(side))),
    };
    SpanStyle {
        color: Some(color),
        background,
        ..Default::default()
    }
}

pub(super) fn spans(highlights: &[EditHighlight], colors: &ThemeColors) -> ToolSpans {
    highlights
        .iter()
        .map(|highlight| (highlight.range.clone(), span_style(highlight.style, colors)))
        .collect()
}

/// Style a visible row, retaining the original line and its neighbors even when the row is a chunk.
pub(super) fn row_spans(
    diff: &str,
    lines: &[Range<usize>],
    row: &Range<usize>,
    colors: &ThemeColors,
) -> ToolSpans {
    let Some(index) = lines
        .partition_point(|line| line.start <= row.start)
        .checked_sub(1)
    else {
        return Vec::new();
    };
    let mut highlights = Vec::new();
    highlight_line(diff, lines, index, Format::Numbered, &mut highlights);
    highlights
        .into_iter()
        .filter_map(|highlight| {
            let start = highlight.range.start.max(row.start);
            let end = highlight.range.end.min(row.end);
            (start < end).then(|| {
                (
                    start - row.start..end - row.start,
                    span_style(highlight.style, colors),
                )
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_diff_inverts_changed_words_and_mutes_only_context() {
        let colors = crate::ui::Theme::ayu(false).colors;
        let diff =
            "Edit completed\n     ...\n  11 Before\n- 12 café noir\n+ 12 café chaud\n  13 After";
        let spans = spans(&highlights(diff, Format::Numbered), &colors);
        let words: Vec<_> = spans
            .iter()
            .filter_map(|(range, style)| {
                style
                    .background
                    .map(|background| (&diff[range.clone()], style.color, background))
            })
            .collect();
        assert_eq!(
            words,
            [
                ("noir", Some(colors.editor_background), colors.error),
                ("chaud", Some(colors.editor_background), colors.success),
            ]
        );
        assert!(
            spans.iter().all(
                |(range, style)| !style.bold && !diff[range.clone()].contains("Edit completed")
            )
        );
        assert!(
            spans
                .iter()
                .any(|(range, style)| diff[range.clone()].contains("Before")
                    && style.color == Some(colors.text_muted))
        );
    }

    #[test]
    fn standalone_insertions_and_multiline_replacements_are_not_inverted() {
        let diff = " 1 Context\n+2 and another\n 2 Context\n-3 old\n-4 old\n+4 new\n 5 After";
        let highlights = highlights(diff, Format::Numbered);
        assert_eq!(
            highlights
                .iter()
                .filter(|highlight| matches!(highlight.style, Style::Change(_)))
                .count(),
            4
        );
        assert!(
            highlights
                .iter()
                .all(|highlight| !matches!(highlight.style, Style::ChangedWord(_)))
        );
    }
}
