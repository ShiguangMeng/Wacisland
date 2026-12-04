//! 插件 DLL 的加载、卸载与热重载。
//!
//! Windows 会锁定已加载的 DLL 文件，因此始终从 `%TEMP%\wacisland-plugins\` 下的
//! 唯一副本加载，源文件保持可覆盖。热重载即「卸载旧副本 → 重新拷贝 → 加载新副本」。

use std::path::{Path, PathBuf};
use std::time::SystemTime;

use libloading::Library;
use wacisland_plugin_api::{
    api_version, version_major, PluginVTable, API_MAJOR, EXPORT_API_VERSION, EXPORT_MANIFEST_LEN,
    EXPORT_MANIFEST_WRITE, EXPORT_VTABLE,
};

use crate::logger;
use crate::plugin::manifest::{host_meets, PluginManifest};

type ApiVersionFn = unsafe extern "C" fn() -> u32;
type VTableFn = unsafe extern "C" fn() -> *const PluginVTable;
type ManifestLenFn = unsafe extern "C" fn() -> usize;
type ManifestWriteFn = unsafe extern "C" fn(*mut u8, usize) -> isize;

pub struct Plugin {
    pub manifest: PluginManifest,
    /// 用户投放的原始 DLL 路径。
    pub source: PathBuf,
    /// 实际被加载的临时副本。
    pub loaded_from: PathBuf,
    pub capabilities: u64,
    pub slots: Vec<u32>,
    /// 清单声明的缺省启用状态；实际启用状态由宿主配置覆盖。
    pub enabled_default: bool,
    pub vtable: PluginVTable,
    pub initialized: bool,
    pub failures: u32,
    pub last_error: Option<String>,
    pub last_modified: Option<SystemTime>,
    pub data_dir: PathBuf,
    pub library: Option<Library>,
}

impl Plugin {
    /// 复制一份可调用的函数表（全为函数指针，`Copy`），
    /// 使调用点不必持有管理器借用，避免回调重入 panic。
    pub fn vtable_copy(&self) -> PluginVTable {
        self.vtable
    }

    pub fn is_loaded(&self) -> bool {
        self.library.is_some()
    }

    /// 取出 DLL 句柄，用于把新加载的插件并入既有记录。
    pub fn take_library(&mut self) -> Option<Library> {
        self.library.take()
    }

    pub fn fail(&mut self, message: impl Into<String>) {
        let message = message.into();
        self.failures = self.failures.saturating_add(1);
        logger::warn(
            "PLUGIN",
            &format!("[{}] {} (failure #{})", self.manifest.id, message, self.failures),
        );
        self.last_error = Some(message);
    }

    pub fn clear_failure(&mut self) {
        self.failures = 0;
        self.last_error = None;
    }
}

impl Drop for Plugin {
    fn drop(&mut self) {
        // 先让插件释放自身资源，再让系统卸载 DLL。
        if self.initialized {
            unsafe { (self.vtable.shutdown)() };
            self.initialized = false;
        }
        self.library = None;
    }
}

fn plugins_root() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .unwrap_or_else(|| PathBuf::from("."))
        .join("plugins")
}

fn staging_dir() -> PathBuf {
    std::env::temp_dir().join("wacisland-plugins")
}

/// 扫描 `plugins/` 下所有 DLL 并返回源路径，按文件名排序。
pub fn discover(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let Ok(entries) = std::fs::read_dir(root) else {
        return out;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"))
        {
            out.push(path);
        }
    }
    out.sort();
    out
}

pub fn default_root() -> PathBuf {
    plugins_root()
}

/// 从 DLL 读取清单。同目录同名 `.json` 优先，便于在不重编插件的情况下调整配置项。
fn read_manifest(lib: &Library, dll: &Path) -> Result<PluginManifest, String> {
    let stem = dll
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "plugin".into());

    let sidecar = dll.with_extension("json");
    if let Ok(text) = std::fs::read_to_string(&sidecar) {
        let clean = text.trim_start_matches('\u{FEFF}');
        if let Some(manifest) = PluginManifest::parse(clean, &stem) {
            logger::info(
                "PLUGIN",
                &format!("Manifest for '{}' loaded from {:?}", manifest.id, sidecar),
            );
            return Ok(manifest);
        }
    }

    unsafe {
        let len_fn = lib
            .get::<ManifestLenFn>(EXPORT_MANIFEST_LEN.as_bytes())
            .map_err(|_| "missing export wacisland_plugin_manifest_len".to_string())?;
        let write_fn = lib
            .get::<ManifestWriteFn>(EXPORT_MANIFEST_WRITE.as_bytes())
            .map_err(|_| "missing export wacisland_plugin_manifest".to_string())?;
        let len = len_fn();
        if len == 0 || len > 1 << 20 {
            return Err("manifest length out of range".into());
        }
        let mut buf = vec![0u8; len];
        let written = write_fn(buf.as_mut_ptr(), buf.len());
        if written <= 0 {
            return Err("manifest export failed".into());
        }
        let text = std::str::from_utf8(&buf[..written as usize])
            .map_err(|_| "manifest is not valid UTF-8".to_string())?;
        PluginManifest::parse(text, &stem).ok_or_else(|| "manifest rejected".to_string())
    }
}

/// 加载单个插件。失败时返回可读原因，调用方记录为禁用状态。
pub fn load(source: &Path, staging_seq: &mut u64) -> Result<Plugin, String> {
    let staging = staging_dir();
    std::fs::create_dir_all(&staging).map_err(|e| format!("staging dir: {e}"))?;
    *staging_seq += 1;
    let stem = source
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "plugin".into());
    let copy_name = format!(
        "{}-{}-{}.dll",
        sanitize(&stem),
        std::process::id(),
        *staging_seq
    );
    let copy = staging.join(copy_name);
    std::fs::copy(source, &copy).map_err(|e| format!("copy to staging: {e}"))?;

    let modified = std::fs::metadata(source).and_then(|m| m.modified()).ok();

    let library = unsafe {
        Library::new(&copy).map_err(|e| {
            let _ = std::fs::remove_file(&copy);
            format!("LoadLibrary failed: {e}")
        })?
    };

    let version = unsafe {
        let f = library
            .get::<ApiVersionFn>(EXPORT_API_VERSION.as_bytes())
            .map_err(|_| {
                "missing foreign symbol wacisland_plugin_api_version (not a Wacisland plugin?)"
                    .to_string()
            })?;
        f()
    };

    if version_major(version) != API_MAJOR {
        return Err(format!(
            "ABI mismatch: plugin reports {}.{}, host requires {}.x",
            version_major(version),
            version & 0xFFFF,
            API_MAJOR
        ));
    }

    let manifest = read_manifest(&library, source)?;

    if let Some(min) = &manifest.min_host {
        if !host_meets(min) {
            return Err(format!(
                "requires host >= {}, current {}",
                min,
                env!("CARGO_PKG_VERSION")
            ));
        }
    }

    let vtable = unsafe {
        let f = library
            .get::<VTableFn>(EXPORT_VTABLE.as_bytes())
            .map_err(|_| "missing export wacisland_plugin_vtable".to_string())?;
        let ptr = f();
        if ptr.is_null() {
            return Err("plugin returned null vtable".into());
        }
        *ptr
    };

    if vtable.version != api_version() {
        logger::warn(
            "PLUGIN",
            &format!(
                "[{}] vtable version {:#x} differs from host {:#x}",
                manifest.id,
                vtable.version,
                api_version()
            ),
        );
    }

    let data_dir = crate::plugin::manifest::plugin_data_dir(&default_root(), &manifest.id);
    let _ = std::fs::create_dir_all(&data_dir);

    logger::info(
        "PLUGIN",
        &format!(
            "Loaded '{}' v{} ({} bytes manifest, {} slots)",
            manifest.id,
            manifest.version,
            manifest.settings.len(),
            manifest.ui.slots.len()
        ),
    );

    Ok(Plugin {
        capabilities: manifest.capability_bits(),
        slots: manifest.slot_ids(),
        enabled_default: manifest.enabled,
        manifest,
        source: source.to_path_buf(),
        loaded_from: copy,
        vtable,
        initialized: false,
        failures: 0,
        last_error: None,
        last_modified: modified,
        data_dir,
        library: Some(library),
    })
}

fn sanitize(name: &str) -> String {
    name.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}
