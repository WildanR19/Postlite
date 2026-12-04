use serde_json::{Value, json};
use uuid::Uuid;

use crate::scripts::{VariableScope, VariableWrite};
use crate::workspace::Workspace;

pub fn create_collection(workspace: &mut Workspace, name: &str) -> String {
    let id = Uuid::new_v4().to_string();
    workspace.collections.push(json!({
        "id": id, "name": name.trim(), "items": [], "auth": {"type":"noauth"},
        "variables": [], "scripts": {"pre":"", "test":""}, "environmentId": null, "favorite": false,
    }));
    id
}

/// Toggle a collection's favorite flag and keep favorites at the head of the stored array, which
/// is also the order the tree renders. Returns the new flag, or `None` when no collection matches.
pub fn toggle_favorite(workspace: &mut Workspace, id: &str) -> Option<bool> {
    let index = workspace
        .collections
        .iter()
        .position(|collection| has_id(collection, id))?;
    let mut collection = workspace.collections.remove(index);
    let favorite = collection["favorite"] != true;
    collection["favorite"] = json!(favorite);
    let after_favorites = workspace
        .collections
        .iter()
        .filter(|node| node["favorite"] == true)
        .count();
    workspace.collections.insert(after_favorites, collection);
    Some(favorite)
}

pub fn create_environment(workspace: &mut Workspace, name: &str) -> String {
    let id = Uuid::new_v4().to_string();
    workspace
        .environments
        .push(json!({"id":id,"name":name.trim(),"variables":[]}));
    id
}

pub fn create_folder(workspace: &mut Workspace, parent_id: &str, name: &str) -> Option<String> {
    let items = children_mut(find_node_mut(&mut workspace.collections, parent_id)?)?;
    let id = Uuid::new_v4().to_string();
    items.push(json!({
        "kind":"folder", "id":id, "name":name.trim(), "items":[],
        "auth":{"type":"noauth"}, "variables":[], "scripts":{"pre":"","test":""},
    }));
    Some(id)
}

pub fn update_request(
    workspace: &mut Workspace,
    collection_id: &str,
    request: &Value,
) -> Result<(), String> {
    let request = request
        .as_object()
        .ok_or("Request data must be a JSON object")?;
    let id = request
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| !id.trim().is_empty())
        .ok_or("The request has no ID")?;
    if request
        .get("kind")
        .is_some_and(|kind| !kind.is_null() && kind != "request")
    {
        return Err("Only request items can be saved in a collection".to_owned());
    }
    let mut updated = request.clone();
    updated.insert("kind".to_owned(), json!("request"));

    if let Some(saved) = find_node_mut(&mut workspace.collections, id) {
        if saved["kind"] != "request" {
            return Err("The request ID already belongs to another item".to_owned());
        }
        if updated.get("examples").is_none_or(Value::is_null) {
            updated.insert(
                "examples".to_owned(),
                saved.get("examples").cloned().unwrap_or_else(|| json!([])),
            );
        }
        let object = saved
            .as_object_mut()
            .ok_or("Saved request data was unreadable")?;
        object.extend(updated);
    } else {
        let items = find_node_mut(&mut workspace.collections, collection_id)
            .and_then(children_mut)
            .ok_or("Choose a collection or folder to save the request")?;
        items.push(Value::Object(updated));
    }
    Ok(())
}

pub fn rename_node(workspace: &mut Workspace, id: &str, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() {
        return false;
    }
    let node = find_node_mut(&mut workspace.collections, id).or_else(|| {
        workspace
            .environments
            .iter_mut()
            .find(|environment| has_id(environment, id))
    });
    let Some(node) = node else { return false };
    let is_request = node["kind"] == "request";
    node["name"] = json!(name);
    if is_request {
        for tab in workspace
            .tabs
            .iter_mut()
            .filter(|tab| tab["kind"] != "environment" && has_id(tab, id))
        {
            tab["name"] = json!(name);
        }
    }
    true
}

pub fn delete_node(workspace: &mut Workspace, id: &str) -> bool {
    if remove_node(&mut workspace.collections, id) {
        return true;
    }
    let old_len = workspace.environments.len();
    workspace
        .environments
        .retain(|environment| !has_id(environment, id));
    if workspace.environments.len() == old_len {
        return false;
    }
    for collection in workspace
        .collections
        .iter_mut()
        .filter(|collection| collection["environmentId"] == id)
    {
        collection["environmentId"] = Value::Null;
    }
    let active = workspace.active_tab;
    let mut retained_active = None;
    let mut old_index = 0;
    let mut new_index = 0;
    workspace.tabs.retain(|tab| {
        let keep = tab["kind"] != "environment" || tab["envId"] != id;
        if keep {
            if active == Some(old_index) {
                retained_active = Some(new_index);
            }
            new_index += 1;
        }
        old_index += 1;
        keep
    });
    workspace.active_tab = retained_active.or_else(|| workspace.tabs.len().checked_sub(1));
    true
}

/// Delete one saved example from both the open tab and the stored request.
/// Returns the deleted example's name so the caller can clear a banner that
/// was showing it.
pub fn delete_example(workspace: &mut Workspace, request_id: &str, index: usize) -> Option<String> {
    let mut removed = None;
    for tab in workspace
        .tabs
        .iter_mut()
        .filter(|tab| tab["kind"] != "environment" && has_id(tab, request_id))
    {
        if let Some(rows) = tab["examples"].as_array_mut() {
            if index < rows.len() {
                removed = rows[index]["name"].as_str().map(str::to_owned);
                rows.remove(index);
            }
        }
    }
    if let Some(node) = find_node_mut(&mut workspace.collections, request_id) {
        if let Some(rows) = node["examples"].as_array_mut() {
            if index < rows.len() {
                rows.remove(index);
            }
        }
    }
    removed
}

fn has_id(node: &Value, id: &str) -> bool {
    node["id"].as_str() == Some(id)
}

/// Deep-copy a collection, folder, or request with fresh ids everywhere and
/// insert the copy right after the source among its siblings.
pub fn duplicate_node(workspace: &mut Workspace, id: &str) -> Option<String> {
    let source = find_node_mut(&mut workspace.collections, id)?.clone();
    let mut copy = source.clone();
    regenerate_ids(&mut copy);
    let name = source["name"].as_str().unwrap_or("Item");
    copy["name"] = json!(format!("{name} copy"));
    let copy_id = copy["id"].as_str()?.to_owned();
    insert_after(&mut workspace.collections, id, &copy)?;
    Some(copy_id)
}

fn regenerate_ids(node: &mut Value) {
    node["id"] = json!(Uuid::new_v4().to_string());
    if let Some(items) = node.get_mut("items").and_then(Value::as_array_mut) {
        for item in items {
            regenerate_ids(item);
        }
    }
    if let Some(examples) = node.get_mut("examples").and_then(Value::as_array_mut) {
        for example in examples {
            example["id"] = json!(Uuid::new_v4().to_string());
        }
    }
}

fn insert_after(nodes: &mut Vec<Value>, id: &str, copy: &Value) -> Option<()> {
    if let Some(index) = nodes.iter().position(|node| has_id(node, id)) {
        nodes.insert(index + 1, copy.clone());
        return Some(());
    }
    for node in nodes.iter_mut() {
        if let Some(children) = children_mut(node) {
            if insert_after(children, id, copy).is_some() {
                return Some(());
            }
        }
    }
    None
}

fn collect_ids(node: &Value, out: &mut Vec<String>) {
    if let Some(id) = node["id"].as_str() {
        out.push(id.to_owned());
    }
    for child in node["items"].as_array().into_iter().flatten() {
        collect_ids(child, out);
    }
}

/// Move a collection into another workspace. Environments belong to a
/// workspace, so the collection's environment link cannot follow, and tabs
/// open on requests inside it close with the move.
pub fn move_collection(
    document: &mut crate::workspace::Document,
    id: &str,
    target_workspace: &str,
) -> Result<String, String> {
    let from = document
        .workspaces
        .iter()
        .position(|workspace| workspace.collections.iter().any(|node| has_id(node, id)))
        .ok_or_else(|| "That collection no longer exists.".to_owned())?;
    let to = document
        .workspaces
        .iter()
        .position(|workspace| workspace.id == target_workspace)
        .ok_or_else(|| "That workspace no longer exists.".to_owned())?;
    if from == to {
        return Err("The collection is already in that workspace.".into());
    }
    let at = document.workspaces[from]
        .collections
        .iter()
        .position(|node| has_id(node, id))
        .unwrap();
    let mut collection = document.workspaces[from].collections.remove(at);
    let mut ids = Vec::new();
    collect_ids(&collection, &mut ids);
    collection["environmentId"] = Value::Null;

    let workspace = &mut document.workspaces[from];
    let active = workspace.active_tab;
    let mut retained_active = None;
    let mut old_index = 0;
    let mut new_index = 0;
    workspace.tabs.retain(|tab| {
        let keep = tab["kind"] == "environment" || !ids.iter().any(|id| has_id(tab, id));
        if keep {
            if active == Some(old_index) {
                retained_active = Some(new_index);
            }
            new_index += 1;
        }
        old_index += 1;
        keep
    });
    workspace.active_tab = retained_active.or_else(|| workspace.tabs.len().checked_sub(1));

    let favorite = collection["favorite"] == true;
    let target_name = document.workspaces[to].name.clone();
    let target = &mut document.workspaces[to];
    let at = if favorite {
        target
            .collections
            .iter()
            .take_while(|node| node["favorite"] == true)
            .count()
    } else {
        target.collections.len()
    };
    target.collections.insert(at, collection);
    Ok(target_name)
}

fn children_mut(node: &mut Value) -> Option<&mut Vec<Value>> {
    match node["kind"].as_str() {
        Some("request" | "environment") => None,
        _ => node.get_mut("items")?.as_array_mut(),
    }
}

pub(crate) fn find_node_mut<'a>(nodes: &'a mut [Value], id: &str) -> Option<&'a mut Value> {
    for node in nodes {
        if has_id(node, id) {
            return Some(node);
        }
        if let Some(child) = children_mut(node).and_then(|children| find_node_mut(children, id)) {
            return Some(child);
        }
    }
    None
}

pub fn apply_variable_write(
    workspace: &mut Workspace,
    write: &VariableWrite,
) -> Result<(), String> {
    let key = write.key.trim();
    if key.is_empty() {
        return Err(match write.scope {
            VariableScope::Environment(_) => "Environment variable name is required.".to_owned(),
            VariableScope::Collection(_) => "Collection variable name is required.".to_owned(),
        });
    }

    let rows = match &write.scope {
        VariableScope::Environment(name) => {
            let Some(environment) = workspace
                .environments
                .iter_mut()
                .find(|item| item["name"] == name.as_str())
            else {
                return Err(format!(
                    "{name} has no environment bound; pick one in the top bar first."
                ));
            };
            environment["variables"]
                .as_array_mut()
                .ok_or("Environment variables must be an array")?
        }
        VariableScope::Collection(name) => {
            let index = workspace
                .collections
                .iter()
                .position(|item| item["name"] == name.as_str())
                .ok_or("This request has no collection to store collection variables in.")?;
            workspace.collections[index]["variables"]
                .as_array_mut()
                .ok_or("Collection variables must be an array")?
        }
    };

    if write.remove {
        rows.retain(|row| row["key"].as_str().unwrap_or_default().trim() != key);
        return Ok(());
    }
    if let Some(row) = rows
        .iter_mut()
        .find(|row| row["key"].as_str().unwrap_or_default().trim() == key)
    {
        row["value"] = json!(write.value);
        row["secret"] = json!(false);
    } else {
        rows.push(json!({
            "key": key,
            "value": write.value,
            "enabled": true,
            "secret": false,
        }));
    }
    Ok(())
}

fn remove_node(nodes: &mut Vec<Value>, id: &str) -> bool {
    if let Some(index) = nodes.iter().position(|node| has_id(node, id)) {
        nodes.remove(index);
        true
    } else {
        nodes
            .iter_mut()
            .filter_map(children_mut)
            .any(|children| remove_node(children, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn deleting_an_example_updates_the_tab_and_the_stored_request() {
        let mut workspace = Workspace::default();
        workspace.collections = vec![json!({"id":"c", "items":[
            {"id":"r", "kind":"request", "examples":[{"id":"a","name":"One"},{"id":"b","name":"Two"}]}
        ]})];
        workspace.tabs = vec![json!({"id":"r", "kind":"request",
            "examples":[{"id":"a","name":"One"},{"id":"b","name":"Two"}]})];

        assert_eq!(
            delete_example(&mut workspace, "r", 0).as_deref(),
            Some("One")
        );
        assert_eq!(
            workspace.tabs[0]["examples"],
            json!([{"id":"b","name":"Two"}])
        );
        assert_eq!(
            workspace.collections[0]["items"][0]["examples"],
            json!([{"id":"b","name":"Two"}])
        );
        assert_eq!(delete_example(&mut workspace, "r", 9), None);
    }

    #[test]
    fn duplicating_a_folder_copies_every_id_and_inserts_after_the_source() {
        let mut workspace = Workspace::default();
        workspace.collections = vec![
            json!({"id":"c", "name":"API", "items":[
                {"id":"f", "kind":"folder", "name":"Reports", "items":[
                    {"id":"r", "kind":"request", "name":"List",
                     "examples":[{"id":"ex", "name":"Example"}]}
                ]}
            ]}),
            json!({"id":"other", "name":"Other", "items":[]}),
        ];
        let copy = duplicate_node(&mut workspace, "f").unwrap();

        let items = workspace.collections[0]["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[1]["id"], copy);
        assert_eq!(items[1]["name"], "Reports copy");
        assert_ne!(items[1]["items"][0]["id"], "r");
        assert_ne!(items[1]["items"][0]["examples"][0]["id"], "ex");
        assert_eq!(items[1]["items"][0]["examples"][0]["name"], "Example");
        // The source keeps its own ids.
        assert_eq!(items[0]["items"][0]["id"], "r");
    }

    #[test]
    fn moving_a_collection_clears_its_environment_and_closes_its_tabs() {
        let mut document = crate::workspace::Document::default();
        let mut alpha = Workspace::default();
        alpha.id = "a".into();
        alpha.name = "Alpha".into();
        alpha.collections = vec![
            json!({"id":"fav", "name":"Fav", "favorite":true, "items":[]}),
            json!({"id":"c", "name":"Mover", "favorite":false,
                   "environmentId":"env", "items":[
                {"id":"r", "kind":"request", "name":"R"}
            ]}),
        ];
        alpha.tabs = vec![json!({"id":"r", "kind":"request", "name":"R"})];
        alpha.active_tab = Some(0);
        let mut beta = Workspace::default();
        beta.id = "b".into();
        beta.name = "Beta".into();
        document.workspaces = vec![alpha, beta];

        let target = move_collection(&mut document, "c", "b").unwrap();
        assert_eq!(target, "Beta");
        assert_eq!(document.workspaces[0].collections.len(), 1);
        assert!(document.workspaces[0].tabs.is_empty());
        assert_eq!(document.workspaces[0].active_tab, None);
        assert_eq!(document.workspaces[1].collections[0]["id"], "c");
        assert!(document.workspaces[1].collections[0]["environmentId"].is_null());
        assert_eq!(
            move_collection(&mut document, "c", "b").unwrap_err(),
            "The collection is already in that workspace."
        );
        assert_eq!(
            move_collection(&mut document, "missing", "a").unwrap_err(),
            "That collection no longer exists."
        );
    }

    #[test]
    fn creates_unique_collections_environments_and_nested_folders() {
        let mut workspace = Workspace::default();
        let collection = create_collection(&mut workspace, "  API ");
        let environment = create_environment(&mut workspace, "Local");
        let folder = create_folder(&mut workspace, &collection, "Reports").unwrap();
        let nested = create_folder(&mut workspace, &folder, "2026").unwrap();

        assert_eq!(workspace.collections[0]["name"], "API");
        assert_eq!(workspace.environments[0]["name"], "Local");
        assert_eq!(
            workspace.collections[0]["items"][0]["items"][0]["id"],
            nested
        );
        assert_eq!(
            workspace.collections[0]["items"][0]["items"][0]["auth"]["type"],
            "noauth"
        );
        let ids = [&collection, &environment, &folder, &nested];
        assert_eq!(
            ids.into_iter()
                .collect::<std::collections::HashSet<_>>()
                .len(),
            4
        );
        assert!(
            ids.into_iter()
                .all(|id| uuid::Uuid::parse_str(id.as_str()).is_ok())
        );
        assert!(create_folder(&mut workspace, "missing", "Invalid").is_none());
    }

    #[test]
    fn saves_existing_request_in_place_and_preserves_saved_examples() {
        let mut workspace = Workspace::default();
        workspace.collections = vec![json!({"id":"collection", "items":[
            {"id":"folder", "kind":"folder", "items":[
                {"id":"saved", "kind":"request", "url":"old", "examples":[{"id":"a"}],"plugin":"preserved"}
            ]}
        ]})];
        let updated = json!({"id":"saved", "url":"new", "examples":null});
        update_request(&mut workspace, "unrelated", &updated).unwrap();
        let found = workspace.find_request("saved").unwrap();
        assert_eq!(found.ancestors[0]["id"], "folder");
        assert_eq!(found.request["url"], "new");
        assert_eq!(found.request["plugin"], "preserved");
        assert_eq!(found.request["examples"], json!([{"id":"a"}]));

        update_request(
            &mut workspace,
            "collection",
            &json!({"id":"saved", "examples":[]}),
        )
        .unwrap();
        assert_eq!(
            workspace.find_request("saved").unwrap().request["examples"],
            json!([])
        );
    }

    #[test]
    fn adds_new_request_only_to_a_valid_container() {
        let mut workspace = Workspace::default();
        workspace.collections = vec![json!({"id":"collection", "items":[
            {"id":"folder", "kind":"folder", "items":[]}
        ]})];
        update_request(
            &mut workspace,
            "folder",
            &json!({"id":"scratch","url":"http://example.test"}),
        )
        .unwrap();
        let saved = workspace.find_request("scratch").unwrap();
        assert_eq!(saved.ancestors[0]["id"], "folder");
        assert_eq!(saved.request["kind"], "request");
        assert!(update_request(&mut workspace, "scratch", &json!({"id":"wrong"})).is_err());
        assert!(
            update_request(
                &mut workspace,
                "folder",
                &json!({"id":"wrong","kind":"environment"})
            )
            .is_err()
        );
        assert!(update_request(&mut workspace, "folder", &json!({"url":"missing ID"})).is_err());
        assert!(workspace.find_request("wrong").is_none());
    }

    #[test]
    fn renaming_request_updates_open_tabs_but_deleting_tree_node_keeps_them() {
        let mut workspace = Workspace::default();
        let request = json!({"id":"request","kind":"request","name":"Before"});
        workspace.collections = vec![json!({"id":"collection","items":[request.clone()]})];
        workspace.tabs.push(request);
        workspace.active_tab = Some(0);

        assert!(rename_node(&mut workspace, "request", "After"));
        assert!(!rename_node(&mut workspace, "request", "   "));
        assert_eq!(workspace.tabs[0]["name"], "After");
        assert_eq!(
            workspace.find_request("request").unwrap().request["name"],
            "After"
        );
        assert!(delete_node(&mut workspace, "request"));
        assert!(workspace.find_request("request").is_none());
        assert_eq!(workspace.tabs[0]["name"], "After");
    }

    #[test]
    fn deleting_an_environment_clears_binding_and_reselects_a_surviving_tab() {
        let mut workspace = Workspace::default();
        workspace.environments = vec![json!({"id":"prod"})];
        workspace.collections = vec![json!({"id":"collection","environmentId":"prod","items":[]})];
        workspace.tabs = vec![
            json!({"kind":"environment","envId":"prod"}),
            json!({"kind":"request","id":"first"}),
            json!({"kind":"request","id":"second"}),
        ];
        workspace.active_tab = Some(0);

        assert!(delete_node(&mut workspace, "prod"));
        assert!(workspace.environments.is_empty());
        assert!(workspace.collections[0]["environmentId"].is_null());
        assert_eq!(workspace.tabs.len(), 2);
        assert_eq!(workspace.active_tab, Some(1));
        assert_eq!(workspace.tabs[1]["id"], "second");
    }

    #[test]
    fn variable_writes_update_or_create_rows() {
        use crate::scripts::{VariableScope, VariableWrite};

        let mut workspace = Workspace::default();
        workspace.collections = vec![json!({
            "id": "c", "name": "API", "kind": "collection", "variables": [
                {"key": "old", "value": "1", "enabled": true, "secret": false}
            ], "items": []
        })];
        workspace.environments = vec![json!({
            "id": "e", "name": "Team", "variables": [
                {"key": "token", "value": "old", "enabled": true, "secret": true}
            ]
        })];

        apply_variable_write(
            &mut workspace,
            &VariableWrite {
                scope: VariableScope::Environment("Team".into()),
                key: " token ".into(),
                value: "{{token}}".into(),
                remove: false,
            },
        )
        .unwrap();
        assert_eq!(
            workspace.environments[0]["variables"][0]["value"],
            "{{token}}"
        );
        assert_eq!(workspace.environments[0]["variables"][0]["secret"], false);

        apply_variable_write(
            &mut workspace,
            &VariableWrite {
                scope: VariableScope::Collection("API".into()),
                key: "new".into(),
                value: "2".into(),
                remove: false,
            },
        )
        .unwrap();
        assert_eq!(
            workspace.collections[0]["variables"][1],
            json!({"key": "new", "value": "2", "enabled": true, "secret": false})
        );

        let error = apply_variable_write(
            &mut workspace,
            &VariableWrite {
                scope: VariableScope::Environment("Missing".into()),
                key: "k".into(),
                value: "v".into(),
                remove: false,
            },
        )
        .unwrap_err();
        assert_eq!(
            error,
            "Missing has no environment bound; pick one in the top bar first."
        );
    }
}

/// Indices to close so only `keep` survives, highest first: removing a higher
/// index never shifts one still waiting to be removed.
pub fn others_to_close(count: usize, keep: usize) -> Vec<usize> {
    (0..count).rev().filter(|index| *index != keep).collect()
}

/// Every tab index, highest first, for the same reason.
pub fn all_to_close(count: usize) -> Vec<usize> {
    (0..count).rev().collect()
}

#[cfg(test)]
mod tab_close_tests {
    use super::*;

    #[test]
    fn others_excludes_the_kept_tab_and_comes_back_to_front() {
        assert_eq!(others_to_close(4, 1), vec![3, 2, 0]);
    }

    #[test]
    fn closing_the_only_tab_leaves_nothing_to_remove() {
        assert_eq!(others_to_close(1, 0), Vec::<usize>::new());
        assert_eq!(all_to_close(0), Vec::<usize>::new());
        assert_eq!(all_to_close(3), vec![2, 1, 0]);
    }
}

#[cfg(test)]
mod favorite_tests {
    use super::*;

    fn workspace() -> Workspace {
        let mut workspace = Workspace::default();
        workspace.collections = vec![
            json!({"id":"one", "name":"One", "favorite":false}),
            json!({"id":"two", "name":"Two", "favorite":true}),
            json!({"id":"three", "name":"Three", "favorite":false}),
        ];
        workspace
    }

    #[test]
    fn favoriting_moves_a_collection_above_the_others() {
        let mut workspace = workspace();
        assert_eq!(toggle_favorite(&mut workspace, "one"), Some(true));
        assert_eq!(
            workspace
                .collections
                .iter()
                .map(|node| node["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["two", "one", "three"]
        );
        assert_eq!(workspace.collections[1]["favorite"], true);
    }

    #[test]
    fn unfavoriting_drops_the_collection_into_the_regular_group() {
        let mut workspace = workspace();
        assert_eq!(toggle_favorite(&mut workspace, "two"), Some(false));
        // The webview reinserts after the remaining favorites, which is position 0 here.
        assert_eq!(
            workspace
                .collections
                .iter()
                .map(|node| node["id"].as_str().unwrap())
                .collect::<Vec<_>>(),
            vec!["two", "one", "three"]
        );
        assert_eq!(workspace.collections[0]["favorite"], false);
    }

    #[test]
    fn an_unknown_id_changes_nothing() {
        let mut workspace = workspace();
        assert_eq!(toggle_favorite(&mut workspace, "missing"), None);
        assert_eq!(workspace.collections[1]["id"], "two");
        assert_eq!(workspace.collections[1]["favorite"], true);
    }
}
