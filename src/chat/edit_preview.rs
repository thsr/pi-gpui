//! Styles Pi's numbered edit previews and the unnumbered fallback for unavailable previews.

use std::ops::Range;

use similar::{ChangeTag, TextDiff};

use super::ToolSpans;
use crate::selectable::SpanStyle;
use crate::ui::ThemeColors;

pub(super) const STATUS_KEY: &str = "pi-gpui:edit-preview";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Removed,
    Added,
}

pub(super) struct EditHighlight {
    range: Range<usize>,
    side: Side,
    inverse: bool,
}

struct DiffLine<'a> {
    range: Range<usize>,
    change: Option<(Side, &'a str)>,
}

fn changed_content(line: &str, numbered: bool) -> Option<(Side, &str)> {
    let (marker, rest) = line.split_at_checked(1)?;
    let side = match marker {
        "+" => Side::Added,
        "-" => Side::Removed,
        _ => return None,
    };
    let content = if numbered {
        let (number, content) = rest.trim_start_matches(' ').split_once(' ')?;
        if number.is_empty() || !number.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        content
    } else {
        rest.strip_prefix(' ')?
    };
    Some((side, content))
}

pub(super) fn is_numbered_diff(diff: &str) -> bool {
    diff.lines()
        .any(|line| changed_content(line, true).is_some())
}

pub(super) fn highlights(diff: &str, numbered: bool) -> Vec<EditHighlight> {
    if diff.len() > 100_000 {
        return Vec::new();
    }
    let mut offset = 0;
    let lines: Vec<_> = diff
        .split_inclusive('\n')
        .map(|raw_line| {
            let line = raw_line.trim_end_matches(['\r', '\n']);
            let range = offset..offset + line.len();
            offset += raw_line.len();
            DiffLine {
                range,
                change: changed_content(line, numbered),
            }
        })
        .collect();
    let side_at = |index| {
        lines
            .get(index)
            .and_then(|line: &DiffLine<'_>| line.change.map(|(side, _)| side))
    };

    // Like Pi's terminal renderer, pair only isolated one-line replacements for word highlighting.
    let mut highlights = Vec::new();
    let mut index: usize = 0;
    while index < lines.len() {
        let line = &lines[index];
        if let Some((Side::Removed, old)) = line.change
            && let Some((Side::Added, new)) = lines.get(index + 1).and_then(|line| line.change)
            && index.checked_sub(1).and_then(side_at) != Some(Side::Removed)
            && side_at(index + 2) != Some(Side::Added)
            && old.len() + new.len() <= 8192
        {
            let (removed, added) = changed_words(old, new);
            append_highlights(&mut highlights, &line.range, Side::Removed, old, removed);
            append_highlights(
                &mut highlights,
                &lines[index + 1].range,
                Side::Added,
                new,
                added,
            );
            index += 2;
        } else {
            if let Some((side, _)) = line.change {
                highlights.push(EditHighlight {
                    range: line.range.clone(),
                    side,
                    inverse: false,
                });
            }
            index += 1;
        }
    }
    highlights
}

fn changed_words(old: &str, new: &str) -> (Vec<Range<usize>>, Vec<Range<usize>>) {
    let words = TextDiff::from_unicode_words(old, new);
    let (mut old_offset, mut new_offset) = (0, 0);
    let (mut removed, mut added) = (Vec::new(), Vec::new());
    for change in words.iter_all_changes() {
        let bytes = change.value().len();
        match change.tag() {
            ChangeTag::Equal => {
                old_offset += bytes;
                new_offset += bytes;
            }
            ChangeTag::Delete => {
                extend_word_range(&mut removed, old_offset..old_offset + bytes);
                old_offset += bytes;
            }
            ChangeTag::Insert => {
                extend_word_range(&mut added, new_offset..new_offset + bytes);
                new_offset += bytes;
            }
        }
    }
    (removed, added)
}

fn extend_word_range(ranges: &mut Vec<Range<usize>>, word: Range<usize>) {
    if let Some(last) = ranges.last_mut()
        && last.end == word.start
    {
        last.end = word.end;
    } else {
        ranges.push(word);
    }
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
                side,
                inverse: false,
            });
        }
        offset = word.end;
        highlights.push(EditHighlight {
            range: word,
            side,
            inverse: true,
        });
    }
    if offset < line.end {
        highlights.push(EditHighlight {
            range: offset..line.end,
            side,
            inverse: false,
        });
    }
}

pub(super) fn spans(highlights: &[EditHighlight], colors: &ThemeColors) -> ToolSpans {
    highlights
        .iter()
        .map(|highlight| {
            let color = match highlight.side {
                Side::Removed => colors.error,
                Side::Added => colors.success,
            };
            (
                highlight.range.clone(),
                SpanStyle {
                    color: Some(if highlight.inverse {
                        colors.editor_background
                    } else {
                        color
                    }),
                    background: highlight.inverse.then_some(color),
                    ..Default::default()
                },
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbered_preview_inverts_only_the_changed_words_and_leaves_context_muted() {
        let colors = crate::ui::Theme::ayu(false).colors;
        let diff = "     ...\n  11 Before\n- 12 café noir\n+ 12 café chaud\n  13 After";
        let spans = spans(&highlights(diff, true), &colors);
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
            spans
                .iter()
                .all(|(range, style)| !style.bold && !diff[range.clone()].contains("Before"))
        );
    }

    #[test]
    fn standalone_insertions_and_multiline_replacements_are_not_inverted() {
        let diff = " 1 Context\n+2 and another\n 2 Context\n-3 old\n-4 old\n+4 new\n 5 After";
        let highlights = highlights(diff, true);
        assert_eq!(highlights.len(), 4);
        assert!(highlights.iter().all(|highlight| !highlight.inverse));
    }
}
