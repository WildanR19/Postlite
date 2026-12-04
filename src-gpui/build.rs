//! Embeds the Windows icon and VERSIONINFO block into `postlite.exe`.
//!
//! Without this the shipped binary has no icon and no version metadata: Explorer
//! draws a generic executable, and the file-properties dialog is empty even
//! though the installer registers a proper version.

fn main() {
    #[cfg(windows)]
    windows_resource();

    println!("cargo:rerun-if-changed=../src-tauri/icons/icon.ico");
}

#[cfg(windows)]
fn windows_resource() {
    let version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let numbers = version_numbers(&version);
    let packed = pack(numbers);

    let mut resource = winresource::WindowsResource::new();
    if let Some(toolkit) = toolkit_path() {
        resource.set_toolkit_path(&toolkit.to_string_lossy());
    }
    resource
        .set_icon("../src-tauri/icons/icon.ico")
        .set("ProductName", "Postlite")
        .set("FileDescription", "Postlite")
        .set("CompanyName", "Postlite")
        .set("LegalCopyright", "MIT License")
        .set("OriginalFilename", "postlite.exe")
        .set("FileVersion", &version)
        .set("ProductVersion", &version)
        .set_version_info(winresource::VersionInfo::FILEVERSION, packed)
        .set_version_info(winresource::VersionInfo::PRODUCTVERSION, packed);

    if let Err(error) = resource.compile() {
        panic!("could not embed the Windows resources: {error}");
    }
}

/// Locate the resource compiler without asking `reg.exe`, which some build
/// sandboxes block. `RC_PATH` and `WindowsSdkDir` win when set; otherwise the
/// usual SDK root is probed for the newest version that ships `rc.exe`.
#[cfg(windows)]
fn toolkit_path() -> Option<std::path::PathBuf> {
    if let Some(rc) = std::env::var_os("RC_PATH").map(std::path::PathBuf::from) {
        return rc.parent().map(std::path::Path::to_path_buf);
    }
    let root = std::env::var_os("WindowsSdkDir")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("ProgramFiles(x86)").map(|path| {
                std::path::PathBuf::from(path)
                    .join("Windows Kits")
                    .join("10")
            })
        })?;
    let mut versions = std::fs::read_dir(root.join("bin"))
        .ok()?
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("x64").join("rc.exe").is_file())
        .collect::<Vec<_>>();
    versions.sort();
    versions.pop().map(|path| path.join("x64"))
}

/// Windows version resources store four 16-bit fields. Cargo versions are
/// three-part in practice, so the fourth field stays zero.
fn version_numbers(version: &str) -> [u64; 4] {
    let mut numbers = [0u64; 4];
    for (index, part) in version.split('.').take(4).enumerate() {
        numbers[index] = part
            .split(['-', '+'])
            .next()
            .unwrap_or_default()
            .parse()
            .unwrap_or(0);
    }
    numbers
}

fn pack(numbers: [u64; 4]) -> u64 {
    (numbers[0] << 48) | (numbers[1] << 32) | (numbers[2] << 16) | numbers[3]
}
