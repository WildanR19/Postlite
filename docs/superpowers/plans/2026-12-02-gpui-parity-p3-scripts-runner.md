# GPUI parity P3 — scripts and runner Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship script execution and the collection runner together in GPUI, so a run can report real pass/fail results and export them.

**Architecture:** A JS prelude, ported from `ui/app.js:443-664`, builds the `pm` object inside rquickjs; a small native bridge owns results, ephemeral variables, data rows, request mutations, and deferred variable writes. One execution pipeline is shared by manual Send and the runner, so a runner entry is exactly a send with a data row. The runner model, reports, and data parsing are pure Rust and independently testable; only the dialog is GPUI-specific.

**Tech Stack:** Rust 2024, rquickjs 0.15 (pregenerated bindings, `bindgen` OFF), serde_json, gpui 0.2.2, gpui-component 0.5.1.

**Spec:** `docs/superpowers/specs/2026-12-01-gpui-parity-closeout-design.md` (P3 section). Behavioural reference: `ui/app.js`.

## Global Constraints

- **rquickjs 0.15**, Rust ≥ 1.87. `bindgen` must stay OFF; the crate ships pregenerated bindings and needs only a C compiler.
- **No webview in GPUI.** Scripts are synchronous `new Function("pm", code)(pm)` equivalents. No `pm.sendRequest`, no async, no timers; unsupported calls surface as a visible script error.
- A script that exceeds the execution deadline is interrupted and recorded as `<label> script timeout` with `passed: false`; it must never freeze the UI.
- Empty or whitespace-only scripts produce no result. A throw outside `pm.test` becomes `{name: "<label> script error", passed: false, message}`.
- Pre-request scripts run ancestors outer→inner then the request. Test scripts run request first, then ancestors inner→outer. `pm.request` exists only in pre-request; `pm.response` only in tests.
- Only `pm.environment` and `pm.collectionVariables` writes persist. `pm.variables` and runner data rows are ephemeral and overwritten per send. Script-created rows always use `secret: false`.
- Interpolated values and resolved secrets must never be written back into the document. Existing `strip_session_credentials` on every save remains in force.
- Tests tab renders on every send, including failed responses; zero results renders `No tests ran for this response.`
- Runner state is ephemeral and never persisted. Results are view-only.
- Local verification: `cargo test --locked -- --test-threads=1` from `src-gpui` (Windows OAuth loopback test is flaky under parallel execution). Also `cargo fmt --check` and `cargo check --locked`.

## Review Focus

- A script writes a variable named like a secret or sets a value containing an interpolated secret: it must persist as a plain `secret: false` row and must never write an interpolated value back. Pinned in Task 2 by `script_variables_do_not_persist_interpolated_values`.
- The chai-lite chain's exact user-visible messages, including `expected NOT expected 1 to equal 1` and deep-equality failures: pinned in Task 1 by `expectation_messages_match_the_webview_verbatim`.
- A runner data file with BOM, CRLF, quoted fields containing `""`, missing trailing cells, and JSON object values that must all stringify: pinned in Task 3 by `data_file_parses_bom_crlf_quotes_and_json_values`.
- Stop-on-first-failure only without data; with data rows failed iterations continue; HTTP 4xx passes but 5xx fails: pinned in Task 3 by `runner_stops_only_without_data_rows` and `http_four_xx_passes_five_xx_fails`.
- JUnit output must mark skipped entries and escape names/messages: pinned in Task 4 by `junit_marks_skipped_entries_and_escapes_text`.

---

### Task 1: Script runtime and `pm` API

**Files:**
- Modify: `src-gpui/Cargo.toml`, `src-gpui/Cargo.lock`, `src-gpui/src/main.rs`
- Create: `src-gpui/src/scripts.rs`
- Test: `src-gpui/src/scripts.rs` (`#[cfg(test)] mod script_tests`)

**Interfaces:**
- Consumes: nothing new; standard `serde_json::Value`.
- Produces:
  - `pub struct TestResult { pub name: String, pub passed: bool, pub message: Option<String> }`
  - `pub enum VariableScope { Environment(String), Collection(String) }`
  - `pub struct VariableWrite { pub scope: VariableScope, pub key: String, pub value: String, pub remove: bool }`
  - `pub struct ScriptInput<'a> { pub code: &'a str, pub label: &'a str, pub vars: &'a BTreeMap<String, String>, pub data: Option<&'a BTreeMap<String, String>>, pub request: Option<&'a Value>, pub response: Option<&'a Value>, pub environment_name: Option<&'a str>, pub collection_name: Option<&'a str>, pub has_environment: bool, pub has_collection: bool, pub deadline: Duration }`
  - `pub struct ScriptOutcome { pub results: Vec<TestResult>, pub vars: BTreeMap<String, String>, pub writes: Vec<VariableWrite>, pub request: Option<Value> }`
  - `pub fn run(input: ScriptInput<'_>) -> ScriptOutcome`

- [ ] **Step 1: Add the dependency and write the first failing test**

  Add `rquickjs = "0.15"` to `src-gpui/Cargo.toml` (no features; do not enable `bindgen`) and `mod scripts;` to `src-gpui/src/main.rs`. In `scripts.rs`, define the types above and write a test calling `run` with code `pm.test("works", () => pm.expect(1).to.equal(1))`, asserting one passing result named `works` with `message == None`.

  - [ ] **Step 2: Run the test and confirm it fails**

  Run `cargo test --locked script_tests::pm_test_records_a_pass -- --test-threads=1`. Expected: compile failure because `run` is unimplemented.

  - [ ] **Step 3: Implement the runtime**

  Put a `const PRELUDE: &str` in `scripts.rs` containing the port of `ui/app.js:443-664`: `fmt`, `deepEqual`, `Expectation` (no-op words, `not`, `deep`, `ok`, `equal`, `eql`, `include`, `a`, `length`, `above`, `below`), `requestApi`, `responseApi`, the environment/collection-variable APIs, `buildPm`, and `runScript`. The prelude receives a native `bridge` object and returns a `buildPm` function. Bridge functions read/write a native state behind `Arc<Mutex<...>>`: `varsGet`, `varsSet`, `dataGet`, `testPush`, `envGet/Has/Set/Unset`, `collectionGet/Set/Unset`, `requestGet/Set/Query/HeaderGet/HeaderSet/HeaderUnset/HeaderAll`, `responseText/Status/Code/Time/HeaderGet/HeaderAll`. `pm.request.query` is exposed as a JS array created from the bridge's params and read back into `request` after execution. Use a rquickjs interrupt handler that flips a flag when `deadline` passes; classifies that error as `<label> script timeout`. Every failure is captured as a `TestResult`, never propagated to the caller.

  - [ ] **Step 4: Run the test and confirm it passes**

  Run the same command. Expected: PASS.

  - [ ] **Step 5: Add and verify the contract tests**

  Add tests to `scripts.rs`:
  - `expectation_messages_match_the_webview_verbatim`: `equal`, `eql`, `include`, `a`, `length`, `above`, `below`, `ok`, plus `not` and `deep`; assert exact failure strings, including the awkward `expected NOT expected 1 to equal 1`.
  - `script_error_uses_the_node_label`: code `throw new Error("boom")` with label `Login` records `{name: "Login script error", passed: false, message: Some("boom")}`.
  - `empty_script_records_nothing`: `""` and `"   "` produce no results.
  - `variables_and_data_follow_webview_precedence`: `pm.variables.set` changes `vars` in the outcome; `pm.data.get` stringifies and returns `None` for missing keys; data keys never appear in `writes`.
  - `environment_without_binding_throws_webview_message`: `has_environment == false` makes `pm.environment.set` produce the exact Tauri error `<collection> has no environment bound; pick one in the top bar first.`
  - `infinite_loop_hits_the_deadline`: `while (true) {}` with a 100 ms deadline records a timeout result and returns.
  - `request_mutations_are_returned`: `pm.request.url = "https://x/"; pm.request.method = "post"; pm.request.headers.set("X-A", "1"); pm.request.query[0].value = "2"` returns a request whose `url`, `method`, `headers`, and `params` are changed.

  Run `cargo test --locked -- --test-threads=1`. Expected: all green.

  - [ ] **Step 6: Commit**

  ```bash
  git add src-gpui/Cargo.toml src-gpui/Cargo.lock src-gpui/src/main.rs src-gpui/src/scripts.rs
  git commit -m "feat(gpui): run Postman-style scripts with rquickjs"
  ```

### Task 2: Send pipeline, variable write-through, and Tests tab

**Files:**
- Modify: `src-gpui/src/prepare.rs`, `src-gpui/src/http.rs`, `src-gpui/src/workspace_edit.rs`, `src-gpui/src/workbench.rs`, `src-gpui/src/panels.rs`
- Test: inline tests in each modified module

**Interfaces:**
- Consumes: `scripts::{run, ScriptInput, ScriptOutcome, TestResult, VariableWrite, VariableScope}`.
- Produces:
  - `prepare::collect_vars(request: &Value, collection: Option<&Value>, ancestors: &[&Value], environment: Option<&Value>, workspace_id: &str) -> BTreeMap<String, String>`
  - `prepare::prepare(..., overrides: &BTreeMap<String, String>) -> Result<Value, String>` — same arguments as today plus `overrides`; callers without scripts pass `&BTreeMap::new()`.
  - `workspace_edit::apply_variable_write(workspace: &mut Workspace, write: &VariableWrite) -> Result<(), String>`
  - `http::Response { tests: Vec<TestResult> }` — new field, default empty at construction in `http::send`.
  - `panels::tests_summary(results: &[TestResult]) -> String` and `panels::tests_rows(results: &[TestResult]) -> Vec<(bool, String, Option<String>)>`
  - `scripts::execute_one(session: Arc<http::Session>, request: &Value, collection: Option<&Value>, ancestors: &[&Value], environment: Option<&Value>, settings: &Value, workspace_id: &str, data: Option<&BTreeMap<String, String>>) -> (Result<http::Response, String>, Vec<TestResult>, Vec<VariableWrite>)` — one async free function used by manual Send and the runner; the returned response already carries its `tests`.

- [ ] **Step 1: Write failing tests for the new prepare contract**

  In `prepare.rs`: (a) `overrides_win_over_document_scopes` passes an override for a key also present in the collection and asserts the prepared URL uses the override; (b) `pre_request_scripts_no_longer_block_prepare` removes the old assertion in `preserves_defaults_and_blocks_missing_presend_behavior` and asserts a request with non-empty `scripts.pre` prepares successfully. Update all other callers of `prepare::prepare` with empty overrides.

  - [ ] **Step 2: Run the tests and confirm they fail**

  Run `cargo test --locked prepare::tests -- --test-threads=1`. Expected: compile failure for the missing `overrides` parameter and `collect_vars`.

  - [ ] **Step 3: Implement the prepare contract**

  Extract variable collection into `collect_vars`; `prepare_impl` applies `overrides` after the collection/environment/ancestor scopes and before interpolation. Delete the pre-request-script guard at `prepare.rs:131-137`. Keep `preview` behaviour unchanged.

  - [ ] **Step 4: Run the tests and confirm they pass**

  Run `cargo test --locked prepare::tests -- --test-threads=1`. Expected: PASS.

  - [ ] **Step 5: Write failing tests for variable write-through**

  In `workspace_edit.rs`, add `variable_writes_update_or_create_rows`: an environment write with key `" token "` updates the row whose trimmed key is `token` and sets `secret: false`; a collection write with a new key appends `{key, value, enabled: true, secret: false}`; a write to a missing environment id returns an `Err` with the exact webview message. In `workbench.rs` (or `scripts.rs`, whichever owns the pipeline), add `script_variables_do_not_persist_interpolated_values`: run a pre-script that calls `pm.environment.set("token", "{{token}}")`, then assert the persisted row value is the literal `{{token}}` and no interpolated secret appears.

  - [ ] **Step 6: Implement write-through and confirm the tests pass**

  Implement `apply_variable_write` using the same trimmed-key lookup as `ui/app.js:564`. Apply `ScriptOutcome.writes` after a script and call `self.changed(cx)` once per send when any write occurred. Run `cargo test --locked -- --test-threads=1`. Expected: PASS.

  - [ ] **Step 7: Wire scripts into manual Send**

  Implement `scripts::execute_one` in `scripts.rs`: collect vars, inject data rows only when no scope has the key, run pre-scripts for each ancestor in stored order then the request using a staged `prepared` view (method, url, params, headers), apply returned request mutations to a cloned request, call `prepare::prepare` with the returned vars as overrides, dispatch through `session`, then run test scripts for the request then ancestors reversed and put their `TestResult`s into `http::Response.tests`. A transport error still records pre-script results but skips test scripts, matching `ui/app.js:3630`. Change `Workbench::send` to call `execute_one` with `data = None`, apply returned `VariableWrite`s through `apply_variable_write` and call `changed(cx)` once if any write occurred, then continue with its existing generation guard, history, and `results.insert`.

  - [ ] **Step 8: Wire the Tests tab**

  In `panels.rs`, replace the static placeholder at `:185` with rows from `tests_rows`; use `tests_summary` for the summary line and the result count for `counts[4]` at `:320`. Render the same rows in the `Some(Err(_))` branch at `:149-150` instead of bypassing `res_section`. Update the clipboard text at `:299` to copy the summary plus one line per result. `tests_summary` returns `"No tests ran for this response."` for an empty slice, otherwise `"{N} assertion{s}, {M} failing"`.

  - [ ] **Step 9: Verify the whole crate**

  Run `cargo fmt --check`, `cargo check --locked`, and `cargo test --locked -- --test-threads=1`. Expected: clean and all green.

  - [ ] **Step 10: Commit**

  ```bash
  git add src-gpui/src/prepare.rs src-gpui/src/http.rs src-gpui/src/workspace_edit.rs src-gpui/src/workbench.rs src-gpui/src/panels.rs
  git commit -m "feat(gpui): run pre-request and test scripts on manual sends"
  ```

### Task 3: Runner model and data files

**Files:**
- Create: `src-gpui/src/runner.rs`
- Modify: `src-gpui/src/main.rs`
- Test: `src-gpui/src/runner.rs` (`#[cfg(test)] mod runner_tests`)

**Interfaces:**
- Consumes: `scripts::TestResult`, `http::Response`.
- Produces:
  - `pub fn parse_data_file(text: &str) -> Result<Vec<BTreeMap<String, String>>, String>`
  - `pub fn clamp_delay(value: i64) -> u32`
  - `pub fn collect_requests(node: &Value) -> Vec<Value>`
  - `pub struct RunnerEntry { pub request: Value, pub data: Option<BTreeMap<String, String>>, pub iteration: Option<usize>, pub status: RunnerStatus, pub response: Option<http::Response>, pub results: Vec<TestResult> }`
  - `pub enum RunnerStatus { Pending, Running, Passed, Failed, Skipped }`
  - `pub fn plan_entries(checked: &[Value], rows: Option<&[BTreeMap<String, String>]>) -> Vec<RunnerEntry>`
  - `pub fn entry_failed(entry: &RunnerEntry) -> bool`
  - `pub fn finish_reason(stop_requested: bool, failed: bool) -> &'static str` returning `"failed"`, `"stopped"`, or `"done"`.

- [ ] **Step 1: Write failing tests for parsing and planning**

  Add `data_file_parses_bom_crlf_quotes_and_json_values`: CSV text with BOM, `\r\n`, a quoted field containing `""`, and a missing trailing cell yields the expected rows; JSON with object values yields all values stringified; empty input, header-only CSV, non-array JSON, and non-object rows return the exact reference errors `data file is empty`, `data file has a header but no rows`, `data file is empty`, `data rows must be objects`. Add `clamp_delay_floors_and_bounds` for `-1 → 0`, `60001 → 60000`, `12000 → 12000`, and `0 → 0`; `clamp_delay` takes an integer because the UI floors numeric input before calling it. Add `collect_requests_keeps_tree_order` with nested folders. Add `plan_entries_is_iteration_major` with two rows and two requests.

  - [ ] **Step 2: Run the tests and confirm they fail**

  Run `cargo test --locked runner_tests -- --test-threads=1`. Expected: compile failure because `runner` is not declared.

  - [ ] **Step 3: Implement the model**

  Declare `mod runner;` in `main.rs`. Implement `parse_data_file` as a small CSV state machine on `char`s (comma delimiter, `"` quoting, `""` escape, `\r\n`/`\r`/`\n` row ends, blank trailing rows dropped) and a JSON path using `serde_json` that requires a non-empty array of non-null non-array objects. `plan_entries` iterates rows outer and checked requests inner; `iteration` is 1-based when rows exist, else `None`.

  - [ ] **Step 4: Write failing tests for stop/failure rules**

  Add `runner_stops_only_without_data_rows`: a failed entry sets `stop_requested` and `endReason = "failed"` when rows are absent, but not when rows are present. Add `http_four_xx_passes_five_xx_fails`: `entry_failed` is true for a transport error, status ≥ 500, or any `!passed` test; false for status 404 with passing tests. Add `finish_reason_precedence`: failed wins over stopped, stopped over done.

  - [ ] **Step 5: Implement and verify**

  Implement `entry_failed` and `finish_reason`. Run `cargo test --locked -- --test-threads=1`. Expected: all green.

  - [ ] **Step 6: Commit**

  ```bash
  git add src-gpui/src/main.rs src-gpui/src/runner.rs
  git commit -m "feat(gpui): add collection runner model and data file parsing"
  ```

### Task 4: Runner reports

**Files:**
- Modify: `src-gpui/src/runner.rs`
- Test: `src-gpui/src/runner.rs` (`runner_tests`)

**Interfaces:**
- Consumes: `RunnerEntry`, `RunnerStatus`, `finish_reason`.
- Produces:
  - `pub struct RunSummary<'a> { pub collection: Option<&'a str>, pub data_file: Option<&'a str>, pub delay_ms: u32, pub end_reason: &'a str, pub entries: &'a [RunnerEntry] }`
  - `pub fn runner_report(summary: RunSummary<'_>) -> Value`
  - `pub fn junit_xml(summary: RunSummary<'_>) -> String`

- [ ] **Step 1: Write failing report tests**

  `runner_report_matches_v1_shape`: assert `kind == "postlite.runner-report"`, `version == 1`, `entries[0]` has exactly `iteration`, `request`, `method`, `url`, `status`, `httpStatus`, `error`, `elapsedMs`, `tests`; a passing test has `message: null`, a failing test has a string message. `junit_marks_skipped_entries_and_escapes_text`: a skipped entry emits `<testcase name="skipped"><skipped /></testcase>`, a transport error emits one `transport` failure, status ≥ 500 emits one `http_status` failure, and names/messages escape `& < > "`.

  - [ ] **Step 2: Run and confirm failure**

  Run `cargo test --locked runner_tests::runner_report_matches_v1_shape -- --test-threads=1`. Expected: compile failure for missing functions.

  - [ ] **Step 3: Implement reports**

  `runner_report` maps entries with `iteration.unwrap_or(0)` → `null`, `httpStatus`/`error` → `null` when absent, `elapsedMs` → 0 when absent, and test messages → `null` when passing. Include `exportedAt` from `chrono::Utc::now().to_rfc3339()`. `junit_xml` emits one `<testsuite>` per entry with `tests`, `failures`, and `time` in seconds to three decimals; root is `<testsuites name="postlite run" tests="..." failures="...">`. Suite name is `"{iteration} · {request}"` when an iteration exists, else the request name.

  - [ ] **Step 4: Verify and commit**

  Run `cargo test --locked -- --test-threads=1`; expected all green.

  ```bash
  git add src-gpui/src/runner.rs
  git commit -m "feat(gpui): export runner JSON and JUnit reports"
  ```

### Task 5: Runner dialog and end-to-end wiring

**Files:**
- Modify: `src-gpui/src/workbench.rs`, `src-gpui/src/tree_menu.rs`, `src-gpui/src/settings_ui.rs`
- Create: `src-gpui/src/runner_ui.rs`
- Test: `src-gpui/src/runner_ui.rs` (`#[cfg(test)] mod runner_ui_tests`)

**Interfaces:**
- Consumes: all of `runner`, `scripts`, and `scripts::execute_one` from Task 2.
- Produces: `pub enum RunnerPhase { Select, Running, Done }`, `pub struct RunnerState { pub phase: RunnerPhase, pub node_id: String, pub checked: HashSet<String>, pub data_name: Option<String>, pub data_rows: Option<Vec<BTreeMap<String, String>>>, pub delay_ms: u32, pub entries: Vec<RunnerEntry>, pub stop_requested: bool, pub end_reason: Option<&'static str> }`, `pub fn selection_label(checked: usize, total: usize) -> String`, `pub fn runner_subtitle(state: &RunnerState) -> String`, and `Workbench::open_runner(node_id: String, window: &mut Window, cx: &mut Context<Self>)`.

- [ ] **Step 1: Write failing state tests**

  In `runner_ui.rs`, add `selection_defaults_to_every_leaf_and_toggles_folders`: a folder with three checked leaves shows `3 of 3 selected` and unchecking the folder clears all three; `runner_subtitle_matches_reference` asserts the exact running and completion strings from `ui/app.js:4810-4812,4852-4858`.

  - [ ] **Step 2: Run and confirm failure**

  Run `cargo test --locked runner_ui_tests -- --test-threads=1`. Expected: compile failure for the missing module.

  - [ ] **Step 3: Implement the dialog shell**

  Declare `#[path = "runner_ui.rs"] mod runner_ui;` in `workbench.rs`. Add a `Run collection` action to the `Collection` menu in `tree_menu.rs` and call `open_runner`. Build the dialog with `window.open_dialog`, following `workspace_ui.rs:247-377`: a checked request list, a data-file picker labelled `No data file — each request runs once` on success or `Data file: {error}` on failure, a delay input clamped by `runner::clamp_delay`, and Run/Stop/Export buttons. Run is disabled when nothing is checked; Escape stops a running dialog.

  - [ ] **Step 4: Wire the run loop**

  On Run, build entries with `runner::plan_entries`. For each entry: mark `Running`, call `scripts::execute_one` with the entry's data row, apply its `VariableWrite`s through `workspace_edit::apply_variable_write`, assign response and results, and set `Passed`/`Failed` via `runner::entry_failed`. Apply the delay only between entries, in chunks no longer than 50 ms so Stop is observed. Without data rows, a failed entry stops the run with `endReason = "failed"`; with data rows, failed iterations continue. After the loop, remaining `Pending` entries become `Skipped`, `end_reason = finish_reason(...)`, and `persist()` runs once. Runner state is never saved to the workspace.

  - [ ] **Step 5: Wire exports**

  Export JSON and JUnit through the existing save-dialog/file-picker pattern using `runner::runner_report` and `runner::junit_xml`. Let `stamp = chrono::Utc::now().to_rfc3339().replace([':', '.'], "-")`; filenames are `postlite-run.{stamp}.json` and `postlite-run.{stamp}.xml`. Update `settings_ui.rs` transfer/help copy to mention runner exports only if it already lists export formats.

  - [ ] **Step 6: Verify and commit**

  Run `cargo fmt --check`, `cargo check --locked`, `cargo test --locked -- --test-threads=1`. Then smoke-test with `.verify/gpui-workbench-smoke.py` if it can open a collection; otherwise state the manual check explicitly in the final report.

  ```bash
  git add src-gpui/src/main.rs src-gpui/src/workbench.rs src-gpui/src/tree_menu.rs src-gpui/src/settings_ui.rs src-gpui/src/runner_ui.rs
  git commit -m "feat(gpui): add collection runner dialog and exports"
  ```

### Task 6: Final whole-branch review

**Files:** none planned; fix commits only if the reviewer finds real defects.

- [ ] **Step 1: Run a fresh reviewer over the whole P3 range**

  Use a fresh reviewer on the range `gpui..HEAD`. It must grade findings Critical / Important / Minor, verify each against the spec and the webview reference, and list any spec requirement with no test.

- [ ] **Step 2: Fix Critical and Important findings with RED→GREEN tests**

  For each finding, write the failing test first, run it, implement the fix, run it again. Re-grade Minor findings into the ledger rather than silently fixing them.

- [ ] **Step 3: Final verification and commit**

  Run `cargo fmt --check`, `cargo check --locked`, `cargo test --locked -- --test-threads=1`. Commit any fixes, then report the branch, commits, and deferred Minor items.
