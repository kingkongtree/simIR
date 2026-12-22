//! Build-time source identity for checkpoint compatibility (ADR 0011).
//!
//! Hashes the workspace manifest, lockfile and every member's `Cargo.toml`/`build.rs`/
//! `src/**` in a canonical order and length-prefixed framing, then injects
//! `SIMIR_SOURCE_DIGEST` as a compile-time constant. No environment switch affects runtime
//! behavior; changing any hashed source file changes the checkpoint artifact id, so a
//! checkpoint from a different build fails closed.

#[allow(dead_code)] // one-shot `sha256` is used by the library build, not this script
#[path = "src/sha256.rs"]
mod sha256;

use std::env;
use std::fs;
use std::path::{Path, PathBuf};

fn collect_src(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<PathBuf> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("read {}: {error}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            collect_src(&path, out);
        } else {
            out.push(path);
        }
    }
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let root = manifest_dir
        .parent()
        .expect("machine is a workspace member")
        .to_path_buf();

    let mut members: Vec<PathBuf> = fs::read_dir(&root)
        .unwrap_or_else(|error| panic!("read {}: {error}", root.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.is_dir() && path.join("Cargo.toml").is_file())
        .collect();
    members.sort();

    let mut files: Vec<(String, PathBuf)> = Vec::new();
    let watch = |path: &Path| {
        println!("cargo:rerun-if-changed={}", path.display());
    };
    for top in ["Cargo.toml", "Cargo.lock"] {
        let path = root.join(top);
        watch(&path);
        files.push((top.to_string(), path));
    }
    for member in &members {
        let name = member
            .file_name()
            .expect("member dir name")
            .to_string_lossy()
            .into_owned();
        let manifest = member.join("Cargo.toml");
        watch(&member.join("Cargo.toml"));
        files.push((format!("{name}/Cargo.toml"), manifest));
        let build = member.join("build.rs");
        if build.is_file() {
            watch(&build);
            files.push((format!("{name}/build.rs"), build));
        }
        let src = member.join("src");
        if src.is_dir() {
            watch(&src);
            let mut src_files = Vec::new();
            collect_src(&src, &mut src_files);
            for path in src_files {
                let relative = path
                    .strip_prefix(&root)
                    .expect("source under workspace")
                    .to_string_lossy()
                    .replace('\\', "/");
                files.push((relative, path));
            }
        }
    }
    files.sort_by(|a, b| a.0.cmp(&b.0));

    let mut hasher = sha256::Sha256::new();
    hasher.update(b"simir-source-v1\0");
    for (relative, path) in &files {
        let content =
            fs::read(path).unwrap_or_else(|error| panic!("read {}: {error}", path.display()));
        let path_len = u32::try_from(relative.len()).expect("source path length fits u32");
        let content_len = u64::try_from(content.len()).expect("source file length fits u64");
        hasher.update(&path_len.to_le_bytes());
        hasher.update(relative.as_bytes());
        hasher.update(&content_len.to_le_bytes());
        hasher.update(&content);
    }
    let digest = sha256::hex(&hasher.finalize());
    println!("cargo:rustc-env=SIMIR_SOURCE_DIGEST={digest}");
}
