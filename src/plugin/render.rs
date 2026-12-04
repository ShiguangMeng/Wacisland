//! 把插件绘制接入岛屿画布。

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::c_void;

use windows::Win32::Graphics::Direct2D::{ID2D1Bitmap1, ID2D1DeviceContext5};
use wacisland_plugin_api::{DrawApi, ThemeInfo};

use crate::plugin::draw;

use crate::gfx::GpuContext;
use crate::island::renderer::Rect;
use crate::plugin::{self, draw::DrawSession, CallCtx};

thread_local! {
    static IMAGE_STORE: RefCell<HashMap<u32, ID2D1Bitmap1>> = RefCell::new(HashMap::new());
}

/// 解码本帧新提交的插件图片。
pub fn sync_images(gpu: &GpuContext, dc: &ID2D1DeviceContext5) {
    if !plugin::any_image_pending() {
        return;
    }
    let pending = plugin::take_pending_images();
    if pending.is_empty() {
        return;
    }
    IMAGE_STORE.with(|store| {
        draw::decode_images(gpu, dc, pending, &mut store.borrow_mut());
    });
    plugin::clear_image_flag();
}

/// 在 `rect` 内绘制指定插件槽位，返回是否实际绘制。
pub fn paint(
    idx: usize,
    slot_id: u32,
    gpu: &GpuContext,
    dc: &ID2D1DeviceContext5,
    theme: &ThemeInfo,
    rect: Rect,
) -> bool {
    if rect.w <= 1.0 || rect.h <= 1.0 {
        return false;
    }
    let painted = IMAGE_STORE.with(|store| {
        let store_ref = store.borrow();
        let Some(mut session) = DrawSession::new(gpu, dc, &store_ref) else {
            return false;
        };
        let mut api: DrawApi = draw::api();
        api.ctx = &mut session as *mut DrawSession as *mut c_void;
        unsafe {
            session.dc.PushAxisAlignedClip(
                &windows::Win32::Graphics::Direct2D::Common::D2D_RECT_F {
                    left: rect.x,
                    top: rect.y,
                    right: rect.x + rect.w,
                    bottom: rect.y + rect.h,
                },
                windows::Win32::Graphics::Direct2D::D2D1_ANTIALIAS_MODE_PER_PRIMITIVE,
            );
        }
        let ok = plugin::paint_slot(idx, slot_id, &api, theme, rect.x, rect.y, rect.w, rect.h);
        unsafe {
            session.dc.PopAxisAlignedClip();
        }
        ok
    });
    painted
}

/// 用当前的调用上下文计算槽位布局。
pub fn claim(slot_id: u32, ctx: &CallCtx, avail_w: f32, avail_h: f32) -> Option<(usize, Rect)> {
    let claim = plugin::claim_slot(slot_id, ctx, avail_w, avail_h)?;
    let w = if claim.layout.width > 0.0 {
        claim.layout.width.min(avail_w)
    } else {
        avail_w
    };
    let h = if claim.layout.height > 0.0 {
        claim.layout.height.min(avail_h)
    } else {
        avail_h
    };
    Some((
        claim.idx,
        Rect {
            x: 0.0,
            y: 0.0,
            w: w.max(1.0),
            h: h.max(1.0),
        },
    ))
}

thread_local! {
    /// 本帧实际绘制的槽位，用于命中测试。按绘制顺序入栈，后绘制者优先。
    static ACTIVE: RefCell<Vec<(u32, usize, Rect)>> = RefCell::new(Vec::new());
}

pub fn begin_frame() {
    ACTIVE.with(|a| a.borrow_mut().clear());
}

/// 记录某槽位已由插件绘制，坐标相对胶囊左上角，单位为 DIP。
pub fn note(slot_id: u32, idx: usize, rect: Rect) {
    ACTIVE.with(|a| {
        let mut list = a.borrow_mut();
        list.retain(|entry| !(entry.0 == slot_id && entry.1 == idx));
        list.push((slot_id, idx, rect));
    });
}

/// 命中测试：`x`/`y` 为相对胶囊左上角的 DIP 坐标。
pub fn hit(x: f32, y: f32) -> Option<(u32, usize, u32)> {
    let candidates = ACTIVE.with(|a| a.borrow().clone());
    for (slot_id, idx, rect) in candidates.into_iter().rev() {
        let inside = x >= rect.x && y >= rect.y && x <= rect.x + rect.w && y <= rect.y + rect.h;
        if !inside {
            continue;
        }
        let action = plugin::hit_slot(idx, slot_id, x - rect.x, y - rect.y);
        if action != 0 {
            return Some((slot_id, idx, action));
        }
    }
    None
}

pub fn active_rect(slot_id: u32) -> Option<Rect> {
    ACTIVE.with(|a| {
        a.borrow()
            .iter()
            .rev()
            .find(|entry| entry.0 == slot_id)
            .map(|entry| entry.2)
    })
}

/// 释放所有插件位图（插件卸载或 GPU 恢复时调用）。
pub fn release() {
    IMAGE_STORE.with(|store| {
        store.borrow_mut().clear();
    });
}

pub fn has(slot_id: u32) -> bool {
    plugin::has_slot(slot_id)
}
