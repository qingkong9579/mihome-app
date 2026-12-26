//! 概况带 sparkline、30 分钟功率曲线与悬停读数，全部用 GPUI 画布本地绘制。
//! 数据为确定性演示序列（见 `product-facts.md`），不访问网络。

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::{
    AnyElement, App, Bounds, FontWeight, InteractiveElement as _, IntoElement, MouseMoveEvent,
    ParentElement as _, PathBuilder, Pixels, Rgba, StatefulInteractiveElement as _, Styled as _,
    Window, canvas, div, point, px, relative, rgb, rgba,
};

use crate::theme::FONT_MONO;

/// 与网页方向稿一致的平滑波形：基值 + 多频正弦叠加。
pub fn wave(base: f32, amp: f32, seed: f32, count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| {
            base + (i as f32 * 0.55 + seed).sin() * amp
                + (i as f32 * 0.21 + seed * 2.1).sin() * amp * 0.55
                + (i as f32 * 1.37 + seed).sin() * amp * 0.18
        })
        .collect()
}

pub fn station_series() -> Vec<f32> {
    wave(45.6, 0.9, 0.5, 44)
}

pub fn plug_series() -> Vec<f32> {
    wave(47.0, 1.3, 1.6, 44)
}

// ───────────────────────── 悬停读数 ─────────────────────────

/// 图表悬停回调：`Some(index)` 表示指针落在第 index 个采样点，`None` 表示离开图表。
pub type HoverCb = Rc<dyn Fn(Option<usize>, &mut App)>;

/// 交给图表的悬停绑定：采样点数、当前高亮下标（来自应用状态）与更新回调。
#[derive(Clone)]
pub struct HoverBind {
    pub n: usize,
    pub active: Option<usize>,
    pub cb: HoverCb,
}

/// 指针位置到采样下标的映射：折线按端点等分，柱状按每根柱子的区间取整。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pick {
    Line,
    Bars,
}

/// 读数浮层的位置。
#[derive(Clone, Copy)]
pub enum TipPlacement {
    /// 大图：在图表顶部跟随悬停 x 位置（靠近右缘时翻到左侧）。
    FollowX,
    /// 小 sparkline：浮在图表右上方，`bottom` 是相对图表底边的距离（px）。
    AboveRight { bottom: f32 },
}

#[derive(Clone, Copy)]
pub struct TipStyle {
    placement: TipPlacement,
    compact: bool,
}

impl TipStyle {
    pub fn follow() -> Self {
        Self {
            placement: TipPlacement::FollowX,
            compact: false,
        }
    }

    pub fn above_right(bottom: f32) -> Self {
        Self {
            placement: TipPlacement::AboveRight { bottom },
            compact: true,
        }
    }
}

pub struct TipRow {
    pub color: Option<Rgba>,
    pub label: Option<String>,
    pub value: String,
}

impl TipRow {
    pub fn new(color: Option<Rgba>, label: Option<String>, value: impl Into<String>) -> Self {
        Self {
            color,
            label,
            value: value.into(),
        }
    }
}

/// 悬停浮层内容：一行标题（时间 / 日期）+ 一行或多行读数。
pub struct ChartTip {
    pub title: String,
    pub rows: Vec<TipRow>,
}

impl ChartTip {
    pub fn single(title: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            rows: vec![TipRow::new(None, None, value)],
        }
    }

    pub fn single_colored(title: impl Into<String>, value: impl Into<String>, color: Rgba) -> Self {
        Self {
            title: title.into(),
            rows: vec![TipRow::new(Some(color), None, value)],
        }
    }

    pub fn rows(title: impl Into<String>, rows: Vec<TipRow>) -> Self {
        Self {
            title: title.into(),
            rows,
        }
    }
}

fn tip_box(tip: ChartTip, compact: bool) -> gpui_kit::Div {
    let mut root = v_flex()
        .rounded(px(8.))
        .bg(rgba(0x1B1C22F5))
        .px(px(if compact { 7. } else { 9. }))
        .py(px(if compact { 4. } else { 6. }))
        .gap(px(2.))
        .whitespace_nowrap();
    if compact {
        let mut row = h_flex().items_center().gap(px(5.));
        if !tip.title.is_empty() {
            row = row.child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(10.))
                    .line_height(relative(1.2))
                    .text_color(rgba(0xFFFFFFA6))
                    .child(tip.title),
            );
        }
        for r in tip.rows {
            if let Some(c) = r.color {
                row = row.child(div().size(px(5.5)).rounded_full().bg(c).flex_none());
            }
            row = row.child(
                div()
                    .font_family(FONT_MONO)
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_height(relative(1.2))
                    .text_color(rgb(0xFFFFFF))
                    .child(r.value),
            );
        }
        return root.child(row);
    }
    if !tip.title.is_empty() {
        root = root.child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(if compact { 10. } else { 10.5 }))
                .line_height(relative(1.2))
                .text_color(rgba(0xFFFFFFA6))
                .child(tip.title),
        );
    }
    for r in tip.rows {
        let mut row = h_flex().items_center().gap(px(6.));
        if let Some(c) = r.color {
            row = row.child(div().size(px(6.)).rounded_full().bg(c).flex_none());
        }
        let has_label = r.label.is_some();
        if let Some(label) = r.label {
            row = row
                .child(
                    div()
                        .text_size(px(10.5))
                        .line_height(relative(1.2))
                        .text_color(rgba(0xFFFFFFB8))
                        .child(label),
                )
                .child(div().flex_1());
        }
        row = row.child(
            div()
                .font_family(FONT_MONO)
                .text_size(px(if compact { 11. } else { 11.5 }))
                .font_weight(FontWeight::SEMIBOLD)
                .line_height(relative(1.2))
                .text_color(rgb(0xFFFFFF))
                .when(!compact && has_label, |s| s.ml(px(12.)))
                .child(r.value),
        );
        root = root.child(row);
    }
    root
}

fn place_tip(tip: ChartTip, style: TipStyle, ratio: f32) -> AnyElement {
    let bubble = tip_box(tip, style.compact);
    let wrap = div().absolute();
    let wrap = match style.placement {
        TipPlacement::FollowX => {
            if ratio <= 0.62 {
                wrap.top(px(3.)).left(relative(ratio)).ml(px(8.))
            } else {
                wrap.top(px(3.)).right(relative(1.0 - ratio)).mr(px(8.))
            }
        }
        TipPlacement::AboveRight { bottom } => wrap.right(px(0.)).bottom(px(bottom)),
    };
    wrap.child(bubble).into_any_element()
}

/// 图表外壳：记录画布几何、把鼠标位置换算成采样下标，并在悬停时叠加读数浮层。
fn chart_shell(
    id: &'static str,
    pick: Pick,
    geom: Rc<Cell<(f32, f32)>>,
    hover: Option<HoverBind>,
    plot: AnyElement,
    tip: Option<(ChartTip, TipStyle, f32)>,
) -> AnyElement {
    let mut root = div().id(id).relative().size_full().child(plot);
    if let Some(h) = hover {
        root = root.cursor_crosshair();
        let n = h.n.max(1);
        let g = geom.clone();
        let cb_move = h.cb.clone();
        root = root.on_mouse_move(move |ev: &MouseMoveEvent, _window, cx| {
            let (ox, w) = g.get();
            if w <= 0.0 {
                return;
            }
            let ratio = ((ev.position.x.as_f32() - ox) / w).clamp(0.0, 1.0);
            let idx = match pick {
                Pick::Line => (ratio * n.saturating_sub(1) as f32).round() as usize,
                Pick::Bars => (ratio * n as f32).floor() as usize,
            };
            cb_move(Some(idx.min(n - 1)), cx);
        });
        let cb_leave = h.cb.clone();
        root = root.on_hover(move |hovered: &bool, _window, cx| {
            if !*hovered {
                cb_leave(None, cx);
            }
        });
        if let Some((tip, style, ratio)) = tip {
            root = root.child(place_tip(tip, style, ratio));
        }
    }
    root.into_any_element()
}

fn paint_circle(window: &mut Window, cx: f32, cy: f32, r: f32, color: Rgba) {
    let k = 0.552_284_8 * r;
    let mut p = PathBuilder::fill();
    p.move_to(point(px(cx + r), px(cy)));
    p.cubic_bezier_to(
        point(px(cx), px(cy + r)),
        point(px(cx + r), px(cy + k)),
        point(px(cx + k), px(cy + r)),
    );
    p.cubic_bezier_to(
        point(px(cx - r), px(cy)),
        point(px(cx - k), px(cy + r)),
        point(px(cx - r), px(cy + k)),
    );
    p.cubic_bezier_to(
        point(px(cx), px(cy - r)),
        point(px(cx - r), px(cy - k)),
        point(px(cx - k), px(cy - r)),
    );
    p.cubic_bezier_to(
        point(px(cx + r), px(cy)),
        point(px(cx + k), px(cy - r)),
        point(px(cx + r), px(cy - k)),
    );
    p.close();
    if let Ok(path) = p.build() {
        window.paint_path(path, color);
    }
}

fn paint_hover_line(window: &mut Window, x: f32, top: f32, bottom: f32) {
    let mut line = PathBuilder::stroke(px(1.0));
    line.move_to(point(px(x), px(top)));
    line.line_to(point(px(x), px(bottom)));
    if let Ok(path) = line.build() {
        window.paint_path(path, rgba(0x1B1C2245));
    }
}

/// 悬停采样点上的圆点：白色描边 + 系列色内心。
fn paint_highlight(window: &mut Window, x: f32, y: f32, color: Rgba) {
    paint_circle(window, x, y, 4.8, rgba(0xFFFFFFF0));
    paint_circle(window, x, y, 2.9, color);
}

fn smooth_stroke(pts: &[(f32, f32)], width: f32) -> PathBuilder {
    let mut path = PathBuilder::stroke(px(width));
    if pts.is_empty() {
        return path;
    }
    path.move_to(point(px(pts[0].0), px(pts[0].1)));
    if pts.len() == 2 {
        path.line_to(point(px(pts[1].0), px(pts[1].1)));
        return path;
    }
    for i in 1..pts.len() - 1 {
        let ctrl = pts[i];
        let next = pts[i + 1];
        path.curve_to(
            point(px((ctrl.0 + next.0) / 2.0), px((ctrl.1 + next.1) / 2.0)),
            point(px(ctrl.0), px(ctrl.1)),
        );
    }
    let last = pts[pts.len() - 1];
    path.line_to(point(px(last.0), px(last.1)));
    path
}

fn smooth_area(pts: &[(f32, f32)], bottom: f32) -> PathBuilder {
    let mut path = PathBuilder::fill();
    if pts.is_empty() {
        return path;
    }
    let first = pts[0];
    path.move_to(point(px(first.0), px(bottom)));
    path.line_to(point(px(first.0), px(first.1)));
    for i in 1..pts.len() - 1 {
        let ctrl = pts[i];
        let next = pts[i + 1];
        path.curve_to(
            point(px((ctrl.0 + next.0) / 2.0), px((ctrl.1 + next.1) / 2.0)),
            point(px(ctrl.0), px(ctrl.1)),
        );
    }
    let last = pts[pts.len() - 1];
    path.line_to(point(px(last.0), px(last.1)));
    path.line_to(point(px(last.0), px(bottom)));
    path.close();
    path
}

fn draw_sparkline(
    bounds: Bounds<Pixels>,
    values: &[f32],
    color: Rgba,
    bars: bool,
    hovered: Option<usize>,
    window: &mut Window,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let ox = bounds.origin.x.as_f32();
    let oy = bounds.origin.y.as_f32();
    if values.is_empty() || w <= 0.0 || h <= 0.0 {
        return;
    }
    let min = values.iter().cloned().fold(f32::INFINITY, f32::min);
    let max = values.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
    let span = (max - min).max(0.001);
    if bars {
        let step = w / values.len() as f32;
        for (i, v) in values.iter().enumerate() {
            let bh = 4.0 + ((v - min) / span) * (h - 6.0);
            let bw = (step - 2.4).max(1.5);
            let x = ox + i as f32 * step + 1.2;
            let y = oy + h - bh;
            let mut p = PathBuilder::fill();
            p.move_to(point(px(x), px(y)));
            p.line_to(point(px(x + bw), px(y)));
            p.line_to(point(px(x + bw), px(y + bh)));
            p.line_to(point(px(x), px(y + bh)));
            p.close();
            if let Ok(path) = p.build() {
                let alpha = 0.28 + 0.55 * (i as f32 / values.len() as f32);
                let alpha = if hovered == Some(i) { 1.0 } else { alpha };
                window.paint_path(path, color.opacity(alpha));
            }
        }
        if let Some(i) = hovered.filter(|i| *i < values.len()) {
            let v = values[i];
            let bh = 4.0 + ((v - min) / span) * (h - 6.0);
            let x = ox + i as f32 * step + step * 0.5;
            let y = oy + h - bh;
            paint_hover_line(window, x, oy, oy + h);
            paint_highlight(window, x, y, color);
        }
        return;
    }
    let n = values.len();
    let pts: Vec<(f32, f32)> = values
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let x = ox + (i as f32 / (n.saturating_sub(1).max(1)) as f32) * w;
            let y = oy + 3.0 + (1.0 - (v - min) / span) * (h - 8.0);
            (x, y)
        })
        .collect();
    if let Ok(path) = smooth_area(&pts, oy + h).build() {
        window.paint_path(path, color.opacity(0.10));
    }
    if let Ok(path) = smooth_stroke(&pts, 1.4).build() {
        window.paint_path(path, color);
    }
    if let Some(i) = hovered.filter(|i| *i < n) {
        let (x, y) = pts[i];
        paint_hover_line(window, x, oy, oy + h);
        paint_highlight(window, x, y, color);
    }
}

/// 迷你曲线 / 柱线（概况带、健康页、聚焦视图共用），带悬停十字线与读数浮层。
///
/// - `values`：绘图数据；
/// - `hover`：`None` 时图表不可悬停（例如只有常量占位）；
/// - `tip_for`：给定采样下标返回该位置的读数（标题 + 数值）。
pub fn sparkline(
    id: &'static str,
    values: Vec<f32>,
    color: Rgba,
    bars: bool,
    hover: Option<HoverBind>,
    style: TipStyle,
    tip_for: impl Fn(usize) -> ChartTip,
) -> AnyElement {
    let n = values.len();
    let pick = if bars { Pick::Bars } else { Pick::Line };
    let active = hover
        .as_ref()
        .and_then(|h| h.active)
        .filter(|i| *i < n);
    let geom = Rc::new(Cell::new((0.0f32, 0.0f32)));
    let geom_paint = geom.clone();
    let plot = canvas(
        move |bounds, _window, _cx| {
            geom_paint.set((bounds.origin.x.as_f32(), bounds.size.width.as_f32()));
        },
        move |bounds, _, window, _cx| {
            draw_sparkline(bounds, &values, color, bars, active, window);
        },
    )
    .size_full()
    .into_any_element();
    let tip = active.map(|i| {
        let ratio = match pick {
            Pick::Bars => (i as f32 + 0.5) / n.max(1) as f32,
            Pick::Line => i as f32 / n.saturating_sub(1).max(1) as f32,
        };
        (tip_for(i), style, ratio)
    });
    chart_shell(id, pick, geom, hover, plot, tip)
}

fn draw_main(
    bounds: Bounds<Pixels>,
    station: &[f32],
    plug: &[f32],
    total: &[f32],
    y_max: f32,
    hovered: Option<usize>,
    window: &mut Window,
) {
    let w = bounds.size.width.as_f32();
    let h = bounds.size.height.as_f32();
    let ox = bounds.origin.x.as_f32();
    let oy = bounds.origin.y.as_f32();
    if w <= 0.0 || h <= 0.0 {
        return;
    }
    let pad_t = 4.0;
    let pad_b = 2.0;
    let ymax = y_max.max(1.0);
    let y_of = |v: f32| -> f32 { pad_t + (1.0 - v.clamp(0.0, ymax) / ymax) * (h - pad_t - pad_b) };
    // 端点留 4px 余量，保证右侧菱形标记不被画布裁掉。
    let x_of = |i: usize, n: usize| -> f32 {
        ox + 4.0 + (i as f32 / (n.saturating_sub(1).max(1)) as f32) * (w - 8.0)
    };

    // 网格
    for k in 0..=4 {
        let gy = oy + pad_t + (k as f32 / 4.0) * (h - pad_t - pad_b);
        let mut grid = PathBuilder::stroke(px(1.0));
        grid.move_to(point(px(ox + 4.0), px(gy)));
        grid.line_to(point(px(ox + w - 4.0), px(gy)));
        if let Ok(path) = grid.build() {
            window.paint_path(path, rgba(0x00000013));
        }
    }

    let n = total.len();
    if n == 0 {
        return;
    }
    // 合计：淡填充 + 细灰线
    let total_pts: Vec<(f32, f32)> = total
        .iter()
        .enumerate()
        .map(|(i, v)| (x_of(i, n), oy + y_of(*v)))
        .collect();
    if let Ok(path) = smooth_area(&total_pts, oy + h).build() {
        window.paint_path(path, rgba(0x5B5F6D0E));
    }
    if let Ok(path) = smooth_stroke(&total_pts, 1.2).build() {
        window.paint_path(path, rgba(0x5B5F6DB3));
    }
    // 充电站
    let station_pts: Vec<(f32, f32)> = station
        .iter()
        .enumerate()
        .map(|(i, v)| (x_of(i, n), oy + y_of(*v)))
        .collect();
    if let Ok(path) = smooth_stroke(&station_pts, 1.8).build() {
        window.paint_path(path, rgba(0x0A8BBDF2));
    }
    // 插座
    let plug_pts: Vec<(f32, f32)> = plug
        .iter()
        .enumerate()
        .map(|(i, v)| (x_of(i, n), oy + y_of(*v)))
        .collect();
    if let Ok(path) = smooth_stroke(&plug_pts, 1.8).build() {
        window.paint_path(path, rgba(0xC27A00F2));
    }

    // 悬停：竖线 + 三条曲线上的采样点
    if let Some(i) = hovered.filter(|i| *i < n) {
        let x = x_of(i, n);
        paint_hover_line(window, x, oy, oy + h);
        for (vals, c) in [
            (station, rgba(0x0A8BBD)),
            (plug, rgba(0xC27A00)),
            (total, rgba(0x5B5F6D)),
        ] {
            if let Some(v) = vals.get(i) {
                paint_highlight(window, x, oy + y_of(*v), c);
            }
        }
    }

    // 当前值端点：小菱形（避免依赖圆形路径）
    for (pts, c) in [
        (&total_pts, rgba(0x5B5F6D)),
        (&station_pts, rgba(0x0A8BBD)),
        (&plug_pts, rgba(0xC27A00)),
    ] {
        if let Some((x, y)) = pts.last() {
            let r = 3.4;
            let mut d = PathBuilder::fill();
            d.move_to(point(px(*x), px(y - r)));
            d.line_to(point(px(x + r), px(*y)));
            d.line_to(point(px(*x), px(y + r)));
            d.line_to(point(px(x - r), px(*y)));
            d.close();
            if let Ok(path) = d.build() {
                window.paint_path(path, c);
            }
        }
    }
}

/// 主图：站 + 插座合计（灰）、充电站（青）、插座（琥珀）；Y 轴上限由调用方给出。
/// 悬停时显示竖直游标与三条曲线的采样值。
pub fn main_chart(
    id: &'static str,
    station: Vec<f32>,
    plug: Vec<f32>,
    total: Vec<f32>,
    y_max: f32,
    hover: Option<HoverBind>,
    style: TipStyle,
    tip_for: impl Fn(usize) -> ChartTip,
) -> AnyElement {
    let n = total.len();
    let active = hover
        .as_ref()
        .and_then(|h| h.active)
        .filter(|i| *i < n);
    let geom = Rc::new(Cell::new((0.0f32, 0.0f32)));
    let geom_paint = geom.clone();
    let plot = canvas(
        move |bounds, _window, _cx| {
            geom_paint.set((bounds.origin.x.as_f32(), bounds.size.width.as_f32()));
        },
        move |bounds, _, window, _cx| {
            draw_main(bounds, &station, &plug, &total, y_max, active, window);
        },
    )
    .size_full()
    .into_any_element();
    let tip = active.map(|i| {
        let ratio = i as f32 / n.saturating_sub(1).max(1) as f32;
        (tip_for(i), style, ratio)
    });
    chart_shell(id, Pick::Line, geom, hover, plot, tip)
}
