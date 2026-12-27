//! Interface geometry scales through `ui_px`; text metrics are resolved in `ui::typography`.
//!
//! Scale icons and their alignment offsets with `ui_px`, and use `ui_text_row`
//! for rows that must also accommodate changes to Text size. Layout widths,
//! ordinary padding, borders and pictures do not follow the interface scale.

use gpui::{App, Pixels};

use crate::settings::Settings;

/// An interface size, written for scale 1, in pixels at the user's
/// `ui_font_scale`. See the module docs for what goes through it.
pub fn ui_px(value: f32, cx: &App) -> Pixels {
    Settings::get(cx).ui_px(value)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    /// The builder calls that set a height or a text size. `.size(` is also
    /// the name of builders that take a size by name (`IconSize::Small`),
    /// so only its calls with pixels in them count.
    const SETTERS: [&str; 6] = [
        ".h(",
        ".min_h(",
        ".max_h(",
        ".text_size(",
        ".line_height(",
        ".size(",
    ];

    /// Every height and text size in the source that is not written with
    /// `ui_px`, and why that is right: file, call, reason. The call is as in
    /// the source with its whitespace collapsed. A call that stands twice in
    /// a file is listed twice, each with its own reason.
    const NOT_UI_PX: &[(&str, &str, &str)] = &[
        (
            "src/ui/button.rs",
            ".h(height)",
            "button height from its icon or text metrics",
        ),
        (
            "src/text_input.rs",
            ".max_h(max_height(max_lines, line_height))",
            "text field's visible line limit, using the inherited line height",
        ),
        (
            "src/chat/overlays.rs",
            ".h(line_height)",
            "tree row height, including space for text",
        ),
        (
            "src/chat/overlays.rs",
            ".h(height)",
            "a branch line: all or half of the tree row height",
        ),
        (
            "src/markdown.rs",
            ".h(self.body.line_height)",
            "aligns the task checkbox with the first line of text",
        ),
        (
            "src/chat/tool_card.rs",
            ".max_h(line_height * f32::from(max_lines))",
            "tool viewport: a configurable number of scaled code lines",
        ),
        (
            "src/chat/log_viewer.rs",
            ".min_h(line_height)",
            "virtualized log row: an already-scaled code line, including blank lines",
        ),
        (
            "src/file_view.rs",
            ".h(deleted_height)",
            "marker between two lines of code",
        ),
        // Pictures: sized by their content.
        (
            "src/markdown.rs",
            ".max_h(px(480.))",
            "a picture in a message",
        ),
        ("src/chat.rs", ".max_h(px(200.))", "a picture's thumbnail"),
        (
            "src/text_input.rs",
            ".max_h(px(240.))",
            "the preview of an attached picture",
        ),
        (
            "src/chat/plugin_view.rs",
            ".h(px(MAX_VIEW_WIDTH * view.aspect))",
            "a plugin's picture",
        ),
        // Lists that scroll: the limit is layout, like a width.
        ("src/chat.rs", ".max_h(px(300.))", "the model list scrolls"),
        (
            "src/chat/overlays.rs",
            ".max_h(px(280.))",
            "the command list scrolls",
        ),
        (
            "src/chat/overlays.rs",
            ".max_h(px(280.))",
            "the list of files for @ scrolls",
        ),
        // No text in them.
        (
            "src/chat/overlays.rs",
            ".h(px(height))",
            "the tree preview, as tall as the user dragged it",
        ),
        (
            "src/chat/overlays.rs",
            ".h(px(7.))",
            "the strip that resizes the tree preview",
        ),
    ];

    /// Each height or text size set in `text`, as `.h(px(28.))`: the call
    /// with its argument, however many lines and brackets it spans.
    fn size_calls(text: &str) -> Vec<String> {
        // A comment that quotes a call is not a call.
        let code: String = text
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
            .collect::<Vec<_>>()
            .join("\n");
        let mut calls = Vec::new();
        for setter in SETTERS {
            let mut rest = code.as_str();
            while let Some(start) = rest.find(setter) {
                rest = &rest[start + setter.len()..];
                let mut depth = 1;
                let Some(end) = rest.find(|character| {
                    match character {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                }) else {
                    break;
                };
                let argument = rest[..end].split_whitespace().collect::<Vec<_>>().join(" ");
                rest = &rest[end..];
                // A getter (`window.line_height()`), or a size by name.
                if argument.is_empty() || setter == ".size(" && !argument.contains("px(") {
                    continue;
                }
                calls.push(format!("{setter}{argument})"));
            }
        }
        calls
    }

    /// Whether a call needs no entry in `NOT_UI_PX`: it is scaled where it
    /// stands, or it has nothing to scale (a share of the parent, nothing,
    /// a hairline).
    fn settled(call: &str) -> bool {
        let argument = call
            .split_once('(')
            .map_or("", |(_, argument)| argument)
            .strip_suffix(')')
            .unwrap_or_default();
        argument.contains("ui_px(")
            || argument.contains("ui_text_row(")
            || argument.starts_with("relative(")
            || argument == "px(0.)"
            || argument == "px(1.)"
    }

    /// The app's sources: path from the repository root with `/`, and text.
    /// Without this file, whose tests quote the code they look for.
    fn sources() -> Vec<(String, String)> {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut sources = Vec::new();
        let mut folders = vec![root.join("src")];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else if path.extension().is_some_and(|extension| extension == "rs") {
                    let name = path
                        .strip_prefix(root)
                        .unwrap()
                        .components()
                        .map(|part| part.as_os_str().to_string_lossy())
                        .collect::<Vec<_>>()
                        .join("/");
                    if name != "src/ui/scale.rs" {
                        sources.push((name, std::fs::read_to_string(&path).unwrap()));
                    }
                }
            }
        }
        sources
    }

    /// The three shapes the first guard of this feature could not see, as
    /// they stood in the code: a height in a variable, a call other than
    /// `.h(`, and a text size, over several lines. All were real misses.
    #[test]
    fn the_guard_reads_every_way_a_size_is_written() {
        let text = "
            let height = self.size.height();
            div()
                .h(height)
                // .h(px(99.)) in a comment
                .text_size(px(
                    (if self.single_line { 13. } else { 15. })
                ))
                .child(
                    div()
                        .max_h(px(LINE_HEIGHT * max_lines + 18.))
                        .size(IconSize::Small)
                        .min_h(px(0.))
                        .h(ui_px(28., cx)),
                )
                .line_height(window.line_height())";
        let unsettled: Vec<String> = size_calls(text)
            .into_iter()
            .filter(|call| !settled(call))
            .collect();
        assert_eq!(
            unsettled,
            [
                ".h(height)",
                ".max_h(px(LINE_HEIGHT * max_lines + 18.))",
                ".text_size(px( (if self.single_line { 13. } else { 15. }) ))",
                ".line_height(window.line_height())",
            ]
        );
    }

    /// How many times each call stands in each file.
    fn tally(
        calls: impl IntoIterator<Item = (String, String)>,
    ) -> BTreeMap<(String, String), usize> {
        let mut counts = BTreeMap::new();
        for call in calls {
            *counts.entry(call).or_default() += 1;
        }
        counts
    }

    /// Where the source and the list disagree: calls that stand in the
    /// source more often than they are listed, and entries listed more often
    /// than their call stands in the source. Counted, so a second call with
    /// the text of a listed one is not covered by that entry.
    fn disagreements(
        found: &BTreeMap<(String, String), usize>,
        listed: &BTreeMap<(String, String), usize>,
    ) -> (Vec<String>, Vec<String>) {
        let surplus = |more: &BTreeMap<(String, String), usize>,
                       fewer: &BTreeMap<(String, String), usize>| {
            more.iter()
                .filter_map(|(key, count)| {
                    let extra = count.saturating_sub(fewer.get(key).copied().unwrap_or(0));
                    (extra > 0).then(|| format!("{}: {} ({extra}x)", key.0, key.1))
                })
                .collect::<Vec<_>>()
        };
        (surplus(found, listed), surplus(listed, found))
    }

    #[test]
    fn font_metrics_are_applied_only_by_shared_typography() {
        let local_sizes: Vec<_> = sources()
            .into_iter()
            .filter(|(file, _)| file != "src/ui/typography.rs")
            .flat_map(|(file, text)| {
                size_calls(&text)
                    .into_iter()
                    .filter(|call| {
                        call.starts_with(".text_size(") || call.starts_with(".line_height(")
                    })
                    .map(move |call| format!("{file}: {call}"))
            })
            .collect();
        assert!(
            local_sizes.is_empty(),
            "Use the shared typography: {local_sizes:#?}"
        );
    }

    /// A height in the source is written with `ui_px`, or is in
    /// `NOT_UI_PX` with the reason it is not, once for each time it stands
    /// there. A new one fails here until it is scaled or its reason is
    /// written down, even when its text repeats a listed call; so does an
    /// entry whose call is gone.
    #[test]
    fn every_height_scales_or_says_why_not() {
        let found = tally(sources().into_iter().flat_map(|(file, text)| {
            size_calls(&text)
                .into_iter()
                .filter(|call| {
                    !call.starts_with(".text_size(") && !call.starts_with(".line_height(")
                })
                .filter(|call| !settled(call))
                .map(move |call| (file.clone(), call))
        }));
        let listed = tally(
            NOT_UI_PX
                .iter()
                .map(|(file, call, _)| (file.to_string(), call.to_string())),
        );
        let (new, gone) = disagreements(&found, &listed);
        assert!(
            new.is_empty(),
            "These heights do not follow the interface scale: {new:#?}\n\
             Use ui_px for icons and ui_text_row for text-bearing rows. If it must not scale, add it to \
             NOT_UI_PX in src/ui/scale.rs with the reason. See the module docs there."
        );
        assert!(
            gone.is_empty(),
            "These entries of NOT_UI_PX in src/ui/scale.rs match no call in the source any \
             more (it was removed, changed or now uses ui_px): {gone:#?}\n\
             Remove them, or update them to the call as it now stands."
        );
    }

    /// The miss a list without counts allowed: a second `.h(height)` in a
    /// file passed on the entry of the first.
    #[test]
    fn a_repeated_call_needs_an_entry_of_its_own() {
        let call = || ("src/a.rs".to_string(), ".h(height)".to_string());
        let once = tally([call()]);
        let twice = tally([call(), call()]);
        assert_eq!(
            disagreements(&twice, &once),
            (vec!["src/a.rs: .h(height) (1x)".to_string()], vec![])
        );
        assert_eq!(disagreements(&twice, &twice), (vec![], vec![]));
        assert_eq!(
            disagreements(&once, &twice),
            (vec![], vec!["src/a.rs: .h(height) (1x)".to_string()])
        );
    }

    /// The scale is multiplied in by `Settings::ui_px` and by nothing else:
    /// a second place is how a text ends up scaled twice.
    #[test]
    fn the_scale_is_multiplied_in_one_place() {
        let multiplications: Vec<String> = sources()
            .into_iter()
            .flat_map(|(file, text)| {
                text.lines()
                    .filter(|line| line.contains("ui_font_scale") && line.contains('*'))
                    .map(|line| format!("{file}: {}", line.trim()))
                    .collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            multiplications,
            ["src/settings.rs: px(value * self.ui_font_scale)"]
        );
    }
}
