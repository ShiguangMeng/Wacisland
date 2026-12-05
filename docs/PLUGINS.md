# Wacisland 插件开发指南

Wacisland 插件是以 `cdylib` 形式编译的 Rust 动态库。宿主通过版本化的 C ABI 加载插件，
向插件提供一组受控的宿主能力与绘制原语；插件不接触任何裸 `HWND` 或 COM 指针。

| 项目 | 位置 |
| --- | --- |
| ABI 契约 crate | `crates/wacisland-plugin-api` |
| 宿主实现 | `src/plugin/` |
| 插件安装目录 | 与 `Wacisland.exe` 同级的 `plugins/` |
| 插件数据目录 | `plugins/<插件 id>/` |
| 示例插件 | `examples/plugin-clock/` |
| API 逐项参考与完整示例 | [`PLUGIN_API.md`](./PLUGIN_API.md) |
| Rust 新手从零教程 | [`PLUGIN_TUTORIAL.md`](./PLUGIN_TUTORIAL.md) |

## 1. 快速开始

```powershell
# 1. 复制示例插件作为起点
Copy-Item -Recurse examples\plugin-clock my-plugin
cd my-plugin

# 2. 修改 Cargo.toml 的包名与 lib.name，修改 manifest.json 的 id
cargo build --release

# 3. 部署到宿主目录
Copy-Item target\release\my_plugin.dll ..\plugins\
Copy-Item manifest.json ..\plugins\my_plugin.json
```

宿主启动时扫描 `plugins/*.dll`。清单优先读取同名的 `plugins/<dll 名>.json`，缺失时回退到
DLL 导出的 `wacisland_plugin_manifest`。

## 2. 导出符号

插件必须导出以下符号，名称固定：

| 符号 | 签名 | 说明 |
| --- | --- | --- |
| `wacisland_plugin_api_version` | `extern "C" fn() -> u32` | `(major << 16) \| minor`，major 不匹配时宿主拒绝加载 |
| `wacisland_plugin_vtable` | `extern "C" fn() -> *const PluginVTable` | 回调表，须为 `'static` |
| `wacisland_plugin_manifest_len` | `extern "C" fn() -> usize` | 清单 JSON 字节数 |
| `wacisland_plugin_manifest` | `extern "C" fn(*mut u8, usize) -> isize` | 写入清单，返回实际写入长度 |

## 3. 清单格式

```json
{
  "id": "com.example.clock",
  "name": "示例时钟",
  "version": "1.0.0",
  "author": "Wacisland",
  "description": "一句话说明",
  "min_host": "0.5.0",
  "capabilities": ["config.read", "config.write", "island.ui", "settings.ui", "log"],
  "ui": {
    "slots": ["idle", "detail"],
    "priority": 10
  },
  "settings": []
}
```

- `id` 只允许 `a-z0-9._-`，长度不超过 64，用作数据目录名。
- `min_host` 低于宿主版本时拒绝加载。
- `ui.slots` 声明接管的槽位；同槽位多插件按 `priority` 竞争，数值大者胜出。
- `enabled` 缺省 `true`；用户可在设置页覆盖。
- `hot_reload` 缺省 `true`，DLL 变更后自动重载。
- `detail_settings` 与 `settings` 结构相同，但只显示在插件设置页的「详情页」分区，
  用于声明该插件详情页自己的配置项，不影响岛上收起态。

## 4. 能力位

未声明能力的调用返回 `ERR_DENIED`，不会静默降级。

| 名称 | 作用 |
| --- | --- |
| `media.read` | 读取当前媒体会话快照 |
| `media.control` | 播放、暂停、切歌、跳转 |
| `lyrics.read` | 读取当前歌词行、下一行与行内进度 |
| `spectrum.read` | 读取 5 段实时频谱电平 |
| `config.read` | 读取插件私有配置键 |
| `config.write` | 写入/删除插件私有配置键 |
| `island.control` | 展开/收起灵动岛 |
| `toast` | 在岛上弹出通知 |
| `timer` | 需要宿主重绘（`request_redraw`） |
| `log` | 写入 `logs/wacisland.log`，标签为 `PLUGIN:<id>` |
| `settings.ui` | 在设置页生成独立标签页 |
| `island.ui` | 参与岛屿绘制 |
| `image` | 提交 PNG/JPEG 字节并由宿主解码为位图 |
| `http` | 预留，v1 未启用 |

## 5. 槽位

槽位坐标统一为**画布绝对 DIP**：`slot_paint` 的 `(x, y, w, h)` 是插件可用的矩形，
绘制原语也使用同一坐标系。

| 槽位 | 生效条件 | 宿主定位 |
| --- | --- | --- |
| `IDLE` | 无媒体会话、无 Toast、未展开 | 矩形在胶囊内居中 |
| `EXPANDED_PANEL` | 灵动岛展开 | 矩形水平居中、贴近底部 |
| `CORNER` | 始终（媒体播放时自动为右侧频谱留 30 DIP） | 右对齐、垂直居中 |
| `FULL` | 未展开时整块接管 | 插件返回的 `width`/`height` 决定胶囊尺寸，宿主钳制在 72–屏幕宽、28–140 DIP |
| `DETAIL` | 点击信息栏中该插件的段 | 展开卡内缩进 12 DIP 的整卡矩形；插件决定全部内容，宿主只叠齿轮与边框 |

`FULL` 槽返回 `width`/`height` 为 0 时视为不接管。示例插件已实现 `FULL` 分支，
把 `manifest.json` 的 `ui.slots` 改为 `["full"]` 重新部署即可体验整块接管。

详情页尺寸由插件在 `slot_layout(DETAIL, avail_w, avail_h, out)` 里声明：
`out.width` / `out.height` 为 DIP，宿主据此设置展开卡的目标宽高并用弹簧过渡；`0` 表示沿用可用空间。
宿主会把声明值钳制在合理范围内（宽 160–屏幕宽−48，高 72–220）。示例插件按当前时间与
`detail_show_hint` 设置自测尺寸，关闭提示文字后卡片会同时变窄变矮。

内置组件（媒体与歌词、时钟、小雨助手）的详情页同样按内容测量自适应：
宽度取标题/问候语/时间文本实测宽度加内边距，高度按「详情页」设置页里启用的元素计算。

声明 `detail` 后，点击或悬停信息栏里该插件的段会直接展开到插件详情页：该页由 `DETAIL` 槽位整卡绘制，
与媒体详情、内置的时钟/小雨卡互斥；未声明 `detail` 的插件，点击其段仍进入媒体详情。
详情页里的按钮通过 `slot_hit` 返回动作 id，宿主照常调用 `action(id)`。

命中测试通过 `slot_hit`：宿主先按槽位矩形裁剪，再传入**相对该矩形的局部坐标**；
返回值是非零动作 id，宿主随即调用 `action(id)`。

## 6. 宿主 API

`HostApi` 在 `init` 时传入，插件应保存其指针但**不得跨线程使用**。

```rust
// 媒体快照
(api.media)(api.ctx, &mut info);          // 字符串指针仅在下次刷新前有效
(api.media_control)(api.ctx, media_cmd::TOGGLE, 0.0);

// 歌词与频谱
(api.lyric)(api.ctx, &mut lyric);
(api.spectrum)(api.ctx, buf.as_mut_ptr(), 5);

// 配置（JSON 值，两段式写入：先传空缓冲拿长度）
let need = (api.config_get)(api.ctx, BorrowedStr::new("font_size"), out.as_mut_ptr(), out.len());
(api.config_set)(api.ctx, BorrowedStr::new("font_size"), BorrowedStr::new("16"));

// 岛控制与通知
(api.island_set_expanded)(api.ctx, 1);
(api.toast)(api.ctx, title, body, 0);
(api.request_redraw)(api.ctx);

// 环境
(api.theme)(api.ctx, &mut theme);         // 颜色按 0xAARRGGBB 交付
(api.dpi)(api.ctx);
(api.now_ms)();
```

副作用调用（媒体控制、展开、Toast、重绘、配置写入）会进入宿主队列，在下一次主循环
安全点执行，因此不会在插件回调内部重入。

## 7. 绘制原语

`DrawApi` 只提供几何与文本，不暴露任何 D2D 接口：

| 函数 | 参数 |
| --- | --- |
| `fill_rrect` | `ctx, x, y, w, h, radius, argb` |
| `stroke_rrect` | `ctx, x, y, w, h, radius, stroke_width, argb` |
| `fill_circle` | `ctx, cx, cy, radius, argb` |
| `line` | `ctx, x1, y1, x2, y2, width, argb` |
| `text` | `ctx, str, x, y, w, h, size, weight, argb, align -> f32` |
| `measure_text` | `ctx, str, size, weight, align -> f32` |
| `image` | `ctx, image_id, x, y, w, h, radius, opacity, fit` |
| `push_clip` / `pop_clip` | 轴对齐矩形裁剪，需成对调用 |
| `progress` | `ctx, x, y, w, h, radius, ratio, track_argb, fill_argb` |

配色请使用 `ThemeInfo` 提供的字段，以保证深色/浅色主题一致。图片按中心方形裁剪，
最大 256 px，超出部分丢弃。

## 8. 设置页

插件在 `manifest.settings` 声明 schema，宿主为每个插件生成独立标签页：

```json
[
  { "type": "toggle", "key": "show_seconds", "label": "显示秒", "default": true },
  { "type": "slider", "key": "font_size", "label": "字号", "min": 11, "max": 22, "step": 0.5, "unit": "px", "default": 14 },
  { "type": "dropdown", "key": "clock_style", "label": "时间格式",
    "options": [{"value":"24h","label":"24 小时制"},{"value":"12h","label":"12 小时制"}], "default": "24h" },
  { "type": "button", "key": "refresh_now", "label": "立即刷新", "style": "primary" },
  { "type": "label", "text": "说明文字" }
]
```

配置值由宿主持久化在 `wacisland.json` 的 `plugins.settings.<id>`，插件可通过
`config_get` 读取。用户在设置页修改后，宿主调用插件的 `settings_set(key, json)`；
插件自行 `config_set` 写入时，宿主同样落盘。

`dropdown` 在设置页呈现为点击循环切换，不弹出二级菜单。

## 9. 热重载与状态迁移

插件目录下的 DLL 变更后（约 900 ms 内），宿主执行：

1. `state_export` 取回插件状态字符串；
2. `shutdown` 释放资源；
3. 卸载旧副本；
4. 复制新 DLL 到 `%TEMP%\wacisland-plugins\` 并重新加载；
5. `init` 后调用 `state_import` 恢复状态。

因此插件应保证 `shutdown` 释放全部资源、`state_export` 输出自包含 JSON。
修改清单后同样会被重载（清单随 DLL 一起重新解析）。

## 9.5 收起态信息栏

宿主可以把多个内容段拼成一条收起态胶囊（顶/底横向，左/右纵向）。参与拼接的内容段：

| 段 id | 来源 | 说明 |
| --- | --- | --- |
| `builtin.media` | 内置 | 封面 + 歌名（可含频谱） |
| `builtin.lyrics` | 内置 | 当前歌词行 |
| `builtin.clock` | 内置 | 时间 |
| `plugin:<id>` | 插件 | 该插件的 `IDLE` 槽 |

插件侧要点：

- `slot_layout(IDLE, avail_w, avail_h, ...)` 的 `avail_w` 在顶/底为 420，在左/右为 28。
  请按传入宽度自适应；建议 `avail_w < 60` 时退化为图标或状态点，否则内容会被裁切。
- 顺序与开关由用户在「设置 → 布局与交互 → 收起态信息栏」调整，插件无需声明顺序。
- 段被关闭后宿主不再调用该插件的 `slot_layout` / `slot_paint`。
- 媒体段之外的内容都不参与模糊过渡，应保持轻量绘制。

## 10. 稳定性约定

- 每个回调都会被宿主包裹 SEH；插件内部请自行 `catch_unwind`，避免 panic 越过 FFI。
- 编译插件时保持 `panic = "unwind"`（默认），不要设成 `abort`。
- 连续 3 次回调失败会触发熔断，插件被自动禁用并记录 `last_error`。
- 回调不得阻塞：单次 `tick` / `slot_paint` 应控制在 1 ms 量级。
- 不要在回调里创建线程后继续调用 `HostApi`，宿主只保证主线程调用安全。

## 11. 调试

```powershell
# 与已安装版本并行运行，避免单实例互斥
$env:WACISLAND_DEV_INSTANCE = "1"
.\Wacisland.exe --settings
```

日志位于 `logs/wacisland.log`，插件日志标签为 `PLUGIN:<id>`。

## 12. 已知边界

- v1 不提供网络能力，`http` 位仅占位。
- 插件与宿主同进程，无内存隔离；只应安装可信插件。
- `FULL` 槽的尺寸请求在展开态不生效，展开布局仍由宿主决定。
- 侧栏在插件超过 9 个时自动压缩行高，超过 14 个将不可见，建议单机插件数控制在 7 个以内。
