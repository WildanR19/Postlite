use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// The identity the shipped app uses. Tauri wrote its workspace, cookie jars, and keyring
/// entries under exactly these names, so adopting them keeps existing users' data.
pub const APP_IDENTIFIER: &str = "app.postlite.desktop";
pub const APP_NAME: &str = "Postlite";
/// The identity the beta builds used before the cutover.
pub const BETA_IDENTIFIER: &str = "app.postlite.gpui";

#[derive(Clone)]
pub struct Document {
    pub settings: Value,
    pub workspaces: Vec<Workspace>,
    pub active_workspace: usize,
    extra: Map<String, Value>,
}

#[derive(Clone)]
pub struct Workspace {
    pub id: String,
    pub name: String,
    pub collections: Vec<Value>,
    pub environments: Vec<Value>,
    pub history: Vec<Value>,
    pub tabs: Vec<Value>,
    pub active_tab: Option<usize>,
    extra: Map<String, Value>,
}

pub struct LocatedRequest<'a> {
    pub request: &'a Value,
    pub collection: &'a Value,
    pub ancestors: Vec<&'a Value>,
}

impl Default for Document {
    fn default() -> Self {
        Self {
            settings: Value::Object(Map::new()),
            workspaces: vec![Workspace::default()],
            active_workspace: 0,
            extra: Map::new(),
        }
    }
}

impl Default for Workspace {
    fn default() -> Self {
        Self::new("default", "My Workspace")
    }
}

pub fn load(path: &Path) -> Result<Document, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Could not read workspace at {}: {error}", path.display()))?;
    let document = serde_json::from_slice(&bytes)
        .map_err(|error| format!("Invalid workspace JSON at {}: {error}", path.display()))?;
    parse(document).map_err(|error| format!("{}: {error}", path.display()))
}

pub fn save_isolated(path: &Path, document: Document) -> Result<(), String> {
    save(path, document)
        .map_err(|error| format!("Could not save workspace at {}: {error}", path.display()))
}

fn save(path: &Path, document: Document) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a workspace filename is required",
        )
    })?;
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty());
    let directory = fs::canonicalize(parent.unwrap_or_else(|| Path::new(".")))?;
    let target = directory.join(file_name);

    let (staging, file) = new_staging_file(&directory)?;
    let mut writer = BufWriter::new(file);
    let result = serde_json::to_writer(&mut writer, &document.into_snapshot())
        .map_err(io::Error::other)
        .and_then(|_| writer.flush())
        .and_then(|_| writer.get_ref().sync_all());
    drop(writer);
    let result = result.and_then(|_| fs::rename(&staging, &target));
    if result.is_err() {
        let _ = fs::remove_file(staging);
    }
    result
}

/// A writable copy gets its own cookie directory and OS credential namespace. The production
/// workspace is the exception: it resolves to the directory and keyring identifier Tauri used,
/// which is what lets existing cookies and saved secrets survive the cutover.
pub(crate) fn session_profile(workspace: &Path) -> Option<(PathBuf, String)> {
    profile_for(workspace, default_workspace_path().as_deref())
}

fn profile_for(workspace: &Path, production: Option<&Path>) -> Option<(PathBuf, String)> {
    let workspace = std::path::absolute(workspace).ok()?;
    let file = absolute_profile_path(workspace.parent()?)?.join(workspace.file_name()?);
    let production = production.and_then(absolute_profile_path);
    if production.as_deref() == Some(file.as_path()) {
        return Some((file.parent()?.to_owned(), APP_IDENTIFIER.to_owned()));
    }
    isolated_session_profile(&file)
}

fn isolated_session_profile(file: &Path) -> Option<(PathBuf, String)> {
    let digest = Sha256::digest(file.as_os_str().as_encoded_bytes());
    let name: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let directory = file.parent()?.join(format!(".postlite-session-{name}"));
    for path in [
        directory.clone(),
        directory.join("cookies"),
        directory.join("secrets"),
    ] {
        if let Ok(metadata) = fs::symlink_metadata(path) {
            if !metadata.is_dir() || metadata.file_type().is_symlink() {
                return None;
            }
        }
    }
    Some((directory, format!("{BETA_IDENTIFIER}.{name}")))
}

fn absolute_profile_path(path: &Path) -> Option<PathBuf> {
    match fs::canonicalize(path) {
        Ok(path) => Some(path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            if fs::symlink_metadata(path).is_ok() {
                return None;
            }
            Some(absolute_profile_path(path.parent()?)?.join(path.file_name()?))
        }
        Err(_) => None,
    }
}

fn new_staging_file(directory: &Path) -> io::Result<(PathBuf, File)> {
    static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    loop {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let name = format!(".postlite-workspace-{}-{id}.tmp", std::process::id());
        let path = directory.join(name);
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
}

pub fn default_workspace_path() -> Option<PathBuf> {
    fn absolute_env(key: &str) -> Option<PathBuf> {
        std::env::var_os(key)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }

    #[cfg(target_os = "windows")]
    let data = absolute_env("APPDATA")
        .or_else(|| absolute_env("USERPROFILE").map(|home| home.join("AppData").join("Roaming")));
    #[cfg(target_os = "macos")]
    let data = absolute_env("HOME").map(|home| home.join("Library").join("Application Support"));
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let data = absolute_env("XDG_DATA_HOME")
        .or_else(|| absolute_env("HOME").map(|home| home.join(".local").join("share")));

    Some(data?.join(APP_IDENTIFIER).join("workspace.json"))
}

/// The beta profile's workspace file, next to the production one. Kept after the cutover so a
/// reconciliation can adopt it and so nothing is ever deleted behind the user's back.
pub fn beta_workspace_path() -> Option<PathBuf> {
    let production = default_workspace_path()?;
    let data = production.parent()?.parent()?;
    Some(data.join(BETA_IDENTIFIER).join("workspace.json"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reconciliation {
    /// The beta profile is absent or not newer, so nothing was written.
    Unchanged,
    /// The beta profile was newer: it replaced the production file, which is now `.bak`.
    Adopted,
    /// There was no production file: the beta profile seeded it.
    Seeded,
}

/// Adopt the beta profile once, at cutover. The newer `workspace.json` wins by modification time;
/// the displaced production file is kept beside it as `workspace.json.bak` and the beta file is
/// left in place, so neither file is ever discarded.
///
/// A beta copy whose bytes already match production is never "adopted", whatever its clock says.
/// That is what keeps the step idempotent when the beta file carries a future mtime (clock skew,
/// or an mtime-preserving copy): without it, every launch would overwrite the backup that holds
/// the only remaining copy of the previous workspace.
pub fn reconcile_beta_profile(production: &Path, beta: &Path) -> Result<Reconciliation, String> {
    let beta_modified = match fs::metadata(beta) {
        Ok(metadata) => metadata.modified().ok(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(Reconciliation::Unchanged);
        }
        Err(error) => {
            return Err(format!(
                "Could not inspect the beta workspace at {}: {error}",
                beta.display()
            ));
        }
    };
    let incoming = fs::read(beta).map_err(|error| {
        format!(
            "Could not read the beta workspace at {}: {error}",
            beta.display()
        )
    })?;
    let production_metadata = fs::metadata(production).ok();
    let Some(production_metadata) = production_metadata else {
        replace_with_bytes(&incoming, production)?;
        return Ok(Reconciliation::Seeded);
    };
    if beta_modified <= production_metadata.modified().ok() {
        return Ok(Reconciliation::Unchanged);
    }
    let previous = fs::read(production).map_err(|error| {
        format!(
            "Could not read the production workspace at {}: {error}",
            production.display()
        )
    })?;
    if previous == incoming {
        return Ok(Reconciliation::Unchanged);
    }
    replace_with_bytes(&previous, &production.with_extension("json.bak")).map_err(|error| {
        format!(
            "Could not back up the production workspace at {}: {error}",
            production.display()
        )
    })?;
    replace_with_bytes(&incoming, production)?;
    Ok(Reconciliation::Adopted)
}

/// Replace `target` with the contents of `source` through a staging file and a rename, so a crash
/// can never leave a half-written workspace behind.
fn replace_with_copy(source: &Path, target: &Path) -> Result<(), String> {
    let bytes = fs::read(source)
        .map_err(|error| format!("Could not read {}: {error}", source.display()))?;
    replace_with_bytes(&bytes, target)
}

fn replace_with_bytes(bytes: &[u8], target: &Path) -> Result<(), String> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent)
        .map_err(|error| format!("Could not create {}: {error}", parent.display()))?;
    let directory = fs::canonicalize(parent)
        .map_err(|error| format!("Could not resolve {}: {error}", parent.display()))?;
    let (staging, mut file) = new_staging_file(&directory)
        .map_err(|error| format!("Could not stage {}: {error}", target.display()))?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written
        .map_err(|error| format!("Could not stage {}: {error}", target.display()))
        .and_then(|_| {
            fs::rename(&staging, target)
                .map_err(|error| format!("Could not replace {}: {error}", target.display()))
        });
    if result.is_err() {
        let _ = fs::remove_file(&staging);
    }
    result
}

impl Workspace {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            collections: Vec::new(),
            environments: Vec::new(),
            history: Vec::new(),
            tabs: Vec::new(),
            active_tab: None,
            extra: Map::new(),
        }
    }

    pub fn find_request(&self, id: &str) -> Option<LocatedRequest<'_>> {
        self.collections.iter().find_map(|collection| {
            let mut ancestors = Vec::new();
            let request = find_request(collection["items"].as_array()?, id, &mut ancestors)?;
            Some(LocatedRequest {
                request,
                collection,
                ancestors,
            })
        })
    }

    fn into_snapshot(self) -> Value {
        let mut snapshot = self.extra;
        snapshot.insert("id".to_owned(), Value::String(self.id));
        snapshot.insert("name".to_owned(), Value::String(self.name));
        snapshot.insert("collections".to_owned(), Value::Array(self.collections));
        snapshot.insert("environments".to_owned(), Value::Array(self.environments));
        snapshot.insert("history".to_owned(), Value::Array(self.history));

        // A session that was disabled at load can still have saved tabs worth retaining.
        if !self.tabs.is_empty() || !snapshot.contains_key("tabs") {
            let active = self.active_tab.filter(|index| *index < self.tabs.len());
            snapshot.insert(
                "activeTabIndex".to_owned(),
                active.map_or(Value::from(-1), Value::from),
            );
            snapshot.insert(
                "activeTabId".to_owned(),
                active
                    .and_then(|index| self.tabs[index].get("id"))
                    .cloned()
                    .unwrap_or(Value::Null),
            );
            snapshot.insert("tabs".to_owned(), Value::Array(self.tabs));
        }
        Value::Object(snapshot)
    }
}

impl Document {
    pub(crate) fn into_snapshot(self) -> Value {
        let mut snapshot = self.extra;
        if snapshot
            .get("version")
            .and_then(Value::as_u64)
            .is_none_or(|version| version < 2)
        {
            snapshot.insert("version".to_owned(), Value::from(2));
        }
        snapshot.insert("settings".to_owned(), self.settings);
        let active = self
            .workspaces
            .get(self.active_workspace)
            .or_else(|| self.workspaces.first());
        snapshot.insert(
            "activeWorkspaceId".to_owned(),
            active.map_or(Value::Null, |workspace| Value::String(workspace.id.clone())),
        );
        snapshot.insert(
            "workspaces".to_owned(),
            Value::Array(
                self.workspaces
                    .into_iter()
                    .map(Workspace::into_snapshot)
                    .collect(),
            ),
        );
        let mut snapshot = Value::Object(snapshot);
        strip_session_credentials(&mut snapshot);
        snapshot
    }
}

fn strip_session_credentials(value: &mut Value) {
    match value {
        Value::Object(map) => {
            if let Some(Value::Object(proxy)) = map.get_mut("proxy") {
                proxy.remove("username");
                proxy.remove("password");
            }
            if let Some(Value::Object(oauth)) = map.get_mut("oauth2") {
                oauth.remove("clientSecret");
            }
            map.values_mut().for_each(strip_session_credentials);
        }
        Value::Array(items) => items.iter_mut().for_each(strip_session_credentials),
        _ => {}
    }
}

fn find_request<'a>(
    nodes: &'a [Value],
    id: &str,
    ancestors: &mut Vec<&'a Value>,
) -> Option<&'a Value> {
    for node in nodes {
        if let Some(items) = node["items"]
            .as_array()
            .filter(|_| node["kind"] == "folder")
        {
            ancestors.push(node);
            if let Some(request) = find_request(items, id, ancestors) {
                return Some(request);
            }
            ancestors.pop();
        } else if node["kind"] == "request" && node["id"].as_str() == Some(id) {
            return Some(node);
        }
    }
    None
}

pub(crate) fn parse(document: Value) -> Result<Document, String> {
    let Value::Object(mut document) = document else {
        return Err("Workspace data must be a JSON object".to_owned());
    };
    let settings = document
        .remove("settings")
        .filter(Value::is_object)
        .unwrap_or_else(|| Value::Object(Map::new()));
    let restore_tabs = settings["general"]["restoreLastSession"]
        .as_bool()
        .unwrap_or(true);
    let active = document.remove("activeWorkspaceId");
    let workspaces = match document.remove("workspaces") {
        Some(Value::Array(items)) => items
            .into_iter()
            .enumerate()
            .map(|(index, item)| {
                let Value::Object(item) = item else {
                    return Err("Workspace entries must be JSON objects".to_owned());
                };
                Ok(hydrate(item, format!("workspace-{index}"), restore_tabs))
            })
            .collect::<Result<Vec<_>, _>>()?,
        None if ["collections", "environments", "tabs"]
            .iter()
            .any(|key| document.contains_key(*key)) =>
        {
            let workspace = [
                "id",
                "name",
                "collections",
                "environments",
                "history",
                "tabs",
                "activeTabIndex",
                "activeTabId",
            ]
            .into_iter()
            .filter_map(|key| document.remove(key).map(|value| (key.to_owned(), value)))
            .collect();
            vec![hydrate(workspace, "default".to_owned(), restore_tabs)]
        }
        _ => return Err("The file contains no workspace data".to_owned()),
    };
    let workspaces = if workspaces.is_empty() {
        vec![Workspace::default()]
    } else {
        workspaces
    };
    let active_workspace = active
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|id| workspaces.iter().position(|workspace| workspace.id == id))
        .unwrap_or(0);
    Ok(Document {
        settings,
        workspaces,
        active_workspace,
        extra: document,
    })
}

fn hydrate(mut data: Map<String, Value>, fallback_id: String, restore_tabs: bool) -> Workspace {
    let mut workspace = Workspace {
        id: take_string(&mut data, "id").unwrap_or(fallback_id),
        name: take_string(&mut data, "name").unwrap_or_else(|| "My Workspace".to_owned()),
        collections: objects(data.remove("collections"))
            .map(|mut collection| {
                normalize_items(&mut collection);
                Value::Object(collection)
            })
            .collect(),
        environments: objects(data.remove("environments"))
            .map(Value::Object)
            .collect(),
        history: objects(data.remove("history"))
            .take(100)
            .map(Value::Object)
            .collect(),
        tabs: Vec::new(),
        active_tab: None,
        extra: Map::new(),
    };
    if restore_tabs {
        workspace.tabs = objects(data.remove("tabs"))
            .filter_map(|mut tab| {
                if tab.get("kind").and_then(Value::as_str) == Some("environment") {
                    let id = tab.get("envId")?.as_str()?;
                    return workspace
                        .environments
                        .iter()
                        .any(|environment| environment["id"].as_str() == Some(id))
                        .then_some(Value::Object(tab));
                }
                tab.insert("kind".to_owned(), Value::String("request".to_owned()));
                if tab.get("examples").is_none_or(Value::is_null) {
                    let examples = tab
                        .get("id")
                        .and_then(Value::as_str)
                        .and_then(|id| workspace.find_request(id))
                        .and_then(|found| found.request.get("examples"))
                        .cloned()
                        .unwrap_or_else(|| Value::Array(Vec::new()));
                    tab.insert("examples".to_owned(), examples);
                }
                Some(Value::Object(tab))
            })
            .collect();
        if !workspace.tabs.is_empty() {
            workspace.active_tab = Some(
                data.get("activeTabIndex")
                    .and_then(Value::as_u64)
                    .and_then(|index| usize::try_from(index).ok())
                    .filter(|index| *index < workspace.tabs.len())
                    .unwrap_or(0),
            );
        }
        data.remove("activeTabIndex");
        data.remove("activeTabId");
    }
    workspace.extra = data;
    workspace
}

fn normalize_items(container: &mut Map<String, Value>) {
    let source = container
        .remove("items")
        .filter(Value::is_array)
        .or_else(|| container.remove("requests"));
    let items = objects(source)
        .map(|mut node| {
            if node.get("kind").and_then(Value::as_str) == Some("folder") {
                normalize_items(&mut node);
            } else {
                node.insert("kind".to_owned(), Value::String("request".to_owned()));
            }
            Value::Object(node)
        })
        .collect();
    container.insert("items".to_owned(), Value::Array(items));
}

fn objects(value: Option<Value>) -> impl Iterator<Item = Map<String, Value>> {
    let items = match value {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };
    items.into_iter().filter_map(|item| match item {
        Value::Object(item) => Some(item),
        _ => None,
    })
}

fn take_string(data: &mut Map<String, Value>, key: &str) -> Option<String> {
    match data.remove(key) {
        Some(Value::String(text)) => Some(text),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static NEXT_ID: AtomicUsize = AtomicUsize::new(0);
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("postlite-save-test-{}-{id}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn loads_the_pre_folder_workspace_fixture() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../.verify/legacy-workspace.json");
        let document = load(&path).expect("legacy workspace loads");
        assert_eq!(document.active_workspace, 0);
        let workspace = &document.workspaces[0];
        assert_eq!(workspace.name, "My Workspace");
        assert_eq!(workspace.collections[0]["items"][0]["kind"], "request");
        let found = workspace.find_request("legacyreq1").unwrap();
        assert_eq!(found.collection["id"], "legacy1");
        assert_eq!(found.request["headers"][0]["value"], "*/*");
        assert!(found.ancestors.is_empty());
    }

    #[test]
    fn restores_v2_selection_and_finds_the_full_folder_chain() {
        let document = parse(json!({
            "version": 2,
            "settings": {"general":{"appearance":"studio"}},
            "activeWorkspaceId": "team",
            "workspaces": [{"id":"first"}, {
                "id":"team",
                "name":"Team",
                "environments":[{"id":"dev","name":"Development"}],
                "collections":[{"id":"collection","environmentId":"dev","items":[
                    {"kind":"folder","id":"outer","items":[
                        {"kind":"folder","id":"inner","items":[
                            {"kind":"request","id":"request","method":"POST","body":{"raw":"payload"},"plugin":{"data":7}}
                        ]}
                    ]}
                ]}],
                "tabs":[{"kind":"environment","envId":"dev"},{"id":"request","url":"edited"}],
                "activeTabIndex":1
            }]
        })).unwrap();
        assert_eq!(document.settings["general"]["appearance"], "studio");
        assert_eq!(document.active_workspace, 1);
        let workspace = &document.workspaces[document.active_workspace];
        assert_eq!(workspace.id, "team");
        assert_eq!(workspace.active_tab, Some(1));
        assert_eq!(workspace.tabs[1]["url"], "edited");
        let found = workspace.find_request("request").unwrap();
        assert_eq!(found.collection["environmentId"], "dev");
        assert_eq!(found.ancestors[0]["id"], "outer");
        assert_eq!(found.ancestors[1]["id"], "inner");
        assert_eq!(found.request["body"]["raw"], "payload");
        assert_eq!(found.request["plugin"]["data"], 7);
        assert!(workspace.find_request("inner").is_none());
    }

    #[test]
    fn turning_off_session_restore_keeps_history() {
        let document = parse(json!({
            "settings":{"general":{"restoreLastSession":false}},
            "collections":[],
            "tabs":[{"id":"request","url":"http://example.test"}],
            "history":[{"id":"previous"}],
            "activeTabIndex":0
        }))
        .unwrap();
        let workspace = &document.workspaces[0];
        assert!(workspace.tabs.is_empty());
        assert_eq!(workspace.active_tab, None);
        assert_eq!(workspace.history[0]["id"], "previous");
    }

    #[test]
    fn rejects_unrecognized_workspace_files() {
        assert!(parse(json!([{"id":"not a workspace document"}])).is_err());
        assert!(parse(json!({"workspaces":[17]})).is_err());
        assert!(parse(json!({"unrelated":true})).is_err());
    }

    #[test]
    fn replacing_a_workspace_keeps_future_fields_and_request_auth() {
        let dir = TempDir::new();
        let file = dir.0.join("workspace.json");
        fs::write(&file, serde_json::to_vec(&json!({
            "version": 3,
            "futureRoot": {"value":1},
            "settings":{"request":{"proxy":{"url":"http://example.test","username":"private","password":"secret"}}},
            "activeWorkspaceId":"team",
            "workspaces":[{
                "id":"team", "name":"Before", "futureWorkspace":[1],
                "collections":[{"items":[{"id":"request","plugin":{"key":"untouched"},"auth":{"bearer":{"token":"valid"}}}]}],
                "tabs":[{"id":"request"}], "activeTabIndex":0
            }]
        })).unwrap()).unwrap();
        let mut document = load(&file).unwrap();
        document.workspaces[0].name = "After".to_owned();
        save_isolated(&file, document).unwrap();

        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["version"], 3);
        assert_eq!(saved["activeWorkspaceId"], "team");
        assert_eq!(saved["futureRoot"]["value"], 1);
        assert_eq!(saved["workspaces"][0]["futureWorkspace"], json!([1]));
        assert!(
            saved["settings"]["request"]["proxy"]
                .get("username")
                .is_none()
        );
        assert!(
            saved["settings"]["request"]["proxy"]
                .get("password")
                .is_none()
        );
        let restored = load(&file).unwrap();
        assert_eq!(restored.workspaces[0].name, "After");
        assert_eq!(restored.workspaces[0].active_tab, Some(0));
        let request = restored.workspaces[0]
            .find_request("request")
            .unwrap()
            .request;
        assert_eq!(request["plugin"]["key"], "untouched");
        assert_eq!(request["auth"]["bearer"]["token"], "valid");
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }

    #[test]
    fn unrelated_edits_preserve_tabs_with_session_restore_disabled() {
        let dir = TempDir::new();
        let file = dir.0.join("workspace.json");
        let document = parse(json!({
            "version":1,
            "futureRoot":31,
            "settings":{"general":{"restoreLastSession":false}},
            "tabs":[{"id":"unshown","name":"Unsaved request"}],
            "activeTabIndex":0,
            "activeTabId":"old-tab"
        }))
        .unwrap();
        save_isolated(&file, document).unwrap();

        let saved: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        assert_eq!(saved["version"], 2);
        assert_eq!(saved["futureRoot"], 31);
        assert_eq!(saved["workspaces"][0]["tabs"][0]["name"], "Unsaved request");
        assert_eq!(saved["workspaces"][0]["activeTabIndex"], 0);
        assert_eq!(saved["workspaces"][0]["activeTabId"], "old-tab");
    }

    #[test]
    fn adopts_a_newer_beta_profile_and_keeps_the_displaced_file() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&production, br#"{"workspaces":[{"name":"Tauri"}]}"#);
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);
        set_modified(&production, 120);
        set_modified(&beta, 60);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Adopted)
        );
        assert_eq!(
            fs::read(&production).unwrap(),
            br#"{"workspaces":[{"name":"Beta"}]}"#
        );
        assert_eq!(
            fs::read(production.with_extension("json.bak")).unwrap(),
            br#"{"workspaces":[{"name":"Tauri"}]}"#
        );
        assert_eq!(
            fs::read(&beta).unwrap(),
            br#"{"workspaces":[{"name":"Beta"}]}"#
        );
    }

    #[test]
    fn seeds_the_production_file_when_it_is_missing() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Seeded)
        );
        assert_eq!(
            fs::read(&production).unwrap(),
            br#"{"workspaces":[{"name":"Beta"}]}"#
        );
        assert!(!production.with_extension("json.bak").exists());
    }

    #[test]
    fn keeps_the_production_file_when_the_beta_is_not_newer() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&production, br#"{"workspaces":[{"name":"Tauri"}]}"#);
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);
        set_modified(&beta, 120);
        set_modified(&production, 60);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Unchanged)
        );
        assert_eq!(
            fs::read(&production).unwrap(),
            br#"{"workspaces":[{"name":"Tauri"}]}"#
        );
        assert!(!production.with_extension("json.bak").exists());
    }

    #[test]
    fn reconciliation_is_idempotent() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&production, br#"{"workspaces":[{"name":"Tauri"}]}"#);
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);
        set_modified(&production, 120);
        set_modified(&beta, 60);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Adopted)
        );
        let adopted = fs::read(&production).unwrap();
        let backup = fs::read(production.with_extension("json.bak")).unwrap();

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Unchanged)
        );
        assert_eq!(fs::read(&production).unwrap(), adopted);
        assert_eq!(
            fs::read(production.with_extension("json.bak")).unwrap(),
            backup
        );
    }

    #[test]
    fn missing_beta_is_unchanged() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Unchanged)
        );
        assert!(!production.exists());
    }

    #[test]
    fn a_future_dated_beta_never_overwrites_the_backup() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&production, br#"{"workspaces":[{"name":"Tauri"}]}"#);
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);
        set_modified(&production, 120);
        set_modified_from_now(&beta, 3600);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Adopted)
        );
        assert_eq!(
            fs::read(&production).unwrap(),
            br#"{"workspaces":[{"name":"Beta"}]}"#
        );
        assert_eq!(
            fs::read(production.with_extension("json.bak")).unwrap(),
            br#"{"workspaces":[{"name":"Tauri"}]}"#
        );

        // The beta is still "newer" by clock, but its bytes already match production.
        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Unchanged)
        );
        assert_eq!(
            fs::read(production.with_extension("json.bak")).unwrap(),
            br#"{"workspaces":[{"name":"Tauri"}]}"#
        );
    }

    #[test]
    fn equal_modification_times_keep_the_production_file() {
        let dir = TempDir::new();
        let production = dir.0.join(APP_IDENTIFIER).join("workspace.json");
        let beta = dir.0.join(BETA_IDENTIFIER).join("workspace.json");
        write_file(&production, br#"{"workspaces":[{"name":"Tauri"}]}"#);
        write_file(&beta, br#"{"workspaces":[{"name":"Beta"}]}"#);
        let same = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        set_modified_to(&production, same);
        set_modified_to(&beta, same);

        assert_eq!(
            reconcile_beta_profile(&production, &beta),
            Ok(Reconciliation::Unchanged)
        );
        assert_eq!(
            fs::read(&production).unwrap(),
            br#"{"workspaces":[{"name":"Tauri"}]}"#
        );
    }

    fn write_file(path: &Path, contents: &[u8]) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn set_modified(path: &Path, seconds_ago: u64) {
        let time = std::time::SystemTime::now() - std::time::Duration::from_secs(seconds_ago);
        set_modified_to(path, time);
    }

    fn set_modified_from_now(path: &Path, offset_seconds: i64) {
        let now = std::time::SystemTime::now();
        let time = if offset_seconds >= 0 {
            now + std::time::Duration::from_secs(offset_seconds as u64)
        } else {
            now - std::time::Duration::from_secs(offset_seconds.unsigned_abs())
        };
        set_modified_to(path, time);
    }

    fn set_modified_to(path: &Path, time: std::time::SystemTime) {
        fs::File::options()
            .write(true)
            .open(path)
            .unwrap()
            .set_modified(time)
            .unwrap();
    }

    #[test]
    fn beta_path_is_a_sibling_of_the_production_path() {
        let (Some(production), Some(beta)) = (default_workspace_path(), beta_workspace_path())
        else {
            // No app-data directory in this environment; nothing to compare.
            return;
        };
        assert_eq!(
            production.parent().unwrap().file_name().unwrap(),
            APP_IDENTIFIER
        );
        assert_eq!(beta.parent().unwrap().file_name().unwrap(), BETA_IDENTIFIER);
        assert_eq!(
            beta.parent().unwrap().parent(),
            production.parent().unwrap().parent()
        );
        assert_eq!(beta.file_name().unwrap(), "workspace.json");
    }

    #[test]
    fn production_profile_matches_the_tauri_layout() {
        let dir = TempDir::new();
        let desktop = dir.0.join(APP_IDENTIFIER);
        fs::create_dir(&desktop).unwrap();
        let live = desktop.join("workspace.json");
        fs::write(&live, b"{}").unwrap();

        assert_eq!(
            profile_for(&live, Some(&live)),
            Some((
                fs::canonicalize(&desktop).unwrap(),
                APP_IDENTIFIER.to_owned()
            ))
        );
    }

    #[test]
    fn isolated_copies_keep_their_own_profile() {
        let dir = TempDir::new();
        let desktop = dir.0.join(APP_IDENTIFIER);
        fs::create_dir(&desktop).unwrap();
        let live = desktop.join("workspace.json");
        fs::write(&live, b"{}").unwrap();
        let outside = dir.0.join("copy.json");
        let inside = desktop.join("other.json");

        let production = profile_for(&live, Some(&live)).unwrap();
        let first = profile_for(&outside, Some(&live)).unwrap();
        let second = profile_for(&inside, Some(&live)).unwrap();

        assert_ne!(first.0, production.0);
        assert_ne!(first.1, production.1);
        assert_ne!(second.0, production.0);
        assert_ne!(second.1, production.1);
        assert_ne!(first.0, second.0);
        assert!(!first.0.exists());
    }

    #[test]
    fn production_workspace_is_writable() {
        let dir = TempDir::new();
        let desktop = dir.0.join(APP_IDENTIFIER);
        fs::create_dir(&desktop).unwrap();
        let live = desktop.join("workspace.json");
        fs::write(
            &live,
            br#"{"version":1,"workspaces":[{"id":"default","name":"Before"}]}"#,
        )
        .unwrap();

        let mut document = load(&live).unwrap();
        document.workspaces[0].name = "Cutover".to_owned();
        save_isolated(&live, document).unwrap();

        let saved: Value = serde_json::from_slice(&fs::read(&live).unwrap()).unwrap();
        assert_eq!(saved["workspaces"][0]["name"], "Cutover");
    }

    #[test]
    fn snapshots_strip_legacy_session_credentials() {
        let doc = parse(json!({
            "settings": {"request": {"proxy": {"username": "user", "password": "secret", "mode": "manual"}}},
            "collections": [{"id": "collection", "auth": {"type": "oauth2",
                "oauth2": {"clientSecret": "secret", "clientId": "client"}
            }}]
        })).unwrap();
        let snapshot = doc.into_snapshot();
        assert_eq!(
            snapshot["settings"]["request"]["proxy"],
            json!({"mode": "manual"})
        );
        assert_eq!(
            snapshot["workspaces"][0]["collections"][0]["auth"]["oauth2"],
            json!({"clientId":"client"})
        );
    }

    #[test]
    fn failed_replace_cleans_up_staging_file() {
        let dir = TempDir::new();
        let file = dir.0.join("workspace.json");
        fs::create_dir(&file).unwrap();
        assert!(save_isolated(&file, Document::default()).is_err());
        assert!(file.is_dir());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 1);
    }
}
