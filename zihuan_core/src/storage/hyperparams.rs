use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use log::warn;
use serde_json::Value;

use crate::error::Result;
use crate::graph::graph_io::NodeGraphDefinition;

/// Returns the central directory that stores hyperparameter value files.
///
/// Windows : `%APPDATA%\zihuan-next_aibot\hyperparams\`
/// Linux/macOS : `$XDG_CONFIG_HOME/zihuan-next_aibot/hyperparams/` (or `~/.config/…`)
fn hp_data_dir() -> Option<PathBuf> {
    Some(crate::system_config::application_data_dir().join("hyperparams"))
}

fn shared_hyperparam_yaml_path() -> Option<PathBuf> {
    Some(hp_data_dir()?.join("shared_hyperparameters.yaml"))
}

fn load_yaml_map(yaml_path: &Path) -> HashMap<String, Value> {
    let content = match fs::read_to_string(yaml_path) {
        Ok(c) => c,
        Err(_) => return HashMap::new(),
    };

    match serde_yaml::from_str::<HashMap<String, serde_yaml::Value>>(&content) {
        Ok(map) => map
            .into_iter()
            .filter_map(|(k, v)| yaml_to_json_value(v).map(|jv| (k, jv)))
            .collect(),
        Err(e) => {
            warn!("[HyperParamStore] Failed to parse {}: {}", yaml_path.display(), e);
            HashMap::new()
        }
    }
}

fn save_yaml_map(yaml_path: &Path, values: &HashMap<String, Value>) -> Result<()> {
    if let Some(parent) = yaml_path.parent() {
        fs::create_dir_all(parent)?;
    }

    let yaml_map: HashMap<String, serde_yaml::Value> = values
        .iter()
        .filter_map(|(k, v)| json_to_yaml_value(v).map(|yv| (k.clone(), yv)))
        .collect();

    let content = serde_yaml::to_string(&yaml_map)
        .map_err(|e| crate::string_error!("yaml serialize error: {e}"))?;
    fs::write(yaml_path, content)?;
    Ok(())
}

fn global_store_key(group: &str, name: &str) -> String {
    format!("{group}::{name}")
}

fn normalize_group(group: &str) -> String {
    let trimmed = group.trim();
    if trimmed.is_empty() {
        "default".to_string()
    } else {
        trimmed.to_string()
    }
}

/// Load hyperparameter values for the current graph from the global shared YAML store.
///
pub fn load_hyperparameter_values(
    _graph_path: &Path,
    graph: &NodeGraphDefinition,
) -> HashMap<String, Value> {
    let shared_path = match shared_hyperparam_yaml_path() {
        Some(p) => p,
        None => return HashMap::new(),
    };

    let shared_store = load_yaml_map(&shared_path);

    graph
        .hyperparameters
        .iter()
        .filter_map(|hp| {
            shared_store
                .get(&global_store_key(&normalize_group(&hp.group), &hp.name))
                .cloned()
                .map(|value| (hp.name.clone(), value))
        })
        .collect()
}

/// Persist hyperparameter values for the current graph into the global shared YAML store.
pub fn save_hyperparameter_values(
    _graph_path: &Path,
    graph: &NodeGraphDefinition,
    values: &HashMap<String, Value>,
) -> Result<()> {
    let yaml_path = match shared_hyperparam_yaml_path() {
        Some(p) => p,
        None => return Ok(()), // nowhere to save, silently ok
    };

    let mut shared_store = load_yaml_map(&yaml_path);

    for hp in &graph.hyperparameters {
        let key = global_store_key(&normalize_group(&hp.group), &hp.name);
        if let Some(value) = values.get(&hp.name) {
            shared_store.insert(key, value.clone());
        } else {
            shared_store.remove(&key);
        }
    }

    save_yaml_map(&yaml_path, &shared_store)
}

fn yaml_to_json_value(v: serde_yaml::Value) -> Option<Value> {
    match v {
        serde_yaml::Value::Null => None,
        serde_yaml::Value::Bool(b) => Some(Value::Bool(b)),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(Value::Number(i.into()))
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f).map(Value::Number)
            } else {
                None
            }
        }
        serde_yaml::Value::String(s) => Some(Value::String(s)),
        _ => None, // arrays/maps not supported as hp values
    }
}

fn json_to_yaml_value(v: &Value) -> Option<serde_yaml::Value> {
    match v {
        Value::Bool(b) => Some(serde_yaml::Value::Bool(*b)),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Some(serde_yaml::Value::Number(i.into()))
            } else if let Some(f) = n.as_f64() {
                // serde_yaml accepts f64 directly via From<f64>
                Some(serde_yaml::Value::Number(serde_yaml::Number::from(f)))
            } else {
                None
            }
        }
        Value::String(s) => Some(serde_yaml::Value::String(s.clone())),
        _ => None,
    }
}
