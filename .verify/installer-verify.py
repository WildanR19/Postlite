#!/usr/bin/env python3
"""Static checks for the GPUI packaging hand-off.

NSIS, rpmbuild and appimagetool are not available on every development
machine, so this checks the invariants that matter for cutover without
building or installing a package: per-user install, identity matching the
Tauri build, silent in-place upgrade, and release assets that actually
replace their Tauri counterparts.

    python3 .verify/installer-verify.py
"""

import json
import re
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
NSI = (ROOT / "src-gpui/installer/postlite.nsi").read_text(encoding="utf-8")
WORKFLOW = (ROOT / ".github/workflows/release.yml").read_text(encoding="utf-8")
LINUX = (ROOT / "scripts/package-gpui-linux.sh").read_text(encoding="utf-8")
TAURI = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text(encoding="utf-8"))
GPUI_VERSION = re.search(
    r'^version = "([^"]+)"',
    (ROOT / "src-gpui/Cargo.toml").read_text(encoding="utf-8"),
    re.MULTILINE,
).group(1)
TAURI_VERSION = re.search(
    r'^version = "([^"]+)"',
    (ROOT / "src-tauri/Cargo.toml").read_text(encoding="utf-8"),
    re.MULTILINE,
).group(1)

checks = []


def check(name, condition, detail=""):
    if not condition:
        raise AssertionError(f"{name}: {detail}" if detail else name)
    checks.append(name)
    print(f"PASS {name}")


# The installer must never need elevation: it installs for the current user.
check("installer runs per-user", "RequestExecutionLevel user" in NSI)
check("shell folders stay current-user", "SetShellVarContext current" in NSI)
check("default install dir is LOCALAPPDATA", 'InstallDir "$LOCALAPPDATA\\${PRODUCT_NAME}"' in NSI)

registry = [line for line in NSI.splitlines() if re.search(r"\b(WriteReg|DeleteReg)\w* ", line)]
check("registry operations exist", bool(registry), "no registry writes found")
check(
    "every registry operation targets HKCU",
    all(re.search(r"\b(WriteReg|DeleteReg)\w+ HKCU ", line) for line in registry),
    "\n".join(line for line in registry if "HKCU " not in line),
)
check("no HKLM access", not re.search(r"\bHKLM\b", NSI))

# Identity has to match the build being replaced, or the upgrade installs twice.
product = TAURI["productName"]
check(
    "product name matches the Tauri build",
    f'!define PRODUCT_NAME "{product}"' in NSI,
    f"tauri productName is {product!r}",
)
check(
    "uninstall key is the Tauri product key",
    '!define UNINST_KEY "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\${PRODUCT_NAME}"'
    in NSI,
)
check(
    "install location is remembered for upgrades",
    'ReadRegStr $R0 HKCU "${UNINST_KEY}" "InstallLocation"' in NSI
    and 'WriteRegStr HKCU "${UNINST_KEY}" "InstallLocation"' in NSI,
)
check(
    "previous build is removed silently",
    'ExecWait \'"$INSTDIR\\uninstall.exe" /S _?=$INSTDIR\'' in NSI,
)
check("installer version has four parts", 'VIProductVersion "${PRODUCT_VERSION}.0"' in NSI)
check("GPUI and Tauri versions agree", GPUI_VERSION == TAURI_VERSION, f"{GPUI_VERSION} vs {TAURI_VERSION}")

# Publishing the GPUI build must replace the Tauri assets, not sit beside them.
check("GPUI release job always runs", "if: always() && !cancelled()" in WORKFLOW)
check("release assets are clobbered", "gh release upload \"v${VER}\" dist/* --clobber" in WORKFLOW)
for asset in (
    "postlite_${ver}_x64-setup.exe",
    "postlite_${ver}_x64-portable.exe",
):
    check(f"Windows asset {asset} is published", asset in WORKFLOW)
for asset in (
    '${NAME}_${VERSION}_amd64.deb',
    '${NAME}-${VERSION}-1.x86_64.rpm',
    '${NAME}_${VERSION}_amd64.AppImage',
):
    check(f"Linux asset {asset} is published", asset in LINUX)
check("AppImage has an AppRun", 'cat >"$APPDIR/AppRun"' in LINUX)
check("desktop entry points at the binary", "Exec=$NAME" in LINUX and "Icon=$APP_ID" in LINUX)
for tool in ("dpkg-deb", "rpmbuild", "appimagetool"):
    check(f"{tool} is used", tool in LINUX)

print(f"\n{len(checks)} installer invariants verified")
