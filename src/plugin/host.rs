//! Host API 实现：插件只能通过这里访问 Wacisland 的内部状态。
//!
//! 设计约束：
//! - 回调不接收任何裸 `HWND` / COM 指针，只返回纯数据。
//! - 有副作用的调用（媒体控制、展开岛、Toast）进入队列，由主循环在安全点执行，
//!   避免在 `AppState` 被借用期间重入。
//! - 每次回调的上下文放在 `RT` 中，回调内部借用它，调用前不持有该借用。

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

use wacisland_plugin_api::{
    capability, media_cmd, status, BorrowedStr, HostApi, LyricInfo, MediaInfo, ThemeInfo,
};

use crate::logger;
use crate::lyrics::LyricTrack;
use crate::smtc::MediaSnapshot;

/// 插件请求宿主执行的动作，在主循环的安全点消费。
#[derive(Debug)]
pub enum HostAction {
    Media(u32, f64),
    SetExpanded(bool),
    Toast {
        title: String,
        body: String,
    },
    RequestRedraw,
    SaveConfig {
        values: BTreeMap<String, serde_json::Value>,
    },
    /// 插件请求自身重载（开发期便利）。
    ReloadSelf,
}

pub struct PendingImage {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub owner: String,
}

/// 单次插件调用上下文。字段在调用前由宿主填充。
pub struct Runtime {
    pub caps: u64,
    pub plugin_id: String,
    pub data_dir: PathBuf,
    pub media: Arc<MediaSnapshot>,
    pub lyric_active: bool,
    pub lyric_line: String,
    pub lyric_next: String,
    pub lyric_index: u32,
    pub lyric_count: u32,
    pub lyric_progress: f32,
    pub spectrum: [f32; 5],
    pub theme: ThemeInfo,
    pub dpi: f32,
    pub expanded: bool,
    pub visible: bool,
    pub performance_mode: bool,
    pub settings: BTreeMap<String, serde_json::Value>,
    pub actions: Vec<HostAction>,
    pub images: BTreeMap<u32, PendingImage>,
    pub next_image_id: u32,
    pub started: Instant,
    pub media_strings: MediaStrings,
    /// 调用深度，用于熔断判定。
    pub depth: u32,
}

#[derive(Default)]
pub struct MediaStrings {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub app_id: String,
    pub display_app: String,
}

impl Default for Runtime {
    fn default() -> Self {
        Self {
            caps: 0,
            plugin_id: String::new(),
            data_dir: PathBuf::new(),
            media: Arc::new(MediaSnapshot::default()),
            lyric_active: false,
            lyric_line: String::new(),
            lyric_next: String::new(),
            lyric_index: 0,
            lyric_count: 0,
            lyric_progress: 0.0,
            spectrum: [0.0; 5],
            theme: ThemeInfo::default(),
            dpi: 96.0,
            expanded: false,
            visible: true,
            performance_mode: false,
            settings: BTreeMap::new(),
            actions: Vec::new(),
            images: BTreeMap::new(),
            next_image_id: 1,
            started: Instant::now(),
            media_strings: MediaStrings::default(),
            depth: 0,
        }
    }
}

thread_local! {
    static RT: RefCell<Runtime> = RefCell::new(Runtime::default());
}

/// 访问运行时上下文。仅在宿主调用插件（或插件回调）期间借用。
pub fn with_rt<R>(f: impl FnOnce(&Runtime) -> R) -> R {
    RT.with(|rt| f(&rt.borrow()))
}

pub fn with_rt_mut<R>(f: impl FnOnce(&mut Runtime) -> R) -> R {
    RT.with(|rt| f(&mut rt.borrow_mut()))
}

pub fn take_actions() -> Vec<HostAction> {
    with_rt_mut(|rt| std::mem::take(&mut rt.actions))
}

pub fn take_images() -> Vec<(u32, PendingImage)> {
    with_rt_mut(|rt| std::mem::take(&mut rt.images).into_iter().collect())
}

pub fn set_settings(values: BTreeMap<String, serde_json::Value>) {
    with_rt_mut(|rt| rt.settings = values);
}

pub fn settings_snapshot() -> BTreeMap<String, serde_json::Value> {
    with_rt(|rt| rt.settings.clone())
}

fn has(caps: u64, bit: u64) -> bool {
    caps & bit != 0
}

fn deny(caps: u64, bit: u64) -> i32 {
    if has(caps, bit) {
        status::OK
    } else {
        status::ERR_DENIED
    }
}

// ---------------------------------------------------------------------------
// 数据读取
// ---------------------------------------------------------------------------

unsafe extern "C" fn host_media(_ctx: *mut c_void, out: *mut MediaInfo) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::MEDIA_READ) {
            return status::ERR_DENIED;
        }
        if out.is_null() {
            return status::ERR_INVALID;
        }
        let m = rt.media.clone();
        rt.media_strings.title.clear();
        rt.media_strings.title.push_str(&m.title);
        rt.media_strings.artist.clear();
        rt.media_strings.artist.push_str(m.artist_or_album());
        rt.media_strings.album.clear();
        rt.media_strings.album.push_str(&m.album);
        rt.media_strings.app_id.clear();
        rt.media_strings.app_id.push_str(&m.app_id);
        rt.media_strings.display_app.clear();
        rt.media_strings.display_app.push_str(if m.source_app.is_empty() {
            &m.app_id
        } else {
            &m.source_app
        });
        let info = MediaInfo {
            has_session: u32::from(m.has_session),
            is_playing: u32::from(m.is_playing),
            can_seek: u32::from(m.can_seek),
            has_timeline: u32::from(m.has_timeline()),
            position_secs: m.live_position_secs(),
            duration_secs: m.duration_secs,
            revision: m.track_revision,
            title: BorrowedStr::new(&rt.media_strings.title),
            artist: BorrowedStr::new(&rt.media_strings.artist),
            album: BorrowedStr::new(&rt.media_strings.album),
            app_id: BorrowedStr::new(&rt.media_strings.app_id),
            display_app: BorrowedStr::new(&rt.media_strings.display_app),
        };
        *out = info;
        status::OK
    })
}

unsafe extern "C" fn host_media_control(_ctx: *mut c_void, cmd: u32, arg: f64) -> i32 {
    with_rt_mut(|rt| {
        if has(rt.caps, capability::MEDIA_CONTROL) {
            rt.actions.push(HostAction::Media(cmd, arg));
            status::OK
        } else {
            status::ERR_DENIED
        }
    })
}

unsafe extern "C" fn host_lyric(_ctx: *mut c_void, out: *mut LyricInfo) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::LYRICS_READ) {
            return status::ERR_DENIED;
        }
        if out.is_null() {
            return status::ERR_INVALID;
        }
        *out = LyricInfo {
            active: u32::from(rt.lyric_active),
            line_index: rt.lyric_index,
            line_count: rt.lyric_count,
            line_progress: rt.lyric_progress,
            line: BorrowedStr::new(&rt.lyric_line),
            next_line: BorrowedStr::new(&rt.lyric_next),
        };
        status::OK
    })
}

unsafe extern "C" fn host_spectrum(_ctx: *mut c_void, out: *mut f32, cap: usize) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::SPECTRUM_READ) {
            return status::ERR_DENIED;
        }
        if out.is_null() {
            return status::ERR_INVALID;
        }
        let n = cap.min(rt.spectrum.len());
        for i in 0..n {
            *out.add(i) = rt.spectrum[i];
        }
        n as i32
    })
}

// ---------------------------------------------------------------------------
// 配置
// ---------------------------------------------------------------------------

unsafe extern "C" fn host_config_get(
    _ctx: *mut c_void,
    key: BorrowedStr,
    out: *mut u8,
    cap: usize,
) -> isize {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::CONFIG_READ) {
            return status::ERR_DENIED as isize;
        }
        let Some(value) = rt.settings.get(key.as_str()) else {
            return status::ERR_INVALID as isize;
        };
        let text = value.to_string();
        write_out(text.as_bytes(), out, cap)
    })
}

fn write_out(bytes: &[u8], out: *mut u8, cap: usize) -> isize {
    if out.is_null() || cap < bytes.len() {
        return -(bytes.len() as isize);
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
    bytes.len() as isize
}

unsafe extern "C" fn host_config_set(
    _ctx: *mut c_void,
    key: BorrowedStr,
    value: BorrowedStr,
) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::CONFIG_WRITE) {
            return status::ERR_DENIED;
        }
        let Ok(parsed) = serde_json::from_str::<serde_json::Value>(value.as_str()) else {
            return status::ERR_INVALID;
        };
        rt.settings.insert(key.as_str().to_string(), parsed);
        let values = rt.settings.clone();
        rt.actions.push(HostAction::SaveConfig { values });
        status::OK
    })
}

unsafe extern "C" fn host_config_remove(_ctx: *mut c_void, key: BorrowedStr) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::CONFIG_WRITE) {
            return status::ERR_DENIED;
        }
        rt.settings.remove(key.as_str());
        let values = rt.settings.clone();
        rt.actions.push(HostAction::SaveConfig { values });
        status::OK
    })
}

// ---------------------------------------------------------------------------
// 岛控制
// ---------------------------------------------------------------------------

unsafe extern "C" fn host_island_set_expanded(_ctx: *mut c_void, expanded: i32) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::ISLAND_CONTROL) {
            return status::ERR_DENIED;
        }
        rt.actions.push(HostAction::SetExpanded(expanded != 0));
        status::OK
    })
}

unsafe extern "C" fn host_island_state(_ctx: *mut c_void) -> u32 {
    with_rt(|rt| {
        let mut bits = 0u32;
        if rt.expanded {
            bits |= 1;
        }
        if rt.visible {
            bits |= 1 << 1;
        }
        if rt.theme.is_dark != 0 {
            bits |= 1 << 2;
        }
        if rt.performance_mode {
            bits |= 1 << 3;
        }
        bits
    })
}

unsafe extern "C" fn host_toast(
    _ctx: *mut c_void,
    title: BorrowedStr,
    body: BorrowedStr,
    _icon: u32,
) -> i32 {
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::TOAST) {
            return status::ERR_DENIED;
        }
        let title = truncate(title.as_str(), 96);
        let body = truncate(body.as_str(), 256);
        rt.actions.push(HostAction::Toast { title, body });
        status::OK
    })
}

unsafe extern "C" fn host_request_redraw(_ctx: *mut c_void) {
    with_rt_mut(|rt| {
        if has(rt.caps, capability::TIMER) {
            rt.actions.push(HostAction::RequestRedraw);
        }
    });
}

unsafe extern "C" fn host_log(_ctx: *mut c_void, level: u32, msg: BorrowedStr) {
    with_rt(|rt| {
        if !has(rt.caps, capability::LOG) {
            return;
        }
        let tag = format!("PLUGIN:{}", rt.plugin_id);
        let text = msg.as_str();
        match level {
            0 => logger::info(&tag, text),
            1 => logger::warn(&tag, text),
            _ => logger::error(&tag, text),
        }
    });
}

unsafe extern "C" fn host_theme(_ctx: *mut c_void, out: *mut ThemeInfo) {
    if out.is_null() {
        return;
    }
    with_rt(|rt| unsafe { *out = rt.theme });
}

unsafe extern "C" fn host_dpi(_ctx: *mut c_void) -> f32 {
    with_rt(|rt| rt.dpi)
}

unsafe extern "C" fn host_now_ms() -> u64 {
    with_rt(|rt| rt.started.elapsed().as_millis() as u64)
}

unsafe extern "C" fn host_plugin_dir(_ctx: *mut c_void, out: *mut u8, cap: usize) -> isize {
    with_rt(|rt| {
        let path = rt.data_dir.to_string_lossy();
        write_out(path.as_bytes(), out, cap)
    })
}

// ---------------------------------------------------------------------------
// 图片
// ---------------------------------------------------------------------------

unsafe extern "C" fn host_image_load(
    _ctx: *mut c_void,
    bytes: *const u8,
    len: usize,
    width: u32,
    height: u32,
) -> u32 {
    if bytes.is_null() || len == 0 || len > 8 << 20 {
        return 0;
    }
    with_rt_mut(|rt| {
        if !has(rt.caps, capability::IMAGE) {
            return 0;
        }
        let data = std::slice::from_raw_parts(bytes, len).to_vec();
        // PNG/JPEG 尺寸由解码器决定，宽高参数仅作为建议值保留。
        let _ = (width, height);
        let id = rt.next_image_id;
        rt.next_image_id = rt.next_image_id.wrapping_add(1).max(1);
        rt.images.insert(
            id,
            PendingImage {
                bytes: data,
                width,
                height,
                owner: rt.plugin_id.clone(),
            },
        );
        id
    })
}

unsafe extern "C" fn host_image_free(_ctx: *mut c_void, id: u32) {
    with_rt_mut(|rt| {
        rt.images.remove(&id);
    });
}

unsafe extern "C" fn host_http_get(_ctx: *mut c_void, _url: BorrowedStr, _timeout_ms: u32) -> u32 {
    // 预留：v1 不开放网络能力，调用直接失败并记录一次告警。
    with_rt(|rt| {
        if has(rt.caps, capability::HTTP) {
            logger::warn(
                "PLUGIN",
                &format!("[{}] http_get is reserved but not enabled in v1", rt.plugin_id),
            );
        }
    });
    0
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    s.chars().take(max).collect()
}

// ---------------------------------------------------------------------------
// 函数表
// ---------------------------------------------------------------------------

fn build_api() -> HostApi {
    HostApi {
        version: wacisland_plugin_api::api_version(),
        ctx: std::ptr::null_mut(),
        media: host_media,
        media_control: host_media_control,
        lyric: host_lyric,
        spectrum: host_spectrum,
        config_get: host_config_get,
        config_set: host_config_set,
        config_remove: host_config_remove,
        island_set_expanded: host_island_set_expanded,
        island_state: host_island_state,
        toast: host_toast,
        request_redraw: host_request_redraw,
        log: host_log,
        theme: host_theme,
        dpi: host_dpi,
        now_ms: host_now_ms,
        plugin_dir: host_plugin_dir,
        image_load: host_image_load,
        image_free: host_image_free,
        http_get: host_http_get,
    }
}

/// 全进程唯一的函数表实例，插件初始化时拿到其地址。
pub fn api_ptr() -> *const HostApi {
    use std::sync::OnceLock;
    static API: OnceLock<usize> = OnceLock::new();
    let addr = *API.get_or_init(|| Box::leak(Box::new(build_api())) as *const HostApi as usize);
    addr as *const HostApi
}

/// 主题色：跟随 Wacisland 的深/浅色判断。
pub fn theme_for(dark: bool, dpi_scale: f32) -> ThemeInfo {
    if dark {
        ThemeInfo {
            is_dark: 1,
            scale: dpi_scale,
            text_primary: 0xFFF5F5F7,
            text_secondary: 0xFFC7C7CC,
            text_muted: 0xFF8E8E93,
            accent: 0xFF4C9AFF,
            surface: 0x40FFFFFF,
            border: 0x2EFFFFFF,
            surface_alpha: 0.55,
        }
    } else {
        ThemeInfo {
            is_dark: 0,
            scale: dpi_scale,
            text_primary: 0xFF16181D,
            text_secondary: 0xFF4B5058,
            text_muted: 0xFF868C96,
            accent: 0xFF2F6BFF,
            surface: 0x40FFFFFF,
            border: 0x22000000,
            surface_alpha: 0.55,
        }
    }
}

/// 把当前歌词轨道写进运行时上下文。
pub fn apply_lyric(rt: &mut Runtime, track: Option<&LyricTrack>, media: &MediaSnapshot, offset: f32) {
    let Some(track) = track else {
        rt.lyric_active = false;
        rt.lyric_line.clear();
        rt.lyric_next.clear();
        rt.lyric_index = 0;
        rt.lyric_count = 0;
        rt.lyric_progress = 0.0;
        return;
    };
    let pos = media.live_position_secs() + offset as f64;
    let pos = pos.max(0.0);
    rt.lyric_active = true;
    rt.lyric_count = track.lines.len() as u32;
    match track.line_index_at(pos) {
        Some(idx) => {
            let line = &track.lines[idx];
            rt.lyric_index = idx as u32;
            rt.lyric_line.clear();
            rt.lyric_line.push_str(&line.text);
            rt.lyric_next.clear();
            if let Some(next) = track.lines.get(idx + 1) {
                rt.lyric_next.push_str(&next.text);
            }
            let span = track
                .lines
                .get(idx + 1)
                .map(|next| next.time_secs - line.time_secs)
                .filter(|span| *span > 0.05)
                .unwrap_or(0.0);
            rt.lyric_progress = if span > 0.0 {
                (((pos - line.time_secs) / span) as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
        }
        None => {
            rt.lyric_index = 0;
            rt.lyric_line.clear();
            rt.lyric_next.clear();
            rt.lyric_progress = 0.0;
        }
    }
}

/// 媒体命令编号 → 内部命令。
pub fn decode_media_command(cmd: u32, arg: f64) -> Option<crate::smtc::MediaCommand> {
    use crate::smtc::MediaCommand;
    Some(match cmd {
        media_cmd::PLAY => {
            if arg >= 0.5 {
                MediaCommand::TogglePlayPause
            } else {
                MediaCommand::TogglePlayPause
            }
        }
        media_cmd::PAUSE => MediaCommand::TogglePlayPause,
        media_cmd::TOGGLE => MediaCommand::TogglePlayPause,
        media_cmd::NEXT => MediaCommand::Next,
        media_cmd::PREVIOUS => MediaCommand::Previous,
        media_cmd::SEEK => MediaCommand::SeekSeconds(arg),
        _ => return None,
    })
}
