//! Runnable code snippets generated from a prepared request. Mirrors the eight targets in
//! `ui/codegen.js`; cURL itself stays in `curl.rs` together with the command parser.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// Target ids and labels in the same order as the webview's Code sheet.
pub const CODE_TARGETS: [(&str, &str); 8] = [
    ("curl", "Shell / cURL"),
    ("js-fetch", "JavaScript / Fetch"),
    ("js-axios", "JavaScript / Axios"),
    ("php-curl", "PHP / cURL extension"),
    ("php-guzzle", "PHP / Guzzle"),
    ("py-requests", "Python / requests"),
    ("py-urllib", "Python / urllib (stdlib)"),
    ("go-http", "Go / net/http"),
];

const EXTENSIONS: [(&str, &str); 8] = [
    ("curl", "sh"),
    ("js-fetch", "js"),
    ("js-axios", "js"),
    ("php-curl", "php"),
    ("php-guzzle", "php"),
    ("py-requests", "py"),
    ("py-urllib", "py"),
    ("go-http", "go"),
];

pub fn extension(target: &str) -> &'static str {
    EXTENSIONS
        .iter()
        .find(|(id, _)| *id == target)
        .map_or("txt", |(_, ext)| ext)
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or("").to_owned()
}

fn json_string(value: &str) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "\"\"".into())
}

fn php_string(value: &str) -> String {
    json_string(value).replace('$', "\\$")
}

fn go_string(value: &str) -> String {
    if !value.contains('`') && !value.contains('\r') {
        return format!("`{value}`");
    }
    let escaped = value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t");
    format!("\"{escaped}\"")
}

#[derive(Clone)]
struct Row {
    key: String,
    value: String,
}

fn rows(request: &Value, field: &str) -> Vec<Row> {
    request[field]
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter(|row| row["enabled"] != false)
                .map(|row| Row {
                    key: text(&row["key"]),
                    value: text(&row["value"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn headers(request: &Value, drop_content_type: bool) -> Vec<Row> {
    let rows = rows(request, "headers");
    if drop_content_type {
        rows.into_iter()
            .filter(|row| row.key.to_ascii_lowercase() != "content-type")
            .collect()
    } else {
        rows
    }
}

fn pairs(rows: &[Row], quote: impl Fn(&str) -> String) -> String {
    rows.iter()
        .map(|row| format!("{}: {}", quote(&row.key), quote(&row.value)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn join(lines: Vec<String>) -> String {
    let joined = lines.join("\n");
    let mut out = String::with_capacity(joined.len());
    let mut newlines = 0;
    for ch in joined.chars() {
        if ch == '\n' {
            newlines += 1;
            if newlines <= 2 {
                out.push(ch);
            }
        } else {
            newlines = 0;
            out.push(ch);
        }
    }
    out.trim().to_owned()
}

fn form_lines(form: &[Row]) -> String {
    form.iter()
        .map(|field| {
            format!(
                "form.append({}, {});",
                json_string(&field.key),
                json_string(&field.value)
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn js_fetch(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let mut lines = vec![
        format!("// {} {}", text(&request["method"]), text(&request["url"])),
        if multipart {
            "// The client sets the multipart boundary.".into()
        } else {
            String::new()
        },
        format!("const headers = {{ {} }};", pairs(&head, json_string)),
    ];
    if multipart {
        lines.push(format!(
            "const form = new FormData();\n{}",
            form_lines(form)
        ));
    } else if !body.is_empty() {
        lines.push(format!("const body = {};", json_string(body)));
    }
    lines.extend([
        "const response = await fetch(".into(),
        format!("  {},", json_string(&text(&request["url"]))),
        "  {".into(),
        format!("    method: {},", json_string(&text(&request["method"]))),
        "    headers,".into(),
        if multipart {
            "    body: form,".into()
        } else if !body.is_empty() {
            "    body,".into()
        } else {
            String::new()
        },
        "  },".into(),
        ");".into(),
        String::new(),
        "console.log(response.status);".into(),
        "console.log(await response.text());".into(),
    ]);
    join(lines)
}

fn js_axios(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let mut lines = vec![
        format!("// {} {}", text(&request["method"]), text(&request["url"])),
        "// Requires: npm install axios".into(),
        "import axios from \"axios\";".into(),
        String::new(),
        format!("const headers = {{ {} }};", pairs(&head, json_string)),
    ];
    if multipart {
        lines.push(format!(
            "const form = new FormData();\n{}",
            form_lines(form)
        ));
    } else if !body.is_empty() {
        lines.push(format!("const body = {};", json_string(body)));
    }
    lines.extend([
        "const response = await axios({".into(),
        format!(
            "  method: {},",
            json_string(&text(&request["method"]).to_ascii_lowercase())
        ),
        format!("  url: {},", json_string(&text(&request["url"]))),
        "  headers,".into(),
        if multipart {
            "  data: form,".into()
        } else if !body.is_empty() {
            "  data: body,".into()
        } else {
            String::new()
        },
        "});".into(),
        String::new(),
        "console.log(response.status);".into(),
        "console.log(response.data);".into(),
    ]);
    join(lines)
}

fn php_curl(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let payload = if multipart {
        format!(
            "$payload = [{}];",
            form.iter()
                .map(|field| format!("{} => {}", php_string(&field.key), php_string(&field.value)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    } else if !body.is_empty() {
        format!("$payload = {};", php_string(body))
    } else {
        String::new()
    };
    join(vec![
        "<?php".into(),
        format!("// {} {}", text(&request["method"]), text(&request["url"])),
        format!(
            "$headers = [{}];",
            head.iter()
                .map(|row| php_string(&format!("{}: {}", row.key, row.value)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        payload,
        "$handle = curl_init();".into(),
        "curl_setopt_array($handle, [".into(),
        format!("  CURLOPT_URL => {},", php_string(&text(&request["url"]))),
        "  CURLOPT_RETURNTRANSFER => true,".into(),
        format!(
            "  CURLOPT_CUSTOMREQUEST => {},",
            php_string(&text(&request["method"]))
        ),
        "  CURLOPT_HTTPHEADER => $headers,".into(),
        if multipart || !body.is_empty() {
            "  CURLOPT_POSTFIELDS => $payload,".into()
        } else {
            String::new()
        },
        "]);".into(),
        "$body = curl_exec($handle);".into(),
        "$status = curl_getinfo($handle, CURLINFO_HTTP_CODE);".into(),
        "if ($body === false) {".into(),
        "  fwrite(STDERR, curl_error($handle) . PHP_EOL);".into(),
        "  exit(1);".into(),
        "}".into(),
        "curl_close($handle);".into(),
        "echo $status . PHP_EOL;".into(),
        "echo $body;".into(),
    ])
}

fn php_guzzle(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let php_pairs = head
        .iter()
        .map(|row| format!("{} => {}", php_string(&row.key), php_string(&row.value)))
        .collect::<Vec<_>>()
        .join(", ");
    join(vec![
        "<?php".into(),
        format!("// {} {}", text(&request["method"]), text(&request["url"])),
        "// Requires: composer require guzzlehttp/guzzle".into(),
        "require __DIR__ . '/vendor/autoload.php';".into(),
        String::new(),
        "$client = new \\GuzzleHttp\\Client();".into(),
        "$response = $client->request(".into(),
        format!("  {},", php_string(&text(&request["method"]))),
        format!("  {},", php_string(&text(&request["url"]))),
        "  [".into(),
        format!("    'headers' => [{}],", php_pairs),
        if multipart {
            format!(
                "    'multipart' => [{}],",
                form.iter()
                    .map(|field| format!(
                        "['name' => {}, 'contents' => {}]",
                        php_string(&field.key),
                        php_string(&field.value)
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else if !body.is_empty() {
            format!("    'body' => {},", php_string(body))
        } else {
            String::new()
        },
        "  ]".into(),
        ");".into(),
        "echo $response->getStatusCode() . PHP_EOL;".into(),
        "echo $response->getBody();".into(),
    ])
}

fn py_requests(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let mut lines = vec![
        format!("# {} {}", text(&request["method"]), text(&request["url"])),
        "# Requires: pip install requests".into(),
        "import requests".into(),
        String::new(),
        format!("url = {}", json_string(&text(&request["url"]))),
        format!("headers = {{ {} }}", pairs(&head, json_string)),
    ];
    if multipart {
        lines.push(format!(
            "files = {{ {} }}",
            form.iter()
                .map(|field| format!(
                    "{}: (None, {})",
                    json_string(&field.key),
                    json_string(&field.value)
                ))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    } else if !body.is_empty() {
        lines.push(format!("body = {}", json_string(body)));
    }
    lines.extend([
        String::new(),
        "response = requests.request(".into(),
        format!("  {},", json_string(&text(&request["method"]))),
        "  url,".into(),
        "  headers=headers,".into(),
        if multipart {
            "  files=files,".into()
        } else if !body.is_empty() {
            "  data=body,".into()
        } else {
            String::new()
        },
        ")".into(),
        String::new(),
        "print(response.status_code)".into(),
        "print(response.text)".into(),
    ]);
    join(lines)
}

fn py_urllib(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let mut head = headers(request, false);
    if multipart {
        if let Some(row) = head
            .iter_mut()
            .find(|row| row.key.to_ascii_lowercase() == "content-type")
        {
            row.value = "application/x-www-form-urlencoded".into();
        } else {
            head.push(Row {
                key: "Content-Type".into(),
                value: "application/x-www-form-urlencoded".into(),
            });
        }
    }
    let mut lines = vec![
        format!("# {} {}", text(&request["method"]), text(&request["url"])),
        if multipart {
            "# urllib cannot build a multipart body, so these fields go out url-encoded.".into()
        } else {
            String::new()
        },
        "import urllib.parse".into(),
        "import urllib.request".into(),
        String::new(),
        format!("url = {}", json_string(&text(&request["url"]))),
        format!("headers = {{ {} }}", pairs(&head, json_string)),
    ];
    if multipart {
        let fields = form.iter().fold(Map::new(), |mut map, field| {
            map.insert(field.key.clone(), Value::String(field.value.clone()));
            map
        });
        lines.push(format!(
            "body = urllib.parse.urlencode({}).encode()",
            serde_json::to_string(&Value::Object(fields)).unwrap_or_else(|_| "{}".into())
        ));
    } else if !body.is_empty() {
        lines.push(format!("body = {}.encode()", json_string(body)));
    }
    let with_body = multipart || !body.is_empty();
    lines.extend([
        String::new(),
        format!(
            "request = urllib.request.Request(url, method={}{})",
            json_string(&text(&request["method"])),
            if with_body { ", data=body" } else { "" }
        ),
        "for name, value in headers.items():".into(),
        "    request.add_header(name, value)".into(),
        String::new(),
        "with urllib.request.urlopen(request) as response:".into(),
        "    print(response.status)".into(),
        "    print(response.read().decode())".into(),
    ]);
    join(lines)
}

fn go_http(request: &Value, form: &[Row], body: &str) -> String {
    let multipart = !form.is_empty();
    let head = headers(request, multipart);
    let with_body = multipart || !body.is_empty();
    let mut imports = BTreeSet::from(["fmt", "io", "net/http", "time"]);
    if with_body {
        imports.insert("bytes");
    }
    if multipart {
        imports.insert("mime/multipart");
    }
    let mut lines = vec![
        format!("// {} {}", text(&request["method"]), text(&request["url"])),
        "package main".into(),
        String::new(),
        "import (".into(),
    ];
    lines.extend(imports.into_iter().map(|name| format!("  \"{name}\"")));
    lines.extend([")".into(), String::new(), "func main() {".into()]);
    if multipart {
        let mut block = vec![
            "  body := &bytes.Buffer{}".to_owned(),
            "  writer := multipart.NewWriter(body)".to_owned(),
        ];
        block.extend(form.iter().map(|field| {
            format!(
                "  writer.WriteField({}, {})",
                go_string(&field.key),
                go_string(&field.value)
            )
        }));
        block.push("  writer.Close()".into());
        lines.push(block.join("\n"));
    } else if !body.is_empty() {
        lines.push(format!(
            "  body := bytes.NewBufferString({})",
            go_string(body)
        ));
    }
    lines.extend([
        String::new(),
        format!(
            "  request, err := http.NewRequest({}, {}, {})",
            go_string(&text(&request["method"])),
            go_string(&text(&request["url"])),
            if with_body { "body" } else { "nil" }
        ),
        "  if err != nil {".into(),
        "    panic(err)".into(),
        "  }".into(),
    ]);
    lines.extend(head.iter().map(|row| {
        format!(
            "  request.Header.Set({}, {})",
            go_string(&row.key),
            go_string(&row.value)
        )
    }));
    lines.extend([
        if multipart {
            "  request.Header.Set(\"Content-Type\", writer.FormDataContentType())".into()
        } else {
            String::new()
        },
        String::new(),
        "  client := &http.Client{Timeout: 60 * time.Second}".into(),
        "  response, err := client.Do(request)".into(),
        "  if err != nil {".into(),
        "    panic(err)".into(),
        "  }".into(),
        "  defer response.Body.Close()".into(),
        String::new(),
        "  payload, _ := io.ReadAll(response.Body)".into(),
        "  fmt.Println(response.Status)".into(),
        "  fmt.Println(string(payload))".into(),
        "}".into(),
    ]);
    join(lines)
}

/// Generate a snippet for one of `CODE_TARGETS`. Unknown targets are reported instead of
/// silently falling back to cURL, so a stale saved preference is visible.
pub fn to_code(request: &Value, target: &str) -> Result<String, String> {
    let form = rows(request, "form");
    let body = text(&request["body"]);
    match target {
        "curl" => Ok(crate::curl::export(request)),
        "js-fetch" => Ok(js_fetch(request, &form, &body)),
        "js-axios" => Ok(js_axios(request, &form, &body)),
        "php-curl" => Ok(php_curl(request, &form, &body)),
        "php-guzzle" => Ok(php_guzzle(request, &form, &body)),
        "py-requests" => Ok(py_requests(request, &form, &body)),
        "py-urllib" => Ok(py_urllib(request, &form, &body)),
        "go-http" => Ok(go_http(request, &form, &body)),
        other => Err(format!("Unknown code target: {other}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn request() -> Value {
        json!({
            "method": "POST",
            "url": "https://api.example.test/items",
            "headers": [{"key":"Content-Type","value":"application/json"},{"key":"X-Key","value":"a$b"}],
            "body": "{\"name\":\"O\\\"Reilly\"}",
            "form": []
        })
    }

    #[test]
    fn targets_and_extensions_match_the_webview() {
        assert_eq!(CODE_TARGETS[0], ("curl", "Shell / cURL"));
        assert_eq!(CODE_TARGETS.len(), 8);
        assert_eq!(extension("php-guzzle"), "php");
        assert_eq!(extension("go-http"), "go");
        assert_eq!(extension("unknown"), "txt");
    }

    #[test]
    fn every_target_emits_the_method_and_url() {
        for (target, _) in CODE_TARGETS {
            let code = to_code(&request(), target).unwrap();
            assert!(
                code.contains("POST") || code.contains("post"),
                "{target}: {code}"
            );
            assert!(code.contains("api.example.test"), "{target}: {code}");
        }
        assert!(to_code(&request(), "unknown").is_err());
    }

    #[test]
    fn language_quotes_escape_the_same_special_characters() {
        assert_eq!(json_string("a\"b\n"), "\"a\\\"b\\n\"");
        assert_eq!(php_string("a$b"), "\"a\\$b\"");
        assert_eq!(go_string("plain"), "`plain`");
        assert_eq!(go_string("a`b"), "\"a`b\"");
        assert_eq!(go_string("a\r\nb"), "\"a\\r\\nb\"");
    }

    #[test]
    fn multipart_targets_drop_the_fixed_content_type() {
        let mut request = request();
        request["form"] = json!([{"key":"file","value":"/tmp/a.png","type":"file"}]);
        let fetch = to_code(&request, "js-fetch").unwrap();
        assert!(!fetch.contains("application/json"));
        let python = to_code(&request, "py-urllib").unwrap();
        assert!(python.contains("application/x-www-form-urlencoded"));
        let go = to_code(&request, "go-http").unwrap();
        assert!(go.contains("writer.FormDataContentType()"));
    }
}
