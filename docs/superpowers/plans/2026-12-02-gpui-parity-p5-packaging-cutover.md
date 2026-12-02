# GPUI parity P5 — packaging and cutover Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make the GPUI build the shipped Postlite: it takes the production `app.postlite.desktop` identity, reconciles the beta profile once without losing data, and publishes Windows and Linux packages from the release workflow.

**Architecture:** Identity is a single set of constants. The production workspace path resolves to Tauri's cookie directory and keyring identifier, so cookies, proxy credentials, and OAuth client secrets survive the cutover untouched. A one-time reconciliation adopts a newer beta `workspace.json` into the production path and keeps the displaced file as `workspace.json.bak`; it is idempotent and never deletes either file. Packaging is a checked-in NSIS script plus a Linux packaging script, both driven by the release workflow so asset names match the ones the Tauri build already publishes.

**Tech Stack:** Rust 2024, gpui 0.2.2, gpui-component 0.5.1, GitHub Actions, NSIS, `dpkg-deb`, `rpmbuild`, `appimagetool`.

**Spec:** `docs/superpowers/specs/2026-12-01-gpui-parity-closeout-design.md` (P5 section).

## Global Constraints

- **No data loss.** Reconciliation never deletes `workspace.json`, never deletes the beta file, and keeps the displaced production file as `workspace.json.bak`. A second launch performs no writes.
- **Production identity.** `app.postlite.desktop` for the app id, keyring identifier, and Linux desktop entry; product name `Postlite`; binary `postlite`.
- **Tauri's data is adopted, not copied.** The production profile must resolve to `<app-data>/app.postlite.desktop` with keyring identifier `app.postlite.desktop`, which is exactly what Tauri wrote.
- **Beta credentials are not migrated.** Cookie jars and secrets under the hashed beta profile are test data and stay behind.
- **Isolated copies stay isolated.** `--workspace` / `--write-workspace` on any path other than the production workspace keeps its hashed cookie directory and `app.postlite.gpui.<hash>` keyring identifier.
- **`ui/` and `src-tauri/` are not removed.** `ui/app.js` remains the behavioural reference.
- Version joins the Tauri line: `0.2.11`, one past the released `v0.2.10`, in both manifests so a single tag builds both.
- Release assets keep the names the Tauri build publishes (`postlite_<ver>_x64-setup.exe`, `postlite_<ver>_x64-portable.exe`, `postlite_<ver>_amd64.deb`, `postlite_<ver>_amd64.AppImage`, `postlite-<ver>-1.x86_64.rpm`) and are uploaded with `--clobber`, because replacing them *is* the cutover.
- Local verification: `cargo fmt --check`, `cargo check --locked`, `cargo test --locked -- --test-threads=1` from `src-gpui`. Workflow YAML is validated with a parser; packaging scripts with `bash -n`.

## Review Focus

- A user who ran the beta and a user who ran Tauri must both keep their data: reconciliation adopts the newer file and keeps the other (pinned in Task 2 by `adopts_a_newer_beta_profile_and_keeps_the_displaced_file`).
- Re-running the app must not rewrite anything or shuffle the `.bak` (pinned in Task 2 by `reconciliation_is_idempotent`).
- Persistent cookies and saved proxy/OAuth secrets must survive the cutover, which requires the production profile to resolve to Tauri's directory and identifier (pinned in Task 1 by `production_profile_matches_the_tauri_layout`).
- An isolated copy must never read production credentials (pinned in Task 1 by `isolated_copies_keep_their_own_profile`).
- The window must present the production identity so Linux launchers and the NSIS upgrade line up (pinned in Task 3 by the constants used in `main.rs` and the install script).

---

### Task 1: Production identity and profile resolution

**Files:**
- Modify: `src-gpui/src/workspace.rs`, `src-gpui/src/main.rs`
- Test: `src-gpui/src/workspace.rs` (`#[cfg(test)] mod tests`)

**Interfaces:**
- Consumes: nothing new.
- Produces:
  - `pub const APP_IDENTIFIER: &str = "app.postlite.desktop";`
  - `pub const APP_NAME: &str = "Postlite";`
  - `pub const BETA_IDENTIFIER: &str = "app.postlite.gpui";`
  - `pub fn beta_workspace_path() -> Option<PathBuf>`
  - `pub(crate) fn session_profile(workspace: &Path) -> Option<(PathBuf, String)>` — production workspace → `(<app-data>/app.postlite.desktop, "app.postlite.desktop")`; any other workspace → the existing hashed directory and `app.postlite.gpui.<hash>`.
  - `pub fn save_isolated(path: &Path, document: Document) -> Result<(), String>` keeps its signature; the `is_tauri_profile` guard and the `read_only` parameter are removed.

- [ ] **Step 1: Write the failing tests**

  Replace `prevents_writes_inside_the_tauri_profile` and `session_storage_is_isolated_from_tauri_and_other_copies` with:

  - `production_profile_matches_the_tauri_layout`: build `<tmp>/app.postlite.desktop/workspace.json`; `session_profile(&live)` returns `(desktop_dir, "app.postlite.desktop")`.
  - `isolated_copies_keep_their_own_profile`: a copy outside the data directory and a different file inside the data directory both return hashed profiles whose directory and identifier differ from the production pair and from each other; neither directory exists yet.
  - `production_workspace_is_writable`: `save_isolated(&live, Document::default())` succeeds and the file contains JSON (this is the guard removal).

  - [ ] **Step 2: Run the tests and confirm they fail**

  Run `cargo test --locked workspace::tests::production_profile -- --test-threads=1`. Expected: the new tests do not compile against the current signatures, and the writability test fails with `the Tauri workspace profile is read-only`.

  - [ ] **Step 3: Implement the constants and resolution**

  Add the three constants. Make `default_workspace_path()` build `<data>/<APP_IDENTIFIER>/workspace.json`. Add `beta_workspace_path()` returning the `BETA_IDENTIFIER` sibling. Rewrite `session_profile` so the exact production workspace path returns the production pair and everything else keeps `isolated_session_profile`; delete `is_tauri_profile` and the `read_only` parameter from `save`. In `main.rs`, replace the `"app.postlite.gpui"` literal with `workspace::BETA_IDENTIFIER`.

  - [ ] **Step 4: Run the full suite**

  Run `cargo test --locked -- --test-threads=1`. Expected: all green.

  - [ ] **Step 5: Commit**

  `feat(gpui): adopt the production app identity and profile`

---

### Task 2: One-time beta profile reconciliation

**Files:**
- Modify: `src-gpui/src/workspace.rs`, `src-gpui/src/main.rs`
- Test: `src-gpui/src/workspace.rs`

**Interfaces:**
- Consumes: `default_workspace_path`, `beta_workspace_path`.
- Produces:
  - `#[derive(Clone, Copy, Debug, PartialEq)] pub enum Reconciliation { Unchanged, Adopted, Seeded }`
  - `pub fn reconcile_beta_profile(production: &Path, beta: &Path) -> Result<Reconciliation, String>`

- [ ] **Step 1: Write the failing tests**

  Add to `workspace.rs`:

  - `adopts_a_newer_beta_profile_and_keeps_the_displaced_file`: production holds `{"workspaces":[{"name":"Tauri"}]}`, beta holds a newer mtime and `{"workspaces":[{"name":"Beta"}]}`; the call returns `Adopted`, production now reads `Beta`, `workspace.json.bak` reads `Tauri`, and the beta file still exists unchanged.
  - `seeds_the_production_file_when_it_is_missing`: production path absent, beta present; returns `Seeded` and production matches beta.
  - `keeps_the_production_file_when_the_beta_is_not_newer`: beta older than production; returns `Unchanged`, production content untouched, no `.bak` created.
  - `reconciliation_is_idempotent`: run twice; the second call returns `Unchanged` and leaves the `.bak` and production bytes identical.
  - `missing_beta_is_unchanged`: no beta file; returns `Unchanged` and writes nothing.

  - [ ] **Step 2: Run the tests and confirm they fail**

  Run `cargo test --locked workspace::tests::reconciliation -- --test-threads=1`. Expected: compile failure, `reconcile_beta_profile` does not exist.

  - [ ] **Step 3: Implement reconciliation and wire the default launch**

  Compare `fs::metadata(beta)?.modified()` with the production file's mtime (missing production counts as older). On adoption, rename the production file to `workspace.json.bak` (replacing an older `.bak`), then `fs::copy` the beta file into place; on seeding, copy the beta file in. Never move or delete the beta file. In `main.rs`'s no-argument branch, call `reconcile_beta_profile` before loading, keep the beta path as the fallback source only when the production file still does not exist, and target the production path as the writable profile.

  - [ ] **Step 4: Run the full suite**

  Run `cargo test --locked -- --test-threads=1`. Expected: all green.

  - [ ] **Step 5: Commit**

  `feat(gpui): reconcile the beta profile once at cutover`

---

### Task 3: Cutover window identity, binary name, and install script

**Files:**
- Modify: `src-gpui/Cargo.toml`, `src-gpui/src/main.rs`, `scripts/install-gpui.sh`, `src-gpui/README.md`, `.github/workflows/ci.yml`
- Test: `src-gpui/src/workspace.rs` (identity constants already covered), plus a `cargo build` smoke

**Interfaces:**
- Consumes: `workspace::APP_IDENTIFIER`, `workspace::APP_NAME`.
- Produces: a `postlite` binary at `src-gpui/target/release/postlite(.exe)`; window title `Postlite`, `app_id` `app.postlite.desktop`; Linux desktop entry `app.postlite.desktop` with `StartupWMClass=app.postlite.desktop`.

- [ ] **Step 1: Rename the binary**

  Add to `src-gpui/Cargo.toml`:

  ```toml
  [[bin]]
  name = "postlite"
  path = "src/main.rs"
  ```

  Update the usage string in `main.rs`, `scripts/install-gpui.sh` (`BIN`, `BUILT`, `APP_ID`, launcher `Name`, `StartupWMClass`), `src-gpui/README.md`, `.github/workflows/ci.yml` artifact paths, and `.verify/gpui-benchmark.py` / `.verify/gpui-workbench-smoke.py` defaults.

  - [ ] **Step 2: Use the constants in the window**

  `title: Some(workspace::APP_NAME.into())` and `app_id: Some(workspace::APP_IDENTIFIER.into())`.

  - [ ] **Step 3: Verify**

  Run `cargo build --locked` and confirm `src-gpui/target/debug/postlite.exe` exists, then `cargo test --locked -- --test-threads=1`.

  - [ ] **Step 4: Commit**

  `feat(gpui): ship the production window and binary identity`

---

### Task 4: Version, release workflow, and download docs

**Files:**
- Modify: `src-gpui/Cargo.toml`, `src-gpui/Cargo.lock`, `src-tauri/Cargo.toml`, `.github/workflows/release.yml`, `README.md`, `src-gpui/README.md`
- Create: `src-gpui/installer/postlite.nsi`, `scripts/package-gpui-linux.sh`

**Interfaces:**
- Consumes: the `postlite` binary from Task 3.
- Produces: release assets named like the Tauri build's, uploaded with `--clobber`.

- [ ] **Step 1: Bump versions**

  `0.2.11` in `src-gpui/Cargo.toml` and `src-tauri/Cargo.toml`; refresh `src-gpui/Cargo.lock` with a non-`--locked` build.

  - [ ] **Step 2: Add the packaging inputs**

  `src-gpui/installer/postlite.nsi`: `BUNDLEID "app.postlite.desktop"`, `InstallDir "$LOCALAPPDATA\postlite"`, `OutFile` from `/DPRODUCT_VERSION`, uninstall key `Software\Microsoft\Windows\CurrentVersion\Uninstall\app.postlite.desktop`, silent uninstall of a previous build in the same directory before installing, start-menu and desktop shortcuts, and a matching uninstall section.

  `scripts/package-gpui-linux.sh`: takes the version and binary, writes `postlite_<ver>_amd64.deb` with `dpkg-deb`, `postlite-<ver>-1.x86_64.rpm` with `rpmbuild`, and `postlite_<ver>_amd64.AppImage` with `appimagetool --appimage-extract-and-run`; all three install `/usr/bin/postlite`, the desktop entry, and the icon.

  - [ ] **Step 3: Extend the release workflow**

  Add a `gpui` job with `needs: release`, the same platform matrix, the Linux dependency list from `ci.yml`, a release build, the Windows portable copy and NSIS run, the Linux packaging script, and `gh release upload --clobber`. Rename the Tauri job to `tauri` so `needs:` is unambiguous.

  - [ ] **Step 4: Update the docs**

  `README.md`: add a **Downloads** subsection under Getting started with the five asset names, state that GPUI is the shipped desktop build, and point the native-GPUI paragraph at the packages instead of build-from-source. `src-gpui/README.md`: lead with the packaged installers and keep the from-source path for contributors.

  - [ ] **Step 5: Verify**

  `python -c "import yaml,sys; yaml.safe_load(open('.github/workflows/release.yml'))"`, `bash -n scripts/package-gpui-linux.sh`, `cargo check --locked`, `cargo test --locked -- --test-threads=1`.

  - [ ] **Step 6: Commit**

  `feat(gpui): publish GPUI installers from the release workflow`

---

### Task 5: Final whole-branch review

**Files:** the whole `gpui..HEAD` diff.

- [ ] **Step 1:** Review against the P5 spec and the plan; grade findings.
- [ ] **Step 2:** Fix Critical/Important findings with RED→GREEN tests.
- [ ] **Step 3:** Record deferred minors in the SDD ledger.
- [ ] **Step 4:** Run `cargo fmt --check`, `cargo check --locked`, `cargo test --locked -- --test-threads=1`.
