//! 绘图代理：插件只拿到这张函数表，不接触任何 COM 指针。
//!
//! 宿主在调用前创建 `DrawSession`，把 `&mut DrawSession` 作为 `ctx` 传入。
//! 所有坐标单位为 DIP，原点为传入矩形的左上角。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::core::HSTRING;
use windows::Foundation::Numerics::Matrix3x2;
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_POINT_2F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Bitmap1, ID2D1DeviceContext5, ID2D1SolidColorBrush, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_ELLIPSE, D2D1_INTERPOLATION_MODE_LINEAR,
    D2D1_LAYER_OPTIONS1_NONE, D2D1_LAYER_PARAMETERS1, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteTextFormat, IDWriteTextLayout, DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT, DWRITE_TEXT_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_LEADING, DWRITE_TEXT_ALIGNMENT_TRAILING, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;

use wacisland_plugin_api::{text, BorrowedStr, DrawApi};

use crate::gfx::album_art::AlbumArt;
use crate::gfx::GpuContext;

pub struct DrawSession<'a> {
    pub gpu: &'a GpuContext,
    pub dc: &'a ID2D1DeviceContext5,
    pub brush: ID2D1SolidColorBrush,
    pub images: &'a HashMap<u32, ID2D1Bitmap1>,
    clip_depth: u32,
}

impl<'a> DrawSession<'a> {
    pub fn new(
        gpu: &'a GpuContext,
        dc: &'a ID2D1DeviceContext5,
        images: &'a HashMap<u32, ID2D1Bitmap1>,
    ) -> Option<Self> {
        let brush = unsafe { dc.CreateSolidColorBrush(&argb(0xFFFFFFFF), None).ok()? };
        Some(Self {
            gpu,
            dc,
            brush,
            images,
            clip_depth: 0,
        })
    }

    fn set_color(&self, color: u32, alpha: f32) {
        let c = argb(color);
        let a = (c.a * alpha.clamp(0.0, 1.0) * 255.0).round() / 255.0;
        unsafe {
            let _ = self.brush.SetColor(&D2D1_COLOR_F {
                r: c.r,
                g: c.g,
                b: c.b,
                a,
            });
        }
    }
}

pub fn argb(color: u32) -> D2D1_COLOR_F {
    let a = ((color >> 24) & 0xFF) as f32 / 255.0;
    let r = ((color >> 16) & 0xFF) as f32 / 255.0;
    let g = ((color >> 8) & 0xFF) as f32 / 255.0;
    let b = (color & 0xFF) as f32 / 255.0;
    D2D1_COLOR_F { r, g, b, a }
}

fn session<'a>(ctx: *mut c_void) -> Option<&'a mut DrawSession<'a>> {
    if ctx.is_null() {
        return None;
    }
    Some(unsafe { &mut *(ctx as *mut DrawSession<'a>) })
}

fn utf16(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

// 文本格式缓存：key = (字号×10, 字重, 对齐)。
thread_local! {
    static FORMATS: RefCell<HashMap<(u32, u32, u32), IDWriteTextFormat>> = RefCell::new(HashMap::new());
}

fn text_format(
    gpu: &GpuContext,
    size: f32,
    weight: u32,
    align: u32,
) -> Option<IDWriteTextFormat> {
    let key = ((size * 10.0).round() as u32, weight, align);
    if let Some(fmt) = FORMATS.with(|f| f.borrow().get(&key).cloned()) {
        return Some(fmt);
    }
    let family = crate::gfx::windows_version().ui_text_font();
    let h_align: DWRITE_TEXT_ALIGNMENT = match align {
        text::ALIGN_CENTER => DWRITE_TEXT_ALIGNMENT_CENTER,
        text::ALIGN_RIGHT => DWRITE_TEXT_ALIGNMENT_TRAILING,
        _ => DWRITE_TEXT_ALIGNMENT_LEADING,
    };
    let fmt = gpu
        .create_text_format(
            family,
            size,
            DWRITE_FONT_WEIGHT(weight as i32),
            h_align,
            DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
            true,
        )
        .ok()?;
    FORMATS.with(|f| {
        f.borrow_mut().insert(key, fmt.clone());
    });
    Some(fmt)
}

unsafe extern "C" fn draw_fill_rrect(
    ctx: *mut c_void,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    color: u32,
) {
    let Some(s) = session(ctx) else { return };
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    s.set_color(color, 1.0);
    unsafe {
        s.dc.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                radiusX: r.min(w * 0.5),
                radiusY: r.min(h * 0.5),
            },
            &s.brush,
        );
    }
}

unsafe extern "C" fn draw_stroke_rrect(
    ctx: *mut c_void,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    r: f32,
    width: f32,
    color: u32,
) {
    let Some(s) = session(ctx) else { return };
    if w <= 0.0 || h <= 0.0 || width <= 0.0 {
        return;
    }
    s.set_color(color, 1.0);
    unsafe {
        s.dc.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                radiusX: r.min(w * 0.5),
                radiusY: r.min(h * 0.5),
            },
            &s.brush,
            width,
            None,
        );
    }
}

unsafe extern "C" fn draw_fill_circle(ctx: *mut c_void, cx: f32, cy: f32, radius: f32, color: u32) {
    let Some(s) = session(ctx) else { return };
    if radius <= 0.0 {
        return;
    }
    s.set_color(color, 1.0);
    let center = D2D_POINT_2F { x: cx, y: cy };
    unsafe {
        s.dc
            .FillEllipse(
                &D2D1_ELLIPSE {
                    point: center,
                    radiusX: radius,
                    radiusY: radius,
                },
                &s.brush,
            );
    }
}

unsafe extern "C" fn draw_line(
    ctx: *mut c_void,
    x1: f32,
    y1: f32,
    x2: f32,
    y2: f32,
    width: f32,
    color: u32,
) {
    let Some(s) = session(ctx) else { return };
    s.set_color(color, 1.0);
    unsafe {
        s.dc.DrawLine(
            D2D_POINT_2F { x: x1, y: y1 },
            D2D_POINT_2F { x: x2, y: y2 },
            &s.brush,
            width.max(0.5),
            None,
        );
    }
}

unsafe extern "C" fn draw_text_impl(
    ctx: *mut c_void,
    value: BorrowedStr,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    size: f32,
    weight: u32,
    color: u32,
    align: u32,
) -> f32 {
    let Some(s) = session(ctx) else { return 0.0 };
    let content = value.as_str();
    if content.is_empty() || w <= 0.0 || h <= 0.0 || size <= 0.0 {
        return 0.0;
    }
    let Some(fmt) = text_format(s.gpu, size, weight, align) else {
        return 0.0;
    };
    s.set_color(color, 1.0);
    let wide = utf16(content);
    unsafe {
        let rt: &windows::Win32::Graphics::Direct2D::ID2D1RenderTarget = s.dc;
        rt.DrawText(
            &wide,
            &fmt,
            &D2D_RECT_F {
                left: x,
                top: y,
                right: x + w,
                bottom: y + h,
            },
            &s.brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
    measure_impl(s, content, size, weight)
}

fn measure_impl(s: &DrawSession, content: &str, size: f32, weight: u32) -> f32 {
    let Some(fmt) = text_format(s.gpu, size, weight, text::ALIGN_LEFT) else {
        return 0.0;
    };
    let wide = utf16(content);
    unsafe {
        let Ok(layout) = s.gpu.dwrite_factory.CreateTextLayout(
            &wide,
            &fmt,
            4096.0,
            4096.0,
        ) else {
            return 0.0;
        };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        if layout.GetMetrics(&mut metrics).is_err() {
            return 0.0;
        }
        metrics.width
    }
}

unsafe extern "C" fn draw_measure_text(
    ctx: *mut c_void,
    value: BorrowedStr,
    size: f32,
    weight: u32,
    _align: u32,
) -> f32 {
    let Some(s) = session(ctx) else { return 0.0 };
    measure_impl(s, value.as_str(), size, weight)
}

unsafe extern "C" fn draw_image_impl(
    ctx: *mut c_void,
    id: u32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    opacity: f32,
    _fit: u32,
) {
    let Some(s) = session(ctx) else { return };
    let Some(bitmap) = s.images.get(&id) else {
        return;
    };
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    unsafe {
        if radius > 0.5 {
            let Ok(factory) = s.dc.GetFactory() else { return };
            let Ok(geom) = factory.CreateRoundedRectangleGeometry(&D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                radiusX: radius.min(w * 0.5),
                radiusY: radius.min(h * 0.5),
            }) else {
                return;
            };
            let params = D2D1_LAYER_PARAMETERS1 {
                contentBounds: D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                },
                geometricMask: std::mem::ManuallyDrop::new(Some(geom.into())),
                maskAntialiasMode: D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
                maskTransform: Matrix3x2::identity(),
                opacity: opacity.clamp(0.0, 1.0),
                opacityBrush: std::mem::ManuallyDrop::new(None),
                layerOptions: D2D1_LAYER_OPTIONS1_NONE,
            };
            s.dc.PushLayer(&params, None);
            let _ = s.dc.DrawBitmap(
                bitmap,
                Some(&D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                }),
                opacity.clamp(0.0, 1.0),
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
            s.dc.PopLayer();
        } else {
            let _ = s.dc.DrawBitmap(
                bitmap,
                Some(&D2D_RECT_F {
                    left: x,
                    top: y,
                    right: x + w,
                    bottom: y + h,
                }),
                opacity.clamp(0.0, 1.0),
                D2D1_INTERPOLATION_MODE_LINEAR,
                None,
                None,
            );
        }
    }
}

unsafe extern "C" fn draw_push_clip(
    ctx: *mut c_void,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    _radius: f32,
) {
    let Some(s) = session(ctx) else { return };
    unsafe {
        s.dc.PushAxisAlignedClip(
            &D2D_RECT_F {
                left: x,
                top: y,
                right: x + w.max(0.0),
                bottom: y + h.max(0.0),
            },
            D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
        );
    }
    s.clip_depth += 1;
}

unsafe extern "C" fn draw_pop_clip(ctx: *mut c_void) {
    let Some(s) = session(ctx) else { return };
    if s.clip_depth == 0 {
        return;
    }
    s.clip_depth -= 1;
    unsafe { s.dc.PopAxisAlignedClip() };
}

unsafe extern "C" fn draw_progress(
    ctx: *mut c_void,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    ratio: f32,
    track: u32,
    fill: u32,
) {
    let Some(s) = session(ctx) else { return };
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let r = radius.min(h * 0.5);
    unsafe {
        draw_fill_rrect(ctx, x, y, w, h, r, track);
        let filled = (w * ratio.clamp(0.0, 1.0)).max(if ratio > 0.0 { h } else { 0.0 });
        if filled > 0.0 {
            draw_fill_rrect(ctx, x, y, filled.min(w), h, r, fill);
        }
    }
    let _ = s;
}

pub fn api() -> DrawApi {
    DrawApi {
        version: wacisland_plugin_api::api_version(),
        ctx: std::ptr::null_mut(),
        fill_rrect: draw_fill_rrect,
        stroke_rrect: draw_stroke_rrect,
        fill_circle: draw_fill_circle,
        line: draw_line,
        text: draw_text_impl,
        measure_text: draw_measure_text,
        image: draw_image_impl,
        push_clip: draw_push_clip,
        pop_clip: draw_pop_clip,
        progress: draw_progress,
    }
}

/// 把插件提交的图片字节解码成 GPU 位图。每次渲染前调用一次。
pub fn decode_images(
    _gpu: &GpuContext,
    dc: &ID2D1DeviceContext5,
    pending: Vec<(u32, crate::plugin::host::PendingImage)>,
    store: &mut HashMap<u32, ID2D1Bitmap1>,
) {
    for (id, image) in pending {
        // 插件可通过重新提交同 id 覆盖旧图。
        store.remove(&id);
        let Ok(art) = AlbumArt::decode(&image.bytes) else {
            crate::logger::warn(
                "PLUGIN",
                &format!("[{}] image {} failed to decode", image.owner, id),
            );
            continue;
        };
        if let Ok(bitmap) = art.upload(dc) {
            store.insert(id, bitmap);
        }
    }
}

pub fn release_images(store: &mut HashMap<u32, ID2D1Bitmap1>) {
    store.clear();
}

/// 保持 DLL 与 windows 类型引用，避免未使用告警。
pub fn _unused(_: IDWriteTextLayout, _: ID2D1Bitmap1) {
    let _ = DXGI_FORMAT_UNKNOWN;
    let _ = HSTRING::new();
}
