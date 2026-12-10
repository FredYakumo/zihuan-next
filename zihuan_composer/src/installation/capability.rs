use serde::Serialize;
use serde_json::Value;

use crate::orchestrator::EnvironmentInfo;

#[derive(Clone, Serialize)]
pub struct InstallMethodOption {
    pub id: &'static str,
    pub label: &'static str,
    pub available: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

pub fn methods_for(kind: &str, environment: &EnvironmentInfo) -> Vec<InstallMethodOption> {
    let docker = docker_method(environment);
    let native = native_method(kind, environment);
    match kind {
        "zihuan" => vec![
            docker,
            native,
            command_method("command_docker", "Docker 安装命令"),
            command_method("command_native", "Native 安装命令"),
        ],
        "sqlite" => vec![InstallMethodOption {
            id: "embedded",
            label: "内嵌数据库",
            available: true,
            reason: None,
        }],
        "wechat_pad" => vec![docker, command_method("command_docker", "Docker 安装命令")],
        _ => vec![
            docker,
            native,
            command_method("command_docker", "Docker 安装命令"),
            command_method("command_native", "Native 安装命令"),
        ],
    }
}

pub fn default_method(methods: &[InstallMethodOption]) -> String {
    methods
        .iter()
        .find(|method| method.available)
        .map(|method| method.id.to_string())
        .unwrap_or_default()
}

pub fn normalize(method: &str) -> &str {
    match method.trim() {
        "binary" => "native",
        "command_binary" => "command_native",
        other => other,
    }
}

pub fn validate_install(
    kind: &str,
    method: &str,
    metadata: &Value,
    environment: &EnvironmentInfo,
) -> Result<String, String> {
    let method = normalize(method);
    if method.is_empty() {
        return Err("当前环境没有可用的安装方式".to_string());
    }
    let methods = methods_for(kind, environment);
    let option = methods
        .iter()
        .find(|option| option.id == method)
        .ok_or_else(|| format!("组件 {kind} 不支持安装方式 {method}"))?;
    if method == "native" && kind == "zihuan" {
        let source = metadata.get("source").and_then(Value::as_str).unwrap_or_default().trim();
        if option.available || !source.is_empty() {
            return Ok(method.to_string());
        }
        return Err(option
            .reason
            .clone()
            .unwrap_or_else(|| "当前环境不支持 Native 安装".to_string()));
    }
    if !option.available {
        return Err(option
            .reason
            .clone()
            .unwrap_or_else(|| format!("当前环境不支持安装方式 {method}")));
    }
    Ok(method.to_string())
}

pub(crate) async fn docker_ready() -> bool {
    crate::installation::check_command("docker", &["compose", "version"]).await
        && crate::installation::check_command("docker", &["info", "--format", "{{.ServerVersion}}"])
            .await
}

fn docker_method(environment: &EnvironmentInfo) -> InstallMethodOption {
    let (available, reason) = if !environment.docker_available {
        (false, Some("未检测到本机 Docker".to_string()))
    } else if !environment.docker_compose_available {
        (false, Some("未检测到 Docker Compose 插件".to_string()))
    } else if !environment.docker_daemon_available {
        (false, Some("本机 Docker 服务未运行".to_string()))
    } else {
        (true, None)
    };
    InstallMethodOption {
        id: "docker",
        label: "Docker",
        available,
        reason,
    }
}

fn native_method(kind: &str, environment: &EnvironmentInfo) -> InstallMethodOption {
    let (available, reason) = match kind {
        "zihuan" => {
            let available = crate::embedded_next_binary().is_some();
            (
                available,
                (!available).then(|| {
                    "此 Composer 构建未包含紫幻本体运行时；请改用 Docker 安装".to_string()
                }),
            )
        }
        "napcat" => (environment.napcat_native_available, environment.napcat_native_reason.clone()),
        _ => (environment.binary_install_available, environment.binary_install_reason.clone()),
    };
    InstallMethodOption {
        id: "native",
        label: "Native",
        available,
        reason,
    }
}

fn command_method(id: &'static str, label: &'static str) -> InstallMethodOption {
    InstallMethodOption { id, label, available: true, reason: None }
}
