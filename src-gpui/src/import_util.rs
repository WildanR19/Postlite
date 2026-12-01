//! Shared document shapes for the three import mappers (Postman, Insomnia, Hoppscotch).
//! Every mapper emits these constructors so a collection, folder or request has the
//! same fields no matter which format it came from.

use std::borrow::Cow;

use serde_json::{Value, json};
use uuid::Uuid;

/// One import operation may add many collections and environments and carry
/// several human-readable skip reports.
#[derive(Debug, Default)]
pub struct Import {
    pub collections: Vec<Value>,
    pub environments: Vec<Value>,
    pub reports: Vec<String>,
}

impl Import {
    pub fn merge(&mut self, other: Import) {
        self.collections.extend(other.collections);
        self.environments.extend(other.environments);
        self.reports.extend(other.reports);
    }
}

pub fn new_id() -> String {
    Uuid::new_v4().to_string()
}

pub fn rows(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

pub fn text<'a>(source: &'a Value, name: &str, default: &'a str) -> &'a str {
    source[name].as_str().unwrap_or(default)
}

pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => false,
        Value::Number(number) => number.as_f64().is_some_and(|number| number != 0.0),
        Value::String(text) => !text.is_empty(),
        _ => true,
    }
}

pub fn string_value(value: &Value) -> Cow<'_, str> {
    match value {
        Value::Null => Cow::Borrowed(""),
        Value::String(text) => Cow::Borrowed(text),
        Value::Object(_) => Cow::Borrowed("[object Object]"),
        Value::Array(values) => Cow::Owned(
            values
                .iter()
                .map(string_value)
                .collect::<Vec<_>>()
                .join(","),
        ),
        value => {
            let encoded = value.to_string();
            Cow::Owned(
                encoded
                    .strip_suffix(".0")
                    .map_or(encoded.clone(), str::to_owned),
            )
        }
    }
}

pub fn row(
    key: impl Into<Value>,
    value: impl Into<Value>,
    enabled: bool,
    secret: bool,
    kind: &str,
) -> Value {
    json!({
        "key": key.into(), "value": value.into(), "enabled": enabled,
        "secret": secret, "description": "", "type": kind
    })
}

fn scripts() -> Value {
    json!({"pre": "", "test": ""})
}

/// The six-field auth object every request, folder and collection carries.
pub fn auth(kind: &str) -> Value {
    json!({
        "type": kind,
        "bearer": {"token": ""},
        "basic": {"username": "", "password": ""},
        "apikey": {"key": "", "value": "", "addTo": "header"},
        "oauth2": {
            "grantType": "client_credentials", "authorizeUrl": "", "tokenUrl": "",
            "clientId": "", "scope": "", "clientAuthIn": "body", "redirectPort": ""
        }
    })
}

pub fn body(mode: &str, raw: &str, content_type: &str, form: Vec<Value>) -> Value {
    json!({"mode": mode, "raw": raw, "contentType": content_type, "form": form})
}

#[allow(clippy::too_many_arguments)]
pub fn request(
    name: &str,
    method: &str,
    url: &str,
    params: Vec<Value>,
    headers: Vec<Value>,
    body: Value,
    auth: Value,
) -> Value {
    json!({
        "kind": "request", "id": new_id(), "name": name,
        "method": method.to_uppercase(), "url": url,
        "params": params, "pathVars": [], "body": body, "headers": headers,
        "auth": auth, "scripts": scripts(), "examples": []
    })
}

pub fn folder(name: &str, items: Vec<Value>, auth: Value) -> Value {
    json!({
        "kind": "folder", "id": new_id(), "name": name, "items": items,
        "auth": auth, "variables": [], "scripts": scripts()
    })
}

pub fn collection(name: &str, items: Vec<Value>, auth: Value) -> Value {
    json!({
        "id": new_id(), "name": name, "items": items, "auth": auth,
        "variables": [], "scripts": scripts(), "environmentId": null, "favorite": false
    })
}

pub fn environment(name: &str, variables: Vec<Value>) -> Value {
    json!({"id": new_id(), "name": name, "variables": variables})
}

#[cfg(test)]
mod util_tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn constructors_match_the_postman_document_shape() {
        let mut batch = Import::default();
        batch.collections.push(collection(
            "C",
            vec![folder(
                "F",
                vec![request(
                    "R",
                    "get",
                    "https://x.test",
                    vec![],
                    vec![],
                    body("none", "", "", vec![]),
                    auth("inherit"),
                )],
                auth("inherit"),
            )],
            auth("noauth"),
        ));
        batch
            .environments
            .push(environment("E", vec![row("k", "v", true, false, "text")]));

        let item = &batch.collections[0]["items"][0];
        assert_eq!(item["kind"], "folder");
        assert!(
            item["items"][0]["id"]
                .as_str()
                .is_some_and(|id| !id.is_empty())
        );
        assert_eq!(item["items"][0]["pathVars"], json!([]));
        assert_eq!(item["items"][0]["scripts"]["pre"], "");
        assert_eq!(batch.collections[0]["variables"], json!([]));
        assert_eq!(batch.collections[0]["environmentId"], Value::Null);
        assert_eq!(batch.environments[0]["variables"][0]["secret"], false);
    }

    #[test]
    fn merge_keeps_every_batch_and_report() {
        let mut first = Import::default();
        first.reports.push("one".into());
        let mut second = Import::default();
        second.collections.push(json!({"name": "C"}));
        second.reports.push("two".into());
        first.merge(second);
        assert_eq!(first.collections.len(), 1);
        assert_eq!(first.reports, vec!["one", "two"]);
    }
}
