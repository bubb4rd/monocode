use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

mod dependency_guard;

fn main() {
    for name in [
        "MONOCODE_NATIVE_VERSION",
        "MONOCODE_NATIVE_UPDATER_ENDPOINT",
        "MONOCODE_NATIVE_UPDATER_PUBKEY",
        "MONOCODE_NATIVE_UPDATER_CHANNEL",
        "MONOCODE_NATIVE_RELEASES_URL",
        "MONOCODE_NATIVE_RELEASE_NOTES",
        "MONOCODE_NATIVE_GIT_SHA",
        "MONOCODE_NATIVE_GIT_SHORT_SHA",
        "MONOCODE_NATIVE_REPO_ROOT",
        "MONOCODE_NATIVE_GIT_REMOTE",
        "MONOCODE_NATIVE_GIT_BRANCH",
    ] {
        println!("cargo:rerun-if-env-changed={name}");
    }
    let manifest_dir = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = non_empty_env("MONOCODE_NATIVE_REPO_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            let candidate = manifest_dir.join("../..");
            fs::canonicalize(&candidate).unwrap_or(candidate)
        });
    let git_dir = resolve_git_dir(&repo_root);
    let base_version = env::var("CARGO_PKG_VERSION").unwrap();
    let version = non_empty_env("MONOCODE_NATIVE_VERSION").unwrap_or_else(|| {
        git_dir
            .as_ref()
            .and_then(|_| derive_fork_version(&repo_root, &base_version))
            .unwrap_or(base_version)
    });
    println!("cargo:rustc-env=MONOCODE_NATIVE_VERSION={version}");
    embed_git_metadata(&repo_root, git_dir.as_deref());
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        embed_windows_icon(&manifest_dir);
    }
    dependency_guard::check(&manifest_dir);
}

fn non_empty_env(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|v| v.trim().to_owned())
        .filter(|v| !v.is_empty())
}

fn resolve_git_dir(repo_root: &Path) -> Option<PathBuf> {
    let dot_git = repo_root.join(".git");
    if dot_git.is_dir() {
        return Some(dot_git);
    }
    let text = fs::read_to_string(&dot_git).ok()?;
    let rel = text.trim().strip_prefix("gitdir:")?.trim();
    let path = PathBuf::from(rel);
    Some(if path.is_absolute() {
        path
    } else {
        repo_root.join(path)
    })
}

fn resolve_common_git_dir(git_dir: &Path) -> PathBuf {
    let commondir = git_dir.join("commondir");
    if let Ok(rel) = fs::read_to_string(&commondir) {
        let rel = rel.trim();
        if !rel.is_empty() {
            let path = PathBuf::from(rel);
            return if path.is_absolute() {
                path
            } else {
                git_dir.join(path)
            };
        }
    }
    git_dir.to_path_buf()
}

fn watch_git_head(git_dir: &Path) {
    let head = git_dir.join("HEAD");
    if head.is_file() {
        println!("cargo:rerun-if-changed={}", head.display());
        if let Ok(contents) = fs::read_to_string(&head)
            && let Some(ref_name) = contents.trim().strip_prefix("ref:")
        {
            let ref_path = git_dir.join(ref_name.trim());
            if ref_path.is_file() {
                println!("cargo:rerun-if-changed={}", ref_path.display());
            }
        }
    }
    let common_dir = resolve_common_git_dir(git_dir);
    let packed = common_dir.join("packed-refs");
    if packed.is_file() {
        println!("cargo:rerun-if-changed={}", packed.display());
    }
    let tags_dir = common_dir.join("refs/tags");
    if tags_dir.is_dir() {
        println!("cargo:rerun-if-changed={}", tags_dir.display());
    }
}

fn parse_fork_describe(described: &str, base_version: &str) -> Option<String> {
    let prefix = format!("fork-v{base_version}-");
    let tail = described.trim().strip_prefix(&prefix)?;
    let mut parts = tail.split('-');
    let fork_num = parts.next()?;
    let distance = parts.next()?;
    let sha_part = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if fork_num.is_empty()
        || !fork_num.bytes().all(|b| b.is_ascii_digit())
        || distance.is_empty()
        || !distance.bytes().all(|b| b.is_ascii_digit())
    {
        return None;
    }
    let hex = sha_part.strip_prefix('g')?;
    if hex.is_empty() || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    if distance == "0" {
        Some(format!("{base_version}-fork.{fork_num}"))
    } else {
        Some(format!("{base_version}-fork.{fork_num}.dev"))
    }
}

fn derive_fork_version(repo_root: &Path, base_version: &str) -> Option<String> {
    if base_version.contains('-') {
        return None;
    }
    let pattern = format!("fork-v{base_version}-*");
    let output = Command::new("git")
        .args([
            "-C",
            &repo_root.to_string_lossy(),
            "describe",
            "--tags",
            "--long",
            "--match",
            &pattern,
            "HEAD",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let described = String::from_utf8_lossy(&output.stdout);
    parse_fork_describe(&described, base_version)
}

fn git_head_sha(repo_root: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["-C", &repo_root.to_string_lossy(), "rev-parse", "HEAD"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if sha.len() >= 8 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(sha)
    } else {
        None
    }
}

fn embed_git_metadata(repo_root: &Path, git_dir: Option<&Path>) {
    if let Some(dir) = git_dir {
        watch_git_head(dir);
    }
    let git_sha = non_empty_env("MONOCODE_NATIVE_GIT_SHA")
        .or_else(|| git_dir.and_then(|_| git_head_sha(repo_root)))
        .unwrap_or_default();
    let git_short_sha = non_empty_env("MONOCODE_NATIVE_GIT_SHORT_SHA")
        .unwrap_or_else(|| git_sha.chars().take(8).collect());
    println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_SHA={git_sha}");
    println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_SHORT_SHA={git_short_sha}");

    // Official release builds configure a signed update feed; only local/fork
    // builds without an updater endpoint embed the checkout path for git checks.
    let has_feed = non_empty_env("MONOCODE_NATIVE_UPDATER_ENDPOINT").is_some();
    if !has_feed && git_dir.is_some() {
        let remote = non_empty_env("MONOCODE_NATIVE_GIT_REMOTE").unwrap_or_else(|| "origin".into());
        let branch = non_empty_env("MONOCODE_NATIVE_GIT_BRANCH").unwrap_or_else(|| "main".into());
        println!(
            "cargo:rustc-env=MONOCODE_NATIVE_REPO_ROOT={}",
            repo_root.display()
        );
        println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_REMOTE={remote}");
        println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_BRANCH={branch}");
    } else {
        println!("cargo:rustc-env=MONOCODE_NATIVE_REPO_ROOT=");
        println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_REMOTE=");
        println!("cargo:rustc-env=MONOCODE_NATIVE_GIT_BRANCH=");
    }
}

/// GPUI loads the window and taskbar icon from resource ID 1 of the executable,
/// which Explorer and the installer shortcuts also show.
fn embed_windows_icon(manifest_dir: &std::path::Path) {
    let icon = manifest_dir.join("../../src-tauri/icons/icon.ico");
    println!("cargo:rerun-if-changed={}", icon.display());
    assert!(
        icon.is_file(),
        "The Windows build requires src-tauri/icons/icon.ico"
    );
    // Not canonicalize: its \\?\ verbatim prefix is rejected by rc.exe.
    let icon = icon.to_string_lossy().replace('\\', "/");
    let rc = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("monocode.rc");
    fs::write(&rc, format!("1 ICON \"{icon}\"\n")).unwrap();
    embed_resource::compile(&rc, embed_resource::NONE)
        .manifest_optional()
        .unwrap();
}
