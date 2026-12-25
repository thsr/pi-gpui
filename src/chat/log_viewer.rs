//! One tool call's submitted input and live result, with saved output loaded on demand.

use std::ops::Range;
use std::rc::Rc;

use gpui::{AvailableSpace, canvas, relative, size};

use crate::selectable::SelectionGroup;

use super::*;

pub(super) const LOG_CONTEXT: &str = "ToolLog";
/// The tail of a log file larger than this is shown.
const MAX_FILE_BYTES: u64 = 16 << 20;
/// Use the shared text viewport for ordinary logs; shape only visible rows of larger logs.
const MAX_SHARED_LOG_BYTES: usize = 100_000;
const MAX_SHARED_LOG_LINES: usize = 2_000;
const MAX_VIRTUAL_ROW_BYTES: usize = 2_000;

struct LargeLog {
    rows: Arc<[Range<usize>]>,
    diff: Option<LargeLogDiff>,
    list: ListState,
}

#[derive(Clone)]
enum LargeLogDiff {
    Unified,
    NumberedEdit { lines: Arc<[Range<usize>]> },
}

fn large_log_diff(text: &str, is_edit: bool) -> Option<LargeLogDiff> {
    Some(match tool_output_diff(text, is_edit)? {
        OutputDiff::Unified => LargeLogDiff::Unified,
        OutputDiff::NumberedEdit => LargeLogDiff::NumberedEdit {
            lines: edit_diff::line_ranges(text).collect(),
        },
    })
}

pub(super) struct LogViewer {
    pub row: usize,
    input: Option<ToolText>,
    result: ToolText,
    large: Option<LargeLog>,
    line_count: usize,
    /// Opening a finished call starts at the top; an active call can follow its tail.
    follow_updates: bool,
    loaded_file: bool,
    loading: bool,
    /// The file held more than the viewer reads.
    cut_bytes: u64,
    error: Option<String>,
    focus: FocusHandle,
    selection: Entity<TextSelection>,
    _selection_subscription: Subscription,
    _load: Task<()>,
}

impl LogViewer {
    pub(super) fn remeasure(&self) {
        if let Some(large) = &self.large {
            let scroll = large.list.logical_scroll_top();
            large.list.reset(large.rows.len());
            if scroll.item_ix < large.rows.len() {
                large.list.scroll_to(scroll);
            }
        }
    }

    fn set_result(&mut self, text: Arc<str>, is_edit: bool, cx: &App) {
        let following = self.follow_updates
            && self.large.as_ref().map_or_else(
                || self.result.at_bottom(),
                |large| {
                    (large.list.max_offset_for_scrollbar().height
                        + large.list.scroll_px_offset_for_scrollbar().y)
                        .abs()
                        <= px(1.)
                },
            );
        self.line_count = text.lines().count();
        self.large = if text.len() > MAX_SHARED_LOG_BYTES || self.line_count > MAX_SHARED_LOG_LINES
        {
            let rows = virtual_log_rows(&text);
            let alignment = if following {
                ListAlignment::Bottom
            } else {
                ListAlignment::Top
            };
            let list = ListState::new(rows.len(), alignment, px(400.));
            if !following {
                if let Some(previous) = &self.large {
                    list.scroll_to(previous.list.logical_scroll_top());
                } else if self.follow_updates && !self.result.text.is_empty() {
                    // A saved log can put many earlier lines before the live tail; anchor to its text.
                    let (_, line_height) =
                        LabelSize::XSmall.scaled(crate::settings::Settings::get(cx));
                    let line =
                        (f32::from(self.result.scroll_top()) / f32::from(line_height)) as usize;
                    let index = saved_log_anchor(&self.result.text, line, &text, &rows);
                    list.scroll_to(gpui::ListOffset {
                        item_ix: index,
                        offset_in_item: px(0.),
                    });
                }
            }
            Some(LargeLog {
                rows,
                list,
                diff: large_log_diff(&text, is_edit),
            })
        } else {
            None
        };
        self.result.replace_snapshot(text, following);
    }
}

impl ChatView {
    pub(super) fn open_log(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Row::Tool {
            status,
            proposed,
            log,
            ..
        }) = self.rows.get(row)
        else {
            return;
        };
        let active = matches!(status, ToolStatus::Queued | ToolStatus::Running);
        let load_file = !active && log.file.is_some();
        let focus = cx.focus_handle();
        let selection = cx.new(|_| TextSelection::new(focus.clone()));
        let selection_subscription = cx.observe(&selection, |_, _, cx| cx.notify());
        window.focus(&focus);
        self.log_viewer = Some(LogViewer {
            row,
            input: proposed.as_ref().map(ToolText::with_fresh_scroll),
            result: ToolText::default(),
            large: None,
            line_count: 0,
            follow_updates: active,
            loaded_file: false,
            loading: false,
            cut_bytes: 0,
            error: None,
            focus,
            selection,
            _selection_subscription: selection_subscription,
            _load: Task::ready(()),
        });
        self.sync_log_viewer(cx);
        if load_file {
            self.load_log_file(cx);
        }
        cx.notify();
    }

    pub(super) fn close_log(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.log_viewer.take().is_some() {
            window.focus(&self.composer.read(cx).focus_handle(cx));
            cx.notify();
        }
    }

    pub(super) fn log_close(&mut self, _: &LogClose, window: &mut Window, cx: &mut Context<Self>) {
        self.close_log(window, cx);
    }

    /// Takes the row's latest preview and output unless the full output file is shown.
    fn sync_log_viewer(&mut self, cx: &App) {
        let Some(viewer) = &mut self.log_viewer else {
            return;
        };
        let Some(Row::Tool {
            name,
            proposed,
            log,
            ..
        }) = self.rows.get(viewer.row)
        else {
            return;
        };
        if let Some(proposed) = proposed {
            if let Some(input) = &mut viewer.input {
                input.sync_input(proposed);
            } else {
                viewer.input = Some(proposed.with_fresh_scroll());
            }
        }
        let output = &log.output.text;
        if viewer.loading || viewer.loaded_file || Arc::ptr_eq(&viewer.result.text, output) {
            return;
        }
        viewer.set_result(output.clone(), name == "edit", cx);
    }

    /// Reads the complete output pi saved, in the background.
    pub(super) fn load_log_file(&mut self, cx: &mut Context<Self>) {
        let Some(viewer) = &mut self.log_viewer else {
            return;
        };
        let Some(Row::Tool { name, log, .. }) = self.rows.get(viewer.row) else {
            return;
        };
        let Some(file) = log.file.clone() else {
            return;
        };
        let is_edit = name == "edit";
        viewer.loading = true;
        let row = viewer.row;
        let read = cx.background_spawn(async move { read_tail(&file) });
        viewer._load = cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |this, cx| {
                let Some(viewer) = this.log_viewer.as_mut().filter(|viewer| viewer.row == row)
                else {
                    return;
                };
                viewer.loading = false;
                match result {
                    Ok((text, cut_bytes)) => {
                        viewer.set_result(Arc::from(text), is_edit, cx);
                        viewer.loaded_file = true;
                        viewer.cut_bytes = cut_bytes;
                    }
                    // Cleaned up temp files: the row's own output stays.
                    Err(error) => viewer.error = Some(error),
                }
                cx.notify();
            })
            .ok();
        });
    }

    pub(super) fn render_log_viewer(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if let Some(row) = self.log_finished.take()
            && self
                .log_viewer
                .as_ref()
                .is_some_and(|viewer| viewer.row == row)
        {
            self.load_log_file(cx);
        }
        self.sync_log_viewer(cx);
        let viewer = self.log_viewer.as_ref()?;
        viewer
            .selection
            .update(cx, |selection, _| selection.start_frame());
        let Some(Row::Tool {
            name,
            detail,
            file: tool_file,
            status,
            log,
            ..
        }) = self.rows.get(viewer.row)
        else {
            return None;
        };
        let colors = cx.theme().colors.clone();
        let running = *status == ToolStatus::Running;
        let active = matches!(status, ToolStatus::Queued | ToolStatus::Running);
        let row = viewer.row;
        let source_path = tool_file
            .as_ref()
            .map_or(detail.as_str(), FileTarget::as_written);

        let mut facts = vec![match status {
            ToolStatus::Queued => t!("chat-tool-queued"),
            ToolStatus::Running => "running".to_string(),
            ToolStatus::Done => "done".to_string(),
            ToolStatus::Failed => "failed".to_string(),
        }];
        match (running, log.started, log.duration_ms) {
            (true, Some(started), _) => {
                facts.push(t!("duration-s", seconds = started.elapsed().as_secs()))
            }
            (false, _, Some(ms)) => facts.push(format_duration(ms)),
            _ => {}
        }
        facts.push(t!("log-lines", count = viewer.line_count));

        let successful_edit = name == "edit" && *status == ToolStatus::Done;
        let proposed_input = viewer.input.as_ref().filter(|_| !successful_edit);
        let has_input = proposed_input.is_some();
        let input_heading = has_input.then(|| {
            div()
                .w_full()
                .pt(px(6.))
                .pb(px(4.))
                .child(log_section_label(t!("chat-tool-proposed-input")))
                .into_any_element()
        });
        let input = proposed_input
            .filter(|input| !input.full_log_text().is_empty())
            .map(|input| {
                v_flex()
                    .w_full()
                    .max_h(relative(1.))
                    .overflow_hidden()
                    .child(input.render(
                        row,
                        "log-input",
                        name,
                        source_path,
                        ToolViewport::Log {
                            vertical_padding: px(0.),
                        },
                        &viewer.selection,
                        cx,
                    ))
                    .into_any_element()
            });
        let result = (!active).then(|| {
            // Explain when the available result differs from the full saved output.
            let note = if viewer.loading {
                Some(t!("log-loading"))
            } else if let Some(error) = &viewer.error {
                Some(t!("log-file-gone", error = error))
            } else if viewer.cut_bytes > 0 {
                Some(t!(
                    "log-showing-the-end",
                    megabytes = viewer.cut_bytes >> 20
                ))
            } else if !viewer.loaded_file && log.output.text.contains("Full output: ") {
                Some(t!("log-cut-and-gone"))
            } else {
                None
            };
            let heading = v_flex()
                .w_full()
                .when(has_input, |heading| {
                    heading.child(
                        div()
                            .pt(px(6.))
                            .border_b_1()
                            .border_color(colors.border_variant),
                    )
                })
                .when(has_input || successful_edit, |heading| {
                    heading.child(log_section_label(t!("chat-tool-result")))
                })
                .children(note.map(|note| {
                    h_flex()
                        .flex_none()
                        .gap(px(6.))
                        .px(px(14.))
                        .py(px(5.))
                        .border_b_1()
                        .border_color(colors.border_variant)
                        .child(
                            Icon::new(IconName::Info)
                                .size(IconSize::XSmall)
                                .color(Color::Muted),
                        )
                        .child(Label::new(note).size(LabelSize::XSmall).color(Color::Muted))
                }))
                .into_any_element();
            let output = if let Some(large) = &viewer.large {
                render_large_log(large, row, &viewer.result.text, &viewer.selection)
            } else if viewer.result.text.is_empty() {
                div()
                    .px(px(14.))
                    .py(px(6.))
                    .child(
                        Label::new(if viewer.loading {
                            t!("log-no-output-yet")
                        } else {
                            t!("log-no-output")
                        })
                        .size(LabelSize::Small)
                        .color(Color::Placeholder),
                    )
                    .into_any_element()
            } else {
                viewer.result.render(
                    row,
                    "log-result",
                    name,
                    source_path,
                    ToolViewport::Log {
                        vertical_padding: px(6.),
                    },
                    &viewer.selection,
                    cx,
                )
            };
            let viewport = v_flex()
                .w_full()
                .max_h(relative(1.))
                .when(viewer.large.is_some(), |panel| panel.h_full())
                .overflow_hidden()
                .child(output)
                .into_any_element();
            (heading, viewport)
        });
        let copy_text = viewer.result.text.clone();
        let file = log.file.clone().filter(|_| viewer.loaded_file);
        let editor_text = viewer.result.text.clone();
        let has_result = !viewer.result.text.is_empty();
        let selection = viewer.selection.clone();
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .right_0()
                .bottom_0()
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::black().opacity(0.45))
                .occlude()
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| this.close_log(window, cx)),
                )
                .child(
                    v_flex()
                        .key_context(LOG_CONTEXT)
                        .track_focus(&viewer.focus)
                        .on_action(move |_: &CopySelection, _, cx| {
                            if let Some(text) = selection.read(cx).selected_text() {
                                crate::platform::write_clipboard(cx, text);
                            }
                            cx.stop_propagation();
                        })
                        .w(px(980.))
                        .max_w(relative(0.94))
                        .h(relative(0.86))
                        .rounded(px(10.))
                        .border_1()
                        .border_color(colors.border)
                        .bg(colors.editor_background)
                        .shadow_lg()
                        .overflow_hidden()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            h_flex()
                                .flex_none()
                                .gap(px(8.))
                                .px(px(14.))
                                .py(px(8.))
                                .border_b_1()
                                .border_color(colors.border_variant)
                                .bg(colors.panel_background)
                                .child(match status {
                                    ToolStatus::Queued => Icon::new(IconName::Ellipsis)
                                        .size(IconSize::XSmall)
                                        .color(Color::Muted)
                                        .into_any_element(),
                                    ToolStatus::Running => Spinner::new()
                                        .size(IconSize::XSmall)
                                        .color(Color::Accent)
                                        .into_any_element(),
                                    ToolStatus::Done => Icon::new(IconName::Check)
                                        .size(IconSize::XSmall)
                                        .color(Color::Success)
                                        .into_any_element(),
                                    ToolStatus::Failed => Icon::new(IconName::Close)
                                        .size(IconSize::XSmall)
                                        .color(Color::Error)
                                        .into_any_element(),
                                })
                                .child(Label::new(name.clone()).weight(FontWeight::MEDIUM))
                                .child(
                                    div().flex_1().min_w(px(0.)).child(
                                        Label::new(attachments::display_text(detail))
                                            .size(LabelSize::Small)
                                            .color(Color::Muted)
                                            .monospace()
                                            .truncate(),
                                    ),
                                )
                                .child(
                                    Label::new(facts.join(" · "))
                                        .size(LabelSize::XSmall)
                                        .color(Color::Placeholder),
                                )
                                .child(
                                    IconButton::new("log-copy", IconName::Copy)
                                        .size(ButtonSize::Compact)
                                        .icon_size(IconSize::XSmall)
                                        .disabled(!has_result)
                                        .tooltip(Tooltip::text(t!("log-copy-the-log")))
                                        .on_click(move |_, _, cx| {
                                            crate::platform::write_clipboard(
                                                cx,
                                                copy_text.to_string(),
                                            )
                                        }),
                                )
                                .child(
                                    IconButton::new("log-open", IconName::File)
                                        .size(ButtonSize::Compact)
                                        .icon_size(IconSize::XSmall)
                                        .disabled(!has_result && file.is_none())
                                        .tooltip(Tooltip::text(t!("log-open-in-editor")))
                                        .on_click(move |_, _, _| {
                                            open_log_in_editor(file.as_deref(), &editor_text)
                                        }),
                                )
                                .child(
                                    IconButton::new("log-close", IconName::Close)
                                        .size(ButtonSize::Compact)
                                        .icon_size(IconSize::XSmall)
                                        .tooltip(Tooltip::with_keys(t!("log-close"), "Esc"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.close_log(window, cx)
                                        })),
                                ),
                        )
                        .child(log_body(input_heading, input, result)),
                )
                .into_any_element(),
        )
    }
}

// Measure the headings at the modal width, then lay out the scroll viewports against the remaining height.
fn log_body(
    mut input_heading: Option<AnyElement>,
    mut input: Option<AnyElement>,
    mut result: Option<(AnyElement, AnyElement)>,
) -> impl IntoElement {
    canvas(
        move |bounds, window, cx| {
            let width = AvailableSpace::Definite(bounds.size.width);
            let natural = size(width, AvailableSpace::MaxContent);
            let input_heading_height = input_heading.as_mut().map_or(px(0.), |heading| {
                heading.layout_as_root(natural, window, cx).height
            });
            let result_heading_height = result.as_mut().map_or(px(0.), |(heading, _)| {
                heading.layout_as_root(natural, window, cx).height
            });
            let text_height =
                (bounds.size.height - input_heading_height - result_heading_height).max(px(0.));
            let input_limit = if result.is_some() {
                text_height / 2.
            } else {
                text_height
            };
            let input_height = input.as_mut().map_or(px(0.), |input| {
                input
                    .layout_as_root(
                        size(width, AvailableSpace::Definite(input_limit)),
                        window,
                        cx,
                    )
                    .height
            });

            let mut origin = bounds.origin;
            if let Some(heading) = &mut input_heading {
                heading.prepaint_at(origin, window, cx);
                origin.y += input_heading_height;
            }
            if let Some(input) = &mut input {
                input.prepaint_at(origin, window, cx);
                origin.y += input_height;
            }
            if let Some((heading, viewport)) = &mut result {
                heading.prepaint_at(origin, window, cx);
                origin.y += result_heading_height;
                viewport.prepaint_as_root(
                    origin,
                    size(
                        width,
                        AvailableSpace::Definite((text_height - input_height).max(px(0.))),
                    ),
                    window,
                    cx,
                );
            }
            (input_heading, input, result)
        },
        |_, (input_heading, input, result), window, cx| {
            for mut element in input_heading.into_iter().chain(input) {
                element.paint(window, cx);
            }
            if let Some((mut heading, mut viewport)) = result {
                heading.paint(window, cx);
                viewport.paint(window, cx);
            }
        },
    )
    .flex_1()
    .min_h(px(0.))
}

fn render_large_log(
    large: &LargeLog,
    row: usize,
    text: &Arc<str>,
    selection: &Entity<TextSelection>,
) -> AnyElement {
    let rows = large.rows.clone();
    let text = text.clone();
    let group = Rc::new(SelectionGroup::new(
        &format!("log-result:{row}"),
        SharedString::new(text.clone()),
    ));
    let selection = selection.clone();
    let diff = large.diff.clone();
    let lines = list(large.list.clone(), move |index, _, cx| {
        let range = &rows[index];
        let line = &text[range.clone()];
        let colors = &cx.theme().colors;
        let (spans, background) = match &diff {
            Some(LargeLogDiff::NumberedEdit { lines }) => {
                (edit_diff::row_spans(&text, lines, range, colors), None)
            }
            Some(LargeLogDiff::Unified) => crate::highlight::diff_line_style(line, colors)
                .map(|(color, background)| {
                    (
                        vec![(
                            0..line.len(),
                            crate::selectable::SpanStyle {
                                color: Some(color),
                                ..Default::default()
                            },
                        )],
                        background,
                    )
                })
                .unwrap_or_default(),
            None => (Vec::new(), None),
        };
        let (_, line_height) = LabelSize::XSmall.scaled(crate::settings::Settings::get(cx));
        div()
            .px(px(8.))
            .min_h(line_height)
            .when_some(background, |this, bg| this.bg(bg))
            .child(
                SelectableText::new(
                    SharedString::from(format!("log:{row}:{index}")),
                    SharedString::from(line.to_owned()),
                    &selection,
                )
                .in_group_at(&group, range.start)
                .spans(spans)
                .size(LabelSize::XSmall)
                .monospace(),
            )
            .into_any_element()
    })
    .size_full()
    .py(px(6.));
    div()
        .relative()
        .flex_1()
        .min_h(px(0.))
        .child(lines)
        .child(Scrollbar::new("log-scrollbar", large.list.clone()))
        .into_any_element()
}

/// Ranges into the original text so selections can span wrapped chunks, blank lines, and line endings.
fn virtual_log_rows(text: &str) -> Arc<[Range<usize>]> {
    let mut rows = Vec::new();
    for Range { mut start, end } in edit_diff::line_ranges(text) {
        while end - start > MAX_VIRTUAL_ROW_BYTES {
            let chunk_end = text.floor_char_boundary(start + MAX_VIRTUAL_ROW_BYTES);
            rows.push(start..chunk_end);
            start = chunk_end;
        }
        rows.push(start..end);
    }
    rows.into()
}

fn saved_log_anchor(live: &str, line: usize, saved: &str, rows: &[Range<usize>]) -> usize {
    live.split_inclusive('\n')
        .skip(line)
        .find(|line| !line.trim().is_empty())
        .and_then(|sample| saved.rfind(sample))
        .map_or(line, |offset| {
            rows.partition_point(|range| range.end <= offset)
        })
        .min(rows.len().saturating_sub(1))
}

fn log_section_label(label: String) -> impl IntoElement {
    div().flex_none().px(px(14.)).pt(px(4.)).child(
        Label::new(label)
            .size(LabelSize::XSmall)
            .color(Color::Muted),
    )
}

/// The file, or its last `MAX_FILE_BYTES` and how many bytes came before.
fn read_tail(path: &Path) -> Result<(String, u64), String> {
    use std::io::{Read as _, Seek as _, SeekFrom};

    let mut file = std::fs::File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let skip = size.saturating_sub(MAX_FILE_BYTES);
    file.seek(SeekFrom::Start(skip))
        .map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .map_err(|error| error.to_string())?;
    let mut text = String::from_utf8_lossy(&bytes).into_owned();
    // Start at a whole line when the head was skipped.
    if skip > 0
        && let Some(newline) = text.find('\n')
    {
        text.drain(..=newline);
    }
    Ok((text, skip))
}

/// The log file itself, or the text in a temporary file.
fn open_log_in_editor(file: Option<&Path>, text: &str) {
    if let Some(file) = file {
        crate::platform::open_in_editor(file);
        return;
    }
    let path = std::env::temp_dir().join(format!(
        "pi-gpui-log-{}.log",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|age| age.as_millis())
            .unwrap_or_default()
    ));
    match std::fs::write(&path, text) {
        Ok(()) => crate::platform::open_in_editor(&path),
        Err(error) => eprintln!("pi-gpui: could not write {}: {error}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn virtual_edit_rows_match_the_shared_diff_style_across_chunk_boundaries() {
        let prefix = "a".repeat(MAX_VIRTUAL_ROW_BYTES - 6);
        let diff = format!(
            "Edit completed\r\n 1 Before\r\n-2 {prefix} noir\r\n+2 {prefix} chaud\r\n 3 After"
        );
        let colors = crate::ui::Theme::ayu(false).colors;
        let Some(LargeLogDiff::NumberedEdit { lines }) = large_log_diff(&diff, true) else {
            panic!("expected a numbered edit diff");
        };
        let expected = edit_diff::spans(
            &edit_diff::highlights(&diff, edit_diff::Format::Numbered),
            &colors,
        );
        let rows = virtual_log_rows(&diff);
        assert!(rows.len() > lines.len());
        for row in rows.iter() {
            let expected: ToolSpans = expected
                .iter()
                .filter_map(|(range, style)| {
                    let start = range.start.max(row.start);
                    let end = range.end.min(row.end);
                    (start < end).then(|| (start - row.start..end - row.start, style.clone()))
                })
                .collect();
            assert_eq!(edit_diff::row_spans(&diff, &lines, row, &colors), expected);
        }
        let large_diff = format!("{}{diff}", "output\n".repeat(MAX_SHARED_LOG_LINES * 8));
        assert!(large_diff.len() > MAX_SHARED_LOG_BYTES);
        let Some(LargeLogDiff::NumberedEdit { lines }) = large_log_diff(&large_diff, true) else {
            panic!("expected a numbered edit diff after the log text");
        };
        assert!(
            virtual_log_rows(&large_diff)
                .iter()
                .rev()
                .take(rows.len())
                .any(|row| {
                    edit_diff::row_spans(&large_diff, &lines, row, &colors)
                        .iter()
                        .any(|(_, span)| span.background == Some(colors.success))
                })
        );
    }

    #[test]
    fn virtual_rows_select_from_the_original_multiline_document() {
        let text = format!("first\r\n\n{}\nlast", "届".repeat(MAX_VIRTUAL_ROW_BYTES));
        let rows = virtual_log_rows(&text);
        assert_eq!(&text[rows[0].clone()], "first");
        assert!(rows[1].is_empty());
        assert!(rows.iter().all(|row| row.len() <= MAX_VIRTUAL_ROW_BYTES));
        assert_eq!(&text[rows.last().unwrap().clone()], "last");
        assert_eq!(
            &text[rows[0].start + 2..rows.last().unwrap().start + 2],
            &text[2..text.len() - 2]
        );
    }

    #[test]
    fn a_saved_log_anchors_to_the_live_text_not_the_old_line_number() {
        let live = "latest one\nlatest two\nlatest three\n";
        let saved = format!("earlier one\nearlier two\n{live}");
        let rows = virtual_log_rows(&saved);
        let line = saved_log_anchor(live, 1, &saved, &rows);
        assert_eq!(&saved[rows[line].clone()], "latest two");
    }
}
