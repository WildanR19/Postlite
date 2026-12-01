//! Hoppscotch collection and environment importer. Port of `ui/app.js:6460-6620`.
//! Exports carry no version field, so both detection and mapping are shape-based
//! across the legacy and verzod field spellings.

use serde_json::{Value, json};

use crate::import_util::{
    Import, auth, body, collection, environment, folder, request, row, rows, string_value, text,
    truthy,
};

fn value_string(value: &Value) -> String {
    string_value(value).into_owned()
}

fn nested<'a>(source: &'a Value, path: &str) -> &'a Value {
    let mut value = source;
    for key in path.split('.') {
        value = &value[key];
    }
    value
}

fn first_nonempty(raw: &Value, names: &[&str]) -> String {
    names
        .iter()
        .map(|name| value_string(nested(raw, name)))
        .find(|value| !value.is_empty())
        .unwrap_or_default()
}

fn is_collection_shape(value: &Value) -> bool {
    value.is_object() && (value["folders"].is_array() || value["requests"].is_array())
}

pub fn looks_like_collections(document: &Value) -> bool {
    if document.is_array() {
        document
            .as_array()
            .is_some_and(|items| items.iter().any(is_collection_shape))
    } else {
        is_collection_shape(document)
    }
}

pub fn looks_like_environments(document: &Value) -> bool {
    document.as_array().is_some_and(|items| {
        !items.is_empty()
            && items.iter().all(|item| {
                item.is_object()
                    && !item["folders"].is_array()
                    && !item["requests"].is_array()
                    && (item["variables"].is_array() || item["variables"].is_object())
            })
    })
}

/// One Hoppscotch row vocabulary covers params, headers and environment rows.
/// The `||` chain skips empty strings, which verzod uses for cleared secrets.
fn hoppscotch_rows(values: &Value) -> Vec<Value> {
    rows(values)
        .filter(|item| truthy(&item["key"]) || truthy(&item["name"]))
        .map(|item| {
            row(
                first_nonempty(item, &["key", "name"]),
                first_nonempty(item, &["value", "currentValue", "initialValue"]),
                item["active"] != false && item["disabled"] != true,
                item["secret"] == true,
                if item["type"] == "file" || item["isFile"] == true {
                    "file"
                } else {
                    "text"
                },
            )
        })
        .collect()
}

/// `None` means inherit. Only genuinely unsupported, active auth is counted.
fn hoppscotch_auth(raw: &Value, reports: &mut Vec<String>, request: &Value) -> Option<Value> {
    let mut mapped = auth("noauth");
    if let Some(kind) = raw.as_str() {
        let kind = kind.to_ascii_lowercase();
        if kind.contains("basic") {
            mapped["type"] = json!("basic");
            mapped["basic"]["username"] = json!(value_string(&request["httpUser"]));
            mapped["basic"]["password"] = json!(value_string(&request["httpPassword"]));
            return Some(mapped);
        }
        let token = value_string(&request["bearerToken"]);
        if kind.contains("bearer") && !token.is_empty() {
            mapped["type"] = json!("bearer");
            mapped["bearer"]["token"] = json!(token);
            return Some(mapped);
        }
        if !kind.contains("none") {
            reports.push("Skipped 1 request with unsupported authentication".into());
        }
        return None;
    }
    let kind = text(raw, "authType", "none");
    if kind == "none" || kind == "inherit" || raw["authActive"] == false {
        return None;
    }
    match kind {
        "basic" => {
            mapped["type"] = json!("basic");
            mapped["basic"]["username"] = json!(first_nonempty(raw, &["username", "httpUser"]));
            mapped["basic"]["password"] = json!(first_nonempty(raw, &["password", "httpPassword"]));
        }
        "bearer" => {
            let token = first_nonempty(raw, &["grantTypeInfo.token", "token", "bearerToken"]);
            if token.is_empty() {
                reports.push("Skipped 1 request with unsupported authentication".into());
                return None;
            }
            mapped["type"] = json!("bearer");
            mapped["bearer"]["token"] = json!(token);
        }
        "oauth-2" | "oauth2" => {
            let token = first_nonempty(
                raw,
                &[
                    "grantTypeInfo.token",
                    "token",
                    "accessToken.access_token",
                    "accessToken.token",
                ],
            );
            if token.is_empty() {
                reports.push("Skipped 1 request with unsupported authentication".into());
                return None;
            }
            mapped["type"] = json!("bearer");
            mapped["bearer"]["token"] = json!(token);
        }
        "api-key" | "apikey" => {
            mapped["type"] = json!("apikey");
            mapped["apikey"]["key"] = json!(value_string(&raw["key"]));
            mapped["apikey"]["value"] = json!(value_string(&raw["value"]));
            mapped["apikey"]["addTo"] = json!(if text(raw, "addTo", "")
                .to_ascii_lowercase()
                .contains("query")
            {
                "query"
            } else {
                "header"
            });
        }
        _ => {
            reports.push("Skipped 1 request with unsupported authentication".into());
            return None;
        }
    }
    Some(mapped)
}

fn hoppscotch_body(raw: &Value, reports: &mut Vec<String>) -> Value {
    if !raw.is_object() {
        return body("none", "", "", vec![]);
    }
    let legacy_kind = text(raw, "body", "").to_ascii_lowercase();
    let is_legacy_kind = [
        "contenttype",
        "formurlencoded",
        "formdata",
        "multipartformdata",
        "multipartform",
        "none",
    ]
    .contains(&legacy_kind.as_str());
    if raw["body"].is_array() {
        let multipart = raw["contentType"] == "multipart/form-data"
            || raw["body"]
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item["isFile"] == true));
        return body(
            if multipart { "form-data" } else { "urlencoded" },
            "",
            if multipart {
                "multipart/form-data"
            } else {
                "application/x-www-form-urlencoded"
            },
            hoppscotch_rows(&raw["body"]),
        );
    }
    if !is_legacy_kind
        && raw["body"].is_string()
        && !value_string(&raw["body"]).is_empty()
        && raw["contentType"].is_string()
        && !value_string(&raw["contentType"]).is_empty()
    {
        return body(
            "raw",
            &value_string(&raw["body"]),
            &value_string(&raw["contentType"]),
            vec![],
        );
    }
    if !is_legacy_kind && (raw["body"].is_null() || raw["contentType"].is_null()) {
        return body("none", "", "", vec![]);
    }
    let kind = if raw["body"].is_string() {
        legacy_kind.clone()
    } else {
        text(raw, "contentType", "").to_ascii_lowercase()
    };
    let form = if raw["form"].is_array() {
        &raw["form"]
    } else if raw["params"].is_array() {
        &raw["params"]
    } else {
        &raw["bodyParams"]
    };
    if (kind.contains("formurlencoded") || kind.contains("urlencoded")) && form.is_array() {
        return body(
            "urlencoded",
            "",
            "application/x-www-form-urlencoded",
            hoppscotch_rows(form),
        );
    }
    if (kind.contains("formdata") || kind.contains("multipart")) && form.is_array() {
        return body(
            "form-data",
            "",
            "multipart/form-data",
            hoppscotch_rows(form),
        );
    }
    let raw_text = first_nonempty(raw, &["raw", "rawParams", "text"]);
    if kind == "contenttype" || !raw_text.is_empty() {
        let content_type = first_nonempty(raw, &["contentType"]);
        return body(
            "raw",
            &raw_text,
            if content_type.is_empty() {
                "application/json"
            } else {
                &content_type
            },
            vec![],
        );
    }
    if !kind.is_empty() && kind != "none" {
        reports.push("Skipped 1 unsupported body".into());
    }
    body("none", "", "", vec![])
}

fn hoppscotch_request(raw: &Value, reports: &mut Vec<String>) -> Option<Value> {
    if !truthy(&raw["endpoint"]) && !truthy(&raw["url"]) {
        // GraphQL requests are a collection union member with no endpoint.
        reports.push("Skipped 1 request with no endpoint".into());
        return None;
    }
    let mapped_auth = hoppscotch_auth(&raw["auth"], reports, raw);
    let request_body =
        if raw["body"].is_object() || raw["body"].is_array() || raw["body"].is_string() {
            raw["body"].clone()
        } else if raw["rawParams"].is_string() {
            // Synthetic body in the modern `{contentType, body}` shape: the
            // raw text must live in `body`, or hoppscotch_body sees a null and
            // returns "none", silently dropping the payload.
            let content_type = first_nonempty(raw, &["contentType"]);
            json!({
                "body": raw["rawParams"],
                "contentType": if content_type.is_empty() { "text/plain" } else { &content_type }
            })
        } else {
            Value::Null
        };
    Some(request(
        text(raw, "name", "Request"),
        text(raw, "method", "GET"),
        &first_nonempty(raw, &["endpoint", "url"]),
        hoppscotch_rows(&raw["params"]),
        hoppscotch_rows(&raw["headers"]),
        hoppscotch_body(&request_body, reports),
        mapped_auth.unwrap_or_else(|| auth("inherit")),
    ))
}

fn hoppscotch_items(folder_value: &Value, reports: &mut Vec<String>) -> Vec<Value> {
    let mut items = Vec::new();
    for sub in rows(&folder_value["folders"]) {
        let mapped_auth = hoppscotch_auth(&sub["auth"], reports, sub);
        items.push(folder(
            text(sub, "name", "Folder"),
            hoppscotch_items(sub, reports),
            mapped_auth.unwrap_or_else(|| auth("inherit")),
        ));
    }
    for raw in rows(&folder_value["requests"]) {
        if let Some(mapped) = hoppscotch_request(raw, reports) {
            items.push(mapped);
        }
    }
    items
}

pub fn import_collections(document: &Value) -> Import {
    let mut result = Import::default();
    let values: Vec<&Value> = if document.is_array() {
        document.as_array().into_iter().flatten().collect()
    } else {
        vec![document]
    };
    for value in values {
        if !value.is_object() {
            result
                .reports
                .push("Skipped 1 non-object collection".into());
            continue;
        }
        let mapped_auth = hoppscotch_auth(&value["auth"], &mut result.reports, value);
        result.collections.push(collection(
            text(value, "name", "Hoppscotch collection"),
            hoppscotch_items(value, &mut result.reports),
            mapped_auth.unwrap_or_else(|| auth("inherit")),
        ));
    }
    result
}

fn flatten_object(data: &Value, prefix: &str, out: &mut Vec<Value>) {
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
            Value::Object(_) => flatten_object(value, &path, out),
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

pub fn import_environments(document: &Value) -> Import {
    let mut result = Import::default();
    for value in document.as_array().into_iter().flatten() {
        if !value.is_object() {
            continue;
        }
        let mut variables = if value["variables"].is_array() {
            hoppscotch_rows(&value["variables"])
        } else {
            let mut flattened = Vec::new();
            flatten_object(&value["variables"], "", &mut flattened);
            flattened
        };
        result
            .environments
            .push(environment(text(value, "name", "Environment"), variables));
    }
    result
}

#[cfg(test)]
mod hoppscotch_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn hoppscotch_accepts_a_single_collection_object() {
        let doc = json!({"name":"H","folders":[{"name":"F","requests":[
            {"name":"R","method":"get","endpoint":"https://h.test"}
        ]}],"requests":[]});
        assert!(looks_like_collections(&doc));
        let imported = import_collections(&doc);
        assert_eq!(imported.collections.len(), 1);
        assert_eq!(
            imported.collections[0]["items"][0]["items"][0]["url"],
            "https://h.test"
        );
    }

    #[test]
    fn hoppscotch_collection_array_is_not_environments() {
        let doc = json!([{"name":"H","requests":[]}]);
        assert!(looks_like_collections(&doc));
        assert!(!looks_like_environments(&doc));
    }

    #[test]
    fn hoppscotch_unknown_auth_is_counted() {
        let doc = json!({"name":"H","requests":[],
            "auth":{"authType":"digest","authActive":true}});
        let imported = import_collections(&doc);
        assert_eq!(imported.collections[0]["auth"]["type"], "inherit");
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
    fn hoppscotch_auth_active_false_is_not_counted() {
        let doc = json!({"name":"H","requests":[],
            "auth":{"authType":"basic","authActive":false,"username":"u","password":"p"}});
        let imported = import_collections(&doc);
        assert_eq!(imported.collections[0]["auth"]["type"], "inherit");
        assert!(imported.reports.is_empty(), "{:?}", imported.reports);
    }

    #[test]
    fn hoppscotch_modern_body_rows_and_legacy_body_kinds() {
        let doc = json!({"name":"H","requests":[
            {"name":"M","method":"POST","endpoint":"https://h.test/m",
             "body":{"contentType":"multipart/form-data",
                     "body":[{"key":"f","isFile":true,"currentValue":"x"}]}},
            {"name":"L","method":"POST","endpoint":"https://h.test/l",
             "body":{"body":"formURLEncoded","params":[{"key":"a","value":"b"}]}}
        ]});
        let imported = import_collections(&doc);
        let items = imported.collections[0]["items"].as_array().unwrap();
        assert_eq!(items[0]["body"]["mode"], "form-data");
        assert_eq!(items[0]["body"]["form"][0]["type"], "file");
        assert_eq!(items[1]["body"]["mode"], "urlencoded");
        assert_eq!(items[1]["body"]["form"][0]["value"], "b");
    }

    #[test]
    fn hoppscotch_environment_rows_fall_back_through_the_value_chain() {
        let doc = json!([{"name":"E","variables":[
            {"key":"k","currentValue":"cur","initialValue":"ini","value":"val"},
            {"key":"c","currentValue":"cur","initialValue":"ini"},
            {"key":"i","initialValue":"ini"},
            {"key":"d","currentValue":"x","active":false}
        ]}]);
        assert!(looks_like_environments(&doc));
        let imported = import_environments(&doc);
        let variables = imported.environments[0]["variables"].as_array().unwrap();
        // `value || currentValue || initialValue`: a non-empty `value` wins.
        assert_eq!(variables[0]["value"], "val");
        assert_eq!(variables[1]["value"], "cur");
        assert_eq!(variables[2]["value"], "ini");
        assert_eq!(variables[3]["enabled"], false);
    }

    #[test]
    fn hoppscotch_request_without_endpoint_is_skipped() {
        let doc = json!({"name":"H","requests":[{"name":"G"}]});
        let imported = import_collections(&doc);
        assert_eq!(
            imported.collections[0]["items"].as_array().unwrap().len(),
            0
        );
        assert!(!imported.reports.is_empty(), "{:?}", imported.reports);
    }

    #[test]
    fn hoppscotch_legacy_raw_params_body_is_imported() {
        let doc = json!({"name": "H", "requests": [
            {"name": "R", "method": "POST", "endpoint": "https://h.test",
             "rawParams": "a=b", "contentType": "text/plain"}
        ]});
        let imported = import_collections(&doc);
        let mapped = &imported.collections[0]["items"][0]["body"];
        assert_eq!(mapped["mode"], "raw");
        assert_eq!(mapped["raw"], "a=b");
        assert_eq!(mapped["contentType"], "text/plain");
    }
}
