//! Insomnia v4 export importer. Port of `ui/app.js:6290-6455`: a tolerant
//! reader over `resources`, keyed by `parentId`, that skips and counts what
//! Postlite cannot express instead of guessing at it.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::import_util::{
    Import, auth, body, collection, environment, folder, request, row, string_value, text, truthy,
};

const KINDS: [&str; 4] = ["workspace", "folder", "request", "environment"];

fn value_string(value: &Value) -> String {
    string_value(value).into_owned()
}

/// The reference counts skipped auth only when authentication is non-empty.
/// `truthy` above treats `{}` as true, which would report a skip for nothing.
fn has_authentication(raw: &Value) -> bool {
    match raw {
        Value::Object(map) => !map.is_empty(),
        Value::Null | Value::Bool(false) => false,
        Value::String(text) => !text.is_empty(),
        value => truthy(value),
    }
}

fn pick(raw: &Value, names: &[&str]) -> String {
    names
        .iter()
        .map(|name| value_string(&raw[*name]))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

pub fn is_export(document: &Value) -> bool {
    document["_type"] == "export" && document["resources"].is_array()
}

pub fn looks_like(document: &Value) -> bool {
    is_export(document) && document["__export_format"].as_i64() == Some(4)
}

/// Insomnia's auth vocabulary mapped onto Postlite's four kinds. `None` means
/// the export carries no usable credential; the caller inherits and counts it.
fn insomnia_auth(raw: &Value) -> Option<Value> {
    let mut mapped = auth("noauth");
    match text(raw, "type", "") {
        "basic" => {
            mapped["type"] = json!("basic");
            mapped["basic"]["username"] = json!(pick(raw, &["username"]));
            mapped["basic"]["password"] = json!(pick(raw, &["password"]));
        }
        "basicAuth" => {
            mapped["type"] = json!("basic");
            mapped["basic"]["username"] = json!(pick(raw, &["httpUser", "username"]));
            mapped["basic"]["password"] = json!(pick(raw, &["httpPassword", "password"]));
        }
        "bearer" | "bearerToken" => {
            let token = pick(raw, &["token"]);
            if token.is_empty() {
                return None;
            }
            mapped["type"] = json!("bearer");
            mapped["bearer"]["token"] = json!(token);
        }
        "oauth2" => {
            let token = pick(raw, &["accessToken"]);
            if token.is_empty() {
                return None;
            }
            mapped["type"] = json!("bearer");
            mapped["bearer"]["token"] = json!(token);
        }
        "apikey" | "api-key" => {
            mapped["type"] = json!("apikey");
            mapped["apikey"]["key"] = json!(pick(raw, &["key"]));
            mapped["apikey"]["value"] = json!(pick(raw, &["value"]));
            mapped["apikey"]["addTo"] = json!(if raw["in"] == "querystring" {
                "query"
            } else {
                "header"
            });
        }
        _ => return None,
    }
    Some(mapped)
}

fn insomnia_body(raw: &Value, reports: &mut Vec<String>) -> Value {
    if !raw.is_object() {
        return body("none", "", "", vec![]);
    }
    let mime = text(raw, "mimeType", "");
    let lower = mime.to_ascii_lowercase();
    if (lower.contains("urlencoded") || lower.contains("multipart")) && raw["params"].is_array() {
        let mode = if lower.contains("urlencoded") {
            "urlencoded"
        } else {
            "form-data"
        };
        let form = raw["params"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|param| truthy(&param["name"]))
            .map(|param| {
                row(
                    value_string(&param["name"]),
                    value_string(&param["value"]),
                    param["disabled"] != true,
                    false,
                    if param["type"] == "file" {
                        "file"
                    } else {
                        "text"
                    },
                )
            })
            .collect();
        return body(mode, "", mime, form);
    }
    if let Some(raw_text) = raw["text"].as_str().filter(|value| !value.is_empty()) {
        return body(
            "raw",
            raw_text,
            if mime.is_empty() {
                "application/json"
            } else {
                mime
            },
            vec![],
        );
    }
    let text_mime = ["json", "xml", "plain", "graphql"]
        .iter()
        .any(|part| lower.contains(part));
    if truthy(&raw["file"]) || (!mime.is_empty() && !text_mime) {
        reports.push("Skipped 1 binary or unknown body".into());
    }
    body("none", "", "", vec![])
}

fn insomnia_rows(rows: &Value) -> Vec<Value> {
    rows.as_array()
        .into_iter()
        .flatten()
        .filter(|item| truthy(&item["name"]))
        .map(|item| {
            row(
                value_string(&item["name"]),
                value_string(&item["value"]),
                item["disabled"] != true,
                false,
                "text",
            )
        })
        .collect()
}

fn insomnia_request(res: &Value, reports: &mut Vec<String>) -> Value {
    let mut url = value_string(&res["url"]);
    if res["parameters"]
        .as_array()
        .is_some_and(|params| !params.is_empty())
    {
        // Insomnia's parameter table wins over a query string already in the URL.
        url = url.split('?').next().unwrap_or_default().to_owned();
    }
    let mapped_auth = insomnia_auth(&res["authentication"]);
    if mapped_auth.is_none() && has_authentication(&res["authentication"]) {
        reports.push("Skipped 1 request with unsupported authentication".into());
    }
    request(
        text(res, "name", "Request"),
        text(res, "method", "GET"),
        &url,
        insomnia_rows(&res["parameters"]),
        insomnia_rows(&res["headers"]),
        insomnia_body(&res["body"], reports),
        mapped_auth.unwrap_or_else(|| auth("inherit")),
    )
}

fn flatten_env_data(data: &Value, prefix: &str, out: &mut Vec<Value>) {
    let Some(object) = data.as_object() else {
        return;
    };
    for (key, value) in object {
        let path = if prefix.is_empty() {
            key.clone()
        } else {
            format!("{prefix}.{key}")
        };
        match value {
            Value::Object(_) => flatten_env_data(value, &path, out),
            Value::Array(_) | Value::Null => {}
            value => out.push(row(
                path,
                string_value(value).into_owned(),
                true,
                false,
                "text",
            )),
        }
    }
}

fn insomnia_environment(res: &Value) -> Value {
    let mut variables = Vec::new();
    flatten_env_data(&res["data"], "", &mut variables);
    environment(text(res, "name", "Environment"), variables)
}

type Resources<'a> = HashMap<String, Vec<&'a Value>>;

fn build_children<'a>(
    parent: &str,
    by_parent: &Resources<'a>,
    built: &mut HashSet<String>,
    known: &mut HashSet<String>,
    items: &mut Vec<Value>,
    reports: &mut Vec<String>,
) {
    for res in by_parent.get(parent).into_iter().flatten() {
        match text(res, "_type", "") {
            "folder" => {
                let id = value_string(&res["_id"]);
                if !built.insert(id.clone()) {
                    continue;
                }
                // A built folder is known: its children must not be treated as
                // dangling and re-imported at the collection root.
                known.insert(id.clone());
                let mapped_auth = insomnia_auth(&res["authentication"]);
                if mapped_auth.is_none() && has_authentication(&res["authentication"]) {
                    reports.push("Skipped 1 folder with unsupported authentication".into());
                }
                let mut children = Vec::new();
                build_children(&id, by_parent, built, known, &mut children, reports);
                items.push(folder(
                    text(res, "name", "Folder"),
                    children,
                    mapped_auth.unwrap_or_else(|| auth("inherit")),
                ));
            }
            "request" => items.push(insomnia_request(res, reports)),
            _ => {}
        }
    }
}

pub fn import(document: &Value) -> Import {
    let mut result = Import::default();
    let resources: Vec<&Value> = document["resources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|res| KINDS.contains(&text(res, "_type", "")))
        .collect();
    let mut by_parent: Resources<'_> = HashMap::new();
    for res in &resources {
        by_parent
            .entry(value_string(&res["parentId"]))
            .or_default()
            .push(res);
    }
    let mut known: HashSet<String> = resources
        .iter()
        .filter(|res| text(res, "_type", "") == "workspace")
        .map(|res| value_string(&res["_id"]))
        .collect();
    let mut built = HashSet::new();

    for workspace in resources
        .iter()
        .filter(|res| text(res, "_type", "") == "workspace")
    {
        let id = value_string(&workspace["_id"]);
        let mut items = Vec::new();
        build_children(
            &id,
            &by_parent,
            &mut built,
            &mut known,
            &mut items,
            &mut result.reports,
        );
        let mut environment_id = None;
        for res in by_parent.get(&id).into_iter().flatten() {
            if text(res, "_type", "") == "environment" {
                let imported = insomnia_environment(res);
                if environment_id.is_none() {
                    environment_id = Some(value_string(&imported["id"]));
                }
                result.environments.push(imported);
            }
        }
        let mut imported = collection(
            text(workspace, "name", "Insomnia workspace"),
            items,
            auth("noauth"),
        );
        if let Some(id) = environment_id {
            imported["environmentId"] = json!(id);
        }
        result.collections.push(imported);
    }

    // Resources whose parent is absent go to the first workspace rather than
    // vanishing. A folder is marked built before descending, so a self-parented
    // or looping folder cannot build itself again.
    let dangling: Vec<String> = by_parent
        .keys()
        .filter(|parent| !known.contains(*parent))
        .cloned()
        .collect();
    for parent in dangling {
        let Some(list) = by_parent.remove(&parent) else {
            continue;
        };
        known.insert(parent);
        let Some(first) = result.collections.first_mut() else {
            result
                .reports
                .push(format!("Skipped {} unknown resources", list.len()));
            continue;
        };
        let mut extra_environments = Vec::new();
        for res in list {
            match text(res, "_type", "") {
                "request" => first["items"]
                    .as_array_mut()
                    .unwrap()
                    .push(insomnia_request(res, &mut result.reports)),
                "folder" => {
                    let id = value_string(&res["_id"]);
                    if !built.insert(id.clone()) {
                        continue;
                    }
                    let mapped_auth = insomnia_auth(&res["authentication"]);
                    if mapped_auth.is_none() && has_authentication(&res["authentication"]) {
                        result
                            .reports
                            .push("Skipped 1 folder with unsupported authentication".into());
                    }
                    let mut children = Vec::new();
                    known.insert(id.clone());
                    build_children(
                        &id,
                        &by_parent,
                        &mut built,
                        &mut known,
                        &mut children,
                        &mut result.reports,
                    );
                    first["items"].as_array_mut().unwrap().push(folder(
                        text(res, "name", "Folder"),
                        children,
                        mapped_auth.unwrap_or_else(|| auth("inherit")),
                    ));
                }
                "environment" => extra_environments.push(insomnia_environment(res)),
                "workspace" => {}
                _ => result.reports.push("Skipped 1 unknown resource".into()),
            }
        }
        result.environments.extend(extra_environments);
    }
    result
}

#[cfg(test)]
mod insomnia_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn insomnia_looks_like_v4_export_and_rejects_other_shapes() {
        assert!(looks_like(
            &json!({"_type":"export","__export_format":4,"resources":[]})
        ));
        assert!(!looks_like(
            &json!({"_type":"export","__export_format":3,"resources":[]})
        ));
        assert!(is_export(
            &json!({"_type":"export","__export_format":3,"resources":[]})
        ));
        assert!(!is_export(&json!({"_type":"document","resources":[]})));
    }

    #[test]
    fn insomnia_builds_workspace_folders_requests_and_bound_environment() {
        let doc = json!({
            "_type": "export", "__export_format": 4,
            "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "f", "_type": "folder", "parentId": "w", "name": "F"},
                {"_id": "r", "_type": "request", "parentId": "f", "name": "R",
                 "method": "get", "url": "https://x.test/a",
                 "authentication": {"type": "bearer", "token": "t"}},
                {"_id": "e", "_type": "environment", "parentId": "w", "name": "E",
                 "data": {"host": "x.test", "nested": {"port": 8080}, "ignored": null}}
            ]
        });
        let imported = import(&doc);
        assert_eq!(imported.collections.len(), 1);
        let folder = &imported.collections[0]["items"][0];
        assert_eq!(folder["kind"], "folder");
        assert_eq!(folder["items"][0]["url"], "https://x.test/a");
        assert_eq!(folder["items"][0]["method"], "GET");
        assert_eq!(folder["items"][0]["auth"]["type"], "bearer");
        assert_eq!(imported.environments.len(), 1);
        assert_eq!(
            imported.collections[0]["environmentId"],
            imported.environments[0]["id"]
        );
        assert!(
            imported.environments[0]["variables"]
                .as_array()
                .unwrap()
                .iter()
                .any(|v| v["key"] == "nested.port" && v["value"] == "8080")
        );
    }

    #[test]
    fn insomnia_unsupported_auth_is_counted_not_guessed() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "r", "_type": "request", "parentId": "w", "name": "R",
                 "method": "GET", "url": "https://x.test",
                 "authentication": {"type": "digest", "username": "u", "password": "p"}}
            ]
        });
        let imported = import(&doc);
        let request = &imported.collections[0]["items"][0];
        assert_eq!(request["auth"]["type"], "inherit");
        assert!(
            imported
                .reports
                .iter()
                .any(|report| report.contains("auth")),
            "{:?}",
            imported.reports
        );
    }

    #[test]
    fn insomnia_cycle_does_not_recurse_forever() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "f", "_type": "folder", "parentId": "f", "name": "F"}
            ]
        });
        let imported = import(&doc);
        assert_eq!(
            imported.collections[0]["items"].as_array().unwrap().len(),
            1
        );
        assert_eq!(
            imported.collections[0]["items"][0]["items"]
                .as_array()
                .unwrap()
                .len(),
            0
        );
    }

    #[test]
    fn insomnia_flat_env_data_becomes_dotted_rows_and_drops_arrays() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "e", "_type": "environment", "parentId": "w", "name": "E",
                 "data": {"host": "x.test", "nested": {"port": 8080}, "arr": [1, 2], "none": null}}
            ]
        });
        let imported = import(&doc);
        let keys: Vec<&str> = imported.environments[0]["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["key"].as_str().unwrap())
            .collect();
        assert_eq!(keys, vec!["host", "nested.port"]);
    }

    #[test]
    fn insomnia_dangling_resources_land_in_first_workspace() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "r", "_type": "request", "parentId": "missing", "name": "R",
                 "method": "POST", "url": "https://x.test"}
            ]
        });
        let imported = import(&doc);
        assert_eq!(
            imported.collections[0]["items"].as_array().unwrap().len(),
            1
        );
        assert_eq!(imported.collections[0]["items"][0]["method"], "POST");
    }

    #[test]
    fn insomnia_folder_children_do_not_duplicate_at_collection_root() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "f", "_type": "folder", "parentId": "w", "name": "F"},
                {"_id": "r", "_type": "request", "parentId": "f", "name": "R",
                 "method": "GET", "url": "https://x.test"}
            ]
        });
        let imported = import(&doc);
        let items = imported.collections[0]["items"].as_array().unwrap();
        assert_eq!(
            items.len(),
            1,
            "a folder's request must not be re-imported at root"
        );
        assert_eq!(items[0]["items"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn insomnia_empty_auth_object_is_not_counted_as_skipped() {
        let doc = json!({
            "_type": "export", "__export_format": 4, "resources": [
                {"_id": "w", "_type": "workspace", "name": "W"},
                {"_id": "r", "_type": "request", "parentId": "w", "name": "R",
                 "method": "GET", "url": "https://x.test", "authentication": {}}
            ]
        });
        let imported = import(&doc);
        assert!(imported.reports.is_empty(), "{:?}", imported.reports);
    }
}
