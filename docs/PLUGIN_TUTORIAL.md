# 从零做一个 Wacisland 插件（Rust 新手向）

这份教程假设你**没写过 Rust**，只要会复制命令、改几行文本，就能做出一个能在灵动岛上
显示文字的插件。每一步都给出完整命令和文件，不需要先学完 Rust。

> 目标：做一个「Hello 插件」——待机时在灵动岛上显示 `HELLO`，鼠标移上去进入插件详情页，
> 点一下切换文字显示/隐藏，设置页里有一个开关。
>
> 完成后你可以直接改这份代码做自己的插件。API 的逐项说明见 [`PLUGIN_API.md`](./PLUGIN_API.md)。

---

## 第 0 步：你需要准备什么

| 需要 | 说明 |
| --- | --- |
| Windows 10/11 x64 | 插件是 64 位 DLL，宿主也是 x64 |
| Rust 工具链 | 提供 `cargo` / `rustc`，负责编译 |
| Visual Studio Build Tools | 提供 Windows 上的链接器 `link.exe` |
| 一个文本编辑器 | VS Code 最省事，记事本也可以 |
| Wacisland 本体 | `Wacisland.exe` 和 `plugins` 目录 |

---

## 第 1 步：安装 Rust 环境

### 1.1 安装 Rust

1. 打开 <https://rustup.rs/>
2. 下载并运行 `rustup-init.exe`
3. 安装界面直接按回车选择默认（**default, stable**）即可
4. 安装完成后**关闭并重新打开** PowerShell，让环境变量生效

### 1.2 安装 Windows 编译组件

Rust 在 Windows 上默认用 MSVC 工具链，还需要 Visual Studio 的 C++ 构建工具：

1. 下载「Visual Studio Build Tools 2022」：
   <https://visualstudio.microsoft.com/downloads/#build-tools-for-visual-studio-2022>
2. 安装时勾选：
   - **使用 C++ 的桌面开发**（Desktop development with C++）
   - 右侧细节里确认包含 **MSVC v143**、**Windows 11 SDK（或 Windows 10 SDK）**
3. 点安装，完成后重启电脑一次最稳妥

### 1.3 验证环境

打开 PowerShell，依次运行：

```powershell
rustc -V
cargo -V
rustup target list --installed
```

预期输出类似下面这样（版本号可以不同）：

```text
rustc 1.99.1 (...)
cargo 1.99.1 (...)
x86_64-pc-windows-msvc
```

如果最后一行没有 `x86_64-pc-windows-msvc`，手动安装：

```powershell
rustup target add x86_64-pc-windows-msvc
```

> 本仓库的 Rust 工具链在 `~/.cargo/bin`，如果你的 PowerShell 找不到 `cargo`，
> 先把这个目录加入 PATH，或直接用完整路径 `C:\Users\<你的用户名>\.cargo\bin\cargo.exe`。

### 1.4（可选）装编辑器

VS Code：<https://code.visualstudio.com/>

扩展搜索安装：**rust-analyzer**。不装也能写代码，只是没有自动提示。

---

## 第 2 步：创建插件项目

### 2.1 用 cargo 生成项目骨架

找一个方便的位置，例如 `D:\my-plugins`，在 PowerShell 里运行：

```powershell
cd D:\
mkdir my-plugins
cd my-plugins
cargo new --lib --vcs none wacisland-plugin-hello
cd wacisland-plugin-hello
```

目录结构：

```text
wacisland-plugin-hello/
├── Cargo.toml        # 项目配置：名字、依赖、编译方式
└── src/
    └── lib.rs        # 插件代码
```

### 2.2 改写 `Cargo.toml`

用编辑器打开 `Cargo.toml`，**全部替换**为下面内容。注意把
`wacisland-plugin-api` 的 `path` 指向你本机 Wacisland 仓库的位置：

```toml
[package]
name = "wacisland-plugin-hello"
version = "1.0.0"
edition = "2021"

[lib]
# 最终产物是 wacisland_plugin_hello.dll
name = "wacisland_plugin_hello"
crate-type = ["cdylib"]

[dependencies]
# 指向 Wacisland 仓库里的 ABI 契约 crate
wacisland-plugin-api = { path = "D:/Meng/Documents/Zhaogmz/Wacisland/crates/wacisland-plugin-api" }

# 独立 workspace：不要让宿主项目把这个插件一起编译
[workspace]

[profile.release]
opt-level = "z"
lto = true
codegen-units = 1
strip = true
```

> `path` 用正斜杠 `/` 或双反斜杠 `\\`，不要写单个 `\`。
> 如果你把插件项目放进 `Wacisland/examples/` 下，就可以用相对路径 `../../crates/wacisland-plugin-api`。

### 2.3 新建 `manifest.json`

在项目根目录（和 `Cargo.toml` 同级）新建文件 `manifest.json`，内容：

```json
{
  "id": "com.example.hello",
  "name": "Hello 插件",
  "version": "1.0.0",
  "author": "you",
  "description": "从零教程示例：灵动岛待机显示 HELLO",
  "min_host": "0.6.0",
  "capabilities": [
    "config.read",
    "config.write",
    "island.ui",
    "settings.ui",
    "timer",
    "log",
    "island.control"
  ],
  "ui": {
    "slots": ["idle", "detail"],
    "priority": 10
  },
  "settings": [
    {
      "type": "toggle",
      "key": "show_label",
      "label": "显示文字",
      "default": true
    }
  ],
  "detail_settings": [
    {
      "type": "label",
      "text": "详情页尺寸由插件自己声明。"
    }
  ]
}
```

这个文件告诉宿主：插件叫什么、要用哪些能力、上哪些岛位、设置页长什么样。
每个字段的完整说明见 [`PLUGIN_API.md` §2.2 和 §9](./PLUGIN_API.md)。

---

## 第 3 步：写代码

打开 `src/lib.rs`，把自动生成的内容**全部删掉**，粘贴下面代码。

代码看起来多，但分成几块后就很好理解，后面会逐块解释。

```rust
use std::ffi::c_void;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

use wacisland_plugin_api::{
    slot, status, text, BorrowedStr, DrawApi, HostApi,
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
        return -(bytes.len() as isize);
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
                if avail_w < 60.0 { return 0; }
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
                    color_with_alpha(theme.surface, 0.22));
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

// helper：把 0xAARRGGBB 的 alpha 换成比例
fn color_with_alpha(c: u32, alpha: f32) -> u32 {
    let a = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
    (c & 0x00FF_FFFF) | (a << 24)
}

unsafe extern "C" fn slot_hit(slot_id: u32, _x: f32, _y: f32) -> u32 {
    guarded!(0, {
        match slot_id {
            slot::IDLE => 1,
            slot::DETAIL => 2,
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

### 代码分块解释

**① 固定开头**

- `use ...`：把需要的类型从 API crate 引进来。
- `MANIFEST`：`include_str!` 在编译时把 `manifest.json` 塞进 DLL。
- `HOST`：保存宿主给你的 API 指针。
- `SHOW_LABEL`：插件自己的状态（是否显示文字）。
- `guarded!`：每个回调都包一层，防止插件 panic 把宿主带崩。
- `write_out`：给宿主写字符串的通用小工具。

**② 生命周期回调**

- `init`：宿主启用插件时调用。这里保存 `HostApi`，读回上次保存的 `show_label`。
- `shutdown`：插件卸载或热重载前调用，把 `HOST` 清空。
- `tick`：宿主每 100 ms 调用一次。这个插件没有定时逻辑，直接返回 OK。
- `event`：宿主状态变化通知，这里只写日志。

**③ 上岛绘制**

- `slot_layout`：告诉宿主“我要多大地方”。`IDLE` 是待机胶囊里的一段，`DETAIL` 是详情页。
- `slot_paint`：真正画图。拿到的 `x/y/w/h` 是可以使用的矩形，直接按这个坐标画。
  - `fill_circle` 画圆点。
  - `text` 写字，最后两个参数是字号和颜色。
- `slot_hit`：点击时返回动作编号。`1` = 点待机段，`2` = 点详情页。
- `action`：执行编号对应的动作。这里 `1` 切换文字显示并写回配置。

**④ 设置与状态**

- `settings_set`：用户在设置页切换开关时调用，更新插件内部状态。
- `settings_get`：v1 宿主不主动调用，保留即可。
- `state_export` / `state_import`：DLL 热重载时保存/恢复状态。

**⑤ 导出符号**

最后 4 个 `#[no_mangle] pub extern "C" fn ...` 是宿主找到插件的入口，
名字**不能改**。少一个宿主就会提示 “not a Wacisland plugin”。

---

## 第 4 步：构建（编译成 DLL）

在项目目录打开 PowerShell：

```powershell
cd D:\my-plugins\wacisland-plugin-hello
cargo build --release
```

看到类似输出就成功：

```text
Finished `release` profile [optimized] target(s) in ...
```

产物位置：

```text
D:\my-plugins\wacisland-plugin-hello\target\release\wacisland_plugin_hello.dll
```

> 如果提示找不到 `link.exe` 或 `cannot find linker`，说明第 1.2 步的 Visual Studio Build Tools
> 没装好；重新勾选“使用 C++ 的桌面开发”再装一次。
>
> 如果提示找不到 `wacisland-plugin-api`，检查 `Cargo.toml` 里 `path` 是否指向正确目录。

---

## 第 5 步：部署到 Wacisland

假设 Wacisland 在 `D:\Wacisland`，并且里面有 `plugins` 文件夹。

```powershell
# 如果 plugins 目录不存在，先创建
mkdir D:\Wacisland\plugins -Force

# 复制 DLL 和清单
Copy-Item D:\my-plugins\wacisland-plugin-hello\target\release\wacisland_plugin_hello.dll `
          D:\Wacisland\plugins\

Copy-Item D:\my-plugins\wacisland-plugin-hello\manifest.json `
          D:\Wacisland\plugins\wacisland_plugin_hello.json
```

注意第二行的文件名：**必须和 DLL 文件名同 stem**，只把 `.dll` 换成 `.json`。
宿主优先读这个 JSON；删掉它才会用 DLL 里内嵌的清单。

---

## 第 6 步：启用并看到效果

1. 启动/重启 `D:\Wacisland\Wacisland.exe`
2. 鼠标移到灵动岛上 → 点右上角齿轮 → 打开设置
3. 左侧找到 **Hello 插件** → 打开开关（清单里 `enabled` 缺省为 true，一般已开启）
4. 回到 **布局与交互** → 滚到 **收起态信息栏** → 找到 `plugin:com.example.hello` → 打开
5. 灵动岛上应出现一个小圆点 + `HELLO`

验证交互：

| 操作 | 预期 |
| --- | --- |
| 鼠标悬停在 `HELLO` 段上约 100 ms | 展开插件详情页，显示 `Hello · 插件详情页` |
| 点击 `HELLO` 段 | `HELLO` 文字隐藏/显示切换 |
| 设置 → Hello 插件 → 显示文字 | 同步控制文字是否显示 |

---

## 第 7 步：改代码并热重载

比如把显示文字从 `HELLO` 改成 `HI`：

1. 编辑 `src/lib.rs`，把两处 `"HELLO"` 改成 `"HI"`
2. 重新构建：

```powershell
cargo build --release
```

3. 覆盖 DLL：

```powershell
Copy-Item target\release\wacisland_plugin_hello.dll D:\Wacisland\plugins\ -Force
```

4. 不用重启 Wacisland。约 900 ms 后宿主会检测到 DLL 变化，自动执行：
   导出状态 → 卸载旧插件 → 加载新插件 → 恢复状态。

如果改的是 `manifest.json`，还要同时覆盖 `plugins\wacisland_plugin_hello.json`。

---

## 第 8 步：做自己的插件（改哪里）

| 想做的事 | 改哪里 |
| --- | --- |
| 改插件名字/ID | `manifest.json` 的 `name` / `id`；`Cargo.toml` 的 `name` / `lib.name` |
| 换上岛内容 | `slot_paint` 的 `slot::IDLE` 分支 |
| 改占位宽度 | `slot_layout` 的 `slot::IDLE` 返回值 |
| 改详情页内容/尺寸 | `slot_layout` 和 `slot_paint` 的 `slot::DETAIL` 分支 |
| 加点按钮/开关 | `manifest.json` 的 `settings`，并在 `settings_set` 里处理对应 key |
| 读媒体/歌词信息 | 在 `manifest.json` 加 `media.read` / `lyrics.read` 能力，在回调里调 `HostApi` |
| 控制播放 | 加 `media.control` 能力，调 `media_control(ctx, media_cmd::TOGGLE, 0.0)` |
| 弹通知 | 加 `toast` 能力，调 `toast(ctx, title, body, 0)` |

更完整的 API 说明见 [`PLUGIN_API.md`](./PLUGIN_API.md)。

---

## 第 9 步：出问题怎么查

### 先看日志

```text
D:\Wacisland\logs\wacisland.log
```

搜索 `PLUGIN` 或你的插件 id，例如：

```text
[PLUGIN:com.example.hello] hello plugin initialized
```

### 常见现象

| 现象 | 原因与处理 |
| --- | --- |
| 宿主提示 “not a Wacisland plugin” | 4 个导出函数少了一个，或名字拼错 |
| “ABI mismatch” | 宿主 API 主版本变了，重新用最新的 `wacisland-plugin-api` 编译 |
| “manifest rejected” | `manifest.json` 不是合法 JSON，或 `id` 含大写/空格；只允许小写字母、数字、`.`、`_`、`-` |
| 设置里没有插件页 | 清单没写 `settings.ui` 能力 |
| 岛上没有插件段 | 清单没写 `idle` 槽位，或信息栏设置里把该段关了 |
| 点击段没反应 | `slot_hit` 返回 0，或 `action` 里没处理对应编号 |
| `config_get` 返回 -1 | 未声明 `config.read`，或这个键还没写过 |
| `request_redraw` 没效果 | 未声明 `timer` 能力 |
| 详情页尺寸不对 | 只在 `slot_layout(DETAIL)` 返回正值才生效；返回 0 表示由宿主决定 |
| 图片不显示 | 未声明 `image` 能力；字节超过 8 MiB；或 id 已释放 |
| 改了 DLL 但没变化 | 等 900 ms；确认覆盖的是 `plugins` 目录里的那份，不是 target 目录 |

### 并行调试（不影响已装版本）

```powershell
$env:WACISLAND_DEV_INSTANCE = "1"
D:\Wacisland\Wacisland.exe
```

这样会用一个独立互斥体，可以同时开两个 Wacisland。

---

## 附录：命令速查

```powershell
# 进入项目
cd D:\my-plugins\wacisland-plugin-hello

# 编译
cargo build --release

# 部署（DLL + 清单）
Copy-Item target\release\wacisland_plugin_hello.dll D:\Wacisland\plugins\ -Force
Copy-Item manifest.json D:\Wacisland\plugins\wacisland_plugin_hello.json -Force

# 查看插件日志
Select-String -Path D:\Wacisland\logs\wacisland.log -Pattern "com.example.hello"
```

到这里你应该已经能独立修改、编译和部署插件了。下一步可以直接读
[`PLUGIN_API.md`](./PLUGIN_API.md) 了解每个 API 的细节。
