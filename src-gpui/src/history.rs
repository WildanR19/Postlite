use serde_json::{Value, json};

use crate::{http::Response, workspace::Workspace};

pub fn record(
    workspace: &mut Workspace,
    request: &Value,
    result: &Result<Response, String>,
) -> bool {
    let url = request["url"].as_str().unwrap_or_default();
    if url.trim().is_empty() {
        return false;
    }
    let reference = request["id"]
        .as_str()
        .filter(|id| workspace.find_request(id).is_some());
    let mut snapshot = if reference.is_none() {
        request.clone()
    } else {
        Value::Null
    };
    if snapshot.is_object() {
        snapshot["examples"] = json!([]);
    }
    let (status, status_text, elapsed) = result.as_ref().map_or((0, "", 0), |response| {
        (
            response.wire.status,
            response.wire.status_text.as_str(),
            response.wire.elapsed_ms as u64,
        )
    });
    let entry = json!({
        "id": uuid::Uuid::new_v4().to_string(), "at": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        "url": url, "method": request["method"].as_str().unwrap_or("GET"),
        "name": request["name"].as_str().unwrap_or_default(), "ref": reference,
        "ok": result.is_ok(), "status": status, "statusText": status_text,
        "elapsedMs": elapsed, "snapshot": snapshot, "runs": 1,
    });
    if let Some(first) = workspace.history.first_mut().filter(|first| {
        ["method", "url", "name", "ref"]
            .iter()
            .all(|key| first[*key] == entry[*key])
    }) {
        for field in ["at", "ok", "status", "statusText", "elapsedMs"] {
            first[field] = entry[field].clone();
        }
        first["runs"] = json!(first["runs"].as_u64().unwrap_or(1).saturating_add(1));
    } else {
        workspace.history.insert(0, entry);
        workspace.history.truncate(100);
    }
    true
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryTone {
    Ok,
    Warn,
    Fail,
    Err,
}

/// The badge a history row shows: `ERR` for transport failures, otherwise the
/// HTTP status the server returned.
pub fn status_label(entry: &Value) -> String {
    if entry["ok"] != true {
        return "ERR".into();
    }
    match entry["status"].as_u64() {
        Some(0) | None => "—".into(),
        Some(status) => status.to_string(),
    }
}

/// 2xx is ok, 3xx neutral, 4xx/5xx failed, and a transport error is always
/// an error — the same buckets the webview colours.
pub fn tone(entry: &Value) -> HistoryTone {
    if entry["ok"] != true {
        return HistoryTone::Err;
    }
    match entry["status"].as_u64().unwrap_or(0) {
        status if status < 300 => HistoryTone::Ok,
        status if status < 400 => HistoryTone::Warn,
        _ => HistoryTone::Fail,
    }
}

/// Latency is only meaningful when the request actually reached the server.
pub fn latency_label(entry: &Value) -> Option<String> {
    (entry["ok"] == true).then(|| format!("{} ms", entry["elapsedMs"].as_u64().unwrap_or(0)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_authored_url_and_coalesces_identical_sends() {
        let mut workspace = Workspace::default();
        let request =
            json!({"id":"r", "method":"GET", "url":"{{secret}}/path", "examples":[{"id":"x"}]});
        let result = Err("did not send".to_owned());
        assert!(record(&mut workspace, &request, &result));
        assert!(record(&mut workspace, &request, &result));
        assert_eq!(workspace.history.len(), 1);
        assert_eq!(workspace.history[0]["runs"], 2);
        assert_eq!(workspace.history[0]["url"], "{{secret}}/path");
        assert_eq!(workspace.history[0]["snapshot"]["examples"], json!([]));
    }

    #[test]
    fn history_badges_match_the_webview_buckets() {
        let ok = json!({"ok": true, "status": 204, "elapsedMs": 12});
        assert_eq!(status_label(&ok), "204");
        assert_eq!(tone(&ok), HistoryTone::Ok);
        assert_eq!(latency_label(&ok).as_deref(), Some("12 ms"));

        let redirect = json!({"ok": true, "status": 302, "elapsedMs": 5});
        assert_eq!(tone(&redirect), HistoryTone::Warn);

        let failed = json!({"ok": true, "status": 500, "elapsedMs": 40});
        assert_eq!(tone(&failed), HistoryTone::Fail);

        let transport = json!({"ok": false, "status": 0, "elapsedMs": 0});
        assert_eq!(status_label(&transport), "ERR");
        assert_eq!(tone(&transport), HistoryTone::Err);
        assert_eq!(latency_label(&transport), None);
    }
}
