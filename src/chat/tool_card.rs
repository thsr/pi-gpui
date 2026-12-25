//! Shared scrollable text and highlighting for inline tool cards and the full log viewer.

use std::cell::OnceCell;

use gpui::{DispatchPhase, HitboxBehavior, ScrollWheelEvent, canvas};

use super::*;

#[derive(Clone)]
enum InputSyntax {
    File,
    Edit(Arc<[edit_diff::EditHighlight]>),
    Json,
    Shell {
        language: &'static str,
        command_start: usize,
    },
}

pub(super) enum ToolViewport {
    Lines(u16),
    Log { vertical_padding: Pixels },
}

#[derive(Default)]
pub(super) struct ToolText {
    pub text: Arc<str>,
    input_syntax: Option<InputSyntax>,
    numbered_result: OnceCell<Option<Vec<edit_diff::EditHighlight>>>,
    scroll: ScrollHandle,
}

impl ToolText {
    pub(super) fn from_history(text: String) -> Self {
        Self {
            text: Arc::from(text),
            ..Self::default()
        }
    }

    pub(super) fn from_edit_diff(diff: &str) -> Option<Self> {
        edit_diff::is_numbered_diff(diff).then(|| Self {
            text: Arc::from(diff),
            input_syntax: Some(InputSyntax::Edit(
                edit_diff::highlights(diff, edit_diff::Format::Numbered).into(),
            )),
            ..Self::default()
        })
    }

    pub(super) fn with_fresh_scroll(&self) -> Self {
        Self {
            text: self.text.clone(),
            input_syntax: self.input_syntax.clone(),
            ..Self::default()
        }
    }

    pub(super) fn sync_input(&mut self, source: &Self) {
        if !Arc::ptr_eq(&self.text, &source.text) {
            self.text = source.text.clone();
            self.input_syntax = source.input_syntax.clone();
        }
    }

    pub(super) fn replace_live(&mut self, text: String, follow_tail: bool) {
        if *self.text == text {
            return;
        }
        self.replace_snapshot(Arc::from(text), follow_tail);
    }

    pub(super) fn scroll_top(&self) -> Pixels {
        -self.scroll.offset().y
    }

    pub(super) fn at_bottom(&self) -> bool {
        self.scroll.max_offset().height - self.scroll_top() <= px(1.)
    }

    pub(super) fn replace_snapshot(&mut self, text: Arc<str>, follow_tail: bool) {
        if follow_tail && self.at_bottom() {
            self.scroll.scroll_to_bottom();
        }
        self.text = text;
        self.numbered_result.take();
    }

    fn spans(&self, tool: &str, detail: &str, colors: &crate::ui::ThemeColors) -> ToolSpans {
        match self.input_syntax.as_ref() {
            None => {
                if tool == "edit"
                    && let Some(highlights) = self.numbered_result.get_or_init(|| {
                        (tool_output_diff(&self.text, true) == Some(OutputDiff::NumberedEdit))
                            .then(|| edit_diff::highlights(&self.text, edit_diff::Format::Numbered))
                    })
                {
                    return edit_diff::spans(highlights, colors);
                }
                tool_output_spans(tool, detail, &self.text, colors)
            }
            Some(InputSyntax::File) => code_spans(&self.text, tool_output_language(detail), colors),
            Some(InputSyntax::Edit(highlights)) => edit_diff::spans(highlights, colors),
            Some(InputSyntax::Json) => code_spans(&self.text, Some("json"), colors),
            Some(&InputSyntax::Shell {
                language,
                command_start,
            }) => {
                let mut spans = code_spans(&self.text[command_start..], Some(language), colors);
                for (range, _) in &mut spans {
                    range.start += command_start;
                    range.end += command_start;
                }
                spans
            }
        }
    }

    pub(super) fn render(
        &self,
        row: usize,
        section: &'static str,
        tool: &str,
        detail: &str,
        viewport: ToolViewport,
        selection: &Entity<TextSelection>,
        cx: &App,
    ) -> AnyElement {
        let spans = self.spans(tool, detail, &cx.theme().colors);
        let color = if spans.is_empty() || matches!(self.input_syntax, Some(InputSyntax::Edit(_))) {
            Color::Muted
        } else {
            Color::Default
        };
        let (_, line_height) = LabelSize::XSmall.scaled(crate::settings::Settings::get(cx));
        let content = div()
            .id("tool-text")
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .map(|content| match viewport {
                ToolViewport::Lines(max_lines) => content.max_h(line_height * f32::from(max_lines)),
                ToolViewport::Log { vertical_padding } => {
                    content.flex_auto().min_h(px(0.)).py(vertical_padding)
                }
            })
            .pl(px(8.))
            .pr(px(14.))
            .child(
                SelectableText::new(
                    SharedString::from(format!("{row}:{section}")),
                    SharedString::new(self.text.clone()),
                    selection,
                )
                .spans(spans)
                .size(LabelSize::XSmall)
                .color(color)
                .monospace(),
            );

        v_flex()
            .id((section, row))
            .relative()
            .when(matches!(viewport, ToolViewport::Log { .. }), |panel| {
                panel.flex_auto().min_h(px(0.))
            })
            .child(content)
            .child(capture_tool_wheel(self.scroll.clone(), line_height))
            .child(Scrollbar::new("tool-text-scrollbar", self.scroll.clone()))
            .into_any_element()
    }
}

/// The outer list handles wheel bubbles first, so route the gesture to the tool viewport in capture.
fn capture_tool_wheel(scroll: ScrollHandle, line_height: Pixels) -> impl IntoElement {
    canvas(
        |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
        move |_, hitbox, window, _| {
            window.on_mouse_event(move |event: &ScrollWheelEvent, phase, window, cx| {
                if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                    return;
                }
                let overflow = scroll.max_offset().height;
                if overflow <= px(0.) {
                    return;
                }
                let mut offset = scroll.offset();
                offset.y =
                    (offset.y + event.delta.pixel_delta(line_height).y).clamp(-overflow, px(0.));
                scroll.set_offset(offset);
                window.refresh();
                cx.stop_propagation();
            });
        },
    )
    .absolute()
    .size_full()
    .top_0()
    .left_0()
}

pub(super) fn proposed_input(name: &str, args: &Value) -> Option<ToolText> {
    let (text, syntax) = match name {
        "write" => args["content"]
            .as_str()
            .map(|text| (text.to_owned(), InputSyntax::File)),
        "bash" | "bash (manual)" | "powershell" => args["command"].as_str().map(|command| {
            let mut text = args["timeout"]
                .as_u64()
                .map(|seconds| format!("{}\n\n", t!("chat-tool-timeout", seconds = seconds)))
                .unwrap_or_default();
            let command_start = text.len();
            text.push_str(command);
            let language = if name == "powershell" { "ps1" } else { "sh" };
            (
                text,
                InputSyntax::Shell {
                    language,
                    command_start,
                },
            )
        }),
        "edit" => proposed_replacements(args),
        _ => None,
    }
    .or_else(|| {
        Some((
            serde_json::to_string_pretty(args)
                .ok()
                .filter(|_| !args.is_null())?,
            InputSyntax::Json,
        ))
    })?;
    Some(ToolText {
        input_syntax: Some(syntax),
        ..ToolText::from_history(text)
    })
}

fn proposed_replacements(args: &Value) -> Option<(String, InputSyntax)> {
    let edits = args["edits"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_else(|| std::slice::from_ref(args));
    let mut preview = String::new();
    for edit in edits {
        let old = edit["oldText"].as_str()?;
        let new = edit["newText"].as_str()?;
        if !preview.is_empty() {
            preview.push('\n');
        }
        for (marker, text) in [("- ", old), ("+ ", new)] {
            for line in text.split_inclusive('\n') {
                preview.push_str(marker);
                preview.push_str(line);
                if !line.ends_with('\n') {
                    preview.push('\n');
                }
            }
        }
    }
    let highlights = edit_diff::highlights(&preview, edit_diff::Format::Snippet).into();
    Some((preview, InputSyntax::Edit(highlights)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proposals_show_complete_commands_and_replacements() {
        let command = "printf 'first\\n'\nprintf 'last\\n'".repeat(16);
        let bash = proposed_input("bash", &json!({"command": command, "timeout": 9})).unwrap();
        assert!(bash.text.ends_with(&command));
        assert!(bash.text.starts_with("Timeout: 9 s"));
        let edit = proposed_input(
            "edit",
            &json!({ "edits": [
            { "oldText": "one\ntwo", "newText": "three" },
            { "oldText": "four", "newText": "five" }
        ] }),
        )
        .unwrap();
        assert_eq!(&*edit.text, "- one\n- two\n+ three\n\n- four\n+ five\n");
    }

    #[test]
    fn input_highlighting_uses_content_kind_and_keeps_timeout_plain() {
        let colors = crate::ui::Theme::ayu_dark().colors;
        let read = proposed_input("read", &json!({"path": "src/main.rs", "limit": 20})).unwrap();
        assert!(!read.spans("read", "src/main.rs", &colors).is_empty());
        let write = proposed_input(
            "write",
            &json!({"path": "src/main.rs", "content": "fn main() {}\n"}),
        )
        .unwrap();
        assert!(!write.spans("write", "src/main.rs", &colors).is_empty());
        let bash = proposed_input(
            "bash",
            &json!({"command": "if true; then echo 'hello'; fi", "timeout": 9}),
        )
        .unwrap();
        let command_start = bash.text.find("if true").unwrap();
        let spans = bash.spans("bash", "", &colors);
        assert!(!spans.is_empty());
        assert!(spans.iter().all(|(range, _)| range.start >= command_start));
        let stdout = ToolText::from_history("if true; then echo 'hello'; fi".into());
        assert!(stdout.spans("bash", "", &colors).is_empty());
    }

    #[test]
    fn numbered_result_and_proposed_input_style_the_same_diff_identically() {
        let colors = crate::ui::Theme::ayu(false).colors;
        let diff = " 1 Before\n-2 café noir\n+2 café chaud\n 3 After";
        let input = ToolText::from_edit_diff(diff).unwrap();
        let mut result = ToolText::from_history("No edit yet".into());
        assert!(result.spans("edit", "sample.txt", &colors).is_empty());
        let status = "Successfully edited sample.txt.\n";
        result.replace_live(format!("{status}{diff}"), false);
        let expected: ToolSpans = input
            .spans("edit", "sample.txt", &colors)
            .into_iter()
            .map(|(range, style)| (range.start + status.len()..range.end + status.len(), style))
            .collect();
        assert!(!expected.is_empty());
        assert_eq!(result.spans("edit", "sample.txt", &colors), expected);
        result.replace_live("File not found".into(), false);
        assert!(result.spans("edit", "sample.txt", &colors).is_empty());
    }

    #[test]
    fn live_output_keeps_the_entire_snapshot_as_one_selectable_text() {
        let mut output = ToolText::default();
        let text = "résultat\r\n\n".repeat(31);
        output.replace_live(text.clone(), true);
        assert_eq!(&*output.text, text);
        let updated = format!("{text}last line");
        output.replace_live(updated.clone(), true);
        assert_eq!(&*output.text, updated);
    }
}
