use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use rquickjs::{Context, Ctx, Error as JsError, Function, Object, Runtime};
use serde_json::{Value, json};

#[derive(Clone, Debug, PartialEq)]
pub struct TestResult {
    pub name: String,
    pub passed: bool,
    pub message: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum VariableScope {
    Environment(String),
    Collection(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct VariableWrite {
    pub scope: VariableScope,
    pub key: String,
    pub value: String,
    pub remove: bool,
}

pub struct ScriptInput<'a> {
    pub code: &'a str,
    pub label: &'a str,
    pub vars: &'a BTreeMap<String, String>,
    pub data: Option<&'a BTreeMap<String, String>>,
    pub request: Option<&'a Value>,
    pub response: Option<&'a Value>,
    pub environment_name: Option<&'a str>,
    pub collection_name: Option<&'a str>,
    /// The environment's own enabled rows, or `None` when no environment is bound.
    pub environment_vars: Option<&'a BTreeMap<String, String>>,
    /// The collection's own enabled rows, or `None` when there is no collection.
    pub collection_vars: Option<&'a BTreeMap<String, String>>,
    pub deadline: Duration,
}

pub struct ScriptOutcome {
    pub results: Vec<TestResult>,
    pub vars: BTreeMap<String, String>,
    pub writes: Vec<VariableWrite>,
    pub request: Option<Value>,
}

#[derive(Default)]
struct State {
    vars: BTreeMap<String, String>,
    data: Option<BTreeMap<String, String>>,
    results: Vec<TestResult>,
    writes: Vec<VariableWrite>,
    request_json: Option<String>,
    environment_vars: Option<BTreeMap<String, String>>,
    collection_vars: Option<BTreeMap<String, String>>,
}

const PRELUDE: &str = r#"
globalThis.__postliteBuildPm = function (bridge, options) {
  const fmt = (value) => {
    try {
      const text = typeof value === "string" ? value : JSON.stringify(value);
      return text ?? String(value);
    } catch { return String(value); }
  };
  const deepEqual = (a, b) => {
    if (a === b) return true;
    if (!a || !b || typeof a !== "object" || typeof b !== "object") return false;
    const ak = Object.keys(a), bk = Object.keys(b);
    if (ak.length !== bk.length) return false;
    return ak.every((k) => Object.prototype.hasOwnProperty.call(b, k) && deepEqual(a[k], b[k]));
  };
  class Expectation {
    constructor(value, negatedByNot = false, assumeDeep = false) {
      this.value = value;
      this.negatedByNot = negatedByNot;
      this.assumeDeep = assumeDeep;
    }
    next(negated = this.negatedByNot, deep = this.assumeDeep) {
      return new Expectation(this.value, negated, deep);
    }
    get to() { return this; }
    get be() { return this; }
    get been() { return this; }
    get is() { return this; }
    get that() { return this; }
    get have() { return this; }
    get has() { return this; }
    get with() { return this; }
    get and() { return this; }
    get at() { return this; }
    get not() { return this.next(!this.negatedByNot); }
    get deep() { return this.next(this.negatedByNot, true); }
    check(passed, message) {
      if (this.negatedByNot ? passed : !passed) {
        throw new Error(this.negatedByNot ? "expected NOT " + message : message);
      }
      return this;
    }
    get ok() { return this.check(Boolean(this.value), "expected " + fmt(this.value) + " to be truthy"); }
    equal(target) {
      const passed = this.assumeDeep ? deepEqual(this.value, target) : this.value === target;
      return this.check(passed, "expected " + fmt(this.value) + " to equal " + fmt(target));
    }
    eql(target) { return new Expectation(this.value, this.negatedByNot, true).equal(target); }
    include(item) {
      let passed = false;
      if (typeof this.value === "string") passed = this.value.includes(String(item));
      else if (this.value && typeof this.value[Symbol.iterator] === "function") {
        passed = Array.from(this.value).some((entry) => deepEqual(entry, item));
      }
      return this.check(passed, "expected " + fmt(this.value) + " to include " + fmt(item));
    }
    a(type) {
      const actual = this.value === null ? "null" : Array.isArray(this.value) ? "array" : typeof this.value;
      return this.check(actual === type, "expected type " + actual + " to be " + type);
    }
    length(n) {
      const actual = this.value == null ? undefined : this.value.length;
      return this.check(actual === n, "expected length " + fmt(actual) + " to be " + n);
    }
    above(n) { return this.check(this.value > n, "expected " + fmt(this.value) + " to be above " + n); }
    below(n) { return this.check(this.value < n, "expected " + fmt(this.value) + " to be below " + n); }
  }
  const prepared = options.request ? JSON.parse(options.request) : null;
  const response = options.response ? JSON.parse(options.response) : null;
  globalThis.__postlite_request = prepared;
  const interpolate = (text) => String(text).replace(/\{\{\s*([^{}]+?)\s*\}\}/g, (whole, name) => {
    const key = String(name);
    const value = bridge.varsGet(key);
    if (value !== null && value !== undefined) return String(value);
    const dynamic = bridge.dynamic(key);
    if (dynamic !== null && dynamic !== undefined) return String(dynamic);
    return whole;
  });
  const requestApi = (prepared) => ({
    get url() { return prepared.url; },
    set url(next) { prepared.url = String(next); },
    get method() { return prepared.method; },
    set method(next) { prepared.method = String(next).toUpperCase(); },
    get query() { return prepared.params; },
    headers: {
      get(name) {
        const hit = prepared.headers.find((h) => String(h.key).toLowerCase() === String(name).toLowerCase());
        return hit ? hit.value : undefined;
      },
      set(name, value) {
        const key = String(name), text = String(value);
        const hit = prepared.headers.find((h) => String(h.key).toLowerCase() === key.toLowerCase());
        if (hit) hit.value = text;
        else prepared.headers.push({ key, value: text });
      },
      unset(name) {
        const index = prepared.headers.findIndex((h) => String(h.key).toLowerCase() === String(name).toLowerCase());
        if (index >= 0) prepared.headers.splice(index, 1);
      },
      all() { return prepared.headers.map((h) => Object.assign({}, h)); },
    },
  });
  const responseApi = (response) => ({
    status: response.status_text,
    code: response.status,
    responseTime: response.elapsed_ms,
    headers: {
      get(name) {
        const hit = (response.headers || []).find((h) => String(h.key).toLowerCase() === String(name).toLowerCase());
        return hit ? hit.value : undefined;
      },
      all() { return (response.headers || []).map((h) => Object.assign({}, h)); },
    },
    text: () => response.body,
    json: () => JSON.parse(response.body),
  });
  const pm = {
    test(name, fn) {
      try {
        fn();
        bridge.testPush(String(name), true, null);
      } catch (err) {
        bridge.testPush(String(name), false, String(err && err.message !== undefined ? err.message : err));
      }
    },
    expect(value) { return new Expectation(value); },
    variables: {
      get: (name) => bridge.varsGet(String(name)),
      set: (name, value) => bridge.varsSet(String(name), String(value)),
      replace: (text) => interpolate(text),
    },
    data: {
      get: (name) => bridge.dataGet(String(name)),
    },
  };
  pm.environment = {
    get name() { return options.environmentName || null; },
    get(name) { return options.environment ? bridge.envGet(String(name)) : bridge.varsGet(String(name)); },
    has(name) { return bridge.envHas(String(name)); },
    set(name, value) {
      if (!options.environment) {
        throw new Error((options.collectionName || "This request") + " has no environment bound; pick one in the top bar first.");
      }
      const key = String(name).trim();
      if (!key) throw new Error("Environment variable name is required.");
      bridge.envSet(key, String(value));
    },
    unset(name) { if (options.environment) bridge.envUnset(String(name).trim()); },
  };
  pm.collectionVariables = {
    get(name) { return bridge.collectionGet(String(name)); },
    has(name) { return bridge.collectionHas(String(name)); },
    set(name, value) {
      if (!options.collectionVariables) throw new Error("This request has no collection to store collection variables in.");
      const key = String(name).trim();
      if (!key) throw new Error("Collection variable name is required.");
      bridge.collectionSet(key, String(value));
    },
    unset(name) { if (options.collectionVariables) bridge.collectionUnset(String(name).trim()); },
  };
  if (prepared) pm.request = requestApi(prepared);
  if (response) pm.response = responseApi(response);
  return pm;
};
"#;

const WRAPPER: &str = r#"
var __postlite_pm = __postliteBuildPm(__postlite_bridge, {
  request: __postlite_options.request,
  response: __postlite_options.response,
  environment: __postlite_options.environment,
  environmentName: __postlite_options.environmentName,
  collectionVariables: __postlite_options.collectionVariables,
  collectionName: __postlite_options.collectionName
});
if (__postlite_options.code && String(__postlite_options.code).trim()) {
  try {
    new Function("pm", __postlite_options.code)(__postlite_pm);
  } catch (err) {
    __postlite_bridge.testPush(__postlite_options.label + " script error", false,
      String(err && err.message !== undefined ? err.message : err));
  }
}
__postlite_bridge.finishRequest(globalThis.__postlite_request ? JSON.stringify(globalThis.__postlite_request) : null);
"#;

fn string_or_none(value: Option<String>) -> Option<String> {
    value
}

pub fn run(input: ScriptInput<'_>) -> ScriptOutcome {
    let state = Arc::new(Mutex::new(State {
        vars: input.vars.clone(),
        data: input.data.cloned(),
        environment_vars: input.environment_vars.cloned(),
        collection_vars: input.collection_vars.cloned(),
        ..State::default()
    }));
    let timed_out = Arc::new(AtomicBool::new(false));
    let runtime = match Runtime::new() {
        Ok(runtime) => runtime,
        Err(_) => {
            {
                let mut locked = state.lock().unwrap();
                locked.results.push(TestResult {
                    name: format!("{} script error", input.label),
                    passed: false,
                    message: Some("script runtime could not be created".into()),
                });
            }
            return outcome(state);
        }
    };

    let deadline = Instant::now() + input.deadline;
    let deadline_flag = timed_out.clone();
    runtime.set_interrupt_handler(Some(Box::new(move || {
        if Instant::now() >= deadline {
            deadline_flag.store(true, Ordering::SeqCst);
            true
        } else {
            false
        }
    })));

    let executed = match Context::full(&runtime) {
        Ok(context) => context.with(|ctx: Ctx<'_>| execute_in_context(ctx, &input, &state)),
        Err(err) => Err(err.to_string()),
    };

    if let Err(message) = executed {
        let mut locked = state.lock().unwrap();
        if timed_out.load(Ordering::SeqCst) {
            locked.results.push(TestResult {
                name: format!("{} script timeout", input.label),
                passed: false,
                message: Some("execution deadline exceeded".into()),
            });
        } else {
            locked.results.push(TestResult {
                name: format!("{} script error", input.label),
                passed: false,
                message: Some(message),
            });
        }
    }
    runtime.set_interrupt_handler(None);
    outcome(state)
}

fn outcome(state: Arc<Mutex<State>>) -> ScriptOutcome {
    let locked = state.lock().unwrap();
    ScriptOutcome {
        results: locked.results.clone(),
        vars: locked.vars.clone(),
        writes: locked.writes.clone(),
        request: locked
            .request_json
            .as_deref()
            .and_then(|text| serde_json::from_str(text).ok()),
    }
}

fn describe_js_error(ctx: &Ctx<'_>, error: JsError) -> String {
    if error.is_exception() {
        let caught = ctx.catch();
        if let Some(object) = caught.as_object() {
            if let Ok(message) = object.get::<_, String>("message") {
                return message;
            }
        }
        format!("{caught:?}")
    } else {
        error.to_string()
    }
}

fn execute_in_context(
    ctx: Ctx<'_>,
    input: &ScriptInput<'_>,
    state: &Arc<Mutex<State>>,
) -> Result<(), String> {
    ctx.eval::<(), _>(PRELUDE)
        .map_err(|err| describe_js_error(&ctx, err))?;

    let bridge = Object::new(ctx.clone()).map_err(|err| err.to_string())?;
    fn set_function<'js>(bridge: &Object<'js>, name: &str, f: Function<'js>) -> Result<(), String> {
        bridge.set(name, f).map_err(|err| err.to_string())
    }

    {
        let s = state.clone();
        set_function(
            &bridge,
            "varsGet",
            Function::new(ctx.clone(), move |name: String| -> Option<String> {
                s.lock().unwrap().vars.get(&name).cloned()
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "varsSet",
            Function::new(ctx.clone(), move |name: String, value: String| {
                s.lock().unwrap().vars.insert(name, value);
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "dataGet",
            Function::new(ctx.clone(), move |name: String| -> Option<String> {
                s.lock()
                    .unwrap()
                    .data
                    .as_ref()
                    .and_then(|rows| rows.get(&name))
                    .cloned()
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "testPush",
            Function::new(
                ctx.clone(),
                move |name: String, passed: bool, message: Option<String>| {
                    s.lock().unwrap().results.push(TestResult {
                        name,
                        passed,
                        message: string_or_none(message),
                    });
                },
            )
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "envGet",
            Function::new(ctx.clone(), move |name: String| -> Option<String> {
                let locked = s.lock().unwrap();
                match locked.environment_vars.as_ref() {
                    Some(rows) => rows.get(&name).cloned(),
                    None => locked.vars.get(&name).cloned(),
                }
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "envHas",
            Function::new(ctx.clone(), move |name: String| -> bool {
                s.lock()
                    .unwrap()
                    .environment_vars
                    .as_ref()
                    .is_some_and(|rows| rows.contains_key(&name))
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        let scope = input
            .environment_name
            .map(str::to_string)
            .unwrap_or_default();
        set_function(
            &bridge,
            "envSet",
            Function::new(ctx.clone(), move |name: String, value: String| -> bool {
                let mut locked = s.lock().unwrap();
                let Some(rows) = locked.environment_vars.as_mut() else {
                    return false;
                };
                rows.insert(name.clone(), value.clone());
                locked.vars.insert(name.clone(), value.clone());
                locked.writes.push(VariableWrite {
                    scope: VariableScope::Environment(scope.clone()),
                    key: name,
                    value,
                    remove: false,
                });
                true
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        let scope = input
            .environment_name
            .map(str::to_string)
            .unwrap_or_default();
        set_function(
            &bridge,
            "envUnset",
            Function::new(ctx.clone(), move |name: String| {
                let mut locked = s.lock().unwrap();
                let Some(rows) = locked.environment_vars.as_mut() else {
                    return;
                };
                rows.remove(&name);
                locked.vars.remove(&name);
                locked.writes.push(VariableWrite {
                    scope: VariableScope::Environment(scope.clone()),
                    key: name,
                    value: String::new(),
                    remove: true,
                });
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "collectionGet",
            Function::new(ctx.clone(), move |name: String| -> Option<String> {
                let locked = s.lock().unwrap();
                locked
                    .collection_vars
                    .as_ref()
                    .and_then(|rows| rows.get(&name).cloned())
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "collectionHas",
            Function::new(ctx.clone(), move |name: String| -> bool {
                s.lock()
                    .unwrap()
                    .collection_vars
                    .as_ref()
                    .is_some_and(|rows| rows.contains_key(&name))
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        let scope = input
            .collection_name
            .map(str::to_string)
            .unwrap_or_default();
        set_function(
            &bridge,
            "collectionSet",
            Function::new(ctx.clone(), move |name: String, value: String| -> bool {
                let mut locked = s.lock().unwrap();
                let Some(rows) = locked.collection_vars.as_mut() else {
                    return false;
                };
                rows.insert(name.clone(), value.clone());
                locked.vars.insert(name.clone(), value.clone());
                locked.writes.push(VariableWrite {
                    scope: VariableScope::Collection(scope.clone()),
                    key: name,
                    value,
                    remove: false,
                });
                true
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        let scope = input
            .collection_name
            .map(str::to_string)
            .unwrap_or_default();
        set_function(
            &bridge,
            "collectionUnset",
            Function::new(ctx.clone(), move |name: String| {
                let mut locked = s.lock().unwrap();
                let Some(rows) = locked.collection_vars.as_mut() else {
                    return;
                };
                rows.remove(&name);
                locked.vars.remove(&name);
                locked.writes.push(VariableWrite {
                    scope: VariableScope::Collection(scope.clone()),
                    key: name,
                    value: String::new(),
                    remove: true,
                });
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        set_function(
            &bridge,
            "dynamic",
            Function::new(ctx.clone(), move |name: String| -> Option<String> {
                crate::prepare::dynamic_token(&name)
            })
            .map_err(|err| err.to_string())?,
        )?;
    }
    {
        let s = state.clone();
        set_function(
            &bridge,
            "finishRequest",
            Function::new(ctx.clone(), move |text: Option<String>| {
                s.lock().unwrap().request_json = text;
            })
            .map_err(|err| err.to_string())?,
        )?;
    }

    let options = json!({
        "code": input.code,
        "label": input.label,
        "environment": input.environment_vars.is_some(),
        "environmentName": input.environment_name,
        "collectionVariables": input.collection_vars.is_some(),
        "collectionName": input.collection_name,
        "request": input.request.map(|value| value.to_string()),
        "response": input.response.map(|value| value.to_string()),
    })
    .to_string();
    ctx.globals()
        .set("__postlite_bridge", bridge)
        .map_err(|err| err.to_string())?;
    let options_value = ctx.json_parse(options).map_err(|err| err.to_string())?;
    ctx.globals()
        .set("__postlite_options", options_value)
        .map_err(|err| err.to_string())?;
    ctx.eval::<(), _>(WRAPPER)
        .map_err(|err| describe_js_error(&ctx, err))?;
    Ok(())
}

fn node_label(node: &Value) -> &str {
    node["name"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or("Request")
}

fn script_text<'a>(node: &'a Value, phase: &str) -> &'a str {
    node["scripts"][phase].as_str().unwrap_or_default()
}

/// One request through the same pipeline as manual Send and the runner.
pub async fn execute_one(
    session: Arc<crate::http::Session>,
    request: &Value,
    collection: Option<&Value>,
    ancestors: &[&Value],
    environment: Option<&Value>,
    settings: &Value,
    workspace_id: &str,
    data: Option<&BTreeMap<String, String>>,
) -> (
    Result<crate::http::Response, String>,
    Vec<TestResult>,
    Vec<VariableWrite>,
) {
    let request = request.clone();
    let collection = collection.cloned();
    let ancestors: Vec<Value> = ancestors.iter().map(|node| (*node).clone()).collect();
    let environment = environment.cloned();
    let settings = settings.clone();
    let workspace_id = workspace_id.to_owned();
    let parent_refs: Vec<&Value> = ancestors.iter().collect();
    let script_parents: Vec<&Value> = collection
        .as_ref()
        .into_iter()
        .chain(parent_refs.iter().copied())
        .collect();

    let mut vars: BTreeMap<String, String> = crate::prepare::collect_vars(
        &request,
        collection.as_ref(),
        &parent_refs,
        environment.as_ref(),
        &workspace_id,
    );
    if let Some(rows) = data {
        for (key, value) in rows {
            vars.entry(key.clone()).or_insert_with(|| value.clone());
        }
    }

    let environment_name = environment.as_ref().map(|value| node_label(value));
    let collection_name = collection.as_ref().map(|value| node_label(value));
    let environment_vars = environment.as_ref().map(crate::prepare::scope_variables);
    let collection_vars = collection.as_ref().map(crate::prepare::scope_variables);
    let deadline = Duration::from_secs(2);
    let mut results = Vec::new();
    let mut writes = Vec::new();
    let mut staged = json!({
        "method": request["method"],
        "url": request["url"],
        "params": request["params"],
        "headers": request["headers"],
    });

    for node in script_parents.iter().chain(std::iter::once(&&request)) {
        let code = script_text(node, "pre");
        if code.trim().is_empty() {
            continue;
        }
        let outcome = run(ScriptInput {
            code,
            label: node_label(node),
            vars: &vars,
            data,
            request: Some(&staged),
            response: None,
            environment_name,
            collection_name,
            environment_vars: environment_vars.as_ref(),
            collection_vars: collection_vars.as_ref(),
            deadline,
        });
        results.extend(outcome.results);
        vars = outcome.vars;
        writes.extend(outcome.writes);
        if let Some(next) = outcome.request {
            staged = next;
        }
    }

    let mut effective = request.clone();
    effective["url"] = staged["url"].clone();
    effective["method"] = staged["method"].clone();
    effective["params"] = staged["params"].clone();
    effective["headers"] = staged["headers"].clone();

    let payload = match crate::prepare::prepare(
        &effective,
        collection.as_ref(),
        &parent_refs,
        environment.as_ref(),
        &settings,
        &workspace_id,
        &vars,
    ) {
        Ok(payload) => payload,
        Err(error) => return (Err(error), results, writes),
    };
    let oauth = match crate::prepare::oauth_config(
        &effective,
        collection.as_ref(),
        &parent_refs,
        &workspace_id,
    ) {
        Ok(oauth) => oauth,
        Err(error) => return (Err(error), results, writes),
    };

    let sent = session.dispatch(payload, oauth).await;
    let mut response = match sent {
        Ok(response) => response,
        Err(error) => return (Err(error), results, writes),
    };

    for node in std::iter::once(&request).chain(script_parents.iter().rev().copied()) {
        let code = script_text(node, "test");
        if code.trim().is_empty() {
            continue;
        }
        let response_value = response.script_value();
        let outcome = run(ScriptInput {
            code,
            label: node_label(node),
            vars: &vars,
            data,
            request: None,
            response: Some(&response_value),
            environment_name,
            collection_name,
            environment_vars: environment_vars.as_ref(),
            collection_vars: collection_vars.as_ref(),
            deadline,
        });
        results.extend(outcome.results);
        vars = outcome.vars;
        writes.extend(outcome.writes);
    }
    response.tests = results.clone();
    (Ok(response), results, writes)
}

#[cfg(test)]
mod script_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    static EMPTY_VARS: BTreeMap<String, String> = BTreeMap::new();

    fn input<'a>(
        code: &'a str,
        vars: &'a BTreeMap<String, String>,
        request: Option<&'a Value>,
        response: Option<&'a Value>,
    ) -> ScriptInput<'a> {
        ScriptInput {
            code,
            label: "Request",
            vars,
            data: None,
            request,
            response,
            environment_name: Some("Team".into()),
            collection_name: Some("API".into()),
            environment_vars: Some(&EMPTY_VARS),
            collection_vars: Some(&EMPTY_VARS),
            deadline: Duration::from_secs(2),
        }
    }

    #[test]
    fn pm_test_records_a_pass() {
        let vars = BTreeMap::new();
        let outcome = run(input(
            "pm.test('works', () => pm.expect(1).to.equal(1))",
            &vars,
            None,
            None,
        ));
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "works".into(),
                passed: true,
                message: None,
            }]
        );
    }

    #[test]
    fn expectation_messages_match_the_webview_verbatim() {
        let vars = BTreeMap::new();
        let code = r#"
pm.test('equal', () => pm.expect(1).to.equal(2));
pm.test('eql', () => pm.expect({a:1}).to.eql({a:2}));
pm.test('include', () => pm.expect('abc').to.include('z'));
pm.test('type', () => pm.expect(1).to.be.a('string'));
pm.test('length', () => pm.expect([1]).to.have.length(2));
pm.test('above', () => pm.expect(1).to.be.above(2));
pm.test('below', () => pm.expect(3).to.be.below(2));
pm.test('ok', () => pm.expect(0).to.be.ok);
pm.test('not', () => pm.expect(1).to.not.equal(1));
pm.test('deep', () => pm.expect({a:1}).to.deep.equal({a:1}));
"#;
        let outcome = run(input(code, &vars, None, None));
        let expected = vec![
            ("equal", "expected 1 to equal 2"),
            ("eql", "expected {\"a\":1} to equal {\"a\":2}"),
            ("include", "expected abc to include z"),
            ("type", "expected type number to be string"),
            ("length", "expected length 1 to be 2"),
            ("above", "expected 1 to be above 2"),
            ("below", "expected 3 to be below 2"),
            ("ok", "expected 0 to be truthy"),
            ("not", "expected NOT expected 1 to equal 1"),
        ];
        assert_eq!(outcome.results.len(), 10);
        for (index, (name, message)) in expected.iter().enumerate() {
            assert_eq!(outcome.results[index].name, *name);
            assert!(!outcome.results[index].passed);
            assert_eq!(outcome.results[index].message.as_deref(), Some(*message));
        }
        assert_eq!(
            outcome.results[9],
            TestResult {
                name: "deep".into(),
                passed: true,
                message: None,
            }
        );
    }

    #[test]
    fn script_error_uses_the_node_label() {
        let vars = BTreeMap::new();
        let mut script = input("throw new Error('boom')", &vars, None, None);
        script.label = "Login";
        let outcome = run(script);
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "Login script error".into(),
                passed: false,
                message: Some("boom".into()),
            }]
        );
    }

    #[test]
    fn empty_script_records_nothing() {
        let vars = BTreeMap::new();
        for code in ["", "   "] {
            let outcome = run(input(code, &vars, None, None));
            assert!(outcome.results.is_empty());
        }
    }

    #[test]
    fn variables_and_data_follow_webview_precedence() {
        let mut vars = BTreeMap::new();
        vars.insert("token".into(), "abc".into());
        let mut data = BTreeMap::new();
        data.insert("x".into(), "1".into());
        let mut script = input(
            "pm.variables.set('extra', '2'); pm.test('data', () => pm.expect(pm.data.get('x')).to.equal('1'));",
            &vars,
            None,
            None,
        );
        script.data = Some(&data);
        let outcome = run(script);
        assert_eq!(outcome.vars.get("extra").map(String::as_str), Some("2"));
        assert!(outcome.writes.is_empty());
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "data".into(),
                passed: true,
                message: None,
            }]
        );
    }

    #[test]
    fn environment_api_reads_only_its_own_rows() {
        let mut vars = BTreeMap::new();
        vars.insert("baseUrl".into(), "https://folder.test".into());
        vars.insert("token".into(), "shadowed".into());
        let mut environment = BTreeMap::new();
        environment.insert("baseUrl".into(), "https://env.test".into());

        let mut script = input(
            "pm.test('env rows', function () {\
               pm.expect(pm.environment.get('baseUrl')).to.equal('https://env.test');\
               pm.expect(pm.environment.has('baseUrl')).to.equal(true);\
               pm.expect(pm.environment.get('token')).to.equal(undefined);\
               pm.expect(pm.environment.has('token')).to.equal(false);\
             })",
            &vars,
            None,
            None,
        );
        script.environment_vars = Some(&environment);
        let outcome = run(script);
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "env rows".into(),
                passed: true,
                message: None,
            }]
        );
    }

    #[test]
    fn environment_get_falls_back_to_variables_without_a_binding() {
        let mut vars = BTreeMap::new();
        vars.insert("baseUrl".into(), "https://folder.test".into());
        let mut script = input(
            "pm.test('fallback', function () { pm.expect(pm.environment.get('baseUrl')).to.equal('https://folder.test') })",
            &vars,
            None,
            None,
        );
        script.environment_vars = None;
        let outcome = run(script);
        assert!(
            outcome.results.iter().all(|result| result.passed),
            "{:?}",
            outcome.results
        );
    }

    #[test]
    fn collection_variables_read_only_collection_rows() {
        let mut vars = BTreeMap::new();
        vars.insert("token".into(), "environment".into());
        let mut collection = BTreeMap::new();
        collection.insert("token".into(), "collection".into());

        let mut script = input(
            "pm.test('collection rows', function () {\
               pm.expect(pm.collectionVariables.get('token')).to.equal('collection');\
               pm.expect(pm.collectionVariables.has('token')).to.equal(true);\
               pm.expect(pm.collectionVariables.get('missing')).to.equal(undefined);\
               pm.expect(pm.collectionVariables.has('missing')).to.equal(false);\
             })",
            &vars,
            None,
            None,
        );
        script.collection_vars = Some(&collection);
        let outcome = run(script);
        assert!(
            outcome.results.iter().all(|result| result.passed),
            "{:?}",
            outcome.results
        );
    }

    #[test]
    fn dynamic_tokens_match_the_webview_formats() {
        let vars = BTreeMap::new();
        let script = input(
            "pm.test('dynamic', function () {\
               var iso = pm.variables.replace('{{$isoTimestamp}}');\
               var n = pm.variables.replace('{{$randomInt}}');\
               pm.expect(/^\\d{4}-\\d{2}-\\d{2}T\\d{2}:\\d{2}:\\d{2}\\.\\d{3}Z$/.test(iso)).to.equal(true);\
               pm.expect(Number(n) >= 0 && Number(n) <= 1000).to.equal(true);\
             })",
            &vars,
            None,
            None,
        );
        let outcome = run(script);
        assert!(
            outcome.results.iter().all(|result| result.passed),
            "{:?}",
            outcome.results
        );
    }

    #[test]
    fn environment_set_is_visible_to_later_reads() {
        let vars = BTreeMap::new();
        let environment = BTreeMap::new();
        let mut script = input(
            "pm.environment.set('token', 'abc');\
             pm.test('read back', function () {\
               pm.expect(pm.environment.get('token')).to.equal('abc');\
               pm.expect(pm.environment.has('token')).to.equal(true);\
             });\
             pm.environment.unset('token');\
             pm.test('unset hides it', function () { pm.expect(pm.environment.has('token')).to.equal(false) })",
            &vars,
            None,
            None,
        );
        script.environment_vars = Some(&environment);
        let outcome = run(script);
        assert!(
            outcome.results.iter().all(|result| result.passed),
            "{:?}",
            outcome.results
        );
        assert!(outcome.vars.get("token").is_none());
        assert!(outcome.writes.iter().any(|write| write.remove));
    }

    #[test]
    fn environment_without_binding_throws_webview_message() {
        let vars = BTreeMap::new();
        let mut script = input("pm.environment.set('k', 'v')", &vars, None, None);
        script.environment_vars = None;
        let outcome = run(script);
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "Request script error".into(),
                passed: false,
                message: Some(
                    "API has no environment bound; pick one in the top bar first.".into()
                ),
            }]
        );
    }

    #[test]
    fn infinite_loop_hits_the_deadline() {
        let vars = BTreeMap::new();
        let mut script = input("while (true) {}", &vars, None, None);
        script.deadline = Duration::from_millis(100);
        let outcome = run(script);
        assert_eq!(
            outcome.results,
            vec![TestResult {
                name: "Request script timeout".into(),
                passed: false,
                message: Some("execution deadline exceeded".into()),
            }]
        );
    }

    #[test]
    fn script_variables_do_not_persist_interpolated_values() {
        let mut vars = BTreeMap::new();
        vars.insert("token".into(), "resolved-secret".into());
        let outcome = run(input(
            "pm.environment.set('token', '{{token}}')",
            &vars,
            None,
            None,
        ));
        assert_eq!(outcome.writes.len(), 1);
        assert_eq!(outcome.writes[0].value, "{{token}}");

        let mut workspace = crate::workspace::Workspace::default();
        workspace.environments = vec![json!({
            "id": "e", "name": "Team", "variables": [
                {"key": "token", "value": "", "enabled": true, "secret": false}
            ]
        })];
        crate::workspace_edit::apply_variable_write(&mut workspace, &outcome.writes[0]).unwrap();
        assert_eq!(
            workspace.environments[0]["variables"][0]["value"],
            "{{token}}"
        );
    }

    #[test]
    fn collection_scripts_run_before_folders_and_again_after_tests() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap() != 0 && line != "\r\n" {
                line.clear();
            }
            stream
                .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nok")
                .unwrap();
        });

        let collection = json!({
            "id": "c", "name": "API", "kind": "collection", "variables": [],
            "scripts": {
                "pre": "pm.variables.set('order', 'collection')",
                "test": "pm.test('collection test', function () { pm.expect(pm.variables.get('order')).to.equal('collection,folder,request') })"
            }
        });
        let folder = json!({
            "id": "f", "name": "Folder", "kind": "folder", "variables": [],
            "scripts": {
                "pre": "pm.variables.set('order', pm.variables.get('order') + ',folder')",
                "test": "pm.test('folder test', function () { pm.expect(pm.variables.get('order')).to.equal('collection,folder,request') })"
            }
        });
        let request = json!({
            "id": "r", "name": "Request", "kind": "request", "method": "GET", "url": url, "variables": [],
            "scripts": {
                "pre": "pm.variables.set('order', pm.variables.get('order') + ',request')",
                "test": "pm.test('request test', function () { pm.expect(pm.variables.get('order')).to.equal('collection,folder,request') })"
            }
        });

        let session = Arc::new(crate::http::Session::open(None, false));
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let (result, results, _) = runtime.block_on(execute_one(
            session,
            &request,
            Some(&collection),
            &[&folder],
            None,
            &json!({}),
            "workspace",
            None,
        ));
        server.join().unwrap();

        assert!(result.is_ok(), "send failed: {:?}", result.err());
        let names = results
            .iter()
            .map(|item| item.name.as_str())
            .collect::<Vec<_>>();
        assert!(names.contains(&"collection test"), "names: {names:?}");
        assert!(
            results.iter().all(|item| item.passed),
            "results: {results:?}"
        );
    }

    #[test]
    fn request_mutations_are_returned() {
        let vars = BTreeMap::new();
        let request = json!({
            "method": "GET",
            "url": "https://a.test/",
            "params": [{"key": "q", "value": "1"}],
            "headers": [],
        });
        let outcome = run(input(
            "pm.request.url = 'https://x/'; pm.request.method = 'post'; pm.request.headers.set('X-A', '1'); pm.request.query[0].value = '2';",
            &vars,
            Some(&request),
            None,
        ));
        let returned = outcome.request.expect("request should be returned");
        assert_eq!(returned["url"], "https://x/");
        assert_eq!(returned["method"], "POST");
        assert_eq!(returned["headers"][0]["key"], "X-A");
        assert_eq!(returned["headers"][0]["value"], "1");
        assert_eq!(returned["params"][0]["value"], "2");
    }
}
