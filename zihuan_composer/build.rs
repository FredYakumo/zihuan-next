#[allow(dead_code)]
mod git_metadata {
    include!("../build_support/git_metadata.rs");
}

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-env-changed=GITHUB_REF_NAME");
    println!("cargo:rerun-if-env-changed=GITHUB_REF_TYPE");
    let manifest_dir = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = git_metadata::find_repo_root(&manifest_dir);
    if let Some(root) = repo_root {
        git_metadata::emit_git_rerun_hints(root);
    }
    let version = match (std::env::var("GITHUB_REF_TYPE"), std::env::var("GITHUB_REF_NAME")) {
        (Ok(kind), Ok(name)) if kind == "tag" && !name.trim().is_empty() => name,
        _ => repo_root
            .and_then(git_metadata::git_describe)
            .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned()),
    };
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "release".to_owned());
    println!("cargo:rustc-env=ZIHUAN_BUILD_VERSION={version}");
    println!("cargo:rustc-env=ZIHUAN_BUILD_TYPE={profile}-cpu");
    emit_embedded_next(&manifest_dir);
}

fn emit_embedded_next(manifest_dir: &Path) {
    println!("cargo:rerun-if-env-changed=ZIHUAN_NEXT_BINARY");
    println!("cargo:rerun-if-env-changed=ZIHUAN_NEXT_VERSION");
    println!("cargo:rerun-if-env-changed=ZIHUAN_ALLOW_MISSING_NEXT");
    let out_dir = PathBuf::from(
        std::env::var("OUT_DIR").expect("cargo always sets OUT_DIR for build scripts"),
    );
    let output = out_dir.join("embedded_next.rs");
    let allow_missing = std::env::var("ZIHUAN_ALLOW_MISSING_NEXT")
        .map(|value| matches!(value.trim(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let source = embedded_source(manifest_dir, allow_missing);
    let source_available = source.is_some();
    let mut body = match source {
        Some(source) => {
            println!("cargo:rerun-if-changed={}", source.display());
            let embedded = out_dir.join("zihuan_next_embedded");
            std::fs::copy(&source, &embedded).unwrap_or_else(|error| {
                panic!("无法复制 zihuan_next 本体 {} 到构建目录：{error}", source.display())
            });
            let version = embedded_version(&source);
            format!(
                "pub static EMBEDDED_NEXT: Option<&'static [u8]> = Some(include_bytes!({embedded:?}));\npub static EMBEDDED_NEXT_VERSION: Option<&'static str> = Some({version:?});\n"
            )
        }
        None => {
            if allow_missing {
                println!(
                    "cargo:warning=未嵌入 zihuan_next 本体（ZIHUAN_ALLOW_MISSING_NEXT=1），构建产物无法执行 Native 安装"
                );
            }
            "pub static EMBEDDED_NEXT: Option<&'static [u8]> = None;\npub static EMBEDDED_NEXT_VERSION: Option<&'static str> = None;\n"
                .to_string()
        }
    };
    body.push_str("pub static RESOURCES: &[(&str, &[u8])] = &[\n");
    if source_available {
        let root = manifest_dir.parent().expect("workspace root");
        for name in ["dag_nodes", "plugins", "sub_agents", "scheduled_jobs", "package.json"] {
            embed_resource(&root.join(name), name, &mut body);
        }
        for file in [
            "engine.mjs",
            "engine_runtime.py",
            "zihuan_sdk.mjs",
            "zihuan_sdk.py",
            "package.json",
        ] {
            let name = format!("dynamic_script_engine/{file}");
            embed_resource(&root.join(&name), &name, &mut body);
        }
        embed_resource(
            &root.join("build_support/release/pyproject.toml"),
            "pyproject.toml",
            &mut body,
        );
    }
    body.push_str("];\n");
    std::fs::write(&output, body).expect("write embedded_next.rs");
}

fn embed_resource(path: &Path, relative: &str, body: &mut String) {
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_file() {
        body.push_str(&format!("({relative:?}, include_bytes!({path:?})),\n"));
        return;
    }
    let mut entries = std::fs::read_dir(path)
        .unwrap_or_else(|error| panic!("无法读取运行资源 {}：{error}", path.display()))
        .map(|entry| entry.expect("读取运行资源失败").path())
        .collect::<Vec<_>>();
    entries.sort();
    for entry in entries {
        let name = entry
            .file_name()
            .and_then(|name| name.to_str())
            .expect("运行资源路径需要 UTF-8");
        if entry.is_symlink()
            || name.starts_with('.')
            || matches!(name, "__pycache__" | "node_modules" | "uv.lock")
            || name.ends_with(".pyc")
        {
            continue;
        }
        embed_resource(&entry, &format!("{relative}/{name}"), body);
    }
}

fn embedded_source(manifest_dir: &Path, allow_missing: bool) -> Option<PathBuf> {
    if let Ok(value) = std::env::var("ZIHUAN_NEXT_BINARY") {
        let value = value.trim();
        if !value.is_empty() {
            let path = PathBuf::from(value);
            let path = if path.is_absolute() {
                path
            } else {
                manifest_dir.join(path)
            };
            if !path.is_file() {
                panic!("ZIHUAN_NEXT_BINARY 指向的文件不存在：{}", path.display());
            }
            return Some(path);
        }
    }
    let expected = expected_binary_path()?;
    println!("cargo:rerun-if-changed={}", expected.display());
    if expected.is_file() {
        return Some(expected);
    }
    if allow_missing {
        return None;
    }
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "release".to_owned());
    let build = if profile == "release" {
        "cargo build --release -p zihuan_service --bin zihuan_next".to_string()
    } else {
        "cargo build -p zihuan_service --bin zihuan_next".to_string()
    };
    panic!(
        "未找到本平台的 zihuan_next 本体：{}\n请先构建本体：{build}\n如使用 --target，请在相同 target 下构建，或设置 ZIHUAN_NEXT_BINARY 指向目标平台二进制。\n仅做 cargo check 或测试时可设置 ZIHUAN_ALLOW_MISSING_NEXT=1，此时构建产物不包含本体运行时。",
        expected.display()
    );
}

fn expected_binary_path() -> Option<PathBuf> {
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").ok()?);
    let profile_dir = out_dir.ancestors().find(|dir| dir.ends_with("build"))?.parent()?;
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let name = if target_os == "windows" {
        "zihuan_next.exe"
    } else {
        "zihuan_next"
    };
    Some(profile_dir.join(name))
}

fn embedded_version(source: &Path) -> String {
    if let Ok(value) = std::env::var("ZIHUAN_NEXT_VERSION") {
        let value = value.trim();
        if !value.is_empty() {
            return value.to_string();
        }
    }
    let host = std::env::var("HOST").unwrap_or_default();
    let target = std::env::var("TARGET").unwrap_or_default();
    if !host.is_empty() && host != target {
        panic!(
            "交叉编译时无法执行 {} 读取本体版本；请设置 ZIHUAN_NEXT_VERSION 指定目标平台本体的版本",
            source.display()
        );
    }
    let output = Command::new(source).arg("--version").output().unwrap_or_else(|error| {
        panic!(
            "无法执行 {} --version 读取本体版本：{error}；可设置 ZIHUAN_NEXT_VERSION 覆盖",
            source.display()
        )
    });
    if !output.status.success() {
        panic!(
            "{} --version 执行失败（退出码 {:?}）：{}",
            source.display(),
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let version = stdout.split_whitespace().last().unwrap_or_default().trim();
    if version.is_empty() {
        panic!("{} --version 没有输出版本；请设置 ZIHUAN_NEXT_VERSION", source.display());
    }
    version.to_string()
}
