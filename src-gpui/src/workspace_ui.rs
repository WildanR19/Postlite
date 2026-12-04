use super::{Rail, Workbench, name, val};
use gpui::{AppContext, Context, ParentElement, PathPromptOptions, Styled, Window, div, px};
use gpui_component::{
    WindowExt,
    button::Button,
    input::{Input, InputState},
};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use crate::{postman, workspace::Workspace, workspace_edit};

#[derive(Clone)]
pub(super) enum NameAction {
    Workspace,
    WorkspaceRename(String),
    Collection,
    Environment,
    Folder(String),
    Rename(String),
    Variable {
        environment: String,
        index: usize,
        field: &'static str,
    },
}

impl Workbench {
    pub(super) fn ask_name(
        &mut self,
        title: &'static str,
        action: NameAction,
        initial: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let masked = if let NameAction::Variable {
            environment,
            index,
            field: "value",
        } = &action
        {
            self.variable_resource(environment)
                .is_some_and(|node| node["variables"][*index]["secret"] == true)
        } else {
            false
        };
        let input = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(title)
                .masked(masked)
        });
        input.update(cx, |state, cx| {
            state.set_value(initial.to_owned(), window, cx)
        });
        let dialog_input = input.clone();
        let workbench = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let state = dialog_input.clone();
            let view = workbench.clone();
            let action = action.clone();
            dialog
                .title(title)
                .confirm()
                .child(Input::new(&dialog_input))
                .on_ok(move |_, window, cx| {
                    let value = state.read(cx).value().to_string();
                    let value = if matches!(action, NameAction::Variable { field: "value", .. }) {
                        value.as_str()
                    } else {
                        value.trim()
                    };
                    if value.is_empty() && !matches!(action, NameAction::Variable { .. }) {
                        return false;
                    }
                    view.update(cx, |this, cx| this.named(action.clone(), value, window, cx))
                        .is_ok()
                })
        });
        input.update(cx, |state, cx| state.focus(window, cx));
    }

    fn named(
        &mut self,
        action: NameAction,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            NameAction::Workspace => {
                let index = self.doc.workspaces.len();
                self.doc
                    .workspaces
                    .push(Workspace::new(uuid::Uuid::new_v4().to_string(), value));
                self.activate_workspace(index, window, cx);
            }
            NameAction::WorkspaceRename(id) => {
                if let Some(workspace) = self
                    .doc
                    .workspaces
                    .iter_mut()
                    .find(|workspace| workspace.id == id)
                {
                    workspace.name = value.to_owned();
                    self.changed(cx);
                }
            }
            NameAction::Collection => {
                let id = workspace_edit::create_collection(self.workspace_mut(), value);
                self.expanded.insert(id);
                self.active_rail = Rail::Collections;
                self.rail_visible = true;
                self.changed(cx);
            }
            NameAction::Environment => {
                let id = workspace_edit::create_environment(self.workspace_mut(), value);
                self.open_tab(json!({"kind":"environment","envId":id}), window, cx);
            }
            NameAction::Folder(parent) => {
                if let Some(id) =
                    workspace_edit::create_folder(self.workspace_mut(), &parent, value)
                {
                    self.expanded.extend([parent, id]);
                    self.changed(cx);
                }
            }
            NameAction::Rename(id) => {
                if workspace_edit::rename_node(self.workspace_mut(), &id, value) {
                    self.changed(cx);
                }
            }
            NameAction::Variable {
                environment,
                index,
                field,
            } => {
                if let Some(row) = self.environment_row(&environment, index) {
                    row[field] = json!(value);
                    self.changed(cx);
                }
            }
        }
    }

    pub(super) fn remove_resource(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.doc.settings["general"]["confirmBeforeDelete"] == false {
            self.delete_resource(&id, window, cx);
            return;
        }
        let view = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let view = view.clone();
            let id = id.clone();
            dialog
                .title("Delete item?")
                .confirm()
                .child("This removes the item from the workspace.")
                .on_ok(move |_, window, cx| {
                    let _ = view.update(cx, |this, cx| this.delete_resource(&id, window, cx));
                    true
                })
        });
    }

    fn delete_resource(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_url(cx);
        let workspace = self.workspace();
        let owners =
            super::oauth_ui::oauth_owners(&workspace.id, find_node(&workspace.collections, id));
        if workspace_edit::delete_node(self.workspace_mut(), id) {
            self.forget_oauth(owners, cx);
            self.expanded.remove(id);
            if self.selected_node.as_deref() == Some(id) {
                self.selected_node = None;
            }
            self.present_active(window, cx);
            self.changed(cx);
        }
    }

    /// Copy a collection, folder, or request next to itself. Tabs stay on the
    /// original; the copy is a separate node with fresh ids.
    pub(super) fn duplicate_resource(&mut self, id: String, cx: &mut Context<Self>) {
        if workspace_edit::duplicate_node(self.workspace_mut(), &id).is_some() {
            self.expanded.insert(id);
            self.changed(cx);
        }
        cx.notify();
    }

    /// Pick the workspace a collection should move to.
    pub(super) fn open_move_dialog(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let targets = self
            .doc
            .workspaces
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != self.doc.active_workspace)
            .map(|(_, workspace)| (workspace.id.clone(), workspace.name.clone()))
            .collect::<Vec<_>>();
        let entity = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let mut body = div().flex().flex_col().gap(px(6.));
            if targets.is_empty() {
                body = body.child("There is no other workspace yet.");
            }
            for (index, (workspace_id, workspace_name)) in targets.iter().enumerate() {
                let entity = entity.clone();
                let collection = id.clone();
                let target = workspace_id.clone();
                body = body.child(
                    Button::new(("move-to-workspace", index))
                        .outline()
                        .label(workspace_name.clone())
                        .on_click(move |_, window, cx| {
                            window.close_dialog(cx);
                            let _ = entity.update(cx, |this, cx| {
                                this.move_collection_to(&collection, &target, cx)
                            });
                        }),
                );
            }
            dialog
                .title("Move to another workspace")
                .width(px(420.))
                .child(body)
        });
    }

    fn move_collection_to(&mut self, id: &str, target: &str, cx: &mut Context<Self>) {
        match workspace_edit::move_collection(&mut self.doc, id, target) {
            Ok(_) => {
                self.expanded.remove(id);
                if self.selected_node.as_deref() == Some(id) {
                    self.selected_node = None;
                }
                self.changed(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    fn variable_resource(&self, id: &str) -> Option<&Value> {
        let workspace = self.workspace();
        workspace
            .environments
            .iter()
            .find(|env| env["id"] == id)
            .or_else(|| find_node(&workspace.collections, id))
    }

    fn variable_resource_mut(&mut self, id: &str) -> Option<&mut Value> {
        let workspace = self.workspace_mut();
        workspace
            .environments
            .iter_mut()
            .find(|env| env["id"] == id)
            .or_else(|| workspace_edit::find_node_mut(&mut workspace.collections, id))
    }

    pub(super) fn environment_row(&mut self, id: &str, index: usize) -> Option<&mut Value> {
        self.variable_resource_mut(id)?["variables"]
            .as_array_mut()?
            .get_mut(index)
    }

    pub(super) fn add_variable(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(resource) = self.variable_resource_mut(&id) else {
            return;
        };
        if !resource["variables"].is_array() {
            resource["variables"] = json!([]);
        }
        if let Some(rows) = resource["variables"].as_array_mut() {
            let index = rows.len();
            rows.push(json!({"key":"","value":"","enabled":true,"secret":false}));
            self.changed(cx);
            self.ask_name(
                "Variable key",
                NameAction::Variable {
                    environment: id,
                    index,
                    field: "key",
                },
                "",
                window,
                cx,
            );
        }
    }

    pub(super) fn remove_variable(&mut self, id: &str, index: usize, cx: &mut Context<Self>) {
        if let Some(rows) = self
            .variable_resource_mut(id)
            .and_then(|node| node["variables"].as_array_mut())
            && index < rows.len()
        {
            rows.remove(index);
            self.changed(cx);
        }
    }

    pub(super) fn confirm_workspace_delete(
        &mut self,
        id: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = weak.clone();
            let id = id.clone();
            dialog
                .title("Delete workspace?")
                .confirm()
                .child("This removes its collections, environments, tabs, and history.")
                .on_ok(move |_, window, cx| {
                    let _ = entity.update(cx, |this, cx| this.delete_workspace(&id, window, cx));
                    true
                })
        });
    }

    fn delete_workspace(&mut self, id: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self
            .doc
            .workspaces
            .iter()
            .position(|workspace| workspace.id == id)
        else {
            return;
        };
        self.sync_url(cx);
        let old_active = self.doc.active_workspace;
        if index == old_active {
            self.dismiss_cookies(window, cx);
        }
        let removed = self.doc.workspaces.remove(index);
        self.forget_oauth(
            super::oauth_ui::oauth_owners(
                &removed.id,
                removed.collections.iter().chain(&removed.tabs),
            ),
            cx,
        );
        self.purge_cookies(removed.id, cx);
        self.results.retain(|(workspace, _), _| workspace != id);
        self.pending.retain(|(workspace, _), _| workspace != id);
        if self.doc.workspaces.is_empty() {
            self.doc.workspaces.push(Workspace::new(
                uuid::Uuid::new_v4().to_string(),
                "My Workspace",
            ));
        }
        self.doc.active_workspace = if index < old_active {
            old_active - 1
        } else {
            old_active.min(self.doc.workspaces.len() - 1)
        };
        self.expanded.clear();
        self.selected_node = None;
        self.present_active(window, cx);
        self.changed(cx);
    }

    pub(super) fn clear_history(&self, window: &mut Window, cx: &mut Context<Self>) {
        let weak = cx.entity().downgrade();
        window.open_dialog(cx, move |dialog, _, _| {
            let entity = weak.clone();
            dialog
                .title("Clear history?")
                .confirm()
                .child("This removes all request history for this workspace.")
                .on_ok(move |_, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.workspace_mut().history.clear();
                        this.changed(cx);
                    });
                    true
                })
        });
    }

    pub(super) fn save_request_to(&mut self, id: &str, cx: &mut Context<Self>) {
        self.sync_url(cx);
        let Some(request) = self.active_request().cloned() else {
            return;
        };
        match workspace_edit::update_request(self.workspace_mut(), id, &request) {
            Ok(()) => {
                self.expanded.insert(id.to_owned());
                self.changed(cx);
                self.save_profile(cx);
            }
            Err(error) => {
                self.error = Some(error);
                cx.notify();
            }
        }
    }

    pub(super) fn import_postman(&mut self, cx: &mut Context<Self>) {
        let prompt = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import Postman, Insomnia or Hoppscotch JSON".into()),
        });
        cx.spawn(async move |view, cx| {
            let result = match prompt.await {
                Ok(Ok(Some(paths))) => {
                    let task = cx.background_executor().spawn(async move {
                        paths
                            .iter()
                            .map(|path| import_path(path))
                            .collect::<Vec<_>>()
                    });
                    task.await
                }
                Ok(Ok(None)) | Err(_) => return,
                Ok(Err(error)) => vec![Err(format!("Could not open import dialog: {error}"))],
            };
            let _ = view.update(cx, |this, cx| this.apply_imports(result, 0, cx));
        })
        .detach();
    }

    /// Import files dropped onto the window. Reads off the main thread, routes each
    /// file by content, and folds the results into the workspace.
    pub(super) fn import_dropped(
        &mut self,
        paths: Vec<PathBuf>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if paths.is_empty() {
            return;
        }
        cx.spawn_in(window, async move |view, cx| {
            let task = cx.background_executor().spawn(async move {
                paths
                    .iter()
                    .map(|path| {
                        let name = path.display().to_string();
                        match std::fs::read(path) {
                            Ok(bytes) => route_bytes(&name, &bytes),
                            Err(error) => Dropped::Failed(format!("{name}: {error}")),
                        }
                    })
                    .collect::<Vec<_>>()
            });
            let results = task.await;
            let _ = view.update_in(cx, |this, window, cx| {
                this.apply_dropped(results, window, cx)
            });
        })
        .detach();
    }

    fn apply_dropped(
        &mut self,
        results: Vec<Dropped>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut imports = Vec::new();
        let mut failures = Vec::new();
        let mut backup = None;
        let mut settings = None;
        let mut tabs = 0usize;
        for result in results {
            match result {
                Dropped::Import(import) => imports.push(Ok(import)),
                Dropped::Backup(payload) => {
                    if backup.is_some() {
                        failures.push("Drop one backup at a time".to_owned());
                    } else {
                        backup = Some(payload);
                    }
                }
                Dropped::Settings(value) => settings = Some(value),
                Dropped::Curl(request) => {
                    self.open_tab(request, window, cx);
                    tabs += 1;
                }
                Dropped::Failed(error) => failures.push(error),
            }
        }
        self.apply_imports(imports, tabs, cx);
        if let Some(settings) = settings {
            self.apply_imported_settings(settings, window, cx);
        }
        if let Some(payload) = backup {
            self.restore_dialog(payload, window, cx);
        }
        if tabs > 0 {
            self.changed(cx);
        }
        if !failures.is_empty() {
            let joined = failures.join(" · ");
            self.error = Some(match self.error.take() {
                Some(existing) => format!("{existing} · {joined}"),
                None => joined,
            });
        }
        cx.notify();
    }

    /// Fold parsed imports into the workspace. Shared by the dialog and the drop target
    /// so the two entry points cannot drift.
    fn apply_imports(
        &mut self,
        result: Vec<Result<Import, String>>,
        tabs: usize,
        cx: &mut Context<Self>,
    ) {
        let mut changed = false;
        let mut reports = Vec::new();
        let mut collections = 0usize;
        let mut environments = 0usize;
        for outcome in result {
            match outcome {
                Ok(import) => {
                    reports.extend(import.reports);
                    collections += import.collections.len();
                    environments += import.environments.len();
                    for collection in import.collections {
                        self.expanded.insert(val(&collection, "id").to_owned());
                        self.workspace_mut().collections.push(collection);
                        changed = true;
                    }
                    for environment in import.environments {
                        self.workspace_mut().environments.push(environment);
                        changed = true;
                    }
                }
                Err(error) => reports.push(error),
            }
        }
        self.error = (!reports.is_empty()).then(|| reports.join(" · "));
        if let Some(summary) = import_summary(collections, environments, tabs) {
            self.flash_notice(summary, cx);
        }
        if changed {
            self.changed(cx);
        }
        cx.notify();
    }

    pub(super) fn export_resource(&mut self, id: &str, cx: &mut Context<Self>) {
        let workspace = self.workspace();
        let (label, document) = if let Some(environment) =
            workspace.environments.iter().find(|item| item["id"] == id)
        {
            (
                name(environment, "environment").to_owned(),
                postman::export_environment(environment),
            )
        } else if let Some(collection) = workspace.collections.iter().find(|item| item["id"] == id)
        {
            (
                name(collection, "collection").to_owned(),
                postman::export_collection(collection, self.bound_environment(collection)),
            )
        } else {
            return;
        };
        let mut file_name = label.replace(
            |character: char| character.is_control() || "/\\:*?\"<>|".contains(character),
            "_",
        );
        file_name.push_str(".json");
        self.save_document(document, &file_name, cx);
    }
}

use crate::import_util::Import;

/// Parse an import from raw bytes, so the file dialog and the OS drop target share one
/// parser. `name` is only used to say which file failed.
fn import_summary(collections: usize, environments: usize, tabs: usize) -> Option<String> {
    let mut parts = Vec::new();
    if collections > 0 {
        parts.push(super::count(collections, "collection"));
    }
    if environments > 0 {
        parts.push(super::count(environments, "environment"));
    }
    if tabs > 0 {
        parts.push(super::count(tabs, "cURL tab"));
    }
    (!parts.is_empty()).then(|| format!("Imported {}.", parts.join(", ")))
}

fn import_bytes(name: &str, bytes: &[u8]) -> Result<Import, String> {
    let document: Value =
        serde_json::from_slice(bytes).map_err(|_| format!("{name}: not valid JSON"))?;
    import_document(name, &document)
}

fn import_document(name: &str, document: &Value) -> Result<Import, String> {
    if postman::is_collection(document) {
        let loaded =
            postman::import_collection(document).map_err(|error| format!("{name}: {error}"))?;
        let mut result = Import {
            collections: vec![loaded.collection],
            ..Import::default()
        };
        if loaded.skipped_auth > 0 {
            result.reports.push(format!(
                "Skipped {} requests with unsupported authentication",
                loaded.skipped_auth
            ));
        }
        Ok(result)
    } else if postman::is_environment(document) {
        let environment =
            postman::import_environment(document).map_err(|error| format!("{name}: {error}"))?;
        Ok(Import {
            environments: vec![environment],
            ..Import::default()
        })
    } else if crate::insomnia::looks_like(document) {
        Ok(crate::insomnia::import(document))
    } else if crate::insomnia::is_export(document) {
        let format = document["__export_format"].as_i64().unwrap_or_default();
        Err(format!(
            "{name}: Insomnia export format {format} is unsupported — re-export with format 4"
        ))
    } else if crate::hoppscotch::looks_like_collections(document) {
        Ok(crate::hoppscotch::import_collections(document))
    } else if crate::hoppscotch::looks_like_environments(document) {
        Ok(crate::hoppscotch::import_environments(document))
    } else {
        Err(format!("{name}: not a recognised export"))
    }
}

fn import_path(path: &Path) -> Result<Import, String> {
    let name = path.display().to_string();
    std::fs::read(path)
        .map_err(|error| format!("{name}: {error}"))
        .and_then(|data| import_bytes(&name, &data))
}

/// What a dropped file turned out to be. The webview routes drops by content,
/// not extension: a `.txt` holding a cURL command imports as a request.
enum Dropped {
    Import(Import),
    Backup(Value),
    Settings(Value),
    Curl(Value),
    Failed(String),
}

fn looks_like_curl(text: &str) -> bool {
    let first = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .unwrap_or_default();
    match first.to_ascii_lowercase().strip_prefix("curl") {
        Some(rest) => rest.is_empty() || rest.starts_with([' ', '\t', '.']),
        None => false,
    }
}

fn route_bytes(name: &str, bytes: &[u8]) -> Dropped {
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim();
    if trimmed.starts_with('{') || trimmed.starts_with('[') {
        if let Ok(document) = serde_json::from_str::<Value>(trimmed) {
            if document["kind"] == "postlite.backup" {
                return match crate::backup::decode(&document) {
                    Ok(payload) => Dropped::Backup(payload),
                    Err(error) => Dropped::Failed(format!("{name}: {error}")),
                };
            }
            if document["kind"] == "postlite.settings" {
                return match crate::workbench::settings_ui::parse_settings(trimmed) {
                    Ok(settings) => Dropped::Settings(settings),
                    Err(error) => Dropped::Failed(format!("{name}: {error}")),
                };
            }
            return match import_document(name, &document) {
                Ok(import) => Dropped::Import(import),
                Err(error) => Dropped::Failed(error),
            };
        }
    }
    if looks_like_curl(trimmed) {
        return match crate::curl::import(trimmed) {
            Ok(import) => Dropped::Curl(import.request),
            Err(error) => Dropped::Failed(format!("{name}: {error}")),
        };
    }
    Dropped::Failed(format!(
        "{name}: unsupported file (JSON exports and cURL scripts only)"
    ))
}

pub(super) fn find_node<'a>(nodes: &'a [Value], id: &str) -> Option<&'a Value> {
    nodes.iter().find_map(|node| {
        if node["id"] == id {
            Some(node)
        } else {
            node["items"]
                .as_array()
                .and_then(|children| find_node(children, id))
        }
    })
}

#[cfg(test)]
mod import_tests {
    use super::*;

    #[test]
    fn the_import_summary_names_what_arrived() {
        assert_eq!(import_summary(0, 0, 0), None);
        assert_eq!(
            import_summary(1, 0, 0).as_deref(),
            Some("Imported 1 collection.")
        );
        assert_eq!(
            import_summary(2, 1, 1).as_deref(),
            Some("Imported 2 collections, 1 environment, 1 cURL tab.")
        );
    }

    #[test]
    fn curl_scripts_are_detected_by_their_first_command_line() {
        assert!(looks_like_curl("curl https://a.test"));
        assert!(looks_like_curl(
            "# generated\ncurl --request POST https://a.test"
        ));
        assert!(looks_like_curl("CURL.exe -X GET https://a.test"));
        assert!(looks_like_curl("  curl   "));
        assert!(!looks_like_curl("curlx https://a.test"));
        assert!(!looks_like_curl("echo curl https://a.test"));
        assert!(!looks_like_curl(""));
    }

    #[test]
    fn dropped_files_route_by_content_not_extension() {
        let script = b"curl --request POST --url https://a.test --data-raw hi";
        match route_bytes("request.txt", script) {
            Dropped::Curl(request) => {
                assert_eq!(request["method"], "POST");
                assert_eq!(request["url"], "https://a.test");
            }
            _ => panic!("expected a cURL request"),
        }

        let backup = json!({
            "kind": "postlite.backup", "version": 1,
            "payload": {"workspaces": [{"id": "w", "name": "W"}]},
        });
        assert!(matches!(
            route_bytes("b.json", backup.to_string().as_bytes()),
            Dropped::Backup(_)
        ));

        let settings = json!({"kind": "postlite.settings", "version": 1, "settings": {}});
        assert!(matches!(
            route_bytes("s.json", settings.to_string().as_bytes()),
            Dropped::Settings(_)
        ));

        let unknown = json!({"hello": "world"});
        assert!(matches!(
            route_bytes("x.json", unknown.to_string().as_bytes()),
            Dropped::Failed(_)
        ));
        assert!(matches!(
            route_bytes("x.txt", b"plain text"),
            Dropped::Failed(_)
        ));
    }

    #[test]
    fn import_bytes_reports_what_it_rejected() {
        let error = import_bytes("x.json", b"not json").unwrap_err();
        assert!(error.contains("not valid JSON"), "{error}");

        let error = import_bytes("x.json", br#"{"hello":"world"}"#).unwrap_err();
        assert!(error.contains("not a recognised export"), "{error}");
    }

    #[test]
    fn import_bytes_accepts_a_collection() {
        let bytes = br#"{"info":{"name":"C","schema":"https://schema.getpostman.com/json/collection/v2.1.0/collection.json"},"item":[]}"#;
        assert_eq!(import_bytes("c.json", bytes).unwrap().collections.len(), 1);
    }

    #[test]
    fn postman_detection_wins_on_ambiguous_documents() {
        let doc = json!({"item":[],"folders":[],"requests":[]});
        let imported = import_bytes("x.json", doc.to_string().as_bytes()).unwrap();
        assert_eq!(imported.collections.len(), 1);
        assert!(imported.reports.is_empty());
    }

    #[test]
    fn insomnia_v4_routes_to_a_collection_and_environment() {
        let bytes = br#"{"_type":"export","__export_format":4,"resources":[
            {"_id":"w","_type":"workspace","name":"W"},
            {"_id":"r","_type":"request","parentId":"w","name":"R","method":"GET","url":"https://x.test"},
            {"_id":"e","_type":"environment","parentId":"w","name":"E","data":{}}
        ]}"#;
        let imported = import_bytes("i.json", bytes).unwrap();
        assert_eq!(imported.collections.len(), 1);
        assert_eq!(imported.environments.len(), 1);
    }

    #[test]
    fn insomnia_other_formats_get_an_actionable_error() {
        let bytes = br#"{"_type":"export","__export_format":3,"resources":[]}"#;
        let error = import_bytes("i.json", bytes).unwrap_err();
        assert!(
            error.contains("format 3") && error.contains("format 4"),
            "{error}"
        );
    }

    #[test]
    fn hoppscotch_collections_and_environments_route_separately() {
        let collections = br#"[{"name":"H","requests":[{"name":"R","method":"GET","endpoint":"https://h.test"}]}]"#;
        assert_eq!(
            import_bytes("h.json", collections)
                .unwrap()
                .collections
                .len(),
            1
        );
        let environments = br#"[{"name":"E","variables":[{"key":"k","currentValue":"v"}]}]"#;
        assert_eq!(
            import_bytes("e.json", environments)
                .unwrap()
                .environments
                .len(),
            1
        );
    }
}
