use std::collections::BTreeMap;

use serde_json::Value;

use crate::http;
use crate::scripts::TestResult;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum RunnerStatus {
    Pending,
    Running,
    Passed,
    Failed,
    Skipped,
}

pub struct RunnerEntry {
    pub request: Value,
    pub data: Option<BTreeMap<String, String>>,
    pub iteration: Option<usize>,
    pub status: RunnerStatus,
    pub response: Option<http::Response>,
    pub results: Vec<TestResult>,
}

pub fn parse_data_file(text: &str) -> Result<Vec<BTreeMap<String, String>>, String> {
    let trimmed = text.strip_prefix('\u{feff}').unwrap_or(text).trim();
    if trimmed.is_empty() {
        return Err("data file is empty".into());
    }
    if !trimmed.starts_with('[') && !trimmed.starts_with('{') {
        let rows = parse_csv_rows(trimmed);
        if rows.is_empty() {
            return Err("data file is empty".into());
        }
        let keys = rows[0]
            .iter()
            .map(|key| key.trim().to_owned())
            .collect::<Vec<_>>();
        if rows.len() == 1 {
            return Err("data file has a header but no rows".into());
        }
        return Ok(rows[1..]
            .iter()
            .map(|cells| {
                keys.iter()
                    .enumerate()
                    .map(|(index, key)| {
                        (key.clone(), cells.get(index).cloned().unwrap_or_default())
                    })
                    .collect()
            })
            .collect());
    }

    let value: Value =
        serde_json::from_str(trimmed).map_err(|_| "data file is empty".to_owned())?;
    let rows = value
        .as_array()
        .filter(|rows| !rows.is_empty())
        .ok_or_else(|| "data file is empty".to_owned())?;
    rows.iter()
        .map(|row| {
            let object = row
                .as_object()
                .ok_or_else(|| "data rows must be objects".to_owned())?;
            Ok(object
                .iter()
                .map(|(key, value)| (key.clone(), json_string(value)))
                .collect())
        })
        .collect()
}

fn json_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "null".into(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        other => other.to_string(),
    }
}

fn parse_csv_rows(text: &str) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(character) = chars.next() {
        if quoted {
            match character {
                '"' if chars.peek() == Some(&'"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => quoted = false,
                other => field.push(other),
            }
            continue;
        }
        match character {
            '"' if field.is_empty() => quoted = true,
            ',' => row.push(std::mem::take(&mut field)),
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            '\n' => {
                row.push(std::mem::take(&mut field));
                rows.push(std::mem::take(&mut row));
            }
            other => field.push(other),
        }
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(field);
        rows.push(row);
    }
    rows.retain(|row| row.len() > 1 || row[0] != "");
    rows
}

pub fn clamp_delay(value: i64) -> u32 {
    value.clamp(0, 60_000) as u32
}

pub fn collect_requests(node: &Value) -> Vec<Value> {
    let mut requests = Vec::new();
    collect_requests_into(node, &mut requests);
    requests
}

fn collect_requests_into(node: &Value, requests: &mut Vec<Value>) {
    if let Some(items) = node["items"].as_array() {
        for item in items {
            collect_requests_into(item, requests);
        }
    } else if node.is_object() {
        requests.push(node.clone());
    }
}

pub fn plan_entries(
    checked: &[Value],
    rows: Option<&[BTreeMap<String, String>]>,
) -> Vec<RunnerEntry> {
    if let Some(rows) = rows.filter(|rows| !rows.is_empty()) {
        rows.iter()
            .enumerate()
            .flat_map(|(index, data)| {
                checked.iter().map(move |request| RunnerEntry {
                    request: request.clone(),
                    data: Some(data.clone()),
                    iteration: Some(index + 1),
                    status: RunnerStatus::Pending,
                    response: None,
                    results: Vec::new(),
                })
            })
            .collect()
    } else {
        checked
            .iter()
            .map(|request| RunnerEntry {
                request: request.clone(),
                data: None,
                iteration: None,
                status: RunnerStatus::Pending,
                response: None,
                results: Vec::new(),
            })
            .collect()
    }
}

pub fn entry_failed(entry: &RunnerEntry) -> bool {
    let response_failed = entry.response.as_ref().is_none_or(|response| {
        response.wire.error.is_some()
            || response.wire.status >= 500
            || response.tests.iter().any(|result| !result.passed)
    });
    response_failed || entry.results.iter().any(|result| !result.passed)
}

pub fn finish_reason(stop_requested: bool, failed: bool) -> &'static str {
    if failed {
        "failed"
    } else if stop_requested {
        "stopped"
    } else {
        "done"
    }
}

#[cfg(test)]
mod runner_tests {
    use super::*;
    use serde_json::json;

    fn response(status: u16, error: Option<&str>, failing_test: bool) -> http::Response {
        http::Response {
            wire: postlite_core::ResponsePayload {
                status,
                status_text: String::new(),
                body: String::new(),
                body_b64: None,
                headers: Vec::new(),
                truncated: false,
                elapsed_ms: 0,
                size_bytes: 0,
                error: error.map(str::to_owned),
                note: None,
            },
            pretty: None,
            tests: if failing_test {
                vec![TestResult {
                    name: "bad".into(),
                    passed: false,
                    message: Some("nope".into()),
                }]
            } else {
                Vec::new()
            },
        }
    }

    #[test]
    fn data_file_parses_bom_crlf_quotes_and_json_values() {
        let csv = "\u{feff}name,note\r\nAda,\"he said \"\"hi\"\"\"\r\nBob\r\n";
        let rows = parse_data_file(csv).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["name"], "Ada");
        assert_eq!(rows[0]["note"], "he said \"hi\"");
        assert_eq!(rows[1]["name"], "Bob");
        assert_eq!(rows[1]["note"], "");

        let json_rows = parse_data_file(r#"[{"a":1,"b":true,"c":null}]"#).unwrap();
        assert_eq!(json_rows[0]["a"], "1");
        assert_eq!(json_rows[0]["b"], "true");
        assert_eq!(json_rows[0]["c"], "null");

        assert_eq!(parse_data_file("").unwrap_err(), "data file is empty");
        assert_eq!(
            parse_data_file("a,b\n").unwrap_err(),
            "data file has a header but no rows"
        );
        assert_eq!(parse_data_file("{}").unwrap_err(), "data file is empty");
        assert_eq!(
            parse_data_file("[1]").unwrap_err(),
            "data rows must be objects"
        );
    }

    #[test]
    fn clamp_delay_floors_and_bounds() {
        assert_eq!(clamp_delay(-1), 0);
        assert_eq!(clamp_delay(0), 0);
        assert_eq!(clamp_delay(12000), 12000);
        assert_eq!(clamp_delay(60001), 60000);
    }

    #[test]
    fn collect_requests_keeps_tree_order() {
        let collection = json!({"items": [
            {"kind": "request", "id": "a"},
            {"kind": "folder", "items": [
                {"kind": "request", "id": "b"},
                {"kind": "folder", "items": [{"kind": "request", "id": "c"}]}
            ]},
            {"kind": "request", "id": "d"}
        ]});
        let ids = collect_requests(&collection)
            .iter()
            .map(|node| node["id"].as_str().unwrap().to_owned())
            .collect::<Vec<_>>();
        assert_eq!(ids, vec!["a", "b", "c", "d"]);
    }

    #[test]
    fn plan_entries_is_iteration_major() {
        let requests = vec![json!({"id": "a"}), json!({"id": "b"})];
        let mut rows = vec![BTreeMap::new(), BTreeMap::new()];
        rows[0].insert("n".into(), "1".into());
        rows[1].insert("n".into(), "2".into());
        let entries = plan_entries(&requests, Some(&rows));
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].iteration, Some(1));
        assert_eq!(entries[0].request["id"], "a");
        assert_eq!(entries[1].request["id"], "b");
        assert_eq!(entries[2].iteration, Some(2));
        assert_eq!(entries[2].request["id"], "a");
        assert_eq!(entries[3].data.as_ref().unwrap()["n"], "2");

        let once = plan_entries(&requests, None);
        assert_eq!(once.len(), 2);
        assert_eq!(once[0].iteration, None);
    }

    #[test]
    fn runner_stops_only_without_data_rows() {
        let entry = RunnerEntry {
            request: json!({"id": "a"}),
            data: None,
            iteration: None,
            status: RunnerStatus::Failed,
            response: None,
            results: Vec::new(),
        };
        let mut rows = vec![BTreeMap::new()];
        rows[0].insert("n".into(), "1".into());
        let with_rows = RunnerEntry {
            data: Some(rows[0].clone()),
            iteration: Some(1),
            ..RunnerEntry {
                request: json!({"id": "a"}),
                data: None,
                iteration: None,
                status: RunnerStatus::Failed,
                response: None,
                results: Vec::new(),
            }
        };
        assert!(entry_failed(&entry));
        assert!(entry_failed(&with_rows));
        assert_eq!(finish_reason(true, true), "failed");
        assert_eq!(finish_reason(true, false), "stopped");
        assert_eq!(finish_reason(false, false), "done");
    }

    #[test]
    fn http_four_xx_passes_five_xx_fails() {
        let mut pass_404 = RunnerEntry {
            request: json!({}),
            data: None,
            iteration: None,
            status: RunnerStatus::Passed,
            response: Some(response(404, None, false)),
            results: Vec::new(),
        };
        assert!(!entry_failed(&pass_404));
        pass_404.response = Some(response(500, None, false));
        assert!(entry_failed(&pass_404));
        pass_404.response = Some(response(200, Some("boom"), false));
        assert!(entry_failed(&pass_404));
        pass_404.response = Some(response(200, None, false));
        pass_404.results.push(TestResult {
            name: "bad".into(),
            passed: false,
            message: None,
        });
        assert!(entry_failed(&pass_404));
    }
}
