use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::{
    AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement,
    PathPromptOptions, Render, StatefulInteractiveElement, Styled, WeakEntity, Window, div,
    prelude::FluentBuilder, px,
};
use gpui_component::{
    Disableable, Sizable, WindowExt,
    button::{Button, ButtonVariants},
    input::{Input, InputState},
};
use serde_json::Value;

use crate::appearance::{Palette, mono};
use crate::http;
use crate::runner::{self, RunnerEntry, RunnerStatus};
use crate::workspace::Workspace;

use super::Workbench;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunnerPhase {
    Select,
    Running,
    Done,
}

pub struct RunnerState {
    pub phase: RunnerPhase,
    #[allow(dead_code)]
    pub node_id: String,
    pub checked: HashSet<String>,
    pub data_name: Option<String>,
    pub data_rows: Option<Vec<BTreeMap<String, String>>>,
    pub delay_ms: u32,
    pub entries: Vec<RunnerEntry>,
    pub expanded: HashSet<usize>,
    pub stop_requested: bool,
    pub end_reason: Option<&'static str>,
    pub data_error: Option<String>,
    pub notice: Option<String>,
}

pub(super) struct RunnerDialog {
    state: RunnerState,
    palette: Palette,
    workbench: WeakEntity<Workbench>,
    collection_name: String,
    workspace: Workspace,
    session: Arc<http::Session>,
    settings: Value,
    requests: Vec<Value>,
    delay_input: Entity<InputState>,
    stop: Arc<AtomicBool>,
}

impl RunnerDialog {
    pub(super) fn new(
        workbench: WeakEntity<Workbench>,
        workspace: Workspace,
        session: Arc<http::Session>,
        settings: Value,
        collection: &Value,
        requests: Vec<Value>,
        palette: Palette,
        delay_input: Entity<InputState>,
        _window: &mut Window,
        cx: &mut Context<Workbench>,
    ) -> Entity<Self> {
        let checked = requests
            .iter()
            .filter_map(|request| request["id"].as_str().map(str::to_owned))
            .collect();
        cx.new(|_cx| {
            let stop = Arc::new(AtomicBool::new(false));
            Self {
                state: RunnerState {
                    phase: RunnerPhase::Select,
                    node_id: collection["id"].as_str().unwrap_or_default().to_owned(),
                    checked,
                    data_name: None,
                    data_rows: None,
                    delay_ms: 0,
                    entries: Vec::new(),
                    expanded: HashSet::new(),
                    stop_requested: false,
                    end_reason: None,
                    data_error: None,
                    notice: None,
                },
                palette,
                workbench,
                collection_name: collection["name"]
                    .as_str()
                    .unwrap_or("Collection")
                    .to_owned(),
                workspace,
                session,
                settings,
                requests,
                delay_input,
                stop,
            }
        })
    }

    fn toggle(&mut self, id: &str, cx: &mut Context<Self>) {
        if !self.state.checked.remove(id) {
            self.state.checked.insert(id.to_owned());
        }
        cx.notify();
    }

    fn toggle_leaves(&mut self, ids: &[String], value: bool, cx: &mut Context<Self>) {
        toggle_leaves(&mut self.state.checked, ids, value);
        cx.notify();
    }

    fn choose_data(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Choose a CSV or JSON data file".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = (match picker.await {
                Ok(Ok(Some(mut paths))) => paths.pop(),
                _ => None,
            }) else {
                return;
            };
            let name = path
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "data".into());
            let parsed = std::fs::read_to_string(&path)
                .map_err(|error| format!("Could not read {}: {error}", path.display()))
                .and_then(|text| runner::parse_data_file(&text));
            let _ = this.update_in(cx, |this, _, cx| match parsed {
                Ok(rows) => {
                    let count = rows.len();
                    this.state.data_rows = Some(rows);
                    this.state.data_error = None;
                    let noun = if count == 1 {
                        "iteration"
                    } else {
                        "iterations"
                    };
                    this.state.data_name = Some(format!("{name} — {count} {noun}"));
                    cx.notify();
                }
                Err(error) => {
                    this.state.data_name = None;
                    this.state.data_rows = None;
                    this.state.data_error = Some(format!("Data file: {error}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.checked.is_empty() || self.state.phase == RunnerPhase::Running {
            return;
        }
        let checked = self
            .requests
            .iter()
            .filter(|request| {
                request["id"]
                    .as_str()
                    .is_some_and(|id| self.state.checked.contains(id))
            })
            .cloned()
            .collect::<Vec<_>>();
        let rows = self.state.data_rows.clone();
        let has_data_rows = rows.is_some();
        let delay = self.state.delay_ms as u64;
        self.state.entries = runner::plan_entries(&checked, rows.as_deref());
        self.state.expanded.clear();
        self.state.phase = RunnerPhase::Running;
        self.state.end_reason = None;
        self.stop.store(false, Ordering::SeqCst);
        cx.notify();

        let workspace = self.workspace.clone();
        let workspace_id = workspace.id.clone();
        let session = self.session.clone();
        let settings = self.settings.clone();
        let workbench = self.workbench.clone();
        let stop = self.stop.clone();
        cx.spawn_in(window, async move |this, cx| {
            let mut document_changed = false;
            let count = this
                .update_in(cx, |dialog, _, _| dialog.state.entries.len())
                .unwrap_or(0);
            for index in 0..count {
                if stop.load(Ordering::SeqCst) {
                    let _ = this.update_in(cx, |dialog, _, cx| {
                        dialog.state.entries[index].status = RunnerStatus::Skipped;
                        cx.notify();
                    });
                    continue;
                }
                let _ = this.update_in(cx, |dialog, _, cx| {
                    dialog.state.entries[index].status = RunnerStatus::Running;
                    cx.notify();
                });
                let (request, data) = this
                    .update_in(cx, |dialog, _, _| dialog.state.entries[index].clone_pair())
                    .unwrap_or_else(|_| (Value::Null, None));
                let located = workspace.find_request(request["id"].as_str().unwrap_or_default());
                let collection = located.as_ref().map(|item| item.collection);
                let ancestors = located
                    .as_ref()
                    .map(|item| item.ancestors.as_slice())
                    .unwrap_or_default();
                let environment = collection.and_then(|item| {
                    workspace
                        .environments
                        .iter()
                        .find(|environment| environment["id"] == item["environmentId"])
                });
                let (result, results, entry_writes) = crate::scripts::execute_one(
                    session.clone(),
                    &request,
                    collection,
                    ancestors,
                    environment,
                    &settings,
                    &workspace_id,
                    data.as_ref(),
                )
                .await;
                document_changed |= workbench
                    .update_in(cx, |view, _, _| {
                        apply_runner_writes(&mut view.doc, &workspace_id, &entry_writes)
                    })
                    .unwrap_or(false);
                let _ = this.update_in(cx, |dialog, _, cx| {
                    let entry = &mut dialog.state.entries[index];
                    entry.results = results;
                    entry.error = result.as_ref().err().cloned();
                    entry.response = result.ok().map(runner::retain_response);
                    entry.status = if runner::entry_failed(entry) {
                        RunnerStatus::Failed
                    } else {
                        RunnerStatus::Passed
                    };
                    cx.notify();
                });
                let (failed, stop_on_failure) = this
                    .update_in(cx, |dialog, _, _| {
                        (
                            runner::entry_failed(&dialog.state.entries[index]),
                            dialog.state.data_rows.is_none(),
                        )
                    })
                    .unwrap_or((false, false));
                if failed && stop_on_failure {
                    stop.store(true, Ordering::SeqCst);
                }
                if delay > 0 && index + 1 < count {
                    let mut waited = 0;
                    while waited < delay && !stop.load(Ordering::SeqCst) {
                        let step = delay.min(50);
                        tokio::time::sleep(Duration::from_millis(step)).await;
                        waited += step;
                    }
                }
            }
            let failed = this
                .update_in(cx, |dialog, _, _| {
                    dialog
                        .state
                        .entries
                        .iter()
                        .any(|entry| entry.status == RunnerStatus::Failed)
                })
                .unwrap_or(false);
            let end_reason = run_end_reason(stop.load(Ordering::SeqCst), failed, has_data_rows);
            let _ = this.update_in(cx, |dialog, _, cx| {
                for entry in &mut dialog.state.entries {
                    if entry.status == RunnerStatus::Pending {
                        entry.status = RunnerStatus::Skipped;
                    }
                }
                dialog.state.phase = RunnerPhase::Done;
                dialog.state.stop_requested = stop.load(Ordering::SeqCst);
                dialog.state.end_reason = Some(end_reason);
                cx.notify();
            });
            if document_changed {
                let _ = workbench.update_in(cx, |view, _, cx| {
                    view.changed(cx);
                    view.save_profile(cx);
                });
            }
        })
        .detach();
    }

    fn export(&mut self, format: &str, window: &mut Window, cx: &mut Context<Self>) {
        let summary = runner::RunSummary {
            collection: Some(&self.collection_name),
            data_file: self.state.data_name.as_deref(),
            delay_ms: self.state.delay_ms,
            end_reason: self.state.end_reason.unwrap_or("done"),
            entries: &self.state.entries,
        };
        let (content, extension) = if format == "junit" {
            (runner::junit_xml(summary), "xml")
        } else {
            (
                serde_json::to_string_pretty(&runner::runner_report(summary))
                    .unwrap_or_else(|_| "{}".into()),
                "json",
            )
        };
        let stamp = export_stamp(chrono::Utc::now());
        let name = format!("postlite-run.{stamp}.{extension}");
        let location = crate::export_path::last_dir();
        let picker = cx.prompt_for_new_path(&location, Some(&name));
        cx.spawn_in(window, async move |this, cx| {
            let Some(path) = picker.await.ok().and_then(|result| result.ok()).flatten() else {
                return;
            };
            let written = std::fs::write(&path, content)
                .map_err(|error| format!("Could not save report: {error}"));
            if written.is_ok() {
                crate::export_path::remember(&path);
            }
            let _ = this.update_in(cx, |dialog, _, cx| {
                dialog.state.notice = written.err();
                cx.notify();
            });
        })
        .detach();
    }
}

impl Render for RunnerDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = &self.palette;
        let subtitle = runner_subtitle(&self.state);
        let mut body = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .text_size(px(12.))
            .child(div().text_color(p.dim).child(subtitle));
        if let Some(notice) = self.state.notice.clone() {
            body = body.child(div().text_color(p.error).child(notice));
        }

        if self.state.phase == RunnerPhase::Select {
            let leaves = self
                .requests
                .iter()
                .filter_map(|request| request["id"].as_str().map(str::to_owned))
                .collect::<Vec<_>>();
            let all = !leaves.is_empty() && leaves.iter().all(|id| self.state.checked.contains(id));
            let runner = cx.entity().clone();
            body = body.child(
                Button::new("runner-all")
                    .ghost()
                    .small()
                    .label(format!("{} Select all", if all { "✓" } else { "○" }))
                    .on_click(move |_, _window, cx| {
                        let _ =
                            runner.update(cx, |dialog, cx| dialog.toggle_leaves(&leaves, !all, cx));
                    }),
            );
            for (index, request) in self.requests.iter().enumerate() {
                let id = request["id"].as_str().unwrap_or_default().to_owned();
                let name = request["name"].as_str().unwrap_or("Request").to_owned();
                let checked = self.state.checked.contains(&id);
                let this = cx.entity().clone();
                body = body.child(
                    Button::new(("runner-request", index))
                        .ghost()
                        .small()
                        .label(format!("{} {name}", if checked { "✓" } else { "○" }))
                        .on_click(move |_, _, cx| {
                            let _ = this.update(cx, |dialog, cx| dialog.toggle(&id, cx));
                        }),
                );
            }
            body = body.child(div().text_color(p.dim).child(selection_label(
                self.state.checked.len(),
                self.requests.len(),
            )));
            let this = cx.entity().clone();
            body = body.child(
                Button::new("runner-data")
                    .outline()
                    .small()
                    .label(
                        self.state
                            .data_error
                            .clone()
                            .or_else(|| self.state.data_name.clone())
                            .unwrap_or_else(|| "No data file — each request runs once".into()),
                    )
                    .on_click(move |_, window, cx| {
                        let _ = this.update(cx, |dialog, cx| dialog.choose_data(window, cx));
                    }),
            );
            let delay = self.delay_input.clone();
            body = body
                .child(div().text_color(p.dim).child("Delay between requests (ms)"))
                .child(Input::new(&delay).w(px(120.)).appearance(false));
        }

        if self.state.phase == RunnerPhase::Done || self.state.phase == RunnerPhase::Running {
            let mut last_iteration: Option<usize> = None;
            for (index, entry) in self.state.entries.iter().enumerate() {
                if self.state.data_rows.is_some() && entry.iteration != last_iteration {
                    last_iteration = entry.iteration;
                    if let Some(iteration) = entry.iteration {
                        body = body.child(
                            div()
                                .mt(px(4.))
                                .text_size(px(11.))
                                .text_color(p.dim)
                                .child(format!("Iteration {iteration}")),
                        );
                    }
                }
                let name = entry.request["name"].as_str().unwrap_or("Request");
                let method = entry.request["method"].as_str().unwrap_or("GET");
                let mark = match entry.status {
                    RunnerStatus::Passed => "✓",
                    RunnerStatus::Failed => "✕",
                    RunnerStatus::Running => "…",
                    _ => "–",
                };
                let color = match entry.status {
                    RunnerStatus::Passed => p.ok,
                    RunnerStatus::Failed => p.error,
                    _ => p.dim,
                };
                let expandable = is_expandable(entry.status);
                let expanded = self.state.expanded.contains(&index);
                let mut head = div()
                    .id(("runner-row", index))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(4.))
                    .py(px(2.))
                    .rounded(px(p.appearance.chip_radius))
                    .when(expandable, |row| {
                        row.cursor_pointer().hover(|style| style.bg(p.hover))
                    })
                    .child(div().text_color(color).child(mark))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_family(mono())
                            .text_color(p.dim)
                            .child(method.to_owned()),
                    )
                    .child(div().flex_1().min_w_0().truncate().child(name.to_owned()))
                    .child(
                        div()
                            .text_size(px(11.))
                            .text_color(p.dim)
                            .child(entry_meta(entry)),
                    );
                if expandable {
                    let this = cx.entity().clone();
                    head = head.on_click(move |_, _, cx| {
                        let _ = this.update(cx, |dialog, cx| {
                            if !dialog.state.expanded.remove(&index) {
                                dialog.state.expanded.insert(index);
                            }
                            cx.notify();
                        });
                    });
                }
                body = body.child(head);
                if expanded {
                    body = body.child(runner_detail(entry, p));
                }
            }
        }

        let this = cx.entity().clone();
        let mut actions = div().flex().gap(px(8.));
        if self.state.phase == RunnerPhase::Select {
            let runner = this.clone();
            actions = actions.child(
                Button::new("runner-start")
                    .primary()
                    .small()
                    .label("Run")
                    .disabled(self.state.checked.is_empty())
                    .on_click(move |_, window, cx| {
                        let _ = runner.update(cx, |dialog, cx| {
                            dialog.state.delay_ms = runner::clamp_delay(
                                dialog
                                    .delay_input
                                    .read(cx)
                                    .value()
                                    .trim()
                                    .parse::<i64>()
                                    .unwrap_or(0),
                            );
                            dialog.run(window, cx)
                        });
                    }),
            );
        } else if self.state.phase == RunnerPhase::Running {
            let stopper = this.clone();
            actions = actions.child(
                Button::new("runner-stop")
                    .outline()
                    .small()
                    .label("Stop")
                    .on_click(move |_, _, cx| {
                        let _ = stopper.update(cx, |dialog, cx| {
                            dialog.stop.store(true, Ordering::SeqCst);
                            dialog.state.stop_requested = true;
                            cx.notify();
                        });
                    }),
            );
        }
        if self.state.phase == RunnerPhase::Done {
            let exporter = this.clone();
            actions = actions
                .child(
                    Button::new("runner-json")
                        .ghost()
                        .small()
                        .label("Export JSON")
                        .on_click(move |_, window, cx| {
                            let _ =
                                exporter.update(cx, |dialog, cx| dialog.export("json", window, cx));
                        }),
                )
                .child({
                    let exporter = this.clone();
                    Button::new("runner-junit")
                        .ghost()
                        .small()
                        .label("Export JUnit")
                        .on_click(move |_, window, cx| {
                            let _ = exporter
                                .update(cx, |dialog, cx| dialog.export("junit", window, cx));
                        })
                });
        }
        body = body.capture_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" && this.state.phase == RunnerPhase::Running {
                this.stop.store(true, Ordering::SeqCst);
                this.state.stop_requested = true;
                cx.notify();
                cx.stop_propagation();
            }
        }));
        body.child(actions)
    }
}

impl RunnerEntry {
    fn clone_pair(&self) -> (Value, Option<BTreeMap<String, String>>) {
        (self.request.clone(), self.data.clone())
    }
}

pub fn selection_label(checked: usize, total: usize) -> String {
    format!("{checked} of {total} selected")
}

pub fn toggle_leaves(checked: &mut HashSet<String>, leaves: &[String], value: bool) {
    for id in leaves {
        if value {
            checked.insert(id.clone());
        } else {
            checked.remove(id);
        }
    }
}

pub fn export_stamp(now: chrono::DateTime<chrono::Utc>) -> String {
    now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
        .replace([':', '.'], "-")
}

pub fn is_expandable(status: RunnerStatus) -> bool {
    matches!(status, RunnerStatus::Passed | RunnerStatus::Failed)
}

pub fn entry_meta(entry: &RunnerEntry) -> String {
    match entry.status {
        RunnerStatus::Pending | RunnerStatus::Skipped => "Not run".to_owned(),
        RunnerStatus::Running => "Running…".to_owned(),
        _ => {
            if let Some(error) = entry.error.as_deref().or_else(|| {
                entry
                    .response
                    .as_ref()
                    .and_then(|response| response.wire.error.as_deref())
            }) {
                return format!("Error · {error}");
            }
            match entry.response.as_ref() {
                Some(response) => {
                    let passed = entry.results.iter().filter(|result| result.passed).count();
                    format!(
                        "{} · {} ms · {}/{} tests",
                        response.wire.status,
                        response.wire.elapsed_ms,
                        passed,
                        entry.results.len()
                    )
                }
                None => "No response".to_owned(),
            }
        }
    }
}

fn runner_detail(entry: &RunnerEntry, p: &Palette) -> Div {
    let mut detail = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .ml(px(24.))
        .mb(px(4.))
        .pl(px(8.))
        .border_l_1()
        .border_color(p.line)
        .text_size(px(11.));
    if entry.results.is_empty() {
        detail = detail.child(div().text_color(p.dim).child("– No tests"));
    }
    for result in &entry.results {
        let (mark, color) = if result.passed {
            ("✓", p.ok)
        } else {
            ("✕", p.error)
        };
        let mut line = div()
            .flex()
            .gap(px(6.))
            .child(div().text_color(color).child(mark))
            .child(div().text_color(p.text).child(result.name.clone()));
        if let Some(message) = result.message.as_deref().filter(|text| !text.is_empty()) {
            line = line.child(div().text_color(p.dim).child(format!("— {message}")));
        }
        detail = detail.child(line);
    }
    let body = entry
        .response
        .as_ref()
        .map(|response| response.wire.body.clone())
        .unwrap_or_default();
    if !body.is_empty() {
        detail = detail.child(
            div()
                .max_h(px(160.))
                .overflow_hidden()
                .rounded(px(4.))
                .bg(p.panel)
                .border_1()
                .border_color(p.line)
                .p(px(6.))
                .font_family(mono())
                .text_size(px(10.5))
                .text_color(p.dim)
                .child(body),
        );
    }
    detail
}

pub(crate) fn apply_runner_writes(
    document: &mut crate::workspace::Document,
    workspace_id: &str,
    writes: &[crate::scripts::VariableWrite],
) -> bool {
    let mut changed = false;
    for workspace in &mut document.workspaces {
        if workspace.id != workspace_id {
            continue;
        }
        for write in writes {
            changed |= crate::workspace_edit::apply_variable_write(workspace, write).is_ok();
        }
    }
    changed
}

pub fn run_end_reason(stop_requested: bool, failed: bool, has_data_rows: bool) -> &'static str {
    runner::finish_reason(stop_requested, failed && !has_data_rows)
}

pub fn runner_subtitle(state: &RunnerState) -> String {
    match state.phase {
        RunnerPhase::Select => "Requests run in tree order through the same pipeline as Send. The run stops at the first failure.".into(),
        RunnerPhase::Running => {
            if let Some(rows) = state.data_rows.as_ref() {
                let iterations = if rows.len() == 1 { "iteration" } else { "iterations" };
                let requests = if state.checked.len() == 1 { "request" } else { "requests" };
                format!(
                    "Running {} {} × {} {}. Failed iterations continue.",
                    rows.len(), iterations, state.checked.len(), requests
                )
            } else {
                "Running…".into()
            }
        }
        RunnerPhase::Done => {
            let suffix = "Results are view-only — nothing is saved.";
            match state.end_reason {
                Some("failed") => format!("Stopped at the first failure. {suffix}"),
                Some("stopped") => format!("Stopped. {suffix}"),
                _ => {
                    let failed = state
                        .entries
                        .iter()
                        .filter(|entry| entry.status == RunnerStatus::Failed)
                        .count();
                    if let Some(rows) = state.data_rows.as_ref() {
                        let iterations = if rows.len() == 1 { "iteration" } else { "iterations" };
                        if failed == 0 {
                            format!(
                                "All requests passed across {} {}. {suffix}",
                                rows.len(), iterations
                            )
                        } else {
                            let requests = if failed == 1 { "request" } else { "requests" };
                            format!(
                                "Completed {} {} — {} failed {}. {suffix}",
                                rows.len(), iterations, failed, requests
                            )
                        }
                    } else {
                        format!("All requests passed. {suffix}")
                    }
                }
            }
        }
    }
}

impl Workbench {
    pub(super) fn open_runner(&self, node_id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(collection) =
            super::workspace_ui::find_node(&self.workspace().collections, &node_id).cloned()
        else {
            return;
        };
        let requests = runner::collect_requests(&collection)
            .into_iter()
            .filter(|node| node["kind"] == "request" || node["items"].is_null())
            .collect::<Vec<_>>();
        if requests.is_empty() {
            return;
        }
        let delay_input = cx.new(|cx| InputState::new(window, cx).placeholder("0"));
        let workspace = self.workspace().clone();
        let session = self.session.clone();
        let settings = self.doc.settings.clone();
        let palette = self.palette.clone();
        let weak = cx.entity().downgrade();
        let dialog = RunnerDialog::new(
            weak,
            workspace,
            session,
            settings,
            &collection,
            requests,
            palette,
            delay_input,
            window,
            cx,
        );
        window.open_dialog(cx, move |dialog_view, _, _| {
            dialog_view
                .title(format!(
                    "Run “{}”",
                    collection["name"].as_str().unwrap_or("Collection")
                ))
                .width(px(640.))
                .alert()
                .child(dialog.clone())
        });
    }
}

#[cfg(test)]
mod runner_ui_tests {
    use super::*;
    use crate::scripts::{VariableScope, VariableWrite};
    use crate::workspace::Document;
    use serde_json::json;

    fn state(phase: RunnerPhase) -> RunnerState {
        RunnerState {
            phase,
            node_id: "c".into(),
            checked: HashSet::new(),
            data_name: None,
            data_rows: None,
            delay_ms: 0,
            entries: Vec::new(),
            expanded: HashSet::new(),
            stop_requested: false,
            end_reason: None,
            data_error: None,
            notice: None,
        }
    }

    fn entry(status: RunnerStatus) -> RunnerEntry {
        RunnerEntry {
            request: json!({"id": "a", "name": "Login", "method": "GET", "url": "https://a.test"}),
            data: None,
            iteration: None,
            status,
            response: None,
            error: None,
            results: Vec::new(),
        }
    }

    #[test]
    fn selection_defaults_to_every_leaf_and_toggles_folders() {
        let leaves = vec!["a".to_owned(), "b".to_owned(), "c".to_owned()];
        let mut checked = leaves.iter().cloned().collect::<HashSet<_>>();
        assert_eq!(
            selection_label(checked.len(), leaves.len()),
            "3 of 3 selected"
        );
        toggle_leaves(&mut checked, &leaves, false);
        assert!(checked.is_empty());
        assert_eq!(
            selection_label(checked.len(), leaves.len()),
            "0 of 3 selected"
        );
        toggle_leaves(&mut checked, &leaves, true);
        assert_eq!(checked.len(), 3);
    }

    #[test]
    fn the_export_stamp_matches_the_webview() {
        let now = chrono::DateTime::parse_from_rfc3339("2026-12-04T14:33:37.123Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        assert_eq!(export_stamp(now), "2026-12-04T14-33-37-123Z");
    }

    #[test]
    fn only_finished_entries_can_expand() {
        assert!(!is_expandable(RunnerStatus::Pending));
        assert!(!is_expandable(RunnerStatus::Running));
        assert!(!is_expandable(RunnerStatus::Skipped));
        assert!(is_expandable(RunnerStatus::Passed));
        assert!(is_expandable(RunnerStatus::Failed));
    }

    #[test]
    fn entry_meta_surfaces_transport_errors_and_http_status() {
        assert_eq!(entry_meta(&entry(RunnerStatus::Pending)), "Not run");

        let mut failed = entry(RunnerStatus::Failed);
        assert_eq!(entry_meta(&failed), "No response");
        failed.error = Some("connection refused".into());
        assert_eq!(entry_meta(&failed), "Error · connection refused");

        let mut passed = entry(RunnerStatus::Passed);
        passed.response = Some(http::Response {
            wire: postlite_core::ResponsePayload {
                status: 201,
                status_text: "Created".into(),
                body: String::new(),
                body_b64: None,
                headers: Vec::new(),
                truncated: false,
                elapsed_ms: 42,
                size_bytes: 0,
                error: None,
                note: None,
            },
            pretty: None,
            tests: Vec::new(),
        });
        passed.results.push(crate::scripts::TestResult {
            name: "ok".into(),
            passed: true,
            message: None,
        });
        assert_eq!(entry_meta(&passed), "201 · 42 ms · 1/1 tests");
    }

    #[test]
    fn runner_writes_reach_the_workspace_immediately() {
        let mut document = Document::default();
        document.workspaces[0].collections = vec![json!({
            "id": "c", "name": "API", "variables": [], "items": []
        })];
        let workspace_id = document.workspaces[0].id.clone();
        let first = vec![VariableWrite {
            scope: VariableScope::Collection("API".into()),
            key: "token".into(),
            value: "one".into(),
            remove: false,
        }];
        assert!(apply_runner_writes(&mut document, &workspace_id, &first));
        assert_eq!(
            document.workspaces[0].collections[0]["variables"][0]["value"],
            "one"
        );

        let second = vec![VariableWrite {
            scope: VariableScope::Collection("API".into()),
            key: "token".into(),
            value: "two".into(),
            remove: false,
        }];
        assert!(apply_runner_writes(&mut document, &workspace_id, &second));
        assert_eq!(
            document.workspaces[0].collections[0]["variables"][0]["value"],
            "two"
        );
    }

    #[test]
    fn data_row_failures_do_not_report_stopped_at_first_failure() {
        assert_eq!(run_end_reason(false, true, true), "done");
        assert_eq!(run_end_reason(false, true, false), "failed");
        assert_eq!(run_end_reason(true, false, true), "stopped");
    }

    #[test]
    fn runner_subtitle_matches_reference() {
        let select = state(RunnerPhase::Select);
        assert_eq!(
            runner_subtitle(&select),
            "Requests run in tree order through the same pipeline as Send. The run stops at the first failure."
        );

        let mut running = state(RunnerPhase::Running);
        running.entries = vec![entry(RunnerStatus::Running), entry(RunnerStatus::Pending)];
        assert_eq!(runner_subtitle(&running), "Running…");
        running.data_name = Some("data.csv".into());
        running.data_rows = Some(vec![BTreeMap::new(), BTreeMap::new()]);
        running.checked = ["a".to_owned(), "b".to_owned()].into_iter().collect();
        assert_eq!(
            runner_subtitle(&running),
            "Running 2 iterations × 2 requests. Failed iterations continue."
        );

        let mut done = state(RunnerPhase::Done);
        done.end_reason = Some("failed");
        assert_eq!(
            runner_subtitle(&done),
            "Stopped at the first failure. Results are view-only — nothing is saved."
        );
        done.end_reason = Some("stopped");
        assert_eq!(
            runner_subtitle(&done),
            "Stopped. Results are view-only — nothing is saved."
        );
        done.end_reason = Some("done");
        done.entries = vec![entry(RunnerStatus::Passed)];
        assert_eq!(
            runner_subtitle(&done),
            "All requests passed. Results are view-only — nothing is saved."
        );
        done.data_rows = Some(vec![BTreeMap::new(), BTreeMap::new()]);
        done.entries = vec![entry(RunnerStatus::Failed)];
        assert_eq!(
            runner_subtitle(&done),
            "Completed 2 iterations — 1 failed request. Results are view-only — nothing is saved."
        );
    }
}
