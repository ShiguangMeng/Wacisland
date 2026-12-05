//! Wacisland 示例插件。
//!
//! 演示四类岛屿槽位（待机 / 展开面板 / 角落挂件）、设置页 schema、点击回调与配置读写。
//! 该文件同时也是插件作者的最小参考实现。

use std::ffi::c_void;
use std::panic::AssertUnwindSafe;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};

use wacisland_plugin_api::{
    capability, color, media_cmd, slot, status, text, BorrowedStr, DrawApi, HostApi, MediaInfo,
    PluginVTable, SlotLayout, ThemeInfo,
};

static MANIFEST: &str = include_str!("../manifest.json");

static HOST: AtomicPtr<HostApi> = AtomicPtr::new(std::ptr::null_mut());
static SHOW_SECONDS: AtomicBool = AtomicBool::new(true);
static STYLE_12H: AtomicBool = AtomicBool::new(false);
static FONT_TENTHS: AtomicU32 = AtomicU32::new(140);
/// 插件详情页是否显示底部提示文字（detail_settings 演示项）。
static DETAIL_HINT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

macro_rules! guarded {
    ($fallback:expr, $body:block) => {
        std::panic::catch_unwind(AssertUnwindSafe(|| unsafe { $body })).unwrap_or($fallback)
    };
}

fn host() -> Option<&'static HostApi> {
    let ptr = HOST.load(Ordering::Acquire);
    if ptr.is_null() {
        None
    } else {
        Some(unsafe { &*ptr })
    }
}

fn log(level: u32, message: &str) {
    if let Some(api) = host() {
        unsafe {
            (api.log)(
                api.ctx,
                level,
                BorrowedStr::new(message),
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 本地时间（避免给示例引入额外依赖）
// ---------------------------------------------------------------------------

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct SystemTime {
    year: u16,
    month: u16,
    day_of_week: u16,
    day: u16,
    hour: u16,
    minute: u16,
    second: u16,
    milliseconds: u16,
}

#[link(name = "kernel32")]
extern "system" {
    fn GetLocalTime(out: *mut SystemTime);
}

fn now_parts() -> (u16, u16, u16) {
    let mut st = SystemTime::default();
    unsafe { GetLocalTime(&mut st) };
    (st.hour, st.minute, st.second)
}

fn clock_text() -> String {
    let (hour, minute, second) = now_parts();
    let seconds = SHOW_SECONDS.load(Ordering::Relaxed);
    if STYLE_12H.load(Ordering::Relaxed) {
        let suffix = if hour < 12 { "AM" } else { "PM" };
        let h = match hour % 12 {
            0 => 12,
            v => v,
        };
        if seconds {
            format!("{h}:{minute:02}:{second:02} {suffix}")
        } else {
            format!("{h}:{minute:02} {suffix}")
        }
    } else if seconds {
        format!("{hour:02}:{minute:02}:{second:02}")
    } else {
        format!("{hour:02}:{minute:02}")
    }
}

// ---------------------------------------------------------------------------
// 生命周期
// ---------------------------------------------------------------------------

unsafe extern "C" fn plugin_init(api: *const HostApi) -> i32 {
    guarded!(status::ERR_INVALID, {
        if api.is_null() {
            return status::ERR_INVALID;
        }
        HOST.store(api as *mut HostApi, Ordering::Release);
        let api = &*api;

        // 读取持久化设置；缺失时保留清单默认值。
        let mut buf = [0u8; 64];
        let mut read = |key: &str| -> Option<String> {
            let n = (api.config_get)(
                api.ctx,
                BorrowedStr::new(key),
                buf.as_mut_ptr(),
                buf.len(),
            );
            if n <= 0 {
                return None;
            }
            std::str::from_utf8(&buf[..n as usize])
                .ok()
                .map(|s| s.to_string())
        };
        if let Some(v) = read("show_seconds") {
            SHOW_SECONDS.store(v.trim() == "true", Ordering::Relaxed);
        }
        if let Some(v) = read("clock_style") {
            STYLE_12H.store(v.contains("12h"), Ordering::Relaxed);
        }
        if let Some(v) = read("font_size") {
            if let Ok(size) = v.trim().parse::<f32>() {
                FONT_TENTHS.store((size * 10.0).round() as u32, Ordering::Relaxed);
            }
        }
        if let Some(v) = read("detail_show_hint") {
            DETAIL_HINT.store(v.trim() == "true", Ordering::Relaxed);
        }
        log(0, "clock plugin initialized");
        status::OK
    })
}

unsafe extern "C" fn plugin_shutdown() {
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        log(0, "clock plugin shutting down");
        HOST.store(std::ptr::null_mut(), Ordering::Release);
    }));
}

unsafe extern "C" fn plugin_tick(_dt: f32) -> i32 {
    status::OK
}

unsafe extern "C" fn plugin_event(kind: u32, payload: BorrowedStr) {
    let _ = std::panic::catch_unwind(AssertUnwindSafe(|| {
        log(0, &format!("event {} {}", kind, payload.as_str()));
    }));
}

// ---------------------------------------------------------------------------
// 槽位布局与绘制
// ---------------------------------------------------------------------------

unsafe extern "C" fn plugin_slot_layout(
    slot_id: u32,
    avail_w: f32,
    avail_h: f32,
    out: *mut SlotLayout,
) -> i32 {
    guarded!(0, {
        if out.is_null() {
            return 0;
        }
        let playing = host()
            .map(|api| {
                let mut info = MediaInfo::default();
                let ok = (api.media)(api.ctx, &mut info) == status::OK;
                ok && info.has_session == 1
            })
            .unwrap_or(false);
        let (w, h) = match slot_id {
            slot::IDLE => {
                // 侧边信息栏只有 28 DIP，退化为一个状态点，不占额外宽度。
                if avail_w < 60.0 {
                    return 0;
                }
                // 宽度按字数估算：活动点占 14 DIP，右侧留 4 DIP。
                let size = FONT_TENTHS.load(Ordering::Relaxed) as f32 / 10.0;
                let chars = clock_text().chars().count() as f32;
                let text_w = chars * size * 0.58;
                let width = (14.0 + text_w + 4.0).ceil().min(avail_w);
                (width, 28.0_f32.min(avail_h))
            }
            // 有媒体时让出角落空间，避免与频谱、标题竞争。
            slot::CORNER => {
                if playing {
                    return 0;
                }
                (16.0_f32.min(avail_w), 16.0_f32.min(avail_h))
            }
            slot::EXPANDED_PANEL => (avail_w.max(120.0), 24.0_f32.min(avail_h)),
            // 详情页：按当前内容自测尺寸，由插件自行声明给宿主。
            slot::DETAIL => {
                let label = clock_text();
                let title_size = if DETAIL_HINT.load(Ordering::Relaxed) { 30.0 } else { 34.0 };
                let chars = label.chars().count() as f32;
                let hint_w = if DETAIL_HINT.load(Ordering::Relaxed) { 240.0 } else { 0.0 };
                let w = (chars * title_size * 0.62 + hint_w + 56.0)
                    .ceil()
                    .clamp(180.0, avail_w);
                let h: f32 = if DETAIL_HINT.load(Ordering::Relaxed) { 132.0 } else { 96.0 };
                (w, h.min(avail_h))
            }
            // 完整形态接管：自行决定胶囊尺寸（宿主钳制在 72–屏幕宽、28–140 DIP）。
            slot::FULL => (220.0_f32.min(avail_w), 56.0_f32.min(avail_h.max(56.0))),
            _ => return 0,
        };
        *out = SlotLayout {
            width: w,
            height: h,
            priority: 10,
            opaque: 0,
        };
        1
    })
}

unsafe extern "C" fn plugin_slot_paint(
    slot_id: u32,
    draw: *const DrawApi,
    theme: *const ThemeInfo,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
) -> i32 {
    guarded!(0, {
        if draw.is_null() || theme.is_null() {
            return 0;
        }
        let draw = &*draw;
        let theme = &*theme;
        match slot_id {
            slot::IDLE => {
                if w < 60.0 {
                    (draw.fill_circle)(
                        draw.ctx,
                        x + w * 0.5,
                        y + h * 0.5,
                        3.0,
                        color::with_alpha(theme.accent, 0.9),
                    );
                    return 1;
                }
                let size = FONT_TENTHS.load(Ordering::Relaxed) as f32 / 10.0;
                let label = clock_text();
                // 左对齐：活动点固定在左侧，文字紧随其后，右侧只留最小内边距。
                (draw.text)(
                    draw.ctx,
                    BorrowedStr::new(&label),
                    x + 14.0,
                    y,
                    (w - 18.0).max(8.0),
                    h,
                    size,
                    text::WEIGHT_SEMIBOLD,
                    theme.text_primary,
                    text::ALIGN_LEFT,
                );
                (draw.fill_circle)(
                    draw.ctx,
                    x + 7.0,
                    y + h * 0.5,
                    2.0,
                    color::with_alpha(theme.accent, 0.9),
                );
                1
            }
            slot::CORNER => {
                (draw.fill_circle)(
                    draw.ctx,
                    x + w * 0.5,
                    y + h * 0.5,
                    (h * 0.30).max(2.0),
                    color::with_alpha(theme.accent, 0.85),
                );
                1
            }
            slot::FULL => {
                (draw.fill_rrect)(
                    draw.ctx,
                    x,
                    y,
                    w,
                    h,
                    14.0,
                    color::with_alpha(theme.surface, 0.92),
                );
                let label = clock_text();
                (draw.text)(
                    draw.ctx,
                    BorrowedStr::new(&label),
                    x,
                    y + 4.0,
                    w,
                    h * 0.5,
                    18.0,
                    text::WEIGHT_SEMIBOLD,
                    theme.text_primary,
                    text::ALIGN_CENTER,
                );
                (draw.text)(
                    draw.ctx,
                    BorrowedStr::new("完整形态接管 · 点击展开"),
                    x,
                    y + h * 0.5,
                    w,
                    h * 0.5 - 4.0,
                    10.0,
                    text::WEIGHT_REGULAR,
                    theme.text_muted,
                    text::ALIGN_CENTER,
                );
                1
            }
            slot::DETAIL => {
                let label = clock_text();
                let show_hint = DETAIL_HINT.load(Ordering::Relaxed);
                let title_size = if show_hint { 30.0 } else { 34.0 };
                (draw.fill_rrect)(
                    draw.ctx,
                    x,
                    y,
                    w,
                    h,
                    16.0,
                    color::with_alpha(theme.surface, 0.22),
                );
                (draw.text)(
                    draw.ctx,
                    BorrowedStr::new(&label),
                    x,
                    y + h * 0.14,
                    w,
                    h * 0.46,
                    title_size,
                    text::WEIGHT_SEMIBOLD,
                    theme.text_primary,
                    text::ALIGN_CENTER,
                );
                if show_hint {
                    (draw.text)(
                        draw.ctx,
                        BorrowedStr::new("示例插件详情页 · 由插件整卡自绘"),
                        x,
                        y + h * 0.64,
                        w,
                        h * 0.22,
                        11.0,
                        text::WEIGHT_MEDIUM,
                        theme.text_muted,
                        text::ALIGN_CENTER,
                    );
                }
                (draw.fill_circle)(
                    draw.ctx,
                    x + w - 16.0,
                    y + 14.0,
                    2.5,
                    color::with_alpha(theme.accent, 0.85),
                );
                1
            }
            slot::EXPANDED_PANEL => {
                let is_playing = host()
                    .map(|api| {
                        let mut info = MediaInfo::default();
                        let ok = (api.media)(api.ctx, &mut info) == status::OK;
                        ok && info.has_session == 1 && info.is_playing == 1
                    })
                    .unwrap_or(false);
                let label = if is_playing {
                    "示例插件 · 正在播放"
                } else {
                    "示例插件 · 待机"
                };
                (draw.text)(
                    draw.ctx,
                    BorrowedStr::new(label),
                    x,
                    y,
                    w,
                    h,
                    11.0,
                    text::WEIGHT_MEDIUM,
                    theme.text_muted,
                    text::ALIGN_CENTER,
                );
                1
            }
            _ => 0,
        }
    })
}

unsafe extern "C" fn plugin_slot_hit(slot_id: u32, x: f32, y: f32) -> u32 {
    guarded!(0, {
        match slot_id {
            slot::IDLE => {
                if x >= 0.0 && y >= 0.0 {
                    1
                } else {
                    0
                }
            }
            slot::CORNER => {
                if x >= 0.0 && y >= 0.0 {
                    2
                } else {
                    0
                }
            }
            slot::FULL => 3,
            _ => 0,
        }
    })
}

unsafe extern "C" fn plugin_action(action: u32) -> i32 {
    guarded!(status::ERR_UNSUPPORTED, {
        match action {
            1 => {
                // 待机时钟：切换 12/24 小时制并写回配置。
                let next = !STYLE_12H.load(Ordering::Relaxed);
                STYLE_12H.store(next, Ordering::Relaxed);
                if let Some(api) = host() {
                    let value = if next { "\"12h\"" } else { "\"24h\"" };
                    (api.config_set)(
                        api.ctx,
                        BorrowedStr::new("clock_style"),
                        BorrowedStr::new(value),
                    );
                    (api.request_redraw)(api.ctx);
                }
                status::OK
            }
            3 => {
                // 完整形态接管：切换展开状态。
                if let Some(api) = host() {
                    let expanded = (api.island_state)(api.ctx) & 1;
                    (api.island_set_expanded)(api.ctx, if expanded == 0 { 1 } else { 0 });
                }
                status::OK
            }
            2 => {
                // 角落挂件：弹出一条岛上通知。
                if let Some(api) = host() {
                    (api.toast)(
                        api.ctx,
                        BorrowedStr::new("示例插件"),
                        BorrowedStr::new(&clock_text()),
                        0,
                    );
                }
                status::OK
            }
            _ => status::ERR_UNSUPPORTED,
        }
    })
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------

unsafe extern "C" fn plugin_settings_get(key: BorrowedStr, out: *mut u8, cap: usize) -> isize {
    guarded!(status::ERR_INVALID as isize, {
        let value = match key.as_str() {
            "show_seconds" => {
                if SHOW_SECONDS.load(Ordering::Relaxed) {
                    "true".to_string()
                } else {
                    "false".to_string()
                }
            }
            "clock_style" => {
                if STYLE_12H.load(Ordering::Relaxed) {
                    "\"12h\"".to_string()
                } else {
                    "\"24h\"".to_string()
                }
            }
            "font_size" => format!("{}", FONT_TENTHS.load(Ordering::Relaxed) as f32 / 10.0),
            _ => return status::ERR_INVALID as isize,
        };
        write_out(value.as_bytes(), out, cap)
    })
}

unsafe extern "C" fn plugin_settings_set(key: BorrowedStr, value: BorrowedStr) -> i32 {
    guarded!(status::ERR_INVALID, {
        let raw = value.as_str().trim();
        match key.as_str() {
            "show_seconds" => SHOW_SECONDS.store(raw == "true", Ordering::Relaxed),
            "clock_style" => STYLE_12H.store(raw.contains("12h"), Ordering::Relaxed),
            "detail_show_hint" => DETAIL_HINT.store(raw == "true", Ordering::Relaxed),
            "font_size" => {
                if let Ok(size) = raw.parse::<f32>() {
                    FONT_TENTHS.store((size * 10.0).round().clamp(80.0, 320.0) as u32, Ordering::Relaxed);
                }
            }
            "refresh_now" => {
                if let Some(api) = host() {
                    (api.request_redraw)(api.ctx);
                }
            }
            _ => return status::ERR_INVALID,
        }
        status::OK
    })
}

fn write_out(bytes: &[u8], out: *mut u8, cap: usize) -> isize {
    if out.is_null() || cap < bytes.len() {
        return -(bytes.len() as isize);
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
    bytes.len() as isize
}

// ---------------------------------------------------------------------------
// 状态导出 / 导入（热重载）
// ---------------------------------------------------------------------------

unsafe extern "C" fn plugin_state_export(out: *mut u8, cap: usize) -> isize {
    guarded!(0, {
        let json = format!(
            "{{\"style12\":{},\"seconds\":{},\"font\":{}}}",
            STYLE_12H.load(Ordering::Relaxed),
            SHOW_SECONDS.load(Ordering::Relaxed),
            FONT_TENTHS.load(Ordering::Relaxed)
        );
        write_out(json.as_bytes(), out, cap)
    })
}

unsafe extern "C" fn plugin_state_import(state: BorrowedStr) -> i32 {
    guarded!(status::ERR_INVALID, {
        let raw = state.as_str();
        if raw.is_empty() {
            return status::OK;
        }
        STYLE_12H.store(raw.contains("\"style12\":true"), Ordering::Relaxed);
        SHOW_SECONDS.store(!raw.contains("\"seconds\":false"), Ordering::Relaxed);
        status::OK
    })
}

// ---------------------------------------------------------------------------
// 导出
// ---------------------------------------------------------------------------

static VTABLE: PluginVTable = PluginVTable {
    version: wacisland_plugin_api::api_version(),
    init: plugin_init,
    shutdown: plugin_shutdown,
    tick: plugin_tick,
    event: plugin_event,
    slot_layout: plugin_slot_layout,
    slot_paint: plugin_slot_paint,
    slot_hit: plugin_slot_hit,
    action: plugin_action,
    settings_get: plugin_settings_get,
    settings_set: plugin_settings_set,
    state_export: plugin_state_export,
    state_import: plugin_state_import,
};

#[no_mangle]
pub extern "C" fn wacisland_plugin_api_version() -> u32 {
    wacisland_plugin_api::api_version()
}

#[no_mangle]
pub extern "C" fn wacisland_plugin_vtable() -> *const PluginVTable {
    &VTABLE
}

#[no_mangle]
pub extern "C" fn wacisland_plugin_manifest_len() -> usize {
    MANIFEST.len()
}

#[no_mangle]
pub extern "C" fn wacisland_plugin_manifest(out: *mut u8, cap: usize) -> isize {
    write_out(MANIFEST.as_bytes(), out, cap)
}

/// 保留：确保 capability 常量在链接期不被裁剪，同时供文档示例引用。
#[no_mangle]
pub extern "C" fn wacisland_plugin_capabilities() -> u64 {
    capability::MEDIA_READ
        | capability::CONFIG_READ
        | capability::CONFIG_WRITE
        | capability::ISLAND_UI
        | capability::SETTINGS_UI
        | capability::LOG
        | capability::ISLAND_CONTROL
}

/// 保持 media_cmd 引用（真实插件可在此实现播放控制）。
#[no_mangle]
pub extern "C" fn wacisland_plugin_reserved() -> u32 {
    let _ = media_cmd::TOGGLE;
    let _: *mut c_void = std::ptr::null_mut();
    0
}
