//! 插件清单：由插件 DLL 导出，或由同目录 `<dll 名>.json` 覆盖。

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;
use wacisland_plugin_api::{capability, slot};

use crate::logger;

fn default_true() -> bool {
    true
}

fn default_step() -> f64 {
    1.0
}

fn default_min() -> f64 {
    0.0
}

fn default_max() -> f64 {
    100.0
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct PluginManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub capabilities: Vec<String>,
    pub ui: UiSpec,
    pub settings: Vec<SettingSpec>,
    /// 详情页专属配置：显示在该插件设置页的「详情页」分区，由插件自行声明。
    pub detail_settings: Vec<SettingSpec>,
    /// 宿主最低版本要求，形如 `0.5.0`。
    pub min_host: Option<String>,
    /// 缺省启用状态。
    pub enabled: bool,
    /// 是否在运行时监听 DLL 变更并自动重载。
    pub hot_reload: bool,
}

impl Default for PluginManifest {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            version: "0.0.0".into(),
            author: String::new(),
            description: String::new(),
            capabilities: Vec::new(),
            ui: UiSpec::default(),
            settings: Vec::new(),
            detail_settings: Vec::new(),
            min_host: None,
            enabled: true,
            hot_reload: true,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UiSpec {
    pub slots: Vec<String>,
    /// 同槽位竞争优先级。
    pub priority: i32,
    /// 是否在展开态接管整块面板。
    pub exclusive: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SettingSpec {
    Toggle {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        default: bool,
    },
    Slider {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default = "default_min")]
        min: f64,
        #[serde(default = "default_max")]
        max: f64,
        #[serde(default = "default_step")]
        step: f64,
        #[serde(default)]
        unit: String,
        #[serde(default)]
        default: f64,
    },
    Dropdown {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        #[serde(default)]
        options: Vec<SelectOption>,
        #[serde(default)]
        default: String,
    },
    Button {
        key: String,
        label: String,
        #[serde(default)]
        description: String,
        /// 按钮语义：`primary` 使用强调色。
        #[serde(default)]
        style: String,
    },
    Label {
        #[serde(default)]
        text: String,
    },
}

impl SettingSpec {
    pub fn key(&self) -> Option<&str> {
        match self {
            Self::Toggle { key, .. }
            | Self::Slider { key, .. }
            | Self::Dropdown { key, .. }
            | Self::Button { key, .. } => Some(key),
            Self::Label { .. } => None,
        }
    }

    pub fn default_value(&self) -> Option<serde_json::Value> {
        Some(match self {
            Self::Toggle { default, .. } => serde_json::Value::Bool(*default),
            Self::Slider { default, .. } => serde_json::json!(*default),
            Self::Dropdown { default, .. } => serde_json::Value::String(default.clone()),
            Self::Button { .. } | Self::Label { .. } => return None,
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum SelectOption {
    Plain(String),
    Detailed { value: String, label: String },
}

impl SelectOption {
    pub fn value(&self) -> &str {
        match self {
            Self::Plain(v) => v,
            Self::Detailed { value, .. } => value,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Self::Plain(v) => v,
            Self::Detailed { label, .. } => label,
        }
    }
}

impl PluginManifest {
    /// 解析并校验清单。`fallback_id` 用于清单缺 id 时以 DLL 文件名兜底。
    pub fn parse(text: &str, fallback_id: &str) -> Option<Self> {
        let parsed: Self = match serde_json::from_str(text) {
            Ok(v) => v,
            Err(err) => {
                logger::warn("PLUGIN", &format!("Manifest parse failed: {}", err));
                return None;
            }
        };
        let mut manifest = parsed;
        if manifest.id.trim().is_empty() {
            manifest.id = fallback_id.to_string();
        }
        if !is_valid_id(&manifest.id) {
            logger::warn(
                "PLUGIN",
                &format!("Rejected plugin id '{}': use [a-z0-9._-]", manifest.id),
            );
            return None;
        }
        if manifest.name.trim().is_empty() {
            manifest.name = manifest.id.clone();
        }
        Some(manifest)
    }

    pub fn capability_bits(&self) -> u64 {
        let mut bits = 0u64;
        for name in &self.capabilities {
            match capability::from_name(name.trim()) {
                Some(bit) => bits |= bit,
                None => logger::warn(
                    "PLUGIN",
                    &format!("Plugin '{}' declares unknown capability '{}'", self.id, name),
                ),
            }
        }
        bits
    }

    pub fn slot_ids(&self) -> Vec<u32> {
        let mut out = Vec::new();
        for name in &self.ui.slots {
            match slot::from_name(name.trim()) {
                Some(id) => {
                    if !out.contains(&id) {
                        out.push(id);
                    }
                }
                None => logger::warn(
                    "PLUGIN",
                    &format!("Plugin '{}' declares unknown slot '{}'", self.id, name),
                ),
            }
        }
        if out.is_empty() && self.ui.exclusive {
            out.push(slot::FULL);
        }
        out
    }

    /// 设置项默认值集合。
    pub fn default_settings(&self) -> BTreeMap<String, serde_json::Value> {
        let mut map = BTreeMap::new();
        for spec in &self.settings {
            if let (Some(key), Some(value)) = (spec.key(), spec.default_value()) {
                map.insert(key.to_string(), value);
            }
        }
        map
    }
}

pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '.' || c == '-' || c == '_')
}

/// `0.5.0` 形式的最小版本比较，只比较前三段数字。
pub fn host_meets(min: &str) -> bool {
    fn parts(v: &str) -> (u32, u32, u32) {
        let mut it = v.trim().split('.').map(|p| {
            p.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u32>()
                .unwrap_or(0)
        });
        (
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
            it.next().unwrap_or(0),
        )
    }
    let host = parts(env!("CARGO_PKG_VERSION"));
    let need = parts(min);
    host >= need
}

/// 插件配置落盘目录：`plugins/<id>/`。
pub fn plugin_data_dir(root: &Path, id: &str) -> std::path::PathBuf {
    root.join(id)
}
