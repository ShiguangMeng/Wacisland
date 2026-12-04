//! 插件设置值的读写与格式化。

use serde_json::Value;
use wacisland_plugin_api::capability;

use crate::plugin::{self, manifest::SettingSpec};

pub fn value(id: &str, spec: &SettingSpec) -> Value {
    let key = spec.key().unwrap_or_default();
    let stored = plugin::settings_for(id);
    if let Some(v) = stored.get(key) {
        return v.clone();
    }
    spec.default_value().unwrap_or(Value::Null)
}

pub fn as_f64(id: &str, spec: &SettingSpec) -> f64 {
    value(id, spec).as_f64().unwrap_or(0.0)
}

pub fn as_bool(id: &str, spec: &SettingSpec) -> bool {
    value(id, spec).as_bool().unwrap_or(false)
}

pub fn as_str(id: &str, spec: &SettingSpec) -> String {
    value(id, spec).as_str().unwrap_or_default().to_string()
}

pub fn update(id: &str, spec: &SettingSpec, value: Value) {
    if let Some(key) = spec.key() {
        plugin::set_plugin_setting(id, key, value);
    }
}

/// 插件是否声明了设置界面能力；未声明则设置页只展示只读信息。
pub fn can_render_settings(id: &str) -> bool {
    plugin::manifest_of(id)
        .map(|m| m.capability_bits() & capability::SETTINGS_UI != 0)
        .unwrap_or(false)
}

pub fn format_number(value: f64, step: f64) -> String {
    if step >= 1.0 {
        format!("{}", value.round() as i64)
    } else if step >= 0.1 {
        format!("{:.1}", value)
    } else {
        format!("{:.2}", value)
    }
}

/// 把滑块值按步长吸附到合法值。
pub fn snap(value: f64, min: f64, max: f64, step: f64) -> f64 {
    let step = if step > 0.0 { step } else { 1.0 };
    let snapped = ((value - min) / step).round() * step + min;
    snapped.clamp(min, max)
}
