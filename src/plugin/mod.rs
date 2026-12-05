//! 插件子系统入口：管理器、调度、事件派发与熔断。
//!
//! 借用约定：调用插件前先从管理器取出 `PluginVTable`（`Copy`）并释放借用，
//! 这样插件回调内部可以自由访问 `host::RT`，不会触发 `RefCell` 重入。

pub mod draw;
pub mod host;
pub mod loader;
pub mod manifest;
pub mod render;
pub mod settings;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::Instant;

pub use wacisland_plugin_api::{event, slot};
use wacisland_plugin_api::{
    event as plugin_event, status, BorrowedStr, PluginVTable, SlotLayout, ThemeInfo,
};

use crate::logger;
use crate::lyrics::LyricTrack;
use crate::smtc::MediaSnapshot;
use host::HostAction;
use loader::Plugin;
use manifest::{PluginManifest, SettingSpec};

/// 连续失败达到该次数即自动禁用，避免异常插件拖慢每帧路径。
const FAILURE_LIMIT: u32 = 3;

pub struct Manager {
    pub plugins: Vec<Plugin>,
    pub root: PathBuf,
    staging_seq: u64,
    pub last_scan: Instant,
    pub images_dirty: bool,
}

thread_local! {
    static MANAGER: RefCell<Option<Manager>> = const { RefCell::new(None) };
}

/// 插件运行信息快照，供设置界面渲染，避免长期借用管理器。
#[derive(Debug, Clone)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub enabled: bool,
    pub loaded: bool,
    pub slots: Vec<u32>,
    pub settings: Vec<SettingSpec>,
    pub detail_settings: Vec<SettingSpec>,
    pub source: PathBuf,
    pub error: Option<String>,
    pub failures: u32,
}

pub struct CallCtx<'a> {
    pub media: &'a MediaSnapshot,
    pub lyric: Option<&'a LyricTrack>,
    pub lyric_offset: f32,
    pub spectrum: [f32; 5],
    pub theme: ThemeInfo,
    pub dpi: f32,
    pub expanded: bool,
    pub visible: bool,
    pub performance: bool,
}

pub fn init(root: PathBuf) {
    let plugins = load_all(&root);
    MANAGER.with(|m| {
        *m.borrow_mut() = Some(Manager {
            plugins,
            root,
            staging_seq: 0,
            last_scan: Instant::now(),
            images_dirty: false,
        });
    });
}

fn load_all(root: &PathBuf) -> Vec<Plugin> {
    let sources = loader::discover(root);
    if sources.is_empty() {
        logger::info("PLUGIN", &format!("No plugins found in {:?}", root));
        return Vec::new();
    }
    let mut seq = 0u64;
    let mut out = Vec::new();
    for source in sources {
        match loader::load(&source, &mut seq) {
            Ok(plugin) => out.push(plugin),
            Err(err) => logger::error(
                "PLUGIN",
                &format!("Failed to load {:?}: {}", source.file_name(), err),
            ),
        }
    }
    logger::info(
        "PLUGIN",
        &format!("{} plugin(s) discovered in {:?}", out.len(), root),
    );
    out
}

fn with_manager<R>(f: impl FnOnce(&mut Manager) -> R) -> Option<R> {
    MANAGER.with(|m| m.borrow_mut().as_mut().map(f))
}

/// 插件是否声明了某个槽位。信息栏点击时用它决定是否进插件详情页。
pub fn declares_slot(idx: usize, id: u32) -> bool {
    with_manager(|mgr| {
        mgr.plugins
            .get(idx)
            .map(|p| p.slots.contains(&id) && p.initialized)
            .unwrap_or(false)
    })
    .unwrap_or(false)
}

pub fn is_ready() -> bool {
    MANAGER.with(|m| m.borrow().is_some())
}

pub fn infos() -> Vec<PluginInfo> {
    MANAGER.with(|m| {
        m.borrow()
            .as_ref()
            .map(|mgr| {
                mgr.plugins
                    .iter()
                    .map(|p| PluginInfo {
                        id: p.manifest.id.clone(),
                        name: p.manifest.name.clone(),
                        version: p.manifest.version.clone(),
                        author: p.manifest.author.clone(),
                        description: p.manifest.description.clone(),
                        enabled: p.initialized,
                        loaded: p.is_loaded(),
                        slots: p.slots.clone(),
                        settings: p.manifest.settings.clone(),
                        detail_settings: p.manifest.detail_settings.clone(),
                        source: p.source.clone(),
                        error: p.last_error.clone(),
                        failures: p.failures,
                    })
                    .collect()
            })
            .unwrap_or_default()
    })
}

pub fn plugin_ids() -> Vec<String> {
    MANAGER.with(|m| {
        m.borrow()
            .as_ref()
            .map(|mgr| mgr.plugins.iter().map(|p| p.manifest.id.clone()).collect())
            .unwrap_or_default()
    })
}

pub fn manifest_of(id: &str) -> Option<PluginManifest> {
    with_manager(|mgr| {
        mgr.plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .map(|p| p.manifest.clone())
    })
    .flatten()
}

fn index_of(mgr: &Manager, id: &str) -> Option<usize> {
    mgr.plugins.iter().position(|p| p.manifest.id == id)
}

fn vtable_of(mgr: &Manager, idx: usize) -> Option<PluginVTable> {
    mgr.plugins.get(idx).filter(|p| p.is_loaded()).map(|p| p.vtable)
}

/// 初始化所有应当启用的插件。`enabled` 为配置中的启用表。
pub fn start_enabled(enabled: &BTreeMap<String, bool>) {
    let count = with_manager(|mgr| mgr.plugins.len()).unwrap_or(0);
    for idx in 0..count {
        let (id, default_on) = match with_manager(|mgr| {
            mgr.plugins
                .get(idx)
                .map(|p| (p.manifest.id.clone(), p.enabled_default))
        })
        .flatten()
        {
            Some(v) => v,
            None => continue,
        };
        let on = enabled.get(&id).copied().unwrap_or(default_on);
        if on {
            let _ = set_enabled(&id, true);
        }
    }
}

/// 启用 / 禁用插件。禁用会卸载 DLL 并释放其占用的资源。
pub fn set_enabled(id: &str, on: bool) -> bool {
    let idx = match with_manager(|mgr| index_of(mgr, id)).flatten() {
        Some(i) => i,
        None => return false,
    };
    if on {
        ensure_loaded(idx)
    } else {
        unload(idx);
        true
    }
}

fn ensure_loaded(idx: usize) -> bool {
    let state = with_manager(|mgr| {
        mgr.plugins
            .get(idx)
            .map(|p| (p.is_loaded(), p.initialized, p.vtable, p.source.clone()))
    })
    .flatten();
    let Some((loaded, initialized, existing_vt, source)) = state else {
        return false;
    };

    // 已加载但尚未初始化（启动扫描后首次启用）。
    if loaded && !initialized {
        prepare_basic(idx);
        let ok = unsafe { (existing_vt.init)(host::api_ptr()) } == status::OK;
        drain_images();
        if ok {
            with_manager(|mgr| {
                if let Some(p) = mgr.plugins.get_mut(idx) {
                    p.initialized = true;
                    p.clear_failure();
                }
            });
            dispatch(plugin_event::ENABLED, "{}", Some(idx));
            return true;
        }
        with_manager(|mgr| {
            if let Some(p) = mgr.plugins.get_mut(idx) {
                p.fail("init returned failure");
            }
        });
        return false;
    }

    if loaded && initialized {
        return true;
    }

    let mut seq = with_manager(|mgr| {
        mgr.staging_seq += 1;
        mgr.staging_seq
    })
    .unwrap_or(0);
    let mut loaded = match loader::load(&source, &mut seq) {
        Ok(p) => p,
        Err(err) => {
            with_manager(|mgr| {
                if let Some(p) = mgr.plugins.get_mut(idx) {
                    p.fail(format!("enable failed: {err}"));
                }
                mgr.staging_seq = seq;
            });
            return false;
        }
    };

    let vt = loaded.vtable;
    let loaded_from = loaded.loaded_from.clone();
    let library = loaded.take_library();
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            p.vtable = vt;
            p.loaded_from = loaded_from;
            p.library = library;
            p.initialized = false;
            p.clear_failure();
        }
        mgr.staging_seq = seq;
    });

    prepare_basic(idx);
    let api = host::api_ptr();
    let ok = unsafe { (vt.init)(api) } == status::OK;
    drain_images();
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            if ok {
                p.initialized = true;
            } else {
                p.fail("init returned failure");
            }
        }
    });
    if ok {
        dispatch(plugin_event::ENABLED, "{}", Some(idx));
    }
    ok
}

fn unload(idx: usize) {
    let vt = with_manager(|mgr| vtable_of(mgr, idx)).flatten();
    if let Some(vt) = vt {
        let initialized = with_manager(|mgr| mgr.plugins.get(idx).is_some_and(|p| p.initialized))
            .unwrap_or(false);
        if initialized {
            unsafe { (vt.shutdown)() };
        }
    }
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            p.initialized = false;
            p.library = None;
        }
        mgr.images_dirty = true;
    });
    drain_images();
}

/// 卸载并重新加载，保留插件状态（state_export / state_import）。
pub fn reload(id: &str) -> bool {
    let idx = match with_manager(|mgr| index_of(mgr, id)).flatten() {
        Some(i) => i,
        None => return false,
    };
    let (vt, initialized, source, mut seq) = match with_manager(|mgr| {
        let p = mgr.plugins.get(idx)?;
        Some((p.vtable, p.initialized, p.source.clone()))
    })
    .flatten()
    {
        Some((vt, initialized, source)) => {
            let seq = with_manager(|mgr| {
                mgr.staging_seq += 1;
                mgr.staging_seq
            })
            .unwrap_or(0);
            (vt, initialized, source, seq)
        }
        None => return false,
    };

    let mut state = String::new();
    if initialized {
        state = export_state(&vt);
        unsafe { (vt.shutdown)() };
    }
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            p.initialized = false;
            p.library = None;
        }
    });
    drain_images();

    let mut loaded = match loader::load(&source, &mut seq) {
        Ok(p) => p,
        Err(err) => {
            with_manager(|mgr| {
                if let Some(p) = mgr.plugins.get_mut(idx) {
                    p.fail(format!("reload failed: {err}"));
                }
                mgr.staging_seq = seq;
            });
            logger::error("PLUGIN", &format!("[{}] reload failed: {}", id, err));
            return false;
        }
    };
    let new_vt = loaded.vtable;
    let loaded_from = loaded.loaded_from.clone();
    let library = loaded.take_library();
    let new_manifest = loaded.manifest.clone();
    let new_caps = loaded.capabilities;
    let new_slots = loaded.slots.clone();
    let new_modified = std::fs::metadata(&source).and_then(|m| m.modified()).ok();
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            p.vtable = new_vt;
            p.loaded_from = loaded_from;
            p.library = library;
            p.initialized = false;
            p.manifest = new_manifest;
            p.capabilities = new_caps;
            p.slots = new_slots;
            p.last_modified = new_modified;
        }
        mgr.staging_seq = seq;
    });

    prepare_basic(idx);
    let ok = unsafe { (new_vt.init)(host::api_ptr()) } == status::OK;
    drain_images();
    if ok {
        unsafe { (new_vt.state_import)(BorrowedStr::new(&state)) };
    }
    with_manager(|mgr| {
        if let Some(p) = mgr.plugins.get_mut(idx) {
            p.initialized = ok;
            if !ok {
                p.fail("init after reload returned failure");
            }
        }
    });
    logger::info("PLUGIN", &format!("[{}] hot reload {}", id, if ok { "ok" } else { "failed" }));
    ok
}

fn export_state(vt: &PluginVTable) -> String {
    let needed = unsafe { (vt.state_export)(std::ptr::null_mut(), 0) };
    if needed <= 0 || needed > 1 << 20 {
        return String::new();
    }
    let mut buf = vec![0u8; needed as usize];
    let written = unsafe { (vt.state_export)(buf.as_mut_ptr(), buf.len()) };
    if written <= 0 {
        return String::new();
    }
    String::from_utf8_lossy(&buf[..written as usize]).into_owned()
}

/// 检测源 DLL 的变更并自动重载。由宿主按固定间隔调用。
pub fn poll_hot_reload() {
    let changed: Vec<String> = with_manager(|mgr| {
        let mut out = Vec::new();
        for p in mgr.plugins.iter_mut() {
            if !p.manifest.hot_reload || !p.is_loaded() {
                continue;
            }
            let current = std::fs::metadata(&p.source).and_then(|m| m.modified()).ok();
            let Some(current) = current else { continue };
            if p.last_modified != Some(current) {
                // 先记录时间戳，reload 期间不会重复触发同一变更。
                p.last_modified = Some(current);
                out.push(p.manifest.id.clone());
            }
        }
        out
    })
    .unwrap_or_default();

    for id in changed {
        logger::info("PLUGIN", &format!("[{}] source changed, reloading", id));
        reload(&id);
    }
}

/// 记录一次回调异常；达到阈值自动禁用。
fn record_failure(idx: usize, reason: &str) {
    let disabled = with_manager(|mgr| {
        let Some(p) = mgr.plugins.get_mut(idx) else {
            return false;
        };
        p.fail(reason);
        if p.failures >= FAILURE_LIMIT {
            p.enabled_default = false;
            p.last_error = Some(format!("auto-disabled after {FAILURE_LIMIT} failures: {reason}"));
            return true;
        }
        false
    })
    .unwrap_or(false);
    if disabled {
        unload(idx);
        logger::error(
            "PLUGIN",
            &format!("plugin #{idx} auto-disabled; reload host to retry"),
        );
    }
}

fn prepare_basic(idx: usize) {
    let info = with_manager(|mgr| {
        mgr.plugins.get(idx).map(|p| {
            (
                p.capabilities,
                p.manifest.id.clone(),
                p.data_dir.clone(),
                mgr_settings(mgr, &p.manifest),
            )
        })
    })
    .flatten();
    if let Some((caps, id, dir, settings)) = info {
        host::with_rt_mut(|rt| {
            rt.caps = caps;
            rt.plugin_id = id;
            rt.data_dir = dir;
            rt.settings = settings;
        });
    }
}

fn prepare(idx: usize, ctx: &CallCtx) {
    let (caps, id, dir, settings) = with_manager(|mgr| {
        mgr.plugins.get(idx).map(|p| {
            (
                p.capabilities,
                p.manifest.id.clone(),
                p.data_dir.clone(),
                mgr_settings(mgr, &p.manifest),
            )
        })
    })
    .flatten()
    .unwrap_or((0, String::new(), PathBuf::new(), BTreeMap::new()));

    host::with_rt_mut(|rt| {
        rt.caps = caps;
        rt.plugin_id = id;
        rt.data_dir = dir;
        rt.settings = settings;
        rt.media = std::sync::Arc::new(ctx.media.clone());
        rt.spectrum = ctx.spectrum;
        rt.theme = ctx.theme;
        rt.dpi = ctx.dpi;
        rt.expanded = ctx.expanded;
        rt.visible = ctx.visible;
        rt.performance_mode = ctx.performance;
        host::apply_lyric(rt, ctx.lyric, ctx.media, ctx.lyric_offset);
    });
}

/// 设置值权威副本存放在管理器内，与配置文件同步。
fn mgr_settings(_mgr: &Manager, manifest: &PluginManifest) -> BTreeMap<String, serde_json::Value> {
    SETTINGS.with(|s| {
        let mut map = manifest.default_settings();
        if let Some(saved) = s.borrow().get(&manifest.id) {
            for (k, v) in saved {
                map.insert(k.clone(), v.clone());
            }
        }
        map
    })
}

thread_local! {
    static SETTINGS: RefCell<BTreeMap<String, BTreeMap<String, serde_json::Value>>> =
        const { RefCell::new(BTreeMap::new()) };
}

pub fn load_settings(all: BTreeMap<String, BTreeMap<String, serde_json::Value>>) {
    SETTINGS.with(|s| *s.borrow_mut() = all);
}

pub fn settings_for(id: &str) -> BTreeMap<String, serde_json::Value> {
    SETTINGS.with(|s| s.borrow().get(id).cloned().unwrap_or_default())
}

pub fn settings_all() -> BTreeMap<String, BTreeMap<String, serde_json::Value>> {
    SETTINGS.with(|s| s.borrow().clone())
}

fn store_settings(id: &str, values: BTreeMap<String, serde_json::Value>) {
    SETTINGS.with(|s| {
        s.borrow_mut().insert(id.to_string(), values);
    });
}

/// 消费回调期间产生的副作用。
pub fn drain_actions() -> Vec<(String, HostAction)> {
    let id = host::with_rt(|rt| rt.plugin_id.clone());
    host::take_actions()
        .into_iter()
        .map(|a| (id.clone(), a))
        .collect()
}

pub fn drain_images() {
    let pending = host::take_images();
    if pending.is_empty() {
        return;
    }
    IMAGE_QUEUE.with(|q| {
        for (id, image) in pending {
            q.borrow_mut().insert(id, image);
        }
    });
    with_manager(|mgr| mgr.images_dirty = true);
}

thread_local! {
    static IMAGE_QUEUE: RefCell<BTreeMap<u32, host::PendingImage>> = const { RefCell::new(BTreeMap::new()) };
}

pub fn take_pending_images() -> Vec<(u32, host::PendingImage)> {
    IMAGE_QUEUE.with(|q| std::mem::take(&mut *q.borrow_mut()).into_iter().collect())
}

// ---------------------------------------------------------------------------
// 槽位调度
// ---------------------------------------------------------------------------

/// 槽位仲裁结果。
pub struct SlotClaim {
    pub idx: usize,
    pub layout: SlotLayout,
}

/// 选中接管某槽位的插件，返回其布局请求。
pub fn claim_slot(id: u32, ctx: &CallCtx, avail_w: f32, avail_h: f32) -> Option<SlotClaim> {
    let count = with_manager(|mgr| mgr.plugins.len()).unwrap_or(0);
    let mut best: Option<SlotClaim> = None;
    for idx in 0..count {
        let (vt, handles, priority, enabled) = match with_manager(|mgr| {
            mgr.plugins.get(idx).map(|p| {
                (
                    p.vtable,
                    p.slots.contains(&id),
                    p.manifest.ui.priority,
                    p.initialized,
                )
            })
        })
        .flatten()
        {
            Some(v) => v,
            None => continue,
        };
        if !handles || !enabled {
            continue;
        }
        prepare(idx, ctx);
        let mut layout = SlotLayout::default();
        let claimed = unsafe { (vt.slot_layout)(id, avail_w, avail_h, &mut layout) };
        drain_images();
        if claimed != 1 {
            continue;
        }
        if layout.priority == 0 {
            layout.priority = priority;
        }
        let better = best
            .as_ref()
            .is_none_or(|b| layout.priority > b.layout.priority);
        if better {
            best = Some(SlotClaim { idx, layout });
        }
    }
    best
}

/// 针对指定插件请求某个槽位的布局。信息栏按插件 id 定位时必须用这个，
/// 否则所有插件段都会拿到同一个（最高优先级）插件的 layout。
pub fn claim_slot_of(
    idx: usize,
    id: u32,
    ctx: &CallCtx,
    avail_w: f32,
    avail_h: f32,
) -> Option<SlotClaim> {
    let (vt, handles, priority, enabled) = with_manager(|mgr| {
        mgr.plugins.get(idx).map(|p| {
            (
                p.vtable,
                p.slots.contains(&id),
                p.manifest.ui.priority,
                p.initialized,
            )
        })
    })
    .flatten()?;
    if !handles || !enabled {
        return None;
    }
    prepare(idx, ctx);
    let mut layout = SlotLayout::default();
    let claimed = unsafe { (vt.slot_layout)(id, avail_w, avail_h, &mut layout) };
    drain_images();
    if claimed != 1 {
        return None;
    }
    if layout.priority == 0 {
        layout.priority = priority;
    }
    Some(SlotClaim { idx, layout })
}

/// 插件在管理器中的下标。
pub fn plugin_index(id: &str) -> Option<usize> {
    with_manager(|mgr| index_of(mgr, id)).flatten()
}

/// 在给定矩形内绘制槽位内容。
pub fn paint_slot(
    idx: usize,
    slot_id: u32,
    draw: *const wacisland_plugin_api::DrawApi,
    theme: &ThemeInfo,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> bool {
    let vt = match with_manager(|mgr| vtable_of(mgr, idx)).flatten() {
        Some(v) => v,
        None => return false,
    };
    let painted = unsafe {
        (vt.slot_paint)(slot_id, draw, theme as *const ThemeInfo, x, y, w, h)
    };
    drain_images();
    painted == 1
}

/// 槽位命中测试，返回动作 id。
pub fn hit_slot(idx: usize, slot_id: u32, x: f32, y: f32) -> u32 {
    let vt = match with_manager(|mgr| vtable_of(mgr, idx)).flatten() {
        Some(v) => v,
        None => return 0,
    };
    unsafe { (vt.slot_hit)(slot_id, x, y) }
}

pub fn run_action(idx: usize, action: u32) {
    let vt = match with_manager(|mgr| vtable_of(mgr, idx)).flatten() {
        Some(v) => v,
        None => return,
    };
    if unsafe { (vt.action)(action) } != status::OK {
        record_failure(idx, "action returned failure");
    }
}

/// 派发事件给所有已启用插件。`target` 为 None 时广播。
pub fn dispatch(kind: u32, payload: &str, target: Option<usize>) {
    let count = with_manager(|mgr| mgr.plugins.len()).unwrap_or(0);
    for idx in 0..count {
        if target.is_some_and(|t| t != idx) {
            continue;
        }
        let (vt, enabled, id) = match with_manager(|mgr| {
            mgr.plugins
                .get(idx)
                .map(|p| (p.vtable, p.initialized, p.manifest.id.clone()))
        })
        .flatten()
        {
            Some(v) => v,
            None => continue,
        };
        if !enabled {
            continue;
        }
        host::with_rt_mut(|rt| rt.plugin_id = id.clone());
        unsafe { (vt.event)(kind, BorrowedStr::new(payload)) };
        drain_images();
    }
}

/// 逻辑心跳，宿主每 100ms 调用。
pub fn tick(dt_secs: f32) {
    let count = with_manager(|mgr| mgr.plugins.len()).unwrap_or(0);
    for idx in 0..count {
        let (vt, enabled, id) = match with_manager(|mgr| {
            mgr.plugins
                .get(idx)
                .map(|p| (p.vtable, p.initialized, p.manifest.id.clone()))
        })
        .flatten()
        {
            Some(v) => v,
            None => continue,
        };
        if !enabled {
            continue;
        }
        host::with_rt_mut(|rt| rt.plugin_id = id.clone());
        if unsafe { (vt.tick)(dt_secs) } != status::OK {
            record_failure(idx, "tick returned failure");
        }
        drain_images();
    }
}

/// 设置页修改某项后转发给插件，并更新权威副本。
pub fn set_plugin_setting(id: &str, key: &str, value: serde_json::Value) {
    let idx = match with_manager(|mgr| index_of(mgr, id)).flatten() {
        Some(i) => i,
        None => return,
    };
    SETTINGS.with(|s| {
        s.borrow_mut()
            .entry(id.to_string())
            .or_default()
            .insert(key.to_string(), value.clone());
    });
    let vt = with_manager(|mgr| vtable_of(mgr, idx)).flatten();
    if let Some(vt) = vt {
        let text = value.to_string();
        unsafe { (vt.settings_set)(BorrowedStr::new(key), BorrowedStr::new(&text)) };
    }
    dispatch(
        plugin_event::CONFIG_CHANGED,
        &format!("{{\"key\":{}}}", serde_json::to_string(key).unwrap_or_default()),
        None,
    );
}

/// 插件通过 `config_set` 写入后，把内存副本落回配置。
pub fn flush_settings(id: &str, values: BTreeMap<String, serde_json::Value>) {
    let manifest = manifest_of(id);
    let Some(manifest) = manifest else { return };
    let mut filtered = BTreeMap::new();
    for spec in &manifest.settings {
        if let Some(key) = spec.key() {
            if let Some(v) = values.get(key) {
                filtered.insert(key.to_string(), v.clone());
            }
        }
    }
    if !filtered.is_empty() {
        store_settings(id, filtered);
    }
}

pub fn set_theme_ctx(theme: ThemeInfo, dpi: f32) {
    host::with_rt_mut(|rt| {
        rt.theme = theme;
        rt.dpi = dpi;
    });
}

pub fn slot_ids_for(id: &str) -> Vec<u32> {
    with_manager(|mgr| {
        mgr.plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .map(|p| p.slots.clone())
            .unwrap_or_default()
    })
    .unwrap_or_default()
}

pub fn has_slot(slot_id: u32) -> bool {
    with_manager(|mgr| {
        mgr.plugins
            .iter()
            .any(|p| p.initialized && p.slots.contains(&slot_id))
    })
    .unwrap_or(false)
}

pub fn plugin_dir_of(id: &str) -> Option<PathBuf> {
    with_manager(|mgr| {
        mgr.plugins
            .iter()
            .find(|p| p.manifest.id == id)
            .map(|p| p.data_dir.clone())
    })
    .flatten()
}

pub fn any_image_pending() -> bool {
    with_manager(|mgr| mgr.images_dirty).unwrap_or(false)
}

pub fn clear_image_flag() {
    with_manager(|mgr| mgr.images_dirty = false);
}

/// 退出前显式卸载全部插件：此时主线程 TLS 仍然有效，插件在 shutdown 中的
/// 回调和日志都能安全执行。
pub fn shutdown_all() {
    let count = with_manager(|mgr| mgr.plugins.len()).unwrap_or(0);
    for idx in 0..count {
        unload(idx);
    }
    render::release();
    MANAGER.with(|m| {
        *m.borrow_mut() = None;
    });
    logger::info("PLUGIN", "all plugins shut down");
}

pub fn ensure_active() -> bool {
    is_ready()
}

pub fn all_settings_as_config() -> BTreeMap<String, BTreeMap<String, serde_json::Value>> {
    settings_all()
}

pub fn collect_enabled() -> BTreeMap<String, bool> {
    with_manager(|mgr| {
        mgr.plugins
            .iter()
            .map(|p| (p.manifest.id.clone(), p.initialized))
            .collect()
    })
    .unwrap_or_default()
}

pub fn images_by_plugin() -> HashMap<u32, String> {
    IMAGE_QUEUE.with(|q| {
        q.borrow()
            .iter()
            .map(|(id, img)| (*id, img.owner.clone()))
            .collect()
    })
}

/// 供 renderer 判断是否存在完整形态接管插件。
pub fn full_present() -> bool {
    has_slot(slot::FULL)
}
