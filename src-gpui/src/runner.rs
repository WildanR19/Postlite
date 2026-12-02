use std::collections::BTreeMap;

use serde_json::{Value, json};

use crate::http;
use crate::scripts::TestResult;

/// Body bytes a finished runner entry keeps. The runner renders metadata only; retaining a full
/// response for every iteration would pin as many bodies as the run has iterations.
pub const BODY_PREVIEW_BYTES: usize = 16 * 1024;

/// Reduce a completed response to what the runner shows: metadata, test results, and a bounded text
/// preview. Binary bodies and the pretty-printed copy are dropped, matching the webview runner's
/// snapshot so long data-driven runs stay bounded.
pub fn retain_response(mut response: http::Response) -> http::Response {
    if response.wire.body.as_bytes().len() > BODY_PREVIEW_BYTES {
        let cut = response.wire.body.floor_char_boundary(BODY_PREVIEW_BYTES);
        response.wire.body.truncate(cut);
        response
            .wire
            .body
            .push_str("\n… (body preview limited to 16 KiB)");
    }
    if response.wire.truncated {
        response
            .wire
            .body
            .push_str("\n… (response truncated by size limit)");
    }
    response.wire.body_b64 = None;
    response.pretty = None;
    response
}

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
    pub error: Option<String>,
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
                    error: None,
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
                error: None,
                results: Vec::new(),
            })
            .collect()
    }
}

pub fn entry_failed(entry: &RunnerEntry) -> bool {
    if entry.error.is_some() {
        return true;
    }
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

#[derive(Clone, Copy)]
pub struct RunSummary<'a> {
    pub collection: Option<&'a str>,
    pub data_file: Option<&'a str>,
    pub delay_ms: u32,
    pub end_reason: &'a str,
    pub entries: &'a [RunnerEntry],
}

fn status_label(status: RunnerStatus) -> &'static str {
    match status {
        RunnerStatus::Pending => "pending",
        RunnerStatus::Running => "running",
        RunnerStatus::Passed => "passed",
        RunnerStatus::Failed => "failed",
        RunnerStatus::Skipped => "skipped",
    }
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

pub fn runner_report(summary: RunSummary<'_>) -> Value {
    let entries = summary
        .entries
        .iter()
        .map(|entry| {
            let response = entry.response.as_ref();
            json!({
                "iteration": entry.iteration,
                "request": entry.request["name"].as_str().unwrap_or_default(),
                "method": entry.request["method"].as_str().unwrap_or_default(),
                "url": entry.request["url"].as_str().unwrap_or_default(),
                "status": status_label(entry.status),
                "httpStatus": response
                    .map(|value| json!(value.wire.status))
                    .unwrap_or(Value::Null),
                "error": entry
                    .error
                    .as_deref()
                    .or_else(|| response.and_then(|value| value.wire.error.as_deref()))
                    .map(|error| json!(error))
                    .unwrap_or(Value::Null),
                "elapsedMs": response.map(|value| value.wire.elapsed_ms as u64).unwrap_or(0),
                "tests": entry.results.iter().map(|result| json!({
                    "name": result.name,
                    "passed": result.passed,
                    "message": if result.passed { Value::Null } else {
                        json!(result.message.as_deref().unwrap_or_default())
                    },
                })).collect::<Vec<_>>(),
            })
        })
        .collect::<Vec<_>>();
    json!({
        "kind": "postlite.runner-report",
        "version": 1,
        "exportedAt": chrono::Utc::now().to_rfc3339(),
        "collection": summary.collection,
        "dataFile": summary.data_file,
        "delayMs": summary.delay_ms,
        "endReason": summary.end_reason,
        "entries": entries,
    })
}

pub fn junit_xml(summary: RunSummary<'_>) -> String {
    let mut suites = Vec::new();
    let mut all_tests = 0usize;
    let mut all_failures = 0usize;
    for entry in summary.entries {
        let name = entry.request["name"].as_str().unwrap_or_default();
        let suite_name = match entry.iteration {
            Some(iteration) => format!("{iteration} · {name}"),
            None => name.to_owned(),
        };
        let mut cases = Vec::new();
        let mut failures = 0usize;
        if let Some(error) = entry.error.as_deref().or_else(|| {
            entry
                .response
                .as_ref()
                .and_then(|value| value.wire.error.as_deref())
        }) {
            let message = escape_xml(error);
            cases.push(format!(
                "<testcase name=\"transport\"><failure message=\"{message}\">{message}</failure></testcase>"
            ));
            failures += 1;
        } else if entry
            .response
            .as_ref()
            .is_some_and(|value| value.wire.status >= 500)
        {
            let response = entry.response.as_ref().unwrap();
            let message = format!("HTTP {}{}", response.wire.status, {
                let text = &response.wire.status_text;
                if text.is_empty() {
                    String::new()
                } else {
                    format!(" {text}")
                }
            });
            let message = escape_xml(&message);
            cases.push(format!(
                "<testcase name=\"http_status\"><failure message=\"{message}\">{message}</failure></testcase>"
            ));
            failures += 1;
        }
        for result in &entry.results {
            let case_name = escape_xml(&result.name);
            if result.passed {
                cases.push(format!("<testcase name=\"{case_name}\" />"));
            } else {
                let message = escape_xml(result.message.as_deref().unwrap_or_default());
                cases.push(format!(
                    "<testcase name=\"{case_name}\"><failure message=\"{message}\">{message}</failure></testcase>"
                ));
                failures += 1;
            }
        }
        if entry.status == RunnerStatus::Skipped {
            cases.push("<testcase name=\"skipped\"><skipped /></testcase>".to_owned());
        }
        let elapsed = entry
            .response
            .as_ref()
            .map(|value| value.wire.elapsed_ms as f64 / 1000.0)
            .unwrap_or(0.0);
        all_tests += cases.len();
        all_failures += failures;
        suites.push(format!(
            "<testsuite name=\"{}\" tests=\"{}\" failures=\"{}\" time=\"{:.3}\">\n{}\n</testsuite>",
            escape_xml(&suite_name),
            cases.len(),
            failures,
            elapsed,
            cases.join("\n")
        ));
    }
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<testsuites name=\"postlite run\" tests=\"{all_tests}\" failures=\"{all_failures}\">\n{}\n</testsuites>",
        suites.join("\n")
    )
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
            error: None,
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
                error: None,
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
            error: None,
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

    #[test]
    fn entry_errors_are_failed_and_reported() {
        let entry = RunnerEntry {
            request: json!({"name": "Login", "method": "GET", "url": "https://a.test"}),
            data: None,
            iteration: None,
            status: RunnerStatus::Failed,
            response: None,
            error: Some("connection refused".into()),
            results: Vec::new(),
        };
        assert!(entry_failed(&entry));
        let summary = RunSummary {
            collection: Some("API"),
            data_file: None,
            delay_ms: 0,
            end_reason: "failed",
            entries: std::slice::from_ref(&entry),
        };
        assert_eq!(
            runner_report(summary)["entries"][0]["error"],
            "connection refused"
        );
        let xml = junit_xml(summary);
        assert!(xml.contains(
            "<testcase name=\"transport\"><failure message=\"connection refused\">connection refused</failure></testcase>"
        ));
    }

    #[test]
    fn runner_report_matches_v1_shape() {
        let entry = RunnerEntry {
            request: json!({"name": "Login", "method": "POST", "url": "https://a.test"}),
            data: None,
            iteration: None,
            status: RunnerStatus::Passed,
            response: Some(response(200, None, false)),
            error: None,
            results: vec![
                TestResult {
                    name: "ok".into(),
                    passed: true,
                    message: None,
                },
                TestResult {
                    name: "bad".into(),
                    passed: false,
                    message: Some("nope".into()),
                },
            ],
        };
        let summary = RunSummary {
            collection: Some("API"),
            data_file: None,
            delay_ms: 0,
            end_reason: "done",
            entries: &[entry],
        };
        let report = runner_report(summary);
        assert_eq!(report["kind"], "postlite.runner-report");
        assert_eq!(report["version"], 1);
        assert_eq!(report["collection"], "API");
        assert!(report["dataFile"].is_null());
        assert_eq!(report["endReason"], "done");
        let saved = &report["entries"][0];
        let keys = saved
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<Vec<_>>();
        assert_eq!(
            keys,
            vec![
                "iteration",
                "request",
                "method",
                "url",
                "status",
                "httpStatus",
                "error",
                "elapsedMs",
                "tests"
            ]
        );
        assert!(saved["iteration"].is_null());
        assert_eq!(saved["request"], "Login");
        assert_eq!(saved["httpStatus"], 200);
        assert_eq!(
            saved["tests"][0],
            json!({"name": "ok", "passed": true, "message": null})
        );
        assert_eq!(
            saved["tests"][1],
            json!({"name": "bad", "passed": false, "message": "nope"})
        );
    }

    #[test]
    fn junit_marks_skipped_entries_and_escapes_text() {
        let plain = RunnerEntry {
            request: json!({"name": "A&B <x>", "method": "GET", "url": "https://a.test"}),
            data: None,
            iteration: None,
            status: RunnerStatus::Failed,
            response: Some(response(200, Some("boom <bad>"), false)),
            error: None,
            results: Vec::new(),
        };
        let server = RunnerEntry {
            request: json!({"name": "Five", "method": "GET", "url": "https://a.test"}),
            data: Some(BTreeMap::new()),
            iteration: Some(2),
            status: RunnerStatus::Failed,
            response: Some(response(500, None, false)),
            error: None,
            results: Vec::new(),
        };
        let skipped = RunnerEntry {
            request: json!({"name": "Later", "method": "GET", "url": "https://a.test"}),
            data: None,
            iteration: None,
            status: RunnerStatus::Skipped,
            response: None,
            error: None,
            results: Vec::new(),
        };
        let entries = vec![plain, server, skipped];
        let xml = junit_xml(RunSummary {
            collection: None,
            data_file: None,
            delay_ms: 0,
            end_reason: "failed",
            entries: &entries,
        });
        assert!(xml.starts_with("<?xml version=\"1.0\" encoding=\"UTF-8\"?>"));
        assert!(xml.contains("<testsuites name=\"postlite run\""));
        assert!(xml.contains("name=\"A&amp;B &lt;x&gt;\""));
        assert!(xml.contains("message=\"boom &lt;bad&gt;\""));
        assert!(xml.contains("name=\"http_status\""));
        assert!(xml.contains("2 · Five"));
        assert!(xml.contains("<testcase name=\"skipped\"><skipped /></testcase>"));
    }

    #[test]
    fn finished_entries_keep_a_bounded_body_preview() {
        let mut original = response(200, None, false);
        original.wire.body = "x".repeat(BODY_PREVIEW_BYTES * 2);
        original.wire.body_b64 = Some("eHg=".into());
        original.wire.size_bytes = BODY_PREVIEW_BYTES * 2;
        original.pretty = Some("pretty copy".into());

        let kept = retain_response(original);

        assert_eq!(kept.wire.size_bytes, BODY_PREVIEW_BYTES * 2);
        assert_eq!(
            kept.wire.body,
            format!(
                "{}\n… (body preview limited to 16 KiB)",
                "x".repeat(BODY_PREVIEW_BYTES)
            )
        );
        assert!(kept.wire.body_b64.is_none());
        assert!(kept.pretty.is_none());
    }

    #[test]
    fn a_short_body_is_kept_verbatim() {
        let mut original = response(200, None, false);
        original.wire.body = "hello".into();

        let kept = retain_response(original);

        assert_eq!(kept.wire.body, "hello");
    }

    #[test]
    fn a_capped_response_keeps_its_size_limit_note() {
        let mut original = response(200, None, false);
        original.wire.body = "hello".into();
        original.wire.truncated = true;

        let kept = retain_response(original);

        assert_eq!(
            kept.wire.body,
            "hello\n… (response truncated by size limit)"
        );
    }

    #[test]
    fn the_preview_cuts_on_a_character_boundary() {
        let mut original = response(200, None, false);
        original.wire.body = format!("a{}", "é".repeat(BODY_PREVIEW_BYTES));

        let kept = retain_response(original);

        assert!(
            kept.wire
                .body
                .starts_with(&format!("a{}", "é".repeat(8_191)))
        );
        assert!(
            kept.wire
                .body
                .ends_with("… (body preview limited to 16 KiB)")
        );
    }
}
