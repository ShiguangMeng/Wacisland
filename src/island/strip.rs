//! 收起态信息栏：把多个内容段拼接在同一条胶囊里。
//!
//! 顶/底为横向排列，左/右为纵向排列。段宽由持有测量能力的调用方给出，
//! 本模块只负责顺序与几何，不接触绘制。

use crate::island::renderer::Rect;

pub const ROW_H: f32 = 28.0;
/// 横向两端内边距。
pub const EDGE_PAD: f32 = 10.0;
/// 纵向两端内边距。
pub const SIDE_PAD: f32 = 4.0;
/// 封面/图标边长。
pub const GLYPH: f32 = 18.0;
/// 侧边模式的胶囊宽度。
pub const SIDE_W: f32 = 28.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegmentKind {
    /// 媒体与歌词合并单元：封面 · 歌词/歌名 · 频谱。
    Media,
    Clock,
    Plugin(usize),
}

#[derive(Debug, Clone)]
pub struct Segment {
    pub id: String,
    pub kind: SegmentKind,
    pub rect: Rect,
    /// 媒体标题、歌词或时钟文本；插件段为空。
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct Strip {
    pub segments: Vec<Segment>,
    pub width: f32,
    pub height: f32,
    pub vertical: bool,
}

/// 调用方测量出的单段宽度请求。
pub struct Measured {
    pub id: String,
    pub kind: SegmentKind,
    pub width: f32,
    pub text: String,
}

pub fn layout_horizontal(items: Vec<Measured>, spacing: f32) -> Strip {
    let spacing = spacing.max(0.0);
    let count = items.len();
    let mut x = EDGE_PAD;
    let mut segments = Vec::with_capacity(count);
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            x += spacing;
        }
        let width = item.width.max(8.0);
        segments.push(Segment {
            id: item.id,
            kind: item.kind,
            text: item.text,
            rect: Rect {
                x,
                y: 0.0,
                w: width,
                h: ROW_H,
            },
        });
        x += width;
    }
    let width = if count == 0 {
        EDGE_PAD * 2.0
    } else {
        x + EDGE_PAD
    };
    Strip {
        segments,
        width,
        height: ROW_H,
        vertical: false,
    }
}

pub fn layout_vertical(items: Vec<Measured>, spacing: f32) -> Strip {
    let spacing = spacing.max(0.0);
    let count = items.len();
    let mut y = SIDE_PAD;
    let mut segments = Vec::with_capacity(count);
    for (i, item) in items.into_iter().enumerate() {
        if i > 0 {
            y += spacing;
        }
        segments.push(Segment {
            id: item.id,
            kind: item.kind,
            text: item.text,
            rect: Rect {
                x: 0.0,
                y,
                w: SIDE_W,
                h: ROW_H,
            },
        });
        y += ROW_H;
    }
    let height = if count == 0 {
        SIDE_PAD * 2.0
    } else {
        y + SIDE_PAD
    };
    Strip {
        segments,
        width: SIDE_W,
        height,
        vertical: true,
    }
}

impl Strip {
    pub fn is_empty(&self) -> bool {
        self.segments.is_empty()
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<&Segment> {
        self.segments
            .iter()
            .find(|s| x >= s.rect.x && x <= s.rect.x + s.rect.w && y >= s.rect.y && y <= s.rect.y + s.rect.h)
    }
}
