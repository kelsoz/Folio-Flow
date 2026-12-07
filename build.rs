//! Places the PDFium library next to the built executable, where the engine
//! looks for it at run time. Fetch it first with `scripts/fetch-pdfium.sh`.
//!
//! On Windows it also gives the executable its icon.

use std::path::{Path, PathBuf};

fn main() {
    let target = std::env::var("TARGET").unwrap();
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let pkg_version = std::env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
    let (display_version, build_number) = resolve_display_version(&manifest_dir, &pkg_version);

    println!("cargo:rustc-env=FOLIO_DISPLAY_VERSION={display_version}");

    if target.contains("windows") {
        embed_icon(&manifest_dir, &pkg_version, &display_version, build_number);
    } else if target.contains("apple-darwin")
        && std::env::var("FOLIO_PACKAGED_BUNDLE").as_deref() != Ok("1")
    {
        println!("cargo:rerun-if-env-changed=FOLIO_PACKAGED_BUNDLE");
        embed_macos_info_plist(&pkg_version, &display_version);
    }

    let library = if target.contains("windows") {
        "pdfium.dll"
    } else if target.contains("apple") {
        "libpdfium.dylib"
    } else {
        "libpdfium.so"
    };

    let source = manifest_dir
        .join("vendor/pdfium")
        .join(&target)
        .join(library);

    println!("cargo:rerun-if-changed={}", source.display());

    if !source.exists() {
        println!(
            "cargo:warning=PDFium not found at {}; run scripts/fetch-pdfium.sh",
            source.display()
        );
        return;
    }

    // OUT_DIR is `<target>/<profile>/build/<pkg>-<hash>/out` (classic Cargo)
    // or `<target>/<profile>/build/<pkg>/<hash>/out` (Cargo build-dir layout).
    // Locate `<target>/<profile>` as the parent of the `build` directory so
    // `folio(.exe)` and all test executables always receive the library beside them.
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let _ = std::fs::copy(&source, out_dir.join(library));

    if let Some(profile_dir) = out_dir
        .ancestors()
        .find(|dir| dir.file_name().and_then(|n| n.to_str()) == Some("build"))
        .and_then(Path::parent)
    {
        let _ = std::fs::copy(&source, profile_dir.join(library));
        // Classic test executables run from `deps`.
        let _ = std::fs::copy(&source, profile_dir.join("deps").join(library));
    }
}

fn resolve_display_version(manifest_dir: &Path, pkg_version: &str) -> (String, u16) {
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    println!("cargo:rerun-if-env-changed=GITHUB_RUN_NUMBER");
    println!("cargo:rerun-if-env-changed=GITHUB_RUN_ATTEMPT");

    if let Ok(run_number) = std::env::var("GITHUB_RUN_NUMBER") {
        let run = run_number.trim();
        if !run.is_empty() {
            let attempt = std::env::var("GITHUB_RUN_ATTEMPT")
                .ok()
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
                .unwrap_or_else(|| "1".into());
            let build = run.parse::<u16>().unwrap_or(0);
            return (format!("{pkg_version} (build.{run}.{attempt})"), build);
        }
    }

    let git_head = manifest_dir.join(".git/HEAD");
    if git_head.is_file() {
        println!("cargo:rerun-if-changed={}", git_head.display());
        if let Ok(head) = std::fs::read_to_string(&git_head)
            && let Some(reference) = head.trim().strip_prefix("ref: ")
        {
            let ref_path = manifest_dir.join(".git").join(reference.trim());
            if ref_path.is_file() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            }
        }
    }

    let short_sha = std::process::Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .current_dir(manifest_dir)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());

    match short_sha {
        Some(sha) => (format!("{pkg_version} ({sha})"), 0),
        None => (pkg_version.to_owned(), 0),
    }
}

/// Embeds an `Info.plist` into the Mach-O `__TEXT,__info_plist` section for
/// macOS builds so `NSBundle.mainBundle` reports "Folio Flow" even when running
/// the bare binary outside a `.app` bundle during development.
fn embed_macos_info_plist(pkg_version: &str, display_version: &str) {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let plist_path = out_dir.join("Info.plist");
    let plist = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Folio Flow</string>
  <key>CFBundleDisplayName</key><string>Folio Flow</string>
  <key>CFBundleIdentifier</key><string>com.kelsoz.folio-flow</string>
  <key>CFBundleShortVersionString</key><string>{pkg_version}</string>
  <key>CFBundleVersion</key><string>{display_version}</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleDevelopmentRegion</key><string>zh_CN</string>
  <key>CFBundleAllowMixedLocalizations</key><true/>
  <key>CFBundleLocalizations</key>
  <array>
    <string>zh-Hans</string>
    <string>zh_CN</string>
    <string>en</string>
  </array>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
"#
    );
    std::fs::write(&plist_path, plist).expect("write Info.plist");
    println!("cargo:rustc-link-arg-bin=folio=-Wl,-sectcreate,__TEXT,__info_plist");
    println!(
        "cargo:rustc-link-arg-bin=folio=-Wl,{}",
        plist_path.display()
    );
}

/// Links `assets/icon/folio.ico` (app icon, index 0), `assets/icon/pdf-doc.ico`
/// (associated PDF document icon, index 1), per-format macOS-style image icons
/// (indices 2..=8), `assets/icon/docx-doc.ico` (Word `.docx` icon, index 9),
/// `assets/icon/doc-doc.ico` (Word 97–2003 `.doc` icon, index 10),
/// and `VERSIONINFO` into the Windows executable as resources.
///
/// The resource file is written here rather than by a resource compiler,
/// which the cross-build does not have: the linker takes a `.res` as it is.
fn embed_icon(manifest_dir: &Path, pkg_version: &str, display_version: &str, build_number: u16) {
    // Group order determines Windows shell icon indices (0..=10).
    const ICON_FILES: [&str; 11] = [
        "assets/icon/folio.ico",
        "assets/icon/pdf-doc.ico",
        "assets/icon/img-jpeg.ico",
        "assets/icon/img-png.ico",
        "assets/icon/img-tiff.ico",
        "assets/icon/img-webp.ico",
        "assets/icon/img-gif.ico",
        "assets/icon/img-bmp.ico",
        "assets/icon/img-generic.ico",
        "assets/icon/docx-doc.ico",
        "assets/icon/doc-doc.ico",
    ];

    let icons: Vec<Vec<u8>> = ICON_FILES
        .iter()
        .map(|relative| {
            let path = manifest_dir.join(relative);
            println!("cargo:rerun-if-changed={}", path.display());
            std::fs::read(&path).unwrap_or_else(|e| panic!("read {relative}: {e}"))
        })
        .collect();
    let resource = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("icon.res");

    std::fs::write(
        &resource,
        windows_resources(&icons, pkg_version, display_version, build_number),
    )
    .expect("write icon.res");

    // Binaries only: test executables have no use for an icon.
    println!("cargo:rustc-link-arg-bins={}", resource.display());
}

/// Appends one `.ico` file as an `RT_GROUP_ICON` resource (`group_id`) plus its
/// individual `RT_ICON` images starting at `*next_icon_id`.
fn push_icon_group(resource: &mut Vec<u8>, ico: &[u8], group_id: u16, next_icon_id: &mut u16) {
    const RT_ICON: u16 = 3;
    const RT_GROUP_ICON: u16 = 14;
    const LANGUAGE_NEUTRAL: u16 = 0;
    /// Size of the `.ico` header, and of each entry of its directory.
    const HEADER: usize = 6;
    const ENTRY: usize = 16;

    let count = usize::from(u16::from_le_bytes([ico[4], ico[5]]));
    let mut group = ico[..HEADER].to_vec();

    for entry in ico[HEADER..].as_chunks::<ENTRY>().0.iter().take(count) {
        let id = *next_icon_id;
        *next_icon_id = id.checked_add(1).expect("icon resource id overflow");
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;

        push_resource(
            resource,
            RT_ICON,
            id,
            LANGUAGE_NEUTRAL,
            &ico[offset..offset + size],
        );
        group.extend_from_slice(&entry[..12]);
        group.extend_from_slice(&id.to_le_bytes());
    }

    push_resource(resource, RT_GROUP_ICON, group_id, LANGUAGE_NEUTRAL, &group);
}

/// A `.res` file holding the app icon (group 1 / index 0), the associated PDF
/// document icon (group 2 / index 1), per-format image icons (groups 3..=9 /
/// indices 2..=8), Word `.docx` and `.doc` icons (groups 10..=11 / indices 9..=10),
/// and `VERSIONINFO` metadata.
fn windows_resources(
    icons: &[Vec<u8>],
    pkg_version: &str,
    display_version: &str,
    build_number: u16,
) -> Vec<u8> {
    const RT_VERSION: u16 = 16;
    const LANGUAGE_NEUTRAL: u16 = 0;
    const LANGUAGE_EN_US: u16 = 0x0409;

    // Every .res file opens with an empty entry.
    let mut resource = Vec::new();
    push_resource(&mut resource, 0, 0, LANGUAGE_NEUTRAL, &[]);

    let mut next_icon_id = 1_u16;
    // Explorer maps ascending RT_GROUP_ICON IDs to 0-based icon indices.
    for (index, ico) in icons.iter().enumerate() {
        let group_id = u16::try_from(index + 1).expect("icon group id fits in u16");
        push_icon_group(&mut resource, ico, group_id, &mut next_icon_id);
    }

    let version_info = build_version_info(pkg_version, display_version, build_number);
    push_resource(&mut resource, RT_VERSION, 1, LANGUAGE_EN_US, &version_info);

    resource
}

fn parse_version_quad(version: &str) -> [u16; 4] {
    let mut parts = version
        .split(['.', '-', '+'])
        .filter_map(|part| part.parse::<u16>().ok());
    [
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    ]
}

fn encode_utf16_nul(text: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity((text.len() + 1) * 2);
    for unit in text.encode_utf16().chain([0_u16]) {
        bytes.extend_from_slice(&unit.to_le_bytes());
    }
    bytes
}

fn push_version_block(
    out: &mut Vec<u8>,
    key: &str,
    value_type: u16,
    value_len: u16,
    value: &[u8],
    children: impl FnOnce(&mut Vec<u8>),
) {
    out.resize(out.len().next_multiple_of(4), 0);
    let start = out.len();
    out.extend_from_slice(&0_u16.to_le_bytes());
    out.extend_from_slice(&value_len.to_le_bytes());
    out.extend_from_slice(&value_type.to_le_bytes());
    out.extend_from_slice(&encode_utf16_nul(key));
    out.resize(out.len().next_multiple_of(4), 0);
    out.extend_from_slice(value);
    children(out);
    let length = u16::try_from(out.len() - start).expect("VERSIONINFO block fits in u16");
    out[start..start + 2].copy_from_slice(&length.to_le_bytes());
}

fn push_version_string(out: &mut Vec<u8>, key: &str, value: &str) {
    let value_bytes = encode_utf16_nul(value);
    let value_words = u16::try_from(value_bytes.len() / 2).unwrap();
    push_version_block(out, key, 1, value_words, &value_bytes, |_| {});
}

fn build_version_info(pkg_version: &str, display_version: &str, build_number: u16) -> Vec<u8> {
    let [major, minor, patch, parsed_build] = parse_version_quad(pkg_version);
    let build = if build_number != 0 {
        build_number
    } else {
        parsed_build
    };
    let version_ms = (u32::from(major) << 16) | u32::from(minor);
    let version_ls = (u32::from(patch) << 16) | u32::from(build);

    // VS_FIXEDFILEINFO (52 bytes)
    let mut fixed = Vec::with_capacity(52);
    for field in [
        0xFEEF_04BD_u32, // dwSignature
        0x0001_0000_u32, // dwStrucVersion
        version_ms,      // dwFileVersionMS
        version_ls,      // dwFileVersionLS
        version_ms,      // dwProductVersionMS
        version_ls,      // dwProductVersionLS
        0x0000_003F_u32, // dwFileFlagsMask
        0x0000_0000_u32, // dwFileFlags
        0x0004_0004_u32, // dwFileOS (VOS_NT_WINDOWS32)
        0x0000_0001_u32, // dwFileType (VFT_APP)
        0x0000_0000_u32, // dwFileSubtype
        0x0000_0000_u32, // dwFileDateMS
        0x0000_0000_u32, // dwFileDateLS
    ] {
        fixed.extend_from_slice(&field.to_le_bytes());
    }

    let mut out = Vec::new();
    push_version_block(&mut out, "VS_VERSION_INFO", 0, 52, &fixed, |root| {
        push_version_block(root, "StringFileInfo", 1, 0, &[], |sfi| {
            push_version_block(sfi, "040904b0", 1, 0, &[], |table| {
                push_version_string(table, "FileDescription", "Folio Flow");
                push_version_string(table, "FileVersion", display_version);
                push_version_string(table, "InternalName", "Folio Flow");
                push_version_string(table, "LegalCopyright", "MIT License");
                push_version_string(table, "OriginalFilename", "Folio Flow.exe");
                push_version_string(table, "ProductName", "Folio Flow");
                push_version_string(table, "ProductVersion", display_version);
            });
        });
        push_version_block(root, "VarFileInfo", 1, 0, &[], |vfi| {
            // Language 0x0409 (en-US), codepage 0x04B0 (Unicode)
            let translation = [0x09_u8, 0x04, 0xB0, 0x04];
            push_version_block(vfi, "Translation", 0, 4, &translation, |_| {});
        });
    });

    out
}

/// Appends one entry of a `.res` file, named by number.
fn push_resource(resource: &mut Vec<u8>, kind: u16, id: u16, language: u16, data: &[u8]) {
    const HEADER_SIZE: u32 = 32;
    /// MOVEABLE | PURE | DISCARDABLE, as a resource compiler marks icons.
    const MEMORY_FLAGS: u16 = 0x1030;

    resource.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes());
    resource.extend_from_slice(&HEADER_SIZE.to_le_bytes());

    // 0xFFFF marks a number where a name could stand.
    for ordinal in [kind, id] {
        resource.extend_from_slice(&0xFFFF_u16.to_le_bytes());
        resource.extend_from_slice(&ordinal.to_le_bytes());
    }

    resource.extend_from_slice(&0_u32.to_le_bytes()); // data version
    resource.extend_from_slice(&MEMORY_FLAGS.to_le_bytes());
    resource.extend_from_slice(&language.to_le_bytes());
    resource.extend_from_slice(&0_u32.to_le_bytes()); // version
    resource.extend_from_slice(&0_u32.to_le_bytes()); // characteristics
    resource.extend_from_slice(data);

    // Entries start on four-byte boundaries.
    resource.resize(resource.len().next_multiple_of(4), 0);
}
