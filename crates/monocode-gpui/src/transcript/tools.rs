//! Compact semantic tool captions with clickable file targets, live command
//! output streaming, and expandable input/output drawers.
use super::{TranscriptView, tasks};
use crate::theme::*;
use gpui::{AnyElement, ClipboardItem, Context, Div, Role, div, prelude::*, px, rgb};
use monocode_core::tool::{CommandStep, ToolCall, ToolPresentation, ToolState};

/// How tool call inputs and outputs are displayed in the transcript.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum ToolOutputMode {
    /// Original minimal mode: only failed outputs and chained steps expand.
    Off,
    /// Stay compact while running, but let any tool call expand on click.
    Expand,
    /// Stream live output for running/active commands and expand any tool on click.
    #[default]
    Live,
}

impl ToolOutputMode {
    pub(crate) fn parse(value: &str) -> Self {
        match value {
            "off" => Self::Off,
            "expand" => Self::Expand,
            _ => Self::Live,
        }
    }
}

const LIVE_PREVIEW_LINES: usize = 8;
const LIVE_PREVIEW_BYTES: usize = 4 * 1024;
const EXPANDED_MAX_LINES: usize = 400;
const EXPANDED_MAX_BYTES: usize = 24 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
struct InputDetail {
    label: &'static str,
    body: String,
    is_diff: bool,
    /// Whether this input carries meaningful detail beyond the one-line caption.
    rich: bool,
}

/// Whether this tool call should auto-display its output while active in Live mode.
fn is_live_result_tool(tool: &ToolCall, shown: &ToolPresentation) -> bool {
    if shown.action == "Run" {
        return true;
    }
    let name = tool.name.to_ascii_lowercase();
    if matches!(
        name.as_str(),
        "bash" | "commandexecution" | "shell" | "execute" | "exec_command" | "run_command"
    ) {
        return true;
    }
    !matches!(shown.action.as_str(), "Read" | "List" | "Find" | "Search")
}

/// Format structured or multi-line tool input for the expanded detail drawer.
fn format_tool_input(
    tool: &ToolCall,
    shown: &ToolPresentation,
    chain: bool,
) -> Option<InputDetail> {
    if chain {
        return None;
    }
    if let Some(cmd) = shown
        .command
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let multiline = cmd.contains('\n');
        let long_run = shown.action == "Run" && cmd.chars().count() > 72;
        let has_description = shown.description.is_some();
        let rich = multiline || long_run || has_description;
        let differs = multiline || cmd != shown.target.trim();
        if rich || (shown.action == "Run" && differs) {
            return Some(InputDetail {
                label: "Command",
                body: cmd.to_owned(),
                is_diff: false,
                rich,
            });
        }
        return None;
    }
    let trimmed_raw = tool.input.trim();
    if trimmed_raw.is_empty() || trimmed_raw == "{}" {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed_raw) {
        if let Some(diff) = extract_edit_diff(&value) {
            return Some(InputDetail {
                label: "Changes",
                body: diff,
                is_diff: true,
                rich: true,
            });
        }
        for key in ["content", "Content", "new_content", "text"] {
            if let Some(content) = value[key].as_str().map(str::trim).filter(|s| !s.is_empty()) {
                return Some(InputDetail {
                    label: "Content",
                    body: content.to_owned(),
                    is_diff: false,
                    rich: true,
                });
            }
        }
    }
    if matches!(shown.action.as_str(), "Read" | "List" | "Find" | "Search") {
        return None;
    }
    let detail = tool.input_detail();
    let trimmed = detail.trim();
    if trimmed.is_empty() || trimmed == "{}" || trimmed == shown.target.trim() {
        return None;
    }
    Some(InputDetail {
        label: "Input",
        body: trimmed.to_owned(),
        is_diff: false,
        rich: true,
    })
}

fn extract_edit_diff(value: &serde_json::Value) -> Option<String> {
    let pair = |obj: &serde_json::Value| -> Option<(String, String)> {
        let old = obj
            .get("old_string")
            .or_else(|| obj.get("oldString"))
            .or_else(|| obj.get("old_text"))
            .or_else(|| obj.get("oldText"))
            .or_else(|| obj.get("Target"))
            .and_then(|v| v.as_str());
        let new = obj
            .get("new_string")
            .or_else(|| obj.get("newString"))
            .or_else(|| obj.get("new_text"))
            .or_else(|| obj.get("newText"))
            .or_else(|| obj.get("Replacement"))
            .and_then(|v| v.as_str());
        match (old, new) {
            (Some(old), Some(new)) if !old.is_empty() || !new.is_empty() => {
                Some((old.to_owned(), new.to_owned()))
            }
            _ => None,
        }
    };
    let mut hunks = Vec::new();
    if let Some(p) = pair(value) {
        hunks.push(p);
    } else if let Some(edits) = value
        .get("edits")
        .or_else(|| value.get("Edits"))
        .and_then(|v| v.as_array())
    {
        for edit in edits {
            if let Some(p) = pair(edit) {
                hunks.push(p);
            }
        }
    }
    if hunks.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    for (index, (old, new)) in hunks.iter().enumerate() {
        if index > 0 {
            out.push("@@".to_owned());
        }
        for line in old.lines() {
            out.push(format!("- {line}"));
        }
        for line in new.lines() {
            out.push(format!("+ {line}"));
        }
    }
    Some(out.join("\n"))
}

fn looks_like_diff(text: &str) -> bool {
    let mut plus = 0usize;
    let mut minus = 0usize;
    let mut header = false;
    for line in text.lines().take(60) {
        if line.starts_with("@@")
            || line.starts_with("diff --git ")
            || line.starts_with("+++ ")
            || line.starts_with("--- ")
        {
            header = true;
        } else if line.starts_with("+ ") || (line.starts_with('+') && !line.starts_with("+++")) {
            plus += 1;
        } else if line.starts_with("- ") || (line.starts_with('-') && !line.starts_with("---")) {
            minus += 1;
        }
    }
    (header && (plus > 0 || minus > 0)) || (plus > 0 && minus > 0)
}

/// Compact muted metadata hint for the summary row when output is available.
fn output_badge(output: &str, running: bool) -> Option<String> {
    let trimmed = output.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() == 1 && !running {
        let one = lines[0].trim();
        if one.chars().count() <= 44 {
            return Some(one.to_owned());
        }
        let clipped: String = one.chars().take(43).collect();
        return Some(format!("{clipped}…"));
    }
    let count = lines.len();
    Some(if running {
        format!(
            "live · {count} {}",
            if count == 1 { "line" } else { "lines" }
        )
    } else {
        format!("{count} {}", if count == 1 { "line" } else { "lines" })
    })
}

/// Keep the newest tail lines for live inline previews without stealing scroll.
fn tail_preview(text: &str, max_lines: usize, max_bytes: usize) -> (String, usize) {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.is_empty() {
        return (String::new(), 0);
    }
    let start = lines.len().saturating_sub(max_lines);
    let mut joined = lines[start..].join("\n");
    let mut omitted = start;
    if joined.len() > max_bytes {
        let mut cut = joined.len() - max_bytes;
        while !joined.is_char_boundary(cut) {
            cut += 1;
        }
        if let Some(nl) = joined[cut..].find('\n') {
            omitted += joined[..cut + nl + 1].matches('\n').count();
            joined = joined[cut + nl + 1..].to_owned();
        } else {
            joined = format!("…{}", &joined[cut..]);
        }
    }
    (joined, omitted)
}

/// Cap expanded rendering to keep GPUI text layout instant while Copy keeps full output.
fn bounded_display(text: &str, max_lines: usize, max_bytes: usize) -> (String, usize) {
    let trimmed = text.trim_end_matches(['\r', '\n']);
    let lines: Vec<&str> = trimmed.lines().collect();
    if lines.len() <= max_lines && trimmed.len() <= max_bytes {
        return (trimmed.to_owned(), 0);
    }
    let take = lines.len().min(max_lines);
    let mut joined = lines[..take].join("\n");
    let mut omitted = lines.len().saturating_sub(take);
    if joined.len() > max_bytes {
        let mut cut = max_bytes;
        while cut > 0 && !joined.is_char_boundary(cut) {
            cut -= 1;
        }
        let kept = &joined[..cut];
        let kept_lines = kept.matches('\n').count() + 1;
        omitted = lines.len().saturating_sub(kept_lines);
        joined = kept.to_owned();
    }
    (joined, omitted)
}

fn render_code_body(text: &str, failed: bool, is_diff: bool) -> AnyElement {
    if is_diff || (!failed && looks_like_diff(text)) {
        return div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .font_family(crate::fonts::mono())
            .text_size(px(12.))
            .line_height(px(18.))
            .children(text.lines().map(|line| {
                let (bg, color) = if line.starts_with("@@") {
                    (None, content(0.45))
                } else if line.starts_with('+') && !line.starts_with("+++") {
                    (
                        Some(gpui::hsla(142. / 360., 0.55, 0.45, 0.12)),
                        rgb(0x86efac).into(),
                    )
                } else if line.starts_with('-') && !line.starts_with("---") {
                    (Some(gpui::hsla(0., 0.65, 0.5, 0.12)), rgb(0xfca5a5).into())
                } else {
                    (None, content(0.75))
                };
                div()
                    .w_full()
                    .min_w_0()
                    .px_1()
                    .rounded(px(3.))
                    .when_some(bg, |d, fill| d.bg(fill))
                    .text_color(color)
                    .child(line.to_owned())
            }))
            .into_any_element();
    }
    div()
        .w_full()
        .min_w_0()
        .font_family(crate::fonts::mono())
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(if failed {
            rgb(0xf87171).into()
        } else {
            content(0.78)
        })
        .child(text.to_owned())
        .into_any_element()
}

/// Shell plumbing that says nothing about what a chained command was for.
fn is_noise(step: &CommandStep) -> bool {
    step.action == "Run"
        && matches!(
            step.command.split_whitespace().next(),
            Some("cd" | "pwd" | "echo" | "printf" | "true" | "false" | "sleep" | "clear")
        )
}

/// `git status --short` reads as `git status`; flags and paths are detail.
fn command_label(command: &str) -> String {
    let mut words = command.split_whitespace();
    let program = words.next().unwrap_or("");
    let program = program.rsplit('/').next().unwrap_or(program);
    match words.next() {
        Some(sub)
            if !sub.starts_with('-')
                && !sub.contains(['/', '.', '=', '\'', '"'])
                && sub.len() <= 16 =>
        {
            format!("{program} {sub}")
        }
        _ => program.to_owned(),
    }
}

/// A shared fixed box keeps overflow counts aligned with the pattern pills.
fn search_pill() -> Div {
    div()
        .flex()
        .min_w_0()
        .h(px(24.))
        .items_center()
        .px_2()
        .border_1()
        .border_color(content(0.))
        .rounded(px(6.))
        .bg(content(0.06))
}

impl TranscriptView {
    /// `tiled`: the row leads with its own tile, so the line drops the
    /// inline logo a Monocode tool would otherwise carry.
    pub(super) fn tool(
        &mut self,
        tool: ToolCall,
        start: usize,
        tiled: bool,
        live: bool,
        tail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        self.tool_line(tool, start, None, None, tiled, live, tail, cx)
    }

    pub(super) fn tool_in(
        &mut self,
        tool: ToolCall,
        start: usize,
        scope: Option<&str>,
        width: Option<gpui::Pixels>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let running = tool.state == ToolState::Running;
        self.tool_line(tool, start, scope, width, false, running, running, cx)
    }

    #[allow(clippy::too_many_arguments)]
    fn tool_line(
        &mut self,
        tool: ToolCall,
        start: usize,
        scope: Option<&str>,
        width: Option<gpui::Pixels>,
        tiled: bool,
        live: bool,
        tail: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(panel) = tasks::render(self, &tool, start, width, cx) {
            return panel;
        }
        let identity = scope.map_or_else(|| start.to_string(), |scope| format!("{start}:{scope}"));
        if tool.is_milestone() {
            let running = tool.state == ToolState::Running;
            let failed = tool.state == ToolState::Failed;
            let label = tool.summary().0;
            return div()
                .id(gpui::SharedString::from(format!("tool:{identity}")))
                .debug_selector(move || format!("tool-{start}"))
                .role(Role::Group)
                .aria_label(label.clone())
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap_2()
                .py_1()
                .line_height(px(20.))
                .text_color(if failed {
                    rgb(0xf87171).into()
                } else {
                    content(0.55)
                })
                .child(if running {
                    div()
                        .size(px(14.))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(crate::session_mark::spinner(
                            gpui::SharedString::from(format!("compaction-loader:{identity}")),
                            crate::pulse::Rate::Half,
                        ))
                        .into_any_element()
                } else {
                    let glyph = match tool.state {
                        ToolState::Completed => "check",
                        ToolState::Failed => "close",
                        _ => "minus",
                    };
                    icon(glyph, 14.)
                        .text_color(if failed {
                            rgb(0xf87171).into()
                        } else {
                            content(0.45)
                        })
                        .into_any_element()
                })
                .child(div().min_w_0().truncate().child(if running {
                    crate::activity::shimmer(label, self.started_at.elapsed().as_secs_f32())
                } else {
                    div().child(label).into_any_element()
                }))
                .into_any_element();
        }
        let shown = tool.presentation_in(self.file_link_base.as_deref());
        let visual = tool.visual_step().is_some();
        let failed = matches!(tool.state, ToolState::Failed | ToolState::Cancelled);
        let is_search =
            matches!(shown.action.as_str(), "Find" | "Search") && !shown.target.is_empty();
        let action = if is_search { "Search" } else { &shown.action };
        let is_file = matches!(shown.action.as_str(), "Read" | "Edit" | "Write" | "List");
        let target_path = if is_file {
            shown.file_path.as_deref().map(|path| {
                let (path, location) = crate::file_editor::file_location(
                    path,
                    self.file_link_base.as_deref().unwrap_or(""),
                );
                if location.is_none() {
                    shown
                        .start_line
                        .map_or(path.clone(), |line| format!("{path}:{line}"))
                } else {
                    location.map_or(path.clone(), |(line, col)| format!("{path}:{line}:{col}"))
                }
            })
        } else {
            None
        };
        let link = |path: &str, line: Option<u64>| {
            let (path, location) = crate::file_editor::file_location(
                path,
                self.file_link_base.as_deref().unwrap_or(""),
            );
            match location {
                Some((line, col)) => format!("{path}:{line}:{col}"),
                None => line.map_or(path.clone(), |line| format!("{path}:{line}")),
            }
        };
        let chain = shown.action == "Run" && !shown.steps.is_empty();
        let caption = match (&shown.description, chain) {
            (Some(description), true) => description.clone(),
            _ => format!("{action} {}", shown.target),
        };
        let state_label = match tool.state {
            ToolState::Running => "Running",
            ToolState::Completed => "Completed",
            ToolState::Failed => "Failed",
            ToolState::Cancelled => "Cancelled",
        };
        let detail_key = format!("tool-detail:{start}:{}", tool.id);
        let manual_override = self.agent_panels.part_override(&detail_key);
        let has_output = !tool.output.trim().is_empty();
        let has_error = failed && has_output;
        let input_detail = if self.tool_output == ToolOutputMode::Off {
            None
        } else {
            format_tool_input(&tool, &shown, chain)
        };
        let has_rich_input = input_detail.as_ref().is_some_and(|detail| detail.rich);
        let mode = self.tool_output;
        let can_show_output = match mode {
            ToolOutputMode::Off => has_error,
            ToolOutputMode::Expand | ToolOutputMode::Live => has_output,
        };
        let auto_live = mode == ToolOutputMode::Live
            && has_output
            && manual_override.is_none()
            && (tool.state == ToolState::Running
                || (live && tail && is_live_result_tool(&tool, &shown)));
        let manual_open = manual_override == Some(true);
        let is_open = manual_open || auto_live;
        let has_detail = match mode {
            ToolOutputMode::Off => has_error || chain,
            ToolOutputMode::Expand | ToolOutputMode::Live => has_output || chain || has_rich_input,
        };
        let badge = if mode != ToolOutputMode::Off && !is_open && has_output {
            output_badge(&tool.output, tool.state == ToolState::Running)
        } else {
            None
        };
        let chips = if chain {
            let mut seen = std::collections::HashSet::new();
            let chips: Vec<_> = shown
                .steps
                .iter()
                .filter(|step| !is_noise(step))
                .filter_map(|step| {
                    let (label, path) = match step.action {
                        "Read" | "List" => (
                            step.target
                                .rsplit(['/', '\\'])
                                .find(|part| !part.is_empty())
                                .unwrap_or(&step.target)
                                .to_owned(),
                            step.file_path
                                .as_deref()
                                .map(|path| link(path, step.start_line)),
                        ),
                        "Find" => (step.target.clone(), None),
                        _ => (command_label(&step.command), None),
                    };
                    seen.insert((step.action, label.clone()))
                        .then_some((step.action, label, path))
                })
                .collect();
            chips
        } else {
            Vec::new()
        };
        let steps = if chain {
            shown
                .steps
                .iter()
                .map(|step| {
                    let path = step
                        .file_path
                        .as_deref()
                        .map(|path| link(path, step.start_line));
                    (step.op, step.command.clone(), path)
                })
                .collect()
        } else {
            Vec::new()
        };
        let raw_output = tool.output.clone();
        let is_running = tool.state == ToolState::Running;
        let summary = div()
            .id(gpui::SharedString::from(format!("tool:{identity}")))
            .debug_selector(move || format!("tool-{start}"))
            .role(Role::Group)
            .aria_label(format!("{state_label} tool call: {caption}"))
            .flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_1p5()
            .py_1()
            .line_height(px(20.))
            // React's activity rows are always bare: no status glyph, only
            // a failure stays marked. Monocode's own tools carry its logo.
            .when(visual && !tiled, |d| {
                d.child(crate::activity::glyph("monocode", 14.))
            })
            .when(shown.action != "Run", |d| {
                d.child(
                    div()
                        .flex_shrink_0()
                        .text_color(if failed {
                            rgb(0xf87171).into()
                        } else {
                            content(0.5)
                        })
                        .child(action.to_owned()),
                )
            })
            .child(
                div().min_w_0().flex_1().flex().child(
                    div()
                        .id(gpui::SharedString::from(format!("tool-target:{identity}")))
                        .debug_selector(move || format!("tool-target-{start}"))
                        .min_w_0()
                        .flex()
                        .items_center()
                        .gap_1()
                        // A chain's description is prose; only its chips are
                        // code. A chart's title is prose too.
                        .when(!chain && !visual, |d| {
                            d.font_family(crate::fonts::mono()).text_size(px(12.))
                        })
                        .text_color(if failed {
                            rgb(0xff6467).into()
                        } else {
                            content(0.7)
                        })
                        .when(is_search, |d| {
                            let patterns = shown.search_patterns();
                            let hidden = patterns.len().saturating_sub(2);
                            d.children(patterns.iter().take(2).enumerate().map(
                                |(index, pattern)| {
                                    search_pill()
                                        .debug_selector(move || {
                                            format!("tool-search-pill-{start}-{index}")
                                        })
                                        .child(
                                            div().min_w_0().truncate().child((*pattern).to_owned()),
                                        )
                                },
                            ))
                            .when(hidden > 0, |d| {
                                d.child(
                                    search_pill()
                                        .id(gpui::SharedString::from(format!(
                                            "tool-search-more:{identity}"
                                        )))
                                        .debug_selector(move || format!("tool-search-more-{start}"))
                                        .flex_shrink_0()
                                        .bg(content(0.))
                                        .border_color(content(0.12))
                                        .text_color(if failed {
                                            rgb(0xff6467).into()
                                        } else {
                                            content(0.5)
                                        })
                                        .aria_label(format!(
                                            "{hidden} more patterns: {}",
                                            patterns[2..].join(", ")
                                        ))
                                        .child(format!("+{hidden}")),
                                )
                            })
                        })
                        .when(is_file, |d| {
                            d.rounded(px(4.)).px_1().bg(content(0.06)).child(
                                if shown.action == "List" {
                                    icon("folder", 16.).into_any_element()
                                } else {
                                    crate::activity::file_icon(&shown.target, 16.)
                                },
                            )
                        })
                        .when_some(target_path, |d, path| {
                            d.role(Role::Button)
                                .aria_label(format!("Open {path}"))
                                .cursor_pointer()
                                .hover(|style| style.text_color(rgb(0x7dd3fc)))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    window.dispatch_action(
                                        Box::new(crate::file_editor::OpenPath(path.clone())),
                                        cx,
                                    );
                                })
                        })
                        .when(!is_search && !chain, |d| {
                            d.child(div().min_w_0().truncate().child(shown.target))
                        })
                        .when(chain, |d| {
                            let hidden = chips.len().saturating_sub(3);
                            let rest: Vec<_> = chips
                                .iter()
                                .skip(3)
                                .map(|(_, label, _)| label.clone())
                                .collect();
                            d.gap_1p5()
                                .when_some(shown.description.clone(), |d, description| {
                                    d.child(
                                        div()
                                            .min_w(px(64.))
                                            .flex_shrink(1.)
                                            .truncate()
                                            .child(description),
                                    )
                                })
                                .children(chips.into_iter().take(3).enumerate().map(
                                    |(index, (action, label, path))| {
                                        search_pill()
                                            .id(gpui::SharedString::from(format!(
                                                "tool-step-chip:{identity}:{index}"
                                            )))
                                            .debug_selector(move || {
                                                format!("tool-step-chip-{start}-{index}")
                                            })
                                            .max_w(px(200.))
                                            .flex_shrink(1.)
                                            .font_family(crate::fonts::mono())
                                            .text_size(px(12.))
                                            .gap_1()
                                            .px_1p5()
                                            .when(matches!(action, "Read" | "List"), |d| {
                                                d.child(if action == "List" {
                                                    icon("folder", 14.).into_any_element()
                                                } else {
                                                    crate::activity::file_icon(&label, 14.)
                                                })
                                            })
                                            .when(action == "Find", |d| {
                                                d.child(
                                                    icon("search", 12.)
                                                        .text_color(content(0.45))
                                                        .flex_shrink_0(),
                                                )
                                            })
                                            .child(div().min_w_0().truncate().child(label.clone()))
                                            .when_some(path, |d, path| {
                                                d.role(Role::Button)
                                                    .aria_label(format!("Open {path}"))
                                                    .cursor_pointer()
                                                    .hover(|style| style.text_color(rgb(0x7dd3fc)))
                                                    .on_click(move |_, window, cx| {
                                                        cx.stop_propagation();
                                                        window.dispatch_action(
                                                            Box::new(crate::file_editor::OpenPath(
                                                                path.clone(),
                                                            )),
                                                            cx,
                                                        );
                                                    })
                                            })
                                    },
                                ))
                                .when(hidden > 0, |d| {
                                    d.child(
                                        search_pill()
                                            .id(gpui::SharedString::from(format!(
                                                "tool-step-more:{identity}"
                                            )))
                                            .debug_selector(move || {
                                                format!("tool-step-more-{start}")
                                            })
                                            .flex_shrink_0()
                                            .font_family(crate::fonts::mono())
                                            .text_size(px(12.))
                                            .bg(content(0.))
                                            .border_color(content(0.12))
                                            .text_color(if failed {
                                                rgb(0xff6467).into()
                                            } else {
                                                content(0.5)
                                            })
                                            .aria_label(format!(
                                                "{hidden} more steps: {}",
                                                rest.join(", ")
                                            ))
                                            .child(format!("+{hidden}")),
                                    )
                                })
                        }),
                ),
            )
            .when_some(badge, |d, badge| {
                d.child(
                    div()
                        .debug_selector(move || format!("tool-output-badge-{start}"))
                        .max_w(px(220.))
                        .flex_shrink_0()
                        .truncate()
                        .font_family(crate::fonts::mono())
                        .text_size(px(11.))
                        .text_color(if failed {
                            rgb(0xf87171).into()
                        } else {
                            content(0.38)
                        })
                        .child(badge),
                )
            })
            .when(failed, |d| {
                d.child(icon("close", 14.).text_color(rgb(0xff6467)).flex_shrink_0())
            })
            .when(has_detail, |d| {
                let toggle_key = detail_key.clone();
                let next_open = !is_open;
                let detail_kind = if has_error {
                    "error details"
                } else if has_output {
                    "output"
                } else if chain {
                    "steps"
                } else {
                    "details"
                };
                d.cursor_pointer()
                    .child(
                        div()
                            .id("error-toggle")
                            .role(Role::Button)
                            .aria_expanded(is_open)
                            .aria_label(format!(
                                "{} {detail_kind} for {caption}",
                                if is_open { "Hide" } else { "Show" }
                            ))
                            .p_1()
                            .child(
                                icon(
                                    if is_open {
                                        "chevron-down"
                                    } else {
                                        "chevron-right"
                                    },
                                    14.,
                                )
                                .text_color(if has_error {
                                    rgb(0xf87171).into()
                                } else {
                                    content(0.4)
                                }),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_agent_part(toggle_key.clone(), next_open, start, cx);
                    }))
            });
        let show_steps = chain && manual_open;
        let show_live_preview = auto_live && !manual_open && can_show_output;
        let show_full_detail = manual_open && (can_show_output || input_detail.is_some());
        div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(summary)
            .when(show_steps, |d| {
                d.child(
                    div()
                        .debug_selector(move || format!("tool-steps-{start}"))
                        .min_w_0()
                        .pb_2()
                        .flex()
                        .flex_col()
                        .font_family(crate::fonts::mono())
                        .text_size(px(12.))
                        .line_height(px(20.))
                        .children(steps.into_iter().enumerate().map(
                            |(index, (op, command, path))| {
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "tool-step:{identity}:{index}"
                                    )))
                                    .flex()
                                    .min_w_0()
                                    .gap_2()
                                    .child(
                                        div()
                                            .w(px(16.))
                                            .flex_shrink_0()
                                            .flex()
                                            .justify_end()
                                            .text_color(content(0.3))
                                            .child(op.unwrap_or("")),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_color(content(0.6))
                                            .child(command),
                                    )
                                    .when_some(path, |d, path| {
                                        d.role(Role::Button)
                                            .aria_label(format!("Open {path}"))
                                            .cursor_pointer()
                                            .hover(|style| style.text_color(rgb(0x7dd3fc)))
                                            .on_click(move |_, window, cx| {
                                                cx.stop_propagation();
                                                window.dispatch_action(
                                                    Box::new(crate::file_editor::OpenPath(
                                                        path.clone(),
                                                    )),
                                                    cx,
                                                );
                                            })
                                    })
                            },
                        )),
                )
            })
            .when(show_live_preview, |d| {
                let (preview, omitted) =
                    tail_preview(&raw_output, LIVE_PREVIEW_LINES, LIVE_PREVIEW_BYTES);
                let expand_key = detail_key.clone();
                let copy_text = raw_output.clone();
                let total_lines = raw_output.trim_end().lines().count();
                let header_label = if is_running {
                    "Live output".to_owned()
                } else if failed {
                    "Error".to_owned()
                } else {
                    format!(
                        "Output · {total_lines} {}",
                        if total_lines == 1 { "line" } else { "lines" }
                    )
                };
                d.child(
                    div()
                        .debug_selector(move || format!("tool-live-output-{start}"))
                        .w_full()
                        .min_w_0()
                        .mt_1()
                        .mb_1p5()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if failed {
                            gpui::hsla(0., 0.65, 0.55, 0.28)
                        } else {
                            content(0.08)
                        })
                        .bg(crate::card_surface::well_fill())
                        .px_2p5()
                        .py_1p5()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_1p5()
                                        .text_size(px(11.))
                                        .line_height(px(16.))
                                        .text_color(if failed {
                                            rgb(0xf87171).into()
                                        } else {
                                            content(0.45)
                                        })
                                        .when(is_running, |d| {
                                            d.child(crate::card_surface::status_dot(
                                                crate::card_surface::working_ink(),
                                            ))
                                        })
                                        .child(header_label),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .when(omitted > 0, |d| {
                                            let key = expand_key.clone();
                                            d.child(
                                                div()
                                                    .id(gpui::SharedString::from(format!(
                                                        "tool-expand-all:{identity}"
                                                    )))
                                                    .role(Role::Button)
                                                    .cursor_pointer()
                                                    .text_size(px(11.))
                                                    .line_height(px(16.))
                                                    .text_color(content(0.5))
                                                    .hover(|s| s.text_color(content(0.85)))
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        cx.stop_propagation();
                                                        this.toggle_agent_part(
                                                            key.clone(),
                                                            true,
                                                            start,
                                                            cx,
                                                        );
                                                    }))
                                                    .child(format!("+{omitted} earlier lines")),
                                            )
                                        })
                                        .child(
                                            div()
                                                .id(gpui::SharedString::from(format!(
                                                    "tool-live-copy:{identity}"
                                                )))
                                                .role(Role::Button)
                                                .aria_label("Copy tool output")
                                                .cursor_pointer()
                                                .p(px(2.))
                                                .rounded(px(4.))
                                                .text_color(content(0.42))
                                                .hover(|s| {
                                                    s.bg(content(0.08)).text_color(content(0.85))
                                                })
                                                .on_click(move |_, _, cx| {
                                                    cx.stop_propagation();
                                                    cx.write_to_clipboard(
                                                        ClipboardItem::new_string(
                                                            copy_text.clone(),
                                                        ),
                                                    );
                                                })
                                                .child(icon("copy", 12.)),
                                        ),
                                ),
                        )
                        .child(render_code_body(&preview, failed, false)),
                )
            })
            .when(show_full_detail, |d| {
                if mode == ToolOutputMode::Off {
                    return d.child(
                        div()
                            .debug_selector(move || format!("tool-detail-{start}"))
                            .min_w_0()
                            .pb_2()
                            .font_family(crate::fonts::mono())
                            .text_size(px(12.))
                            .line_height(px(20.))
                            .text_color(rgb(0xf87171))
                            .child(raw_output.clone()),
                    );
                }
                let copy_payload = if has_output {
                    raw_output.clone()
                } else {
                    input_detail
                        .as_ref()
                        .map(|detail| detail.body.clone())
                        .unwrap_or_default()
                };
                let (output_body, omitted_after) = if can_show_output {
                    bounded_display(&raw_output, EXPANDED_MAX_LINES, EXPANDED_MAX_BYTES)
                } else {
                    (String::new(), 0)
                };
                let total_lines = raw_output.trim_end().lines().count();
                let header_label = if can_show_output {
                    if is_running {
                        format!(
                            "Live output · {total_lines} {}",
                            if total_lines == 1 { "line" } else { "lines" }
                        )
                    } else if failed {
                        "Error output".to_owned()
                    } else {
                        format!(
                            "Output · {total_lines} {}",
                            if total_lines == 1 { "line" } else { "lines" }
                        )
                    }
                } else {
                    input_detail
                        .as_ref()
                        .map_or("Details", |detail| detail.label)
                        .to_owned()
                };
                let has_both = can_show_output && input_detail.is_some();
                let copy_button = |copy_id: String, payload: String| {
                    div()
                        .id(gpui::SharedString::from(copy_id))
                        .role(Role::Button)
                        .aria_label("Copy tool output")
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .gap_1()
                        .px_1p5()
                        .py(px(2.))
                        .rounded(px(4.))
                        .text_size(px(11.))
                        .text_color(content(0.45))
                        .hover(|s| s.bg(content(0.08)).text_color(content(0.88)))
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            cx.write_to_clipboard(ClipboardItem::new_string(payload.clone()));
                        })
                        .child(icon("copy", 12.))
                        .child("Copy")
                };
                d.child(
                    div()
                        .debug_selector(move || format!("tool-detail-{start}"))
                        .w_full()
                        .min_w_0()
                        .mt_1()
                        .mb_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(if failed {
                            gpui::hsla(0., 0.65, 0.55, 0.28)
                        } else {
                            content(0.08)
                        })
                        .bg(crate::card_surface::well_fill())
                        .px_2p5()
                        .py_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .when_some(input_detail, |d, detail| {
                            let (body, input_omitted) = bounded_display(
                                &detail.body,
                                EXPANDED_MAX_LINES,
                                EXPANDED_MAX_BYTES,
                            );
                            let input_copy = detail.body.clone();
                            d.child(
                                div()
                                    .w_full()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap_1()
                                    .when(has_both, |d| {
                                        d.pb_2().border_b_1().border_color(content(0.06))
                                    })
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap_2()
                                            .child(
                                                div()
                                                    .text_size(px(11.))
                                                    .line_height(px(16.))
                                                    .text_color(content(0.42))
                                                    .child(detail.label),
                                            )
                                            .when(
                                                !can_show_output && !input_copy.is_empty(),
                                                |d| {
                                                    d.child(copy_button(
                                                        format!("tool-input-copy:{identity}"),
                                                        input_copy,
                                                    ))
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .id(gpui::SharedString::from(format!(
                                                "tool-input-scroll:{identity}"
                                            )))
                                            .w_full()
                                            .min_w_0()
                                            .max_h(px(180.))
                                            .overflow_y_scroll()
                                            .child(render_code_body(&body, false, detail.is_diff)),
                                    )
                                    .when(input_omitted > 0, |d| {
                                        d.child(
                                            div()
                                                .text_size(px(11.))
                                                .text_color(content(0.4))
                                                .child(format!(
                                                    "… {input_omitted} more lines omitted"
                                                )),
                                        )
                                    }),
                            )
                        })
                        .when(can_show_output, |d| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap_1p5()
                                            .text_size(px(11.))
                                            .line_height(px(16.))
                                            .text_color(if failed {
                                                rgb(0xf87171).into()
                                            } else {
                                                content(0.45)
                                            })
                                            .when(is_running, |d| {
                                                d.child(crate::card_surface::status_dot(
                                                    crate::card_surface::working_ink(),
                                                ))
                                            })
                                            .child(header_label),
                                    )
                                    .when(!copy_payload.is_empty(), |d| {
                                        d.child(copy_button(
                                            format!("tool-detail-copy:{identity}"),
                                            copy_payload,
                                        ))
                                    }),
                            )
                            .child(
                                div()
                                    .id(gpui::SharedString::from(format!(
                                        "tool-output-scroll:{identity}"
                                    )))
                                    .w_full()
                                    .min_w_0()
                                    .max_h(px(280.))
                                    .overflow_y_scroll()
                                    .child(render_code_body(&output_body, failed, false)),
                            )
                            .when(omitted_after > 0, |d| {
                                d.child(div().text_size(px(11.)).text_color(content(0.4)).child(
                                    format!(
                                        "… {omitted_after} more lines (use Copy for full output)"
                                    ),
                                ))
                            })
                        }),
                )
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Body;
    use gpui::{TestAppContext, point};
    use monocode_core::transcript::Row;

    #[gpui::test]
    fn search_pills_and_overflow_count_share_a_single_compact_row(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window.update(cx, |view, _, cx| {
            let mut call = ToolCall::new("search", "Bash");
            call.input = r#"{"command":"rg -n 'model_settings_menu|render_model_settings|self.models|models.clone' src"}"#.into();
            call.state = ToolState::Completed;
            view.patch(0, vec![
                Row { role: "user".into(), text: "Find model settings".into(), first: true, sent_at: None },
                Row { role: "tool".into(), text: serde_json::to_string(&call).unwrap(), first: true, sent_at: None },
            ], cx);
            view.work_folds.insert(1, true);
            view.phases.insert(1, true);
            view.rebuild(0, cx);
        }).unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for width in [900., 320.] {
            visual.simulate_resize(gpui::size(px(width), px(600.)));
            visual.run_until_parked();
            let row = visual.debug_bounds("tool-1").expect("search row");
            let first = visual
                .debug_bounds("tool-search-pill-1-0")
                .expect("first pattern");
            let second = visual
                .debug_bounds("tool-search-pill-1-1")
                .expect("second pattern");
            let more = visual
                .debug_bounds("tool-search-more-1")
                .expect("overflow count");
            assert_eq!(first.size.height, px(24.));
            assert_eq!(second.size.height, first.size.height);
            assert_eq!(more.size.height, first.size.height);
            assert_eq!(more.center().y, first.center().y);
            assert!(more.right() <= row.right());
            assert!(visual.debug_bounds("tool-search-pill-1-2").is_none());
            assert!(visual.debug_bounds("tool-input-toggle-1").is_none());
            visual.simulate_click(more.center(), Default::default());
            visual.run_until_parked();
            assert_eq!(
                visual.debug_bounds("tool-1").unwrap().size.height,
                row.size.height
            );
        }
    }

    #[gpui::test]
    fn chained_commands_show_step_chips_and_expand_into_steps(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window.update(cx, |view, _, cx| {
            let mut call = ToolCall::new("chain", "Bash");
            call.input = serde_json::json!({
                "command": "cd /repo && git status --short && cat package.json && sed -n '1,260p' scripts/build-native.mjs && sed -n '1,260p' scripts/dev-native.mjs",
                "description": "Inspect the native build scripts",
            })
            .to_string();
            call.state = ToolState::Completed;
            view.patch(0, vec![
                Row { role: "user".into(), text: "Check the build".into(), first: true, sent_at: None },
                Row { role: "tool".into(), text: serde_json::to_string(&call).unwrap(), first: true, sent_at: None },
            ], cx);
            view.work_folds.insert(1, true);
            view.phases.insert(1, true);
            view.rebuild(0, cx);
        }).unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        for width in [900., 320.] {
            visual.simulate_resize(gpui::size(px(width), px(600.)));
            visual.run_until_parked();
            let row = visual.debug_bounds("tool-1").expect("chain row");
            // `cd` is plumbing: git status, package.json, build-native.mjs, then +1.
            let first = visual
                .debug_bounds("tool-step-chip-1-0")
                .expect("first chip");
            let more = visual.debug_bounds("tool-step-more-1").expect("overflow");
            assert!(visual.debug_bounds("tool-step-chip-1-2").is_some());
            assert!(visual.debug_bounds("tool-step-chip-1-3").is_none());
            assert_eq!(more.center().y, first.center().y);
            assert!(more.right() <= row.right());
            assert!(row.size.height <= px(32.));
            assert!(visual.debug_bounds("tool-steps-1").is_none());
        }
        let row = visual.debug_bounds("tool-1").unwrap();
        visual.simulate_click(
            point(row.right() - px(8.), row.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        let steps = visual.debug_bounds("tool-steps-1").expect("expanded steps");
        assert!(steps.size.height >= px(100.));
    }

    #[gpui::test]
    fn grouped_tool_rows_stay_compact_when_clicked(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                let row = |role: &str, text: String| Row {
                    role: role.into(),
                    text,
                    first: true,
                    sent_at: None,
                };
                let mut call = ToolCall::new("read", "commandExecution");
                call.input = r#"{"command":"/bin/zsh -lc 'cat src/lib.rs'","cwd":"/repo"}"#.into();
                call.output = "pub fn main() {}".into();
                call.state = ToolState::Completed;
                let mut failed = ToolCall::new("run", "Bash");
                failed.input = r#"{"command":"npm run build"}"#.into();
                failed.output = "Build failed".into();
                failed.state = ToolState::Failed;
                view.patch(
                    0,
                    vec![
                        row("user", "Inspect".into()),
                        row("tool", serde_json::to_string(&call).unwrap()),
                        row("tool", serde_json::to_string(&failed).unwrap()),
                        row("assistant", "Done".into()),
                    ],
                    cx,
                );
                view.work_folds.insert(1, true);
                view.phases.insert(1, true);
                view.rebuild(0, cx);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        let caption = visual
            .debug_bounds("tool-1")
            .expect("the grouped tool is visible");
        // Clicking the caption does not open raw command/output details.
        visual.simulate_click(
            point(caption.right() - px(4.), caption.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        window
            .update(visual, |view, _, _| {
                assert!(!view.expanded.contains(&1));
                let calls: Vec<_> = view
                    .rows
                    .iter()
                    .filter_map(|row| match &row.body {
                        Body::Tool { call, .. } => Some(call),
                        _ => None,
                    })
                    .collect();
                assert_eq!(calls.len(), 2);
                assert_eq!(calls[0].presentation().action, "Read");
                assert_eq!(calls[1].state, ToolState::Failed);
            })
            .unwrap();
        assert!(visual.debug_bounds("tool-target-1").is_some());
        assert!(visual.debug_bounds("tool-input-toggle-1").is_none());
    }

    #[gpui::test]
    fn reasoning_and_tools_share_the_phase_rail_and_command_count(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        window
            .update(cx, |view, _, cx| {
                let row = |role: &str, text: &str| Row {
                    role: role.into(),
                    text: text.into(),
                    first: true,
                    sent_at: None,
                };
                let tool = |id: &str, name: &str, input: &str| {
                    let mut call = ToolCall::new(id, name);
                    call.input = input.into();
                    call.state = ToolState::Completed;
                    row("tool", &serde_json::to_string(&call).unwrap())
                };
                view.patch(
                    0,
                    vec![
                        row("user", "Check"),
                        row("assistant", "I'll inspect the connector."),
                        tool("run1", "Bash", r#"{"command":"pwd"}"#),
                        tool("read", "Read", r#"{"file_path":"src/transcript.rs"}"#),
                        row("reasoning", " \n"),
                        tool("find", "Grep", r#"{"pattern":"fn tool"}"#),
                        row(
                            "reasoning",
                            "**The connector is shared.**\n\nCheck its callers.",
                        ),
                        tool("run2", "Bash", r#"{"command":"cargo test"}"#),
                        row("assistant", "Done"),
                    ],
                    cx,
                );
                view.work_folds.insert(1, true);
                view.phases.insert(2, true);
                view.expanded.insert(6);
                view.rebuild(0, cx);
                let phases: Vec<_> = view
                    .rows
                    .iter()
                    .filter_map(|row| match &row.body {
                        Body::Phase { title, group, .. } => Some((title.as_str(), *group)),
                        _ => None,
                    })
                    .collect();
                assert_eq!(phases, [("Ran 2 commands · Explored the project", 2)]);
                assert!(!view.rows.iter().any(|row| row.key.0 == 4));
                let thought: Vec<_> = view.rows.iter().filter(|row| row.key.0 == 6).collect();
                assert!(
                    thought
                        .iter()
                        .any(|row| matches!(row.body, Body::Reasoning))
                );
                assert!(
                    thought
                        .iter()
                        .any(|row| matches!(row.body, Body::Markdown(_)))
                );
                assert!(thought.iter().all(|row| row.phase_group() == Some(2)));
                assert_eq!(
                    view.rows
                        .iter()
                        .filter(|row| matches!(row.body, Body::Tool { .. }))
                        .count(),
                    4
                );
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();
        assert!(visual.debug_bounds("thinking-4").is_none());
        assert!(visual.debug_bounds("thinking-6").is_some());
        assert!(visual.debug_bounds("tool-7").is_some());
    }

    #[gpui::test]
    fn first_assistant_prose_replaces_all_streamed_initial_thoughts(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let view = cx.new(|_| TranscriptView::new());
        view.update(cx, |view, cx| {
            let row = |role: &str, text: &str| Row {
                role: role.into(),
                text: text.into(),
                first: true,
                sent_at: None,
            };
            view.streaming(true, cx);
            view.patch(
                0,
                vec![
                    row("user", "Check"),
                    row("reasoning", "Plan one"),
                    row("reasoning", "Plan two"),
                ],
                cx,
            );
            view.phases.insert(1, true);
            view.rebuild(0, cx);
            assert_eq!(
                view.rows
                    .iter()
                    .filter(|r| matches!(r.body, Body::Reasoning))
                    .count(),
                2
            );
            view.patch(3, vec![row("assistant", "I'll inspect the connector.")], cx);
            assert!(
                !view
                    .rows
                    .iter()
                    .any(|r| matches!(r.body, Body::Reasoning | Body::Phase { .. }))
            );
        });
    }

    #[gpui::test]
    fn a_lone_tool_call_gets_its_own_group_header(cx: &mut TestAppContext) {
        let view = cx.new(|_| TranscriptView::new());
        let row = |role: &str, text: String| Row {
            role: role.into(),
            text,
            first: true,
            sent_at: None,
        };
        let step = |id: &str, state: ToolState| {
            let mut call = ToolCall::new(id, "Bash");
            call.input = r#"{"command":"ls"}"#.into();
            call.state = state;
            row("tool", serde_json::to_string(&call).unwrap())
        };
        // The header's activity, if there is one.
        let header = |view: &TranscriptView| {
            view.rows.iter().find_map(|r| match &r.body {
                Body::Phase { active, .. } => Some(*active),
                _ => None,
            })
        };
        let ungrouped = |view: &TranscriptView| {
            view.rows
                .iter()
                .any(|r| matches!(r.body, Body::Tool { group: None, .. }))
        };
        view.update(cx, |view, cx| {
            view.smooth_reveal = false;
            view.work_folds.insert(1, true);
            view.streaming(true, cx);
            view.patch(
                0,
                vec![
                    row("user", "List files".into()),
                    step("first", ToolState::Completed),
                ],
                cx,
            );
            assert_eq!(
                header(view),
                Some(true),
                "one call already has a live header"
            );
            assert!(!ungrouped(view), "the call sits under its header");

            view.patch(2, vec![row("assistant", "Done".into())], cx);
            assert_eq!(header(view), Some(false), "an answer settles the header");

            cx.set_reduce_motion(true);
            view.work_folds.insert(1, false);
            view.rebuild(1, cx);
            assert_eq!(header(view), None, "collapsed work hides the header too");
        });
    }

    #[gpui::test]
    fn live_command_output_streams_inline_and_tools_expand_on_click(cx: &mut TestAppContext) {
        cx.update(|cx| cx.set_reduce_motion(true));
        let window = cx.update(|cx| {
            cx.open_window(Default::default(), |_, cx| {
                cx.new(|_| TranscriptView::new())
            })
            .unwrap()
        });
        let row = |role: &str, text: String| Row {
            role: role.into(),
            text,
            first: true,
            sent_at: None,
        };
        let mut running_cmd = ToolCall::new("test-run", "run_command");
        running_cmd.input = serde_json::json!({"CommandLine": "cargo test\necho done"}).to_string();
        running_cmd.output = (1..=12)
            .map(|i| format!("test case_{i} ... ok"))
            .collect::<Vec<_>>()
            .join("\n");
        running_cmd.state = ToolState::Running;

        window
            .update(cx, |view, _, cx| {
                view.streaming(true, cx);
                view.patch(
                    0,
                    vec![
                        row("user", "Run the tests".into()),
                        row("tool", serde_json::to_string(&running_cmd).unwrap()),
                    ],
                    cx,
                );
                view.phases.insert(1, true);
                view.rebuild(0, cx);
            })
            .unwrap();
        let visual = &mut gpui::VisualTestContext::from_window(window.into(), cx);
        visual.run_until_parked();

        // Live mode auto-shows the live output preview for a running command.
        assert!(
            visual.debug_bounds("tool-live-output-1").is_some(),
            "running command should show live output automatically"
        );
        assert!(visual.debug_bounds("tool-detail-1").is_none());

        // Switching to Expand mode hides auto-live preview until clicked.
        window
            .update(visual, |view, _, cx| {
                let prefs = crate::settings::Preferences {
                    tool_output: "expand".into(),
                    ..Default::default()
                };
                view.apply_preferences(&prefs, cx);
                view.phases.insert(1, true);
                view.rebuild(0, cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("tool-live-output-1").is_none());
        assert!(visual.debug_bounds("tool-output-badge-1").is_some());

        // Clicking the row expands the full detail drawer.
        let caption = visual.debug_bounds("tool-1").expect("tool row");
        visual.simulate_click(
            point(caption.right() - px(8.), caption.center().y),
            Default::default(),
        );
        visual.run_until_parked();
        assert!(
            visual.debug_bounds("tool-detail-1").is_some(),
            "clicking tool row should expand its detail drawer"
        );

        // Switching to Off mode hides non-error output disclosures.
        window
            .update(visual, |view, _, cx| {
                let prefs = crate::settings::Preferences {
                    tool_output: "off".into(),
                    ..Default::default()
                };
                view.apply_preferences(&prefs, cx);
                view.phases.insert(1, true);
                view.rebuild(0, cx);
            })
            .unwrap();
        visual.run_until_parked();
        assert!(visual.debug_bounds("tool-detail-1").is_none());
        assert!(visual.debug_bounds("tool-live-output-1").is_none());
        assert!(visual.debug_bounds("tool-output-badge-1").is_none());
    }

    #[test]
    fn tool_output_helpers_format_tails_badges_and_edit_diffs() {
        let lines = (1..=12)
            .map(|i| format!("line-{i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let (tail, omitted) = tail_preview(&lines, 4, 1024);
        assert_eq!(omitted, 8);
        assert_eq!(tail, "line-9\nline-10\nline-11\nline-12");

        assert_eq!(output_badge("ok\n", false), Some("ok".into()));
        assert_eq!(output_badge("a\nb\nc", false), Some("3 lines".into()));
        assert_eq!(output_badge("a\nb", true), Some("live · 2 lines".into()));

        let mut edit = ToolCall::new("e1", "Edit");
        edit.input = serde_json::json!({
            "file_path": "src/lib.rs",
            "old_string": "let a = 1;",
            "new_string": "let a = 2;"
        })
        .to_string();
        let shown = edit.presentation();
        let detail = format_tool_input(&edit, &shown, false).expect("edit diff");
        assert!(detail.is_diff);
        assert_eq!(detail.body, "- let a = 1;\n+ let a = 2;");
    }
}
