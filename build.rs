use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn git(args: &[&str]) -> Option<String> {
    let output = Command::new("git").args(args).output().ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

fn main() {
    let package_version = env::var("CARGO_PKG_VERSION").expect("CARGO_PKG_VERSION is set by Cargo");

    // Re-run when the checked-out commit or working tree changes.
    println!("cargo:rerun-if-changed=src");
    println!("cargo:rerun-if-changed=Cargo.toml");
    println!("cargo:rerun-if-changed=Cargo.lock");
    println!("cargo:rerun-if-changed=.git/HEAD");
    println!("cargo:rerun-if-changed=.git/index");
    if let Some(tags_path) = git(&["rev-parse", "--git-path", "refs/tags"])
        && !tags_path.is_empty()
    {
        println!("cargo:rerun-if-changed={tags_path}");
    }
    if let Some(packed_refs_path) = git(&["rev-parse", "--git-path", "packed-refs"])
        && !packed_refs_path.is_empty()
    {
        println!("cargo:rerun-if-changed={packed_refs_path}");
    }
    if let Some(git_ref) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(ref_path) = git(&["rev-parse", "--git-path", &git_ref])
    {
        println!("cargo:rerun-if-changed={ref_path}");
    }

    let display_version = match git(&["describe", "--tags", "--exact-match", "HEAD"]) {
        Some(_) => package_version.clone(),
        None => match git(&["rev-parse", "--short=7", "HEAD"]) {
            Some(commit) => {
                let dirty = git(&["status", "--porcelain", "--untracked-files=normal"])
                    .is_some_and(|status| !status.is_empty());
                if dirty {
                    format!("{package_version} ({commit}, dirty)")
                } else {
                    format!("{package_version} ({commit})")
                }
            }
            None => format!("{package_version} (unknown commit)"),
        },
    };

    println!("cargo:rustc-env=TORRENTUTILSR_VERSION={display_version}");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var_os("CARGO_FEATURE_CLI").is_some()
    {
        let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR is set by Cargo"));
        embed_version_resource(&out_dir, &package_version, &display_version);
    }
}

fn embed_version_resource(out_dir: &Path, package_version: &str, display_version: &str) {
    let major = parse_version_part("CARGO_PKG_VERSION_MAJOR");
    let minor = parse_version_part("CARGO_PKG_VERSION_MINOR");
    let patch = parse_version_part("CARGO_PKG_VERSION_PATCH");
    let description = env::var("CARGO_PKG_DESCRIPTION")
        .unwrap_or_else(|_| "TorrentUtilsR - BitTorrent CLI Utility".to_string());
    let license = env::var("CARGO_PKG_LICENSE").unwrap_or_else(|_| "GPL-3.0-only".to_string());

    let manifest_content = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<assembly xmlns="urn:schemas-microsoft-com:asm.v1" manifestVersion="1.0">
  <application xmlns="urn:schemas-microsoft-com:asm.v3">
    <windowsSettings>
      <longPathAware xmlns="http://schemas.microsoft.com/SMI/2016/WindowsSettings">true</longPathAware>
    </windowsSettings>
  </application>
</assembly>
"#;
    let manifest_path = out_dir.join("TorrentUtilsR.manifest");
    write_if_changed(&manifest_path, manifest_content);

    let rc_content = format!(
        r#"#pragma code_page(65001)

1 24 "TorrentUtilsR.manifest"

1 VERSIONINFO
FILEVERSION {major},{minor},{patch},0
PRODUCTVERSION {major},{minor},{patch},0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x00040004L
FILETYPE 0x00000001L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "FileDescription",  "{file_description}\0"
            VALUE "FileVersion",      "{file_version}\0"
            VALUE "InternalName",     "TorrentUtilsR\0"
            VALUE "LegalCopyright",   "Licensed under {license}\0"
            VALUE "OriginalFilename", "TorrentUtilsR.exe\0"
            VALUE "ProductName",      "TorrentUtilsR\0"
            VALUE "ProductVersion",   "{product_version}\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x0409, 1200
    END
END
"#,
        file_description = escape_rc_string(&description),
        file_version = escape_rc_string(package_version),
        license = escape_rc_string(&license),
        product_version = escape_rc_string(display_version),
    );

    let rc_path = out_dir.join("TorrentUtilsR.rc");
    write_if_changed(&rc_path, &rc_content);

    embed_resource::compile_for(&rc_path, ["TorrentUtilsR"], embed_resource::NONE)
        .manifest_required()
        .unwrap_or_else(|err| {
            panic!("failed to compile Windows version resource for TorrentUtilsR: {err}")
        });
}

fn parse_version_part(var: &str) -> u16 {
    env::var(var)
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(0)
}

fn escape_rc_string(value: &str) -> String {
    value.replace('"', "\"\"")
}

fn write_if_changed(path: &Path, content: &str) {
    if fs::read_to_string(path).ok().as_deref() == Some(content) {
        return;
    }
    fs::write(path, content)
        .unwrap_or_else(|err| panic!("failed to write {}: {err}", path.display()));
}
