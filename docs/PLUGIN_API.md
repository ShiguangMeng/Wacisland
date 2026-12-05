# Wacisland 插件系统 API 参考

本文档是 **API 契约与逐项参考**，配合 [`PLUGINS.md`](./PLUGINS.md) 阅读：
`PLUGINS.md` 讲安装、信息栏配置与快速上手；本文档讲 ABI 类型、每个回调/宿主函数的语义，
并给出一个从零开始可编译的最小插件例子。

> 版本：ABI `1.0`（`API_MAJOR = 1`，`API_MINOR = 0`）。宿主当前版本 0.6.0。
> **Rust 新手请先看 [`PLUGIN_TUTORIAL.md`](./PLUGIN_TUTORIAL.md)**：从安装环境、创建项目、
> 编写代码、构建到部署启用，逐步带你做出第一个插件；本文是做完后查 API 用的参考。
> 插件源码：`crates/wacisland-plugin-api/src/lib.rs`（契约）、`src/plugin/`（实现）、
> `examples/plugin-clock/`（完整参考实现）。

---

## 1. 运行模型

插件是 Windows x64 `cdylib`（DLL），与宿主同进程加载，不存在沙箱。宿主只提供
受控的 `HostApi` / `DrawApi` 函数指针；插件不接触 `HWND`、D2D、DWrite 等裸资源。

```text
Wacisland.exe
└── plugins/
    ├── my_plugin.dll          # 必需：插件实现
    ├── my_plugin.json         # 可选：清单覆盖（优先于 DLL 内嵌清单）
    └── com.example.my/        # 可选：插件自己的数据目录（由插件自行创建/使用）
```

- 宿主按文件名排序扫描 `plugins/*.dll`。
- 加载时先把 DLL 复制到 `%TEMP%\wacisland-plugins\<名字>-<pid>-<序号>.dll` 再加载，
  以便热重载时替换文件。
- `HostApi` / `DrawApi` 指针只在宿主主线程回调中有效，**不要跨线程保存或使用**。
- 所有跨边界字符串都是 UTF-8 的 `(ptr, len)` 视图（`BorrowedStr`），只在本次调用内有效；
  需要留存时必须复制。
- 颜色统一 `0xAARRGGBB`；坐标与尺寸统一 **DIP**（96 DPI 为 1:1）。

---

## 2. 从零做一个插件

> 本节是浓缩版。想要每一步的截图级说明（安装 Rust、VS Build Tools、建项目、逐块代码解释、
> 部署与排错），请读 [`PLUGIN_TUTORIAL.md`](./PLUGIN_TUTORIAL.md)。

### 2.1 项目骨架

新建一个独立 workspace（避免被宿主 workspace 带进默认构建）：

```text
my-plugin/
├── Cargo.toml
├── manifest.json
└── src/
    └── lib.rs
```

`Cargo.toml`：

```toml
[package]
name = "wacisland-plugin-hello"
version = "1.0.0"
edition = "2021"

[lib]
name = "wacisland_plugin_hello"
crate-type = ["cdylib"]

[dependencies]
wacisland-plugin-api = { path = "../../crates/wacisland-plugin-api" }

[workspace]

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
```

> `panic` 必须保持默认的 `unwind`，不要设成 `abort`；每个导出回调都要自行
> `catch_unwind`（宿主另有 SEH 兜底）。

### 2.2 清单 `manifest.json`

```json
{
  "id": "com.example.hello",
  "name": "Hello 插件",
  "version": "1.0.0",
  "author": "you",
  "description": "最小插件示例",
  "min_host": "0.6.0",
  "capabilities": [
    "config.read", "config.write", "island.ui",
    "settings.ui", "timer", "log", "island.control"
  ],
  "ui": { "slots": ["idle", "detail"], "priority": 10 },
  "settings": [
    { "type": "toggle", "key": "show_label", "label": "显示文字", "default": true }
  ],
  "detail_settings": [
    { "type": "label", "text": "详情页尺寸由 slot_layout(DETAIL) 自行声明。" }
  ]
}
```

规则：

| 字段 | 约束 |
| --- | --- |
| `id` | 只允许 `a-z0-9._-`，最长 64；缺省时用 DLL 文件名兜底；同时作为数据目录名 |
| `name` | 缺省时使用 `id` |
| `min_host` | 三段式版本号，高于宿主版本时拒绝加载 |
| `capabilities` | 文本名见 [§4](#4-能力位capability) |
| `ui.slots` | 文本名见 [§5](#5-槽位slot) |
| `ui.priority` | 同槽位竞争，数值大者胜出；`slot_layout` 返回的 `priority` 非 0 时以它为准 |
| `settings` / `detail_settings` | schema 见 [§9](#9-设置界面-schema) |
| `enabled` | 缺省 `true`；用户可在设置页覆盖 |
| `hot_reload` | 缺省 `true` |

### 2.3 最小可运行 `src/lib.rs`

下面的例子实现：待机段显示 `HELLO`；悬停/点击该段进入插件详情页；点待机段切换文字；
设置页开关控制是否显示文字；支持热重载状态迁移。

```rust
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use wacisland_plugin_api::{
    capability, color, slot, status, text, BorrowedStr, DrawApi, HostApi,
    PluginVTable, SlotLayout, ThemeInfo,
};

static MANIFEST: &str = include_str!("../manifest.json");
static HOST: AtomicPtr<HostApi> = AtomicPtr::new(std::ptr::null_mut());
static SHOW_LABEL: AtomicBool = AtomicBool::new(true);

macro_rules! guarded {
    ($fallback:expr, $body:block) => {
        catch_unwind(AssertUnwindSafe(|| unsafe { $body })).unwrap_or($fallback)
    };
}

fn host() -> Option<&'static HostApi> {
    let p = HOST.load(Ordering::Acquire);
    (!p.is_null()).then(|| unsafe { &*p })
}

fn write_out(bytes: &[u8], out: *mut u8, cap: usize) -> isize {
    if out.is_null() || cap < bytes.len() {
        return -(bytes.len() as isize); // 负数绝对值 = 需要的字节数
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), out, bytes.len()) };
    bytes.len() as isize
}

unsafe extern "C" fn init(api: *const HostApi) -> i32 {
    guarded!(status::ERR_INVALID, {
        if api.is_null() { return status::ERR_INVALID; }
        HOST.store(api as *mut HostApi, Ordering::Release);
        let api = &*api;
        let mut buf = [0u8; 32];
        let n = (api.config_get)(
            api.ctx, BorrowedStr::new("show_label"), buf.as_mut_ptr(), buf.len(),
        );
        if n > 0 {
            if let Ok(v) = std::str::from_utf8(&buf[..n as usize]) {
                SHOW_LABEL.store(v.trim() == "true", Ordering::Relaxed);
            }
        }
        (api.log)(api.ctx, 0, BorrowedStr::new("hello plugin initialized"));
        status::OK
    })
}

unsafe extern "C" fn shutdown() {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        HOST.store(std::ptr::null_mut(), Ordering::Release);
    }));
}

unsafe extern "C" fn tick(_dt: f32) -> i32 { status::OK }

unsafe extern "C" fn event(kind: u32, _payload: BorrowedStr) {
    let _ = catch_unwind(AssertUnwindSafe(|| {
        if let Some(api) = host() {
            (api.log)(api.ctx, 0, BorrowedStr::new(&format!("event {kind}")));
        }
    }));
}

unsafe extern "C" fn slot_layout(
    slot_id: u32, avail_w: f32, avail_h: f32, out: *mut SlotLayout,
) -> i32 {
    guarded!(0, {
        if out.is_null() { return 0; }
        let (w, h) = match slot_id {
            slot::IDLE => {
                if avail_w < 60.0 { return 0; }          // 侧边栏退化为不接管
                (56.0_f32.min(avail_w), 28.0_f32.min(avail_h))
            }
            slot::DETAIL => (240.0_f32.min(avail_w), 96.0_f32.min(avail_h)),
            _ => return 0,
        };
        *out = SlotLayout { width: w, height: h, priority: 10, opaque: 0 };
        1
    })
}

unsafe extern "C" fn slot_paint(
    slot_id: u32, draw: *const DrawApi, theme: *const ThemeInfo,
    x: f32, y: f32, w: f32, h: f32,
) -> i32 {
    guarded!(0, {
        if draw.is_null() || theme.is_null() { return 0; }
        let draw = &*draw;
        let theme = &*theme;
        match slot_id {
            slot::IDLE => {
                (draw.fill_circle)(draw.ctx, x + 7.0, y + h * 0.5, 3.0, theme.accent);
                if SHOW_LABEL.load(Ordering::Relaxed) {
                    (draw.text)(
                        draw.ctx, BorrowedStr::new("HELLO"),
                        x + 14.0, y, (w - 18.0).max(8.0), h,
                        13.0, text::WEIGHT_SEMIBOLD, theme.text_primary, text::ALIGN_LEFT,
                    );
                }
                1
            }
            slot::DETAIL => {
                (draw.fill_rrect)(draw.ctx, x, y, w, h, 16.0,
                    color::with_alpha(theme.surface, 0.22));
                (draw.text)(
                    draw.ctx, BorrowedStr::new("Hello · 插件详情页"),
                    x, y + h * 0.14, w, h * 0.6,
                    18.0, text::WEIGHT_SEMIBOLD, theme.text_primary, text::ALIGN_CENTER,
                );
                1
            }
            _ => 0,
        }
    })
}

unsafe extern "C" fn slot_hit(slot_id: u32, _x: f32, _y: f32) -> u32 {
    guarded!(0, {
        match slot_id {
            slot::IDLE => 1,     // 点击待机段：切换文字
            slot::DETAIL => 2,   // 详情页里的按钮动作
            _ => 0,
        }
    })
}

unsafe extern "C" fn action(id: u32) -> i32 {
    guarded!(status::ERR_UNSUPPORTED, {
        match id {
            1 => {
                let next = !SHOW_LABEL.load(Ordering::Relaxed);
                SHOW_LABEL.store(next, Ordering::Relaxed);
                if let Some(api) = host() {
                    let value = if next { "true" } else { "false" };
                    (api.config_set)(api.ctx, BorrowedStr::new("show_label"),
                                      BorrowedStr::new(value));
                    (api.request_redraw)(api.ctx);
                }
                status::OK
            }
            2 => status::OK,
            _ => status::ERR_UNSUPPORTED,
        }
    })
}

unsafe extern "C" fn settings_get(key: BorrowedStr, out: *mut u8, cap: usize) -> isize {
    guarded!(status::ERR_INVALID as isize, {
        if key.as_str() == "show_label" {
            write_out(SHOW_LABEL.load(Ordering::Relaxed).to_string().as_bytes(), out, cap)
        } else {
            status::ERR_INVALID as isize
        }
    })
}

unsafe extern "C" fn settings_set(key: BorrowedStr, value: BorrowedStr) -> i32 {
    guarded!(status::ERR_INVALID, {
        if key.as_str() == "show_label" {
            SHOW_LABEL.store(value.as_str().trim() == "true", Ordering::Relaxed);
            status::OK
        } else {
            status::ERR_INVALID
        }
    })
}

unsafe extern "C" fn state_export(out: *mut u8, cap: usize) -> isize {
    guarded!(0, {
        let json = format!("{{\"show_label\":{}}}", SHOW_LABEL.load(Ordering::Relaxed));
        write_out(json.as_bytes(), out, cap)
    })
}

unsafe extern "C" fn state_import(state: BorrowedStr) -> i32 {
    guarded!(status::ERR_INVALID, {
        SHOW_LABEL.store(!state.as_str().contains("\"show_label\":false"), Ordering::Relaxed);
        status::OK
    })
}

static VTABLE: PluginVTable = PluginVTable {
    version: wacisland_plugin_api::api_version(),
    init, shutdown, tick, event,
    slot_layout, slot_paint, slot_hit, action,
    settings_get, settings_set,
    state_export, state_import,
};

#[no_mangle] pub extern "C" fn wacisland_plugin_api_version() -> u32 {
    wacisland_plugin_api::api_version()
}
#[no_mangle] pub extern "C" fn wacisland_plugin_vtable() -> *const PluginVTable { &VTABLE }
#[no_mangle] pub extern "C" fn wacisland_plugin_manifest_len() -> usize { MANIFEST.len() }
#[no_mangle] pub extern "C" fn wacisland_plugin_manifest(out: *mut u8, cap: usize) -> isize {
    write_out(MANIFEST.as_bytes(), out, cap)
}
```

`capability` 常量在示例里被导入但未直接使用；真实插件应只声明自己需要的 capability，
未声明的能力调用会被宿主拒绝。

### 2.4 构建与部署

```powershell
cargo build --release
Copy-Item target\release\wacisland_plugin_hello.dll <Wacisland>\plugins\
Copy-Item manifest.json <Wacisland>\plugins\wacisland_plugin_hello.json
```

重启宿主，或在设置 → 插件页启用该插件。调试可用 `WACISLAND_DEV_INSTANCE=1` 并行运行，
日志在 `logs/wacisland.log`，标签为 `PLUGIN:com.example.hello`。

---

## 3. ABI 类型参考

### `BorrowedStr`

```rust
#[repr(C)]
pub struct BorrowedStr { pub ptr: *const u8, pub len: usize }
```

- UTF-8，不保证 NUL 结尾；用 `as_str()` 读取。
- **生命周期只到本次调用结束**；缓存请 `to_string()` 复制。
- 构造：`BorrowedStr::new(&text)`；空值：`BorrowedStr::EMPTY`。

### 输出缓冲区约定

所有写缓冲的函数（`config_get`、`settings_get`、`state_export`、`plugin_dir`、
`wacisland_plugin_manifest`）遵循同一约定：

| 返回值 | 含义 |
| --- | --- |
| `>= 0` | 实际写入字节数 |
| 负数 | 绝对值是需要的最小容量（`out == null` 或 `cap` 不足时不写入） |
| `status::ERR_DENIED` (`-1`) | 能力未声明；与“需要 1 字节”在数值上重叠，请以清单能力为准 |

实践建议：用足够大的栈缓冲（如 `[0u8; 256]`）一次读取；确需动态分配时先用
`cap = 0` 探测，再对返回负值取绝对值分配。

### 媒体与歌词快照

```rust
pub struct MediaInfo {
    pub has_session: u32, pub is_playing: u32,
    pub can_seek: u32, pub has_timeline: u32,
    pub position_secs: f64, pub duration_secs: f64,
    pub revision: u64,
    pub title: BorrowedStr, pub artist: BorrowedStr, pub album: BorrowedStr,
    pub app_id: BorrowedStr, pub display_app: BorrowedStr,
}

pub struct LyricInfo {
    pub active: u32, pub line_index: u32, pub line_count: u32,
    pub line_progress: f32,             // 当前行内 0.0–1.0
    pub line: BorrowedStr, pub next_line: BorrowedStr,
}
```

`artist` 在原始歌手为空时由宿主回退到专辑；`display_app` 优先为显示名。
`revision` 变化表示曲目切换，可用来触发缓存重建。

### 主题 `ThemeInfo`

```rust
pub struct ThemeInfo {
    pub is_dark: u32, pub scale: f32,
    pub text_primary: u32, pub text_secondary: u32, pub text_muted: u32,
    pub accent: u32, pub surface: u32, pub border: u32,
    pub surface_alpha: f32,
}
```

`scale = DPI / 96`，颜色 `0xAARRGGBB`。**不要硬编码颜色**，用主题字段配合
`color::with_alpha()`，才能同时兼容深色/浅色与不同 DPI。

### 槽位请求 `SlotLayout`

```rust
pub struct SlotLayout {
    pub width: f32,      // DIP；0 = 撑满可用宽度
    pub height: f32,     // DIP；0 = 撑满可用高度
    pub priority: i32,   // 同槽竞争优先级，0 时用 manifest.ui.priority
    pub opaque: u32,     // 非 0：插件自绘不透明背景
}
```

### 状态码

```rust
status::OK = 0
status::ERR_DENIED = -1    // 能力不足
status::ERR_INVALID = -2   // 空指针 / 非法参数 / 值不合法
status::ERR_BUSY = -3
status::ERR_UNSUPPORTED = -4
```

---

## 4. 能力位（capability）

清单里写文本名；未声明时对应 `HostApi` 调用返回 `ERR_DENIED`（`request_redraw` 与
`log` 会静默无操作）。

| 文本名 | 常量 | 控制的能力 |
| --- | --- | --- |
| `media.read` | `MEDIA_READ` | `media()` 读取媒体快照 |
| `media.control` | `MEDIA_CONTROL` | `media_control()` 播放/暂停/切歌/跳转 |
| `lyrics.read` | `LYRICS_READ` | `lyric()` 读取当前歌词 |
| `spectrum.read` | `SPECTRUM_READ` | `spectrum()` 读取 5 段电平 |
| `config.read` | `CONFIG_READ` | `config_get()` 读取插件私有配置 |
| `config.write` | `CONFIG_WRITE` | `config_set()` / `config_remove()` |
| `island.control` | `ISLAND_CONTROL` | `island_set_expanded()` |
| `toast` | `TOAST` | `toast()` 弹岛上通知 |
| `timer` | `TIMER` | `request_redraw()` 请求重绘 |
| `log` | `LOG` | `log()` 写宿主日志 |
| `http` | `HTTP` | 预留位，v1 不开放 |
| `settings.ui` | `SETTINGS_UI` | 生成插件设置页 |
| `island.ui` | `ISLAND_UI` | 参与岛屿绘制 |
| `image` | `IMAGE` | `image_load()` 解码 PNG/JPEG |

能力只影响宿主 API；`slot_layout` / `slot_paint` 是否被调用由 `ui.slots` 决定，
但仍应声明 `island.ui` 以保持意图清晰。

---

## 5. 槽位（slot）

`slot_layout(id, avail_w, avail_h, out)` 返回 `1` 表示接管；返回 `0` 表示让出。
`slot_paint` 的 `(x, y, w, h)` 是**画布绝对 DIP 矩形**，`slot_hit` 收到的是**相对该矩形的局部 DIP 坐标**。

| 名称 | 常量 | 何时绘制 | 宿主如何放置 |
| --- | --- | --- | --- |
| `idle` | `IDLE` | 收起态，且该段未被用户在信息栏中关闭 | 顶/底信息栏中作为一个可排序段；`avail_w` 最多 420，侧边为 28；声明宽度钳制 24–420 |
| `expanded_panel` | `EXPANDED_PANEL` | 展开态且未停留在任何详情卡 | `avail_h = pill.h * 0.55`，水平居中、贴底 8 DIP |
| `corner` | `CORNER` | 收起/展开都可能 | 右对齐、垂直居中；展开媒体且有频谱时右侧预留 30 DIP；高度钳制到 `pill.h/2` |
| `full` | `FULL` | 仅收起态 | 插件声明尺寸决定胶囊宽高：宽 72–屏幕宽−24，高 28–140 DIP |
| `detail` | `DETAIL` | 悬停或点击信息栏中该插件的段 | 展开卡内缩 12 DIP 的整卡矩形；尺寸由插件在 `slot_layout(DETAIL)` 声明，钳制宽 160–屏幕宽−48、高 72–220 |

细节：

- 只声明 `idle` 时，点击/悬停该段默认进入媒体详情；声明 `detail` 后才进入插件自绘详情页。
- 声明 `detail` 的插件，其 `IDLE` 段点击动作在悬停触发模式下仍会从详情页空白处回退调用
  （先尝试 `DETAIL` 自身动作，再回退 `IDLE`）；详情页上的齿轮等宿主控件不参与回退。
- `FULL` 与 `IDLE` 是互斥思路：前者整块接管、尺寸由插件决定；后者只是信息栏中的一段。
- 侧边（左/右）布局下 `idle` 只有 28 DIP 宽，建议 `avail_w < 60` 时直接返回 `0`
  或退化为一个小圆点。

---

## 6. 宿主 API 参考（`HostApi`）

`init` 收到 `*const HostApi`，应保存指针；所有函数都通过 `(api.fn)(api.ctx, …)` 调用。

### 数据读取

| 函数 | 签名 | 返回 | 能力 |
| --- | --- | --- | --- |
| `media` | `(ctx, *mut MediaInfo) -> i32` | `OK` / `ERR_DENIED` / `ERR_INVALID` | `media.read` |
| `media_control` | `(ctx, cmd: u32, arg: f64) -> i32` | 排入队列，返回 `OK` | `media.control` |
| `lyric` | `(ctx, *mut LyricInfo) -> i32` | 同上 | `lyrics.read` |
| `spectrum` | `(ctx, *mut f32, cap: usize) -> i32` | 实际写入的段数（≤5） | `spectrum.read` |

`media_cmd` 常量：`PLAY=0`、`PAUSE=1`、`TOGGLE=2`、`NEXT=3`、`PREVIOUS=4`、
`SEEK=5`（`arg` 为秒）、`CYCLE_SESSION=6`（`arg` 为方向）。

### 配置

| 函数 | 说明 | 能力 |
| --- | --- | --- |
| `config_get(ctx, key, out, cap) -> isize` | 读插件私有配置，值是 JSON 文本 | `config.read` |
| `config_set(ctx, key, value) -> i32` | 写 JSON 值，宿主异步落盘到 `wacisland.json` 的 `plugins.settings.<id>` | `config.write` |
| `config_remove(ctx, key) -> i32` | 删除键 | `config.write` |

配置键作用在**插件私有命名空间**，不会污染宿主配置；设置页修改的值与这里读写的是同一份数据。

### 岛屿与环境

| 函数 | 说明 | 能力 |
| --- | --- | --- |
| `island_set_expanded(ctx, i32) -> i32` | 1 展开 / 0 收起，排入队列 | `island.control` |
| `island_state(ctx) -> u32` | bit0 展开、bit1 可见、bit2 深色、bit3 性能模式；无能力限制 | — |
| `toast(ctx, title, body, icon) -> i32` | 弹岛上通知；标题截断 96 字符，正文 256 | `toast` |
| `request_redraw(ctx)` | 请求宿主重绘一次 | `timer` |
| `log(ctx, level, msg)` | 0=info、1=warn、其余=error | `log` |
| `theme(ctx, *mut ThemeInfo)` | 取当前主题 | — |
| `dpi(ctx) -> f32` | 取 DPI 比例 | — |
| `now_ms() -> u64` | 宿主启动以来的毫秒数，无 `ctx` 参数 | — |
| `plugin_dir(ctx, out, cap) -> isize` | 插件数据目录路径 | — |

`image_load(ctx, bytes, len, width, height) -> u32` 接受 PNG/JPEG 字节（≤8 MiB），
返回图片 id（0 失败）；`width/height` 只是建议值，实际尺寸由解码器决定。
需要 `image` 能力。`image_free(ctx, id)` 释放。

`http_get(ctx, url, timeout_ms) -> u32` 是 v1 预留位，始终返回 0；不要依赖。

> 副作用调用进入宿主队列，在主循环安全点执行，因此不会在插件回调内部造成重入。
> 调用后如果画面没立即变化，可再调用 `request_redraw(ctx)`（需 `timer` 能力）。

---

## 7. 绘制原语参考（`DrawApi`）

全部调用只在你当前 `slot_paint` 的矩形范围内生效，宿主会做裁剪；坐标与 `slot_paint` 一致。

| 函数 | 参数（除 `ctx`） | 说明 |
| --- | --- | --- |
| `fill_rrect` | `x, y, w, h, radius, argb` | 圆角填充 |
| `stroke_rrect` | `x, y, w, h, radius, stroke_width, argb` | 圆角描边 |
| `fill_circle` | `cx, cy, radius, argb` | 圆形填充 |
| `line` | `x1, y1, x2, y2, width, argb` | 线段 |
| `text` | `str, x, y, w, h, size, weight, argb, align -> f32` | 在矩形内**垂直居中**绘制，返回文本宽度 |
| `measure_text` | `str, size, weight, align -> f32` | 只测量，不绘制 |
| `image` | `id, x, y, w, h, radius, opacity, fit` | `fit` 参数当前被宿主忽略；图片按给定矩形拉伸，圆角由 `radius` 决定 |
| `push_clip` / `pop_clip` | `x, y, w, h, radius` | 轴对齐圆角裁剪，必须成对 |
| `progress` | `x, y, w, h, radius, ratio, track_argb, fill_argb` | 进度条轨道 + 填充 |

`text` 对齐：`text::ALIGN_LEFT / CENTER / RIGHT`；字重：
`WEIGHT_REGULAR(400) / MEDIUM(500) / SEMIBOLD(600)`。

---

## 8. 插件回调表（`PluginVTable`）

所有回调都必须由插件自己 `catch_unwind`；返回值按约定，不要抛 panic 穿过 FFI。

| 回调 | 签名 | 调用时机与约定 |
| --- | --- | --- |
| `init` | `(*const HostApi) -> i32` | 插件启用后首先调用；保存 `HostApi`、读配置、初始化状态；返回非 `OK` 视为加载失败 |
| `shutdown` | `()` | 禁用、卸载或热重载前；释放全部资源并清空 `HostApi` 指针 |
| `tick` | `(dt_secs: f32) -> i32` | 宿主每 100 ms 调用一次；做逻辑推进，不做绘制；返回非 `OK` 计入失败次数 |
| `event` | `(kind: u32, payload: BorrowedStr)` | 宿主状态变化或设置变化，见 [§10](#10-事件event) |
| `slot_layout` | `(id, avail_w, avail_h, *mut SlotLayout) -> i32` | **每帧**可能调用；必须无副作用地按当前内容声明尺寸；返回 0 让出 |
| `slot_paint` | `(id, *const DrawApi, *const ThemeInfo, x, y, w, h) -> i32` | 每帧绘制；返回 1 表示已绘制 |
| `slot_hit` | `(id, local_x, local_y) -> u32` | 鼠标点击时；局部坐标相对 `slot_paint` 矩形；返回 0 表示未命中 |
| `action` | `(id: u32) -> i32` | `slot_hit` 返回非零后，宿主调用；执行业务动作 |
| `settings_get` | `(key, out, cap) -> isize` | 保留接口；v1 宿主不主动调用，权威配置用 `config_get` 读 |
| `settings_set` | `(key, value: BorrowedStr) -> i32` | 用户在设置页改动该键后调用，`value` 是 JSON 文本 |
| `state_export` | `(out, cap) -> isize` | 热重载前导出状态字符串（建议自包含 JSON） |
| `state_import` | `(state: BorrowedStr) -> i32` | 新 DLL `init` 之后调用，恢复状态 |

`VTABLE.version` 必须填 `wacisland_plugin_api::api_version()`；主版本不一致宿主拒绝加载。

### 必须导出的符号

| 符号 | 签名 |
| --- | --- |
| `wacisland_plugin_api_version` | `extern "C" fn() -> u32` |
| `wacisland_plugin_vtable` | `extern "C" fn() -> *const PluginVTable` |
| `wacisland_plugin_manifest_len` | `extern "C" fn() -> usize` |
| `wacisland_plugin_manifest` | `extern "C" fn(*mut u8, usize) -> isize` |

`wacisland_plugin_state_len` / `wacisland_plugin_state` 在契约里保留，但 v1 热重载使用
`state_export` / `state_import` 回调，不必导出。

---

## 9. 设置界面 schema

`manifest.settings` 生成插件独立页签，`detail_settings` 生成同一页签下的「详情页」分区。
两者 schema 完全相同：

```json
[
  { "type": "toggle", "key": "show_label", "label": "显示文字",
    "description": "可选说明", "default": true },
  { "type": "slider", "key": "font_size", "label": "字号",
    "min": 11, "max": 22, "step": 0.5, "unit": "px", "default": 14 },
  { "type": "dropdown", "key": "style", "label": "样式",
    "options": [{"value":"a","label":"样式 A"}, "b"], "default": "a" },
  { "type": "button", "key": "refresh", "label": "立即刷新",
    "description": "点击触发 settings_set", "style": "primary" },
  { "type": "label", "text": "纯说明文字，没有 key" }
]
```

| 类型 | 字段 | 交付给 `settings_set` 的 JSON |
| --- | --- | --- |
| `toggle` | `key`, `label`, `description?`, `default?` | `true` / `false` |
| `slider` | `key`, `label`, `min?`, `max?`, `step?`, `unit?`, `default?` | 数字，按 step 吸附 |
| `dropdown` | `key`, `label`, `options?`, `default?` | 字符串（选项的 `value`） |
| `button` | `key`, `label`, `description?`, `style?` | 宿主写入字符串 `"click"` 并调用 `settings_set`，再发 `CONFIG_CHANGED` |
| `label` | `text` | 不产生键、不回调 |

`dropdown` 在设置页是点击循环切换，不弹出二级菜单。
`options` 支持纯字符串或 `{ "value", "label" }` 两种写法。

---

## 10. 事件（event）

| 常量 | 值 | v1 是否派发 | payload |
| --- | --- | --- | --- |
| `CONFIG_CHANGED` | 1 | 是 | `{"key":"<键名>"}` |
| `MEDIA_CHANGED` | 2 | 是 | `{}` |
| `LYRICS_CHANGED` | 3 | 是 | `{}` |
| `THEME_CHANGED` | 4 | 是 | `{}` |
| `SETTINGS_ACTION` | 5 | 否（保留） | 注释称设置控件 key |
| `HTTP_RESULT` | 6 | 否（`http` 未启用） | `{"id":u32,"status":i32,"body_len":usize}` |
| `ISLAND_STATE` | 7 | 否（保留） | — |
| `ENABLED` | 8 | 是 | `{}`；插件首次启用与热重载后都会派发 |
| `DISABLED` | 9 | 是 | `{}`；用户在设置页关闭插件时派发 |

事件广播给所有已启用插件；`payload` 只在本次回调内有效。

---

## 11. 热重载与状态迁移

DLL 或同名 JSON 清单变更后约 900 ms，宿主执行：

1. `state_export(null, 0)` 探测长度 → 分配缓冲 → `state_export(buf, len)`；
2. `shutdown`；
3. 卸载旧 DLL 副本，复制新 DLL 到 `%TEMP%\wacisland-plugins\` 并加载；
4. `init`（新 `HostApi` 指针）；
5. `state_import(state)`。

状态字符串上限 1 MiB，超过会被丢弃。请保证 `state_export` 输出自包含 JSON，
`shutdown` 释放所有资源，`init` 不假定旧状态仍在。

---

## 12. 稳定性与边界

- 每个回调都有宿主 SEH 包裹，但插件内部仍必须 `catch_unwind`。
- 连续 3 次回调失败会触发熔断，插件自动禁用并记录 `last_error`。
- `tick` / `slot_paint` 应控制在 1 ms 量级；不要在回调里阻塞、创建线程后调用 `HostApi`。
- `HostApi` / `DrawApi` 只在主线程回调内有效。
- 插件与宿主同进程，无内存隔离；只安装可信插件。
- v1 不开放网络（`http` 位仅占位）。
- 侧栏插件超过 9 个时导航行高压缩，超过 14 个不可见，建议单机器插件数 ≤ 7。

---

## 13. 常见问题排查

| 现象 | 检查 |
| --- | --- |
| 宿主提示 “not a Wacisland plugin” | 缺少 4 个必需导出符号之一 |
| “ABI mismatch” | `wacisland_plugin_api_version()` 主版本与宿主不同 |
| “manifest rejected” | JSON 非法，或 `id` 含非法字符；同名 `.json` 会覆盖 DLL 内嵌清单 |
| 设置页没有插件标签页 | 清单未声明 `settings.ui` 能力 |
| 点插件段没进详情页 | 清单未声明 `detail` 槽位，或该段在信息栏设置里被关闭 |
| 详情页尺寸不生效 | 只在 `slot_layout(DETAIL)` 返回正值；返回 0 表示沿用可用空间；宿主会钳制 |
| `config_get` 返回 -1 | 未声明 `config.read`，或该键不存在 |
| `request_redraw` 无效 | 未声明 `timer` 能力 |
| 图像不显示 | 未声明 `image`；字节数 > 8 MiB；或图片 id 已 `image_free` |
| 重载后状态丢失 | `state_export` / `state_import` 未实现，或状态超过 1 MiB |
| 插件段在侧边模式不可见 | `avail_w = 28`，`slot_layout(IDLE)` 应返回 0 或退化为小圆点 |

调试命令：

```powershell
$env:WACISLAND_DEV_INSTANCE = "1"
.\target\release\Wacisland.exe
# 日志：logs/wacisland.log，标签 PLUGIN:<插件 id>
```
