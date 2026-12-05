//! Wacisland 插件 ABI 契约。
//!
//! 宿主与插件 DLL 共用本 crate。所有跨边界类型均为 `#[repr(C)]`，字符串统一用
//! UTF-8 的 `(ptr, len)` 视图，避免 Rust ABI 与分配器耦合。
//!
//! 版本策略：`API_MAJOR` 变化表示不兼容，宿主拒绝加载；`API_MINOR` 只增不改。

use std::ffi::c_void;

pub const API_MAJOR: u32 = 1;
pub const API_MINOR: u32 = 0;

/// 打包成单个 u32 的 ABI 版本号。
pub const fn api_version() -> u32 {
    (API_MAJOR << 16) | API_MINOR
}

pub const fn version_major(packed: u32) -> u32 {
    packed >> 16
}

pub const fn version_minor(packed: u32) -> u32 {
    packed & 0xFFFF
}

// ---------------------------------------------------------------------------
// 字符串视图
// ---------------------------------------------------------------------------

/// 借用字符串：宿主或插件提供，仅在当前调用期间有效。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct BorrowedStr {
    pub ptr: *const u8,
    pub len: usize,
}

impl BorrowedStr {
    pub const EMPTY: Self = Self {
        ptr: std::ptr::null(),
        len: 0,
    };

    pub fn new(s: &str) -> Self {
        Self {
            ptr: s.as_ptr(),
            len: s.len(),
        }
    }

    pub fn as_str(&self) -> &str {
        if self.ptr.is_null() || self.len == 0 {
            return "";
        }
        // 宿主与插件都以 UTF-8 交付，跨边界不重复校验。
        unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(self.ptr, self.len)) }
    }
}

/// 两段式缓冲写入：返回所需字节数；容量不足时不写入并返回负值。
pub type WriteBufFn = unsafe extern "C" fn(*mut u8, usize) -> isize;

// ---------------------------------------------------------------------------
// 能力位
// ---------------------------------------------------------------------------

pub mod capability {
    pub const MEDIA_READ: u64 = 1 << 0;
    pub const MEDIA_CONTROL: u64 = 1 << 1;
    pub const LYRICS_READ: u64 = 1 << 2;
    pub const SPECTRUM_READ: u64 = 1 << 3;
    pub const CONFIG_READ: u64 = 1 << 4;
    pub const CONFIG_WRITE: u64 = 1 << 5;
    pub const ISLAND_CONTROL: u64 = 1 << 6;
    pub const TOAST: u64 = 1 << 7;
    pub const TIMER: u64 = 1 << 8;
    pub const LOG: u64 = 1 << 9;
    pub const HTTP: u64 = 1 << 10;
    pub const SETTINGS_UI: u64 = 1 << 11;
    pub const ISLAND_UI: u64 = 1 << 12;
    pub const IMAGE: u64 = 1 << 13;

    /// 清单里使用的稳定文本名 → 能力位。
    pub fn from_name(name: &str) -> Option<u64> {
        Some(match name {
            "media.read" => MEDIA_READ,
            "media.control" => MEDIA_CONTROL,
            "lyrics.read" => LYRICS_READ,
            "spectrum.read" => SPECTRUM_READ,
            "config.read" => CONFIG_READ,
            "config.write" => CONFIG_WRITE,
            "island.control" => ISLAND_CONTROL,
            "toast" => TOAST,
            "timer" => TIMER,
            "log" => LOG,
            "http" => HTTP,
            "settings.ui" => SETTINGS_UI,
            "island.ui" => ISLAND_UI,
            "image" => IMAGE,
            _ => return None,
        })
    }

    pub fn to_name(bit: u64) -> &'static str {
        match bit {
            MEDIA_READ => "media.read",
            MEDIA_CONTROL => "media.control",
            LYRICS_READ => "lyrics.read",
            SPECTRUM_READ => "spectrum.read",
            CONFIG_READ => "config.read",
            CONFIG_WRITE => "config.write",
            ISLAND_CONTROL => "island.control",
            TOAST => "toast",
            TIMER => "timer",
            LOG => "log",
            HTTP => "http",
            SETTINGS_UI => "settings.ui",
            ISLAND_UI => "island.ui",
            IMAGE => "image",
            _ => "unknown",
        }
    }
}

// ---------------------------------------------------------------------------
// 槽位
// ---------------------------------------------------------------------------

pub mod slot {
    /// 待机态内容替换：接管胶囊空闲时的显示区域。
    pub const IDLE: u32 = 0;
    /// 展开态附加面板：媒体/待机页之外的附加区域。
    pub const EXPANDED_PANEL: u32 = 1;
    /// 常驻角落挂件：贴在胶囊边缘的小型元素。
    pub const CORNER: u32 = 2;
    /// 完整形态接管：插件自行决定胶囊尺寸与全部绘制。
    pub const FULL: u32 = 3;
    /// 详情页：点击信息栏里该插件的段后，整卡绘制自己的详情内容。
    pub const DETAIL: u32 = 4;

    pub fn from_name(name: &str) -> Option<u32> {
        Some(match name {
            "idle" => IDLE,
            "expanded" | "expanded_panel" => EXPANDED_PANEL,
            "corner" => CORNER,
            "full" => FULL,
            "detail" | "details" => DETAIL,
            _ => return None,
        })
    }

    pub fn to_name(id: u32) -> &'static str {
        match id {
            IDLE => "idle",
            EXPANDED_PANEL => "expanded_panel",
            CORNER => "corner",
            FULL => "full",
            DETAIL => "detail",
            _ => "unknown",
        }
    }
}

// ---------------------------------------------------------------------------
// 宿主 API
// ---------------------------------------------------------------------------

/// 当前媒体会话快照。字符串指向宿主内部缓冲，仅本次调用内有效。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct MediaInfo {
    pub has_session: u32,
    pub is_playing: u32,
    pub can_seek: u32,
    pub has_timeline: u32,
    pub position_secs: f64,
    pub duration_secs: f64,
    pub revision: u64,
    pub title: BorrowedStr,
    pub artist: BorrowedStr,
    pub album: BorrowedStr,
    pub app_id: BorrowedStr,
    pub display_app: BorrowedStr,
}

impl Default for MediaInfo {
    fn default() -> Self {
        Self {
            has_session: 0,
            is_playing: 0,
            can_seek: 0,
            has_timeline: 0,
            position_secs: 0.0,
            duration_secs: 0.0,
            revision: 0,
            title: BorrowedStr::EMPTY,
            artist: BorrowedStr::EMPTY,
            album: BorrowedStr::EMPTY,
            app_id: BorrowedStr::EMPTY,
            display_app: BorrowedStr::EMPTY,
        }
    }
}

/// 歌词快照。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct LyricInfo {
    pub active: u32,
    pub line_index: u32,
    pub line_count: u32,
    /// 当前行内进度 0.0–1.0。
    pub line_progress: f32,
    pub line: BorrowedStr,
    pub next_line: BorrowedStr,
}

impl Default for LyricInfo {
    fn default() -> Self {
        Self {
            active: 0,
            line_index: 0,
            line_count: 0,
            line_progress: 0.0,
            line: BorrowedStr::EMPTY,
            next_line: BorrowedStr::EMPTY,
        }
    }
}

/// 主题与视觉常量，避免插件自行猜测配色。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct ThemeInfo {
    pub is_dark: u32,
    pub scale: f32,
    /// 0xAARRGGBB
    pub text_primary: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub surface: u32,
    pub border: u32,
    /// 胶囊主体不透明度 0.0–1.0。
    pub surface_alpha: f32,
}

impl Default for ThemeInfo {
    fn default() -> Self {
        Self {
            is_dark: 0,
            scale: 1.0,
            text_primary: 0xFF1A1A1A,
            text_secondary: 0xFF5A5A5A,
            text_muted: 0xFF8A8A8A,
            accent: 0xFF3B82F6,
            surface: 0x33000000,
            border: 0x1A000000,
            surface_alpha: 0.5,
        }
    }
}

/// 媒体控制命令。
pub mod media_cmd {
    pub const PLAY: u32 = 0;
    pub const PAUSE: u32 = 1;
    pub const TOGGLE: u32 = 2;
    pub const NEXT: u32 = 3;
    pub const PREVIOUS: u32 = 4;
    pub const SEEK: u32 = 5;
    pub const CYCLE_SESSION: u32 = 6;
}

/// 宿主提供给插件的全部受控能力。未在清单声明的能力调用返回 `ERR_DENIED`。
#[repr(C)]
pub struct HostApi {
    pub version: u32,
    pub ctx: *mut c_void,

    pub media: unsafe extern "C" fn(*mut c_void, *mut MediaInfo) -> i32,
    pub media_control: unsafe extern "C" fn(*mut c_void, u32, f64) -> i32,
    pub lyric: unsafe extern "C" fn(*mut c_void, *mut LyricInfo) -> i32,
    /// 写入 `cap` 个 f32（当前 5 段）。
    pub spectrum: unsafe extern "C" fn(*mut c_void, *mut f32, usize) -> i32,

    /// 读插件私有配置节，JSON 值。
    pub config_get: unsafe extern "C" fn(*mut c_void, BorrowedStr, *mut u8, usize) -> isize,
    /// 写插件私有配置节，值必须是合法 JSON。
    pub config_set: unsafe extern "C" fn(*mut c_void, BorrowedStr, BorrowedStr) -> i32,
    /// 删除插件私有配置键。
    pub config_remove: unsafe extern "C" fn(*mut c_void, BorrowedStr) -> i32,

    pub island_set_expanded: unsafe extern "C" fn(*mut c_void, i32) -> i32,
    /// bit0 展开 / bit1 可见 / bit2 深色主题 / bit3 性能模式
    pub island_state: unsafe extern "C" fn(*mut c_void) -> u32,
    pub toast: unsafe extern "C" fn(*mut c_void, BorrowedStr, BorrowedStr, u32) -> i32,
    pub request_redraw: unsafe extern "C" fn(*mut c_void),
    pub log: unsafe extern "C" fn(*mut c_void, u32, BorrowedStr),

    pub theme: unsafe extern "C" fn(*mut c_void, *mut ThemeInfo),
    pub dpi: unsafe extern "C" fn(*mut c_void) -> f32,
    /// 自宿主启动以来的毫秒数，用于动画计时。
    pub now_ms: unsafe extern "C" fn() -> u64,
    /// 插件数据目录，写入 out 缓冲，返回长度。
    pub plugin_dir: unsafe extern "C" fn(*mut c_void, *mut u8, usize) -> isize,

    /// 从 PNG/JPEG 字节创建位图，返回图片 id（0 表示失败）。
    pub image_load: unsafe extern "C" fn(*mut c_void, *const u8, usize, u32, u32) -> u32,
    pub image_free: unsafe extern "C" fn(*mut c_void, u32),

    /// 发起 GET 请求，返回请求 id。结果通过事件 `EVENT_HTTP_RESULT` 回投。
    pub http_get: unsafe extern "C" fn(*mut c_void, BorrowedStr, u32) -> u32,
}

pub mod status {
    pub const OK: i32 = 0;
    pub const ERR_DENIED: i32 = -1;
    pub const ERR_INVALID: i32 = -2;
    pub const ERR_BUSY: i32 = -3;
    pub const ERR_UNSUPPORTED: i32 = -4;
}

// ---------------------------------------------------------------------------
// 绘图原语
// ---------------------------------------------------------------------------

pub mod color {
    /// 0xAARRGGBB
    pub const fn argb(a: u32, r: u32, g: u32, b: u32) -> u32 {
        (a << 24) | (r << 16) | (g << 8) | b
    }

    pub fn with_alpha(c: u32, alpha: f32) -> u32 {
        let a = ((alpha.clamp(0.0, 1.0)) * 255.0).round() as u32;
        (c & 0x00FF_FFFF) | (a << 24)
    }
}

pub mod text {
    pub const ALIGN_LEFT: u32 = 0;
    pub const ALIGN_CENTER: u32 = 1;
    pub const ALIGN_RIGHT: u32 = 2;

    pub const WEIGHT_REGULAR: u32 = 400;
    pub const WEIGHT_MEDIUM: u32 = 500;
    pub const WEIGHT_SEMIBOLD: u32 = 600;
}

/// 宿主代理绘制。插件不接触任何 COM 指针，全部调用被裁剪在给定矩形内。
#[repr(C)]
pub struct DrawApi {
    pub version: u32,
    pub ctx: *mut c_void,

    pub fill_rrect: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32, f32, u32),
    pub stroke_rrect: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32, f32, f32, u32),
    pub fill_circle: unsafe extern "C" fn(*mut c_void, f32, f32, f32, u32),
    pub line: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32, f32, u32),

    /// 返回文本实际宽度；纵向居中于给定矩形。
    #[allow(clippy::too_many_arguments)]
    pub text: unsafe extern "C" fn(
        *mut c_void,
        BorrowedStr,
        f32,
        f32,
        f32,
        f32,
        f32,
        u32,
        u32,
        u32,
    ) -> f32,
    /// 不绘制，只测量。
    pub measure_text:
        unsafe extern "C" fn(*mut c_void, BorrowedStr, f32, u32, u32) -> f32,

    /// 绘制已加载位图，`fit` 0=填满 1=等比包含 2=等比覆盖。
    #[allow(clippy::too_many_arguments)]
    pub image: unsafe extern "C" fn(*mut c_void, u32, f32, f32, f32, f32, f32, f32, u32),

    pub push_clip: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32, f32),
    pub pop_clip: unsafe extern "C" fn(*mut c_void),

    /// 胶囊内进度条：轨道 + 填充。
    #[allow(clippy::too_many_arguments)]
    pub progress: unsafe extern "C" fn(*mut c_void, f32, f32, f32, f32, f32, f32, u32, u32),
}

// ---------------------------------------------------------------------------
// 插件侧契约
// ---------------------------------------------------------------------------

/// 槽位请求的布局。由插件填写，宿主负责钳制到可用区域。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SlotLayout {
    /// 期望宽度（DIP）；0 表示撑满可用宽度。
    pub width: f32,
    /// 期望高度（DIP）；0 表示撑满可用高度。
    pub height: f32,
    /// 同槽位多插件竞争时的优先级，数值大者优先。
    pub priority: i32,
    /// 非 0 表示插件自行绘制不透明背景。
    pub opaque: u32,
}

impl Default for SlotLayout {
    fn default() -> Self {
        Self {
            width: 0.0,
            height: 0.0,
            priority: 0,
            opaque: 0,
        }
    }
}

pub mod event {
    pub const CONFIG_CHANGED: u32 = 1;
    pub const MEDIA_CHANGED: u32 = 2;
    pub const LYRICS_CHANGED: u32 = 3;
    pub const THEME_CHANGED: u32 = 4;
    /// payload = 设置控件 key
    pub const SETTINGS_ACTION: u32 = 5;
    /// payload = JSON {"id":u32,"status":i32,"body_len":usize}，body 需用 `http_take_body` 取回
    pub const HTTP_RESULT: u32 = 6;
    pub const ISLAND_STATE: u32 = 7;
    pub const ENABLED: u32 = 8;
    pub const DISABLED: u32 = 9;
}

/// 插件实现的回调表。全部由插件自行 `catch_unwind`，宿主另有一层 SEH 保护。
#[repr(C)]
#[derive(Clone, Copy)]
pub struct PluginVTable {
    pub version: u32,

    pub init: unsafe extern "C" fn(*const HostApi) -> i32,
    pub shutdown: unsafe extern "C" fn(),
    /// 逻辑心跳，宿主按 100ms 调度，非渲染帧。
    pub tick: unsafe extern "C" fn(f32) -> i32,
    pub event: unsafe extern "C" fn(u32, BorrowedStr),

    /// 返回 1 表示本插件接管该槽位，0 表示不处理。
    pub slot_layout: unsafe extern "C" fn(u32, f32, f32, *mut SlotLayout) -> i32,
    /// 在 rect 内绘制；返回 1 表示已绘制。
    pub slot_paint: unsafe extern "C" fn(
        u32,
        *const DrawApi,
        *const ThemeInfo,
        f32,
        f32,
        f32,
        f32,
    ) -> i32,
    /// 返回命中动作 id，0 表示未命中。
    pub slot_hit: unsafe extern "C" fn(u32, f32, f32) -> u32,
    pub action: unsafe extern "C" fn(u32) -> i32,

    /// 设置项读取，返回 JSON 值字符串；写入 out 缓冲。
    pub settings_get: unsafe extern "C" fn(BorrowedStr, *mut u8, usize) -> isize,
    pub settings_set: unsafe extern "C" fn(BorrowedStr, BorrowedStr) -> i32,

    /// 热重载前的状态导出 / 重载后的状态导入。
    pub state_export: unsafe extern "C" fn(*mut u8, usize) -> isize,
    pub state_import: unsafe extern "C" fn(BorrowedStr) -> i32,
}

// ---------------------------------------------------------------------------
// 导出符号名
// ---------------------------------------------------------------------------

pub const EXPORT_API_VERSION: &str = "wacisland_plugin_api_version";
pub const EXPORT_VTABLE: &str = "wacisland_plugin_vtable";
pub const EXPORT_MANIFEST_LEN: &str = "wacisland_plugin_manifest_len";
pub const EXPORT_MANIFEST_WRITE: &str = "wacisland_plugin_manifest";
pub const EXPORT_STATE_LEN: &str = "wacisland_plugin_state_len";
pub const EXPORT_STATE_WRITE: &str = "wacisland_plugin_state";
