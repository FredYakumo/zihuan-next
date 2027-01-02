use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use salvo::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::api::components::{
    component_from_request, save_component_record, ComponentRecord, InstallComponentRequest,
};
use crate::api::state::AppState;
use crate::orchestrator::emit_progress;
use crate::util::render_error;

#[derive(Clone, Default, Deserialize, Serialize)]
pub struct NativeRuntime {
    pub executable: PathBuf,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
}

pub async fn install(mut request: InstallComponentRequest, depot: &mut Depot, res: &mut Response) {
    if !matches!(request.install_method.as_str(), "docker" | "native") {
        return render_error(
            res,
            StatusCode::BAD_REQUEST,
            "紫幻本体支持 Docker 或 Native 安装".into(),
        );
    }
    if request.install_method == "native" {
        let source = request
            .extra_install_metadata
            .get("source")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .trim();
        if source.is_empty() {
            match crate::embedded_next_version() {
                Some(version) => request.version = version.to_string(),
                None => {
                    return render_error(
                        res,
                        StatusCode::BAD_REQUEST,
                        "此 Composer 构建未包含紫幻本体运行时；请填写发布目录或发布包 URL".into(),
                    )
                }
            }
        }
    }
    let state = depot.obtain::<Arc<AppState>>().unwrap().clone();
    let mut component = component_from_request(&request, "installing");
    let task_id = uuid::Uuid::new_v4().to_string();
    component.extra_install_metadata["install_task_id"] = Value::String(task_id.clone());
    if let Err(error) = save_component_record(&component) {
        return render_error(res, StatusCode::INTERNAL_SERVER_ERROR, error);
    }
    let (sender, _) = tokio::sync::broadcast::channel(256);
    state.register_task(task_id.clone(), sender.clone());
    let accepted = component.clone();
    let task = task_id.clone();
    tokio::spawn(async move {
        emit_progress(Some(&sender), "prepare", "running", "准备安装紫幻组件".into());
        let result = install_impl(&mut component, &request).await;
        match result {
            Ok(()) => {
                component.status = "installed".into();
                component.updated_at = chrono::Utc::now().to_rfc3339();
                match save_component_record(&component) {
                    Ok(()) => emit_progress(
                        Some(&sender),
                        "finished",
                        "success",
                        "紫幻组件安装完成".into(),
                    ),
                    Err(error) => emit_progress(Some(&sender), "failed", "error", error),
                }
            }
            Err(error) => {
                component.status = "failed".into();
                component.extra_install_metadata["last_error"] = Value::String(error.clone());
                let _ = save_component_record(&component);
                emit_progress(Some(&sender), "failed", "error", error);
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        state.setup_tasks.lock().unwrap().remove(&task);
    });
    res.render(Json(json!({"accepted": true, "task_id": task_id, "component": accepted})));
}

#[derive(Serialize)]
pub struct ReleaseInfo {
    pub tag_name: String,
    pub name: Option<String>,
    pub prerelease: bool,
    pub published_at: Option<String>,
}

/// Lists the GitHub releases of zihuan-next so the install form can offer the
/// published versions instead of a free-text version field.
#[handler]
pub async fn list_releases(res: &mut Response) {
    let result = async {
        let client = download_client()?;
        let releases: Value = client
            .get("https://api.github.com/repos/FredYakumo/zihuan-next/releases?per_page=100")
            .timeout(std::time::Duration::from_secs(60))
            .send()
            .await
            .map_err(|error| error.to_string())?
            .error_for_status()
            .map_err(|error| error.to_string())?
            .json()
            .await
            .map_err(|error| error.to_string())?;
        let releases = releases
            .as_array()
            .ok_or("GitHub 发布列表格式不正确")?
            .iter()
            .filter_map(|release| {
                let tag = release["tag_name"].as_str()?.to_string();
                Some(ReleaseInfo {
                    tag_name: tag,
                    name: release["name"].as_str().map(ToOwned::to_owned),
                    prerelease: release["prerelease"].as_bool().unwrap_or(false),
                    published_at: release["published_at"].as_str().map(ToOwned::to_owned),
                })
            })
            .collect::<Vec<_>>();
        if releases.is_empty() {
            return Err("仓库还没有已发布的版本".into());
        }
        Ok::<_, String>(releases)
    }
    .await;
    match result {
        Ok(releases) => res.render(Json(releases)),
        Err(error) => render_error(res, StatusCode::INTERNAL_SERVER_ERROR, error),
    }
}

async fn install_impl(
    component: &mut ComponentRecord,
    request: &InstallComponentRequest,
) -> Result<(), String> {
    let directory = crate::config::root().join("components").join(&component.id);
    tokio::fs::create_dir_all(&directory).await.map_err(|error| error.to_string())?;
    let metadata = &request.extra_install_metadata;
    let host = metadata.get("host").and_then(Value::as_str).unwrap_or("127.0.0.1");
    let port = metadata.get("port").and_then(Value::as_u64).unwrap_or(9951);
    if port == 0 || port > u16::MAX as u64 {
        return Err("端口必须在 1–65535 之间".into());
    }
    component.extra_install_metadata["webui_url"] = json!(format!("http://127.0.0.1:{port}"));
    if request.install_method == "docker" {
        if !crate::installation::capability::docker_ready().await {
            return Err("Docker 服务不可用：请先启动 Docker，并确认 docker compose 可用".into());
        }
        let source = zihuan_compose(metadata, host, port)?;
        let path = directory.join("compose.yaml");
        for relative in ["data", "plugins", "sub_agents", "scheduled_jobs"] {
            tokio::fs::create_dir_all(directory.join(relative))
                .await
                .map_err(|error| error.to_string())?;
        }
        let compose = crate::docker_config::compose(&source, &component.id)?;
        tokio::fs::write(&path, compose).await.map_err(|error| error.to_string())?;
        component.extra_install_metadata["compose_path"] = json!(path);
        save_component_record(component)?;
        return crate::native::run(
            tokio::process::Command::new("docker")
                .args(["compose", "-f"])
                .arg(&path)
                .args(["up", "-d"]),
        )
        .await;
    }
    let install_dir = resolve_install_dir(metadata, &directory)?;
    tokio::fs::create_dir_all(&install_dir)
        .await
        .map_err(|error| error.to_string())?;
    component.extra_install_metadata["install_dir"] = json!(install_dir.clone());
    component.extra_install_metadata["install_dir_created"] = json!(true);
    let source = metadata.get("source").and_then(Value::as_str).unwrap_or("").trim();
    let result = if source.is_empty() {
        extract_embedded(&install_dir).await
    } else {
        prepare_release(source, &install_dir).await
    };
    if let Err(error) = result {
        let _ = tokio::fs::remove_dir_all(&install_dir).await;
        return Err(error);
    }
    let installed_files = match collect_files(&install_dir) {
        Ok(files) => files,
        Err(error) => {
            let _ = tokio::fs::remove_dir_all(&install_dir).await;
            return Err(error);
        }
    };
    component.extra_install_metadata["installed_files"] = json!(installed_files);
    let executable = match find_executable(&install_dir) {
        Some(executable) => executable,
        None => {
            let _ = tokio::fs::remove_dir_all(&install_dir).await;
            return Err("安装包中没有 zihuan_next 可执行文件".into());
        }
    };
    let config_dir = directory.join("data").join("config");
    tokio::fs::create_dir_all(&config_dir)
        .await
        .map_err(|error| error.to_string())?;
    let mut environment = BTreeMap::from([
        ("ZIHUAN_HOST".into(), host.into()),
        ("ZIHUAN_PORT".into(), port.to_string()),
        ("XDG_CONFIG_HOME".into(), config_dir.to_string_lossy().into_owned()),
    ]);
    if cfg!(target_os = "windows") {
        environment.insert("APPDATA".into(), config_dir.to_string_lossy().into_owned());
        environment.insert("LOCALAPPDATA".into(), config_dir.to_string_lossy().into_owned());
    }
    crate::config::write_yaml(
        &directory.join("runtime.yaml"),
        &NativeRuntime {
            executable,
            args: Vec::new(),
            environment,
        },
    )?;
    component.extra_install_metadata["install_path"] = json!(install_dir);
    save_component_record(component)?;
    set_running(component, true).await
}

pub(crate) fn default_docker_image() -> String {
    let namespace = option_env!("DOCKERHUB_NAMESPACE")
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or("fredyakumo");
    format!("docker.io/{namespace}/zihuan-next:latest")
}

fn zihuan_compose(metadata: &Value, host: &str, port: u64) -> Result<String, String> {
    let default_image = default_docker_image();
    let image = metadata
        .get("image")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&default_image);
    let mut compose = json!({"services": {"zihuan": {
        "image": image,
        "restart": "unless-stopped",
        "ports": [format!("{host}:{port}:9951")],
        "environment": {"ZIHUAN_HOST": "0.0.0.0", "ZIHUAN_PORT": "9951", "XDG_CONFIG_HOME": "/data/config"},
        "volumes": ["./data:/data", "./plugins:/app/plugins", "./sub_agents:/app/sub_agents", "./scheduled_jobs:/app/scheduled_jobs"]
    }}});
    if image == default_image {
        compose["services"]["zihuan"]["pull_policy"] = json!("always");
        compose["services"]["zihuan"]["platform"] = json!("linux/amd64");
    }
    serde_yaml::to_string(&compose).map_err(|error| error.to_string())
}

pub(crate) fn generate_install_command(
    request: &InstallComponentRequest,
) -> Result<String, String> {
    let metadata = &request.extra_install_metadata;
    let host = metadata.get("host").and_then(Value::as_str).unwrap_or("127.0.0.1");
    let port = metadata.get("port").and_then(Value::as_u64).unwrap_or(9951);
    if port == 0 || port > u16::MAX as u64 {
        return Err("端口必须在 1–65535 之间".into());
    }
    match request.install_method.as_str() {
        "command_docker" => {
            let compose = zihuan_compose(metadata, host, port)?;
            let compose =
                crate::docker_config::compose(&compose, &command_identity(&request.name))?;
            let encoded = crate::installation::base64_encode(compose.as_bytes());
            Ok(format!(
                "# Run on the target Linux machine\nmkdir -p ~/zihuan-next-install && cd ~/zihuan-next-install\nprintf '%s' '{encoded}' | base64 -d > docker-compose.yaml\ndocker compose -f docker-compose.yaml up -d"
            ))
        }
        "command_native" => native_install_command(request, host, port),
        _ => Err(format!("紫幻本体不支持安装方式 {}", request.install_method)),
    }
}

fn native_install_command(
    request: &InstallComponentRequest,
    host: &str,
    port: u64,
) -> Result<String, String> {
    let source = request
        .extra_install_metadata
        .get("source")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if !source.is_empty() && !(source.starts_with("https://") || source.starts_with("http://")) {
        return Err("安装命令的 source 需为发布包 URL".into());
    }
    let version = request.version.trim();
    let version = if version.is_empty() {
        "latest"
    } else {
        version
    };
    let source_quoted = crate::util::shell_quote(source);
    let version_quoted = crate::util::shell_quote(version);
    let host_quoted = crate::util::shell_quote(host);
    let (archive, extract) = if source.ends_with(".zip") {
        ("release.zip", "unzip -o release.zip")
    } else if source.ends_with(".tar.gz") {
        ("release.tar.gz", "tar -xf release.tar.gz")
    } else if source.ends_with(".tar.xz") || source.is_empty() {
        ("release.tar.xz", "tar -xf release.tar.xz")
    } else {
        return Err("发布包格式需要为 zip、tar.gz 或 tar.xz".into());
    };
    let resolve_url = if source.is_empty() {
        format!(
            "if [ \"$VERSION\" = \"latest\" ]; then URL=$(curl -fsSL https://api.github.com/repos/FredYakumo/zihuan-next/releases/latest | grep -o 'https://[^\"]*Linux-x86_64-cpu\\.tar\\.xz' | head -n 1); else URL=\"https://github.com/FredYakumo/zihuan-next/releases/download/$VERSION/zihuan_next-$VERSION-Linux-x86_64-cpu.tar.xz\"; fi"
        )
    } else {
        "URL=\"$SOURCE\"".to_string()
    };
    Ok(format!(
        "# Run on the target Linux x86_64 machine\nset -e\nmkdir -p ~/zihuan-next-native\ncd ~/zihuan-next-native\nSOURCE={source_quoted}\nVERSION={version_quoted}\n{resolve_url}\nif [ -z \"$URL\" ]; then echo \"未找到可下载的 zihuan_next 发布包\"; exit 1; fi\ncurl -fL \"$URL\" -o {archive}\n{extract}\nBIN=$(find . -maxdepth 3 -type f -name zihuan_next | head -n 1)\nif [ -z \"$BIN\" ]; then echo \"发布包中没有 zihuan_next 可执行文件\"; exit 1; fi\nmkdir -p config\nchmod +x \"$BIN\"\nZIHUAN_HOST={host_quoted} ZIHUAN_PORT={port} XDG_CONFIG_HOME=\"$PWD/config\" nohup \"$BIN\" > runtime.log 2>&1 &\necho $! > runtime.pid"
    ))
}

fn command_identity(name: &str) -> String {
    let identity = name
        .chars()
        .filter_map(|character| {
            let character = character.to_ascii_lowercase();
            (character.is_ascii_alphanumeric() || character == '-' || character == '_')
                .then_some(character)
        })
        .collect::<String>();
    if identity.is_empty() {
        "zihuan".to_string()
    } else {
        identity
    }
}

fn resolve_install_dir(metadata: &Value, component_dir: &Path) -> Result<PathBuf, String> {
    let value = metadata.get("install_dir").and_then(Value::as_str).unwrap_or_default().trim();
    let path = if value.is_empty() {
        component_dir.join("release")
    } else {
        let path = PathBuf::from(value);
        if !path.is_absolute() {
            return Err("安装目录必须是绝对路径".into());
        }
        if path
            .components()
            .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Err("安装目录不能包含 .. 路径段".into());
        }
        path
    };
    let root = crate::config::root();
    if is_same_or_ancestor(&path, &root) {
        return Err("安装目录不能是 Composer 数据目录或其上级目录".into());
    }
    if path == component_dir || path == root.join("components") {
        return Err("安装目录不能是组件管理目录".into());
    }
    if path.exists() {
        return Err(format!(
            "安装目录已存在：{}；请选择一个不存在的目录，以免覆盖现有文件",
            path.display()
        ));
    }
    Ok(path)
}

fn is_same_or_ancestor(ancestor: &Path, path: &Path) -> bool {
    let ancestor = ancestor.to_string_lossy().to_lowercase();
    let path = path.to_string_lossy().to_lowercase();
    path == ancestor || path.starts_with(&format!("{ancestor}{}", std::path::MAIN_SEPARATOR))
}

fn collect_files(root: &Path) -> Result<Vec<String>, String> {
    fn walk(root: &Path, directory: &Path, files: &mut Vec<String>) -> Result<(), String> {
        for entry in std::fs::read_dir(directory).map_err(|error| error.to_string())? {
            let entry = entry.map_err(|error| error.to_string())?;
            let path = entry.path();
            let metadata = std::fs::symlink_metadata(&path).map_err(|error| error.to_string())?;
            let relative = path
                .strip_prefix(root)
                .map_err(|error| error.to_string())?
                .to_string_lossy()
                .replace('\\', "/");
            if metadata.is_dir() {
                walk(root, &path, files)?;
            } else {
                files.push(relative);
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    walk(root, root, &mut files)?;
    Ok(files)
}

fn remove_recorded_files(install_dir: &Path, files: &[String]) {
    for relative in files {
        let relative = Path::new(relative);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            continue;
        }
        let _ = std::fs::remove_file(install_dir.join(relative));
    }
    let mut directories = Vec::new();
    collect_directories(install_dir, &mut directories);
    directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for directory in directories {
        let _ = std::fs::remove_dir(directory);
    }
    let _ = std::fs::remove_dir(install_dir);
}

fn collect_directories(directory: &Path, directories: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            continue;
        };
        if metadata.is_dir() {
            collect_directories(&path, directories);
            directories.push(path);
        }
    }
}

fn download_client() -> Result<reqwest::Client, String> {
    let mut client = reqwest::Client::builder().user_agent("zihuan-composer");
    let proxy = crate::docker_config::load()?.download_proxy;
    if !proxy.is_empty() {
        client = client.proxy(reqwest::Proxy::all(&proxy).map_err(|error| error.to_string())?);
    }
    client.build().map_err(|error| error.to_string())
}

async fn extract_embedded(destination: &Path) -> Result<(), String> {
    let bytes = crate::embedded_next_binary()
        .ok_or("此 Composer 构建未包含紫幻本体运行时；请填写发布目录或发布包 URL")?;
    let filename = if cfg!(target_os = "windows") {
        "zihuan_next.exe"
    } else {
        "zihuan_next"
    };
    for &(relative, contents) in crate::embedded_next::RESOURCES {
        let path = destination.join(relative);
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await.map_err(|error| error.to_string())?;
        }
        tokio::fs::write(&path, contents)
            .await
            .map_err(|error| format!("无法安装运行资源 {relative}：{error}"))?;
    }
    let path = destination.join(filename);
    tokio::fs::write(&path, bytes).await.map_err(|error| error.to_string())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755))
            .map_err(|error| error.to_string())?;
    }
    Ok(())
}

async fn prepare_release(source: &str, destination: &Path) -> Result<(), String> {
    if Path::new(source).is_dir() {
        return copy_release(Path::new(source), destination);
    }
    if !(source.starts_with("https://") || source.starts_with("http://")) {
        return Err("source 需要是发布包 URL 或解压后的目录".into());
    }
    let client = download_client()?;
    let bytes = client
        .get(source)
        .timeout(std::time::Duration::from_secs(900))
        .send()
        .await
        .map_err(|error| error.to_string())?
        .error_for_status()
        .map_err(|error| error.to_string())?
        .bytes()
        .await
        .map_err(|error| error.to_string())?;
    if source.ends_with(".zip") {
        let mut archive =
            zip::ZipArchive::new(std::io::Cursor::new(bytes)).map_err(|error| error.to_string())?;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index).map_err(|error| error.to_string())?;
            let relative = entry.enclosed_name().ok_or("发布包包含非法路径")?.to_path_buf();
            if entry.is_symlink() {
                return Err("发布包不能包含符号链接".into());
            }
            let path = destination.join(relative);
            if entry.is_dir() {
                std::fs::create_dir_all(path).map_err(|error| error.to_string())?;
            } else {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
                }
                let mut file = std::fs::File::create(&path).map_err(|error| error.to_string())?;
                std::io::copy(&mut entry, &mut file).map_err(|error| error.to_string())?;
                #[cfg(unix)]
                if let Some(mode) = entry.unix_mode() {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
                        .map_err(|error| error.to_string())?;
                }
            }
        }
    } else if source.ends_with(".tar.xz") || source.ends_with(".tar.gz") {
        let archive = destination.with_extension("archive");
        tokio::fs::write(&archive, bytes).await.map_err(|error| error.to_string())?;
        let result = crate::native::run(
            tokio::process::Command::new("tar")
                .arg("-xf")
                .arg(&archive)
                .arg("-C")
                .arg(destination),
        )
        .await;
        let _ = tokio::fs::remove_file(archive).await;
        result?;
    } else {
        return Err("发布包格式需要为 zip、tar.gz 或 tar.xz".into());
    }
    Ok(())
}

fn copy_release(source: &Path, destination: &Path) -> Result<(), String> {
    let source = source.canonicalize().map_err(|error| error.to_string())?;
    let destination = destination.canonicalize().map_err(|error| error.to_string())?;
    if destination.starts_with(&source) {
        return Err("安装目录不能位于源目录内".into());
    }
    for entry in std::fs::read_dir(&source).map_err(|error| error.to_string())? {
        let entry = entry.map_err(|error| error.to_string())?;
        let target = destination.join(entry.file_name());
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        if kind.is_symlink() {
            return Err("源目录不能包含符号链接".into());
        }
        if kind.is_dir() {
            std::fs::create_dir_all(&target).map_err(|error| error.to_string())?;
            copy_release(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), target).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

fn find_executable(directory: &Path) -> Option<PathBuf> {
    let filename = if cfg!(target_os = "windows") {
        "zihuan_next.exe"
    } else {
        "zihuan_next"
    };
    let direct = directory.join(filename);
    if direct.is_file() {
        return Some(direct);
    }
    std::fs::read_dir(directory).ok()?.flatten().find_map(|entry| {
        entry
            .file_type()
            .ok()?
            .is_dir()
            .then(|| find_executable(&entry.path()))
            .flatten()
    })
}

pub async fn set_running(component: &ComponentRecord, enabled: bool) -> Result<(), String> {
    let directory = crate::config::root().join("components").join(&component.id);
    let runtime: NativeRuntime = crate::config::read_yaml(&directory.join("runtime.yaml"))?;
    if !runtime.executable.is_file() {
        return Err("紫幻可执行文件不存在".into());
    }
    if enabled {
        if crate::native::running_pid(&directory, &runtime.executable)?.is_some() {
            return Ok(());
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(directory.join("runtime.log"))
            .map_err(|error| error.to_string())?;
        let child = tokio::process::Command::new(&runtime.executable)
            .args(&runtime.args)
            .envs(&runtime.environment)
            .current_dir(runtime.executable.parent().ok_or("可执行文件路径无效")?)
            .stdin(std::process::Stdio::null())
            .stdout(log.try_clone().map_err(|error| error.to_string())?)
            .stderr(log)
            .spawn()
            .map_err(|error| error.to_string())?;
        let pid = child.id().ok_or("无法获取紫幻进程 ID")?;
        tokio::fs::write(directory.join("runtime.pid"), pid.to_string())
            .await
            .map_err(|error| error.to_string())?;
        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
        if crate::native::running_pid(&directory, &runtime.executable)?.is_none() {
            return Err(format!(
                "紫幻启动后退出，请查看 {}",
                directory.join("runtime.log").display()
            ));
        }
    } else {
        crate::native::stop_process(&directory, &runtime.executable).await?;
    }
    Ok(())
}

pub async fn uninstall(component: &ComponentRecord) -> Result<(), String> {
    if crate::config::root()
        .join("components")
        .join(&component.id)
        .join("runtime.yaml")
        .exists()
    {
        set_running(component, false).await?;
    }
    let root = crate::config::root();
    let component_dir = root.join("components").join(&component.id);
    let metadata = &component.extra_install_metadata;
    let install_dir = metadata
        .get("install_dir")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .filter(|path| !is_same_or_ancestor(path, &root))
        .unwrap_or_else(|| component_dir.join("release"));
    let files = metadata.get("installed_files").and_then(Value::as_array).map(|values| {
        values
            .iter()
            .filter_map(Value::as_str)
            .map(ToOwned::to_owned)
            .collect::<Vec<_>>()
    });
    match files {
        Some(files) => remove_recorded_files(&install_dir, &files),
        None if install_dir == component_dir.join("release") && install_dir.exists() => {
            tokio::fs::remove_dir_all(&install_dir)
                .await
                .map_err(|error| error.to_string())?;
        }
        None => {}
    }
    Ok(())
}
