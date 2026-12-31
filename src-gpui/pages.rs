//! 总览之外的四页：设备 / 健康 / 能源 / 设置。
//! 全部由同一份 `Snapshot` 驱动（真实或演示），紧凑窗口下也保持可读。

use std::path::PathBuf;
use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::backend;
use crate::charts;
use crate::model::{self, Page, Role};
use crate::theme::*;
use crate::ui::{self, InstrumentApp};

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingField {
    Mica,
    AutoRestore,
    Remember,
    Encrypt,
    AiEnabled,
    AutoUpdate,
}

fn dev_asset(role: Role) -> (PathBuf, bool) {
    match role {
        Role::Station => (ui::asset("station-screen.webp"), false),
        Role::Plug => (ui::asset("plug.png"), true),
        Role::Band => (ui::asset("band-face.webp"), false),
        Role::Charger => (ui::asset("charger-ultra.png"), true),
        Role::Camera => (ui::asset("camera.png"), true),
        Role::Other => (ui::asset("mi-logo.png"), true),
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::Station => "桌面充电站",
        Role::Plug => "计量插座",
        Role::Band => "智能手环",
        Role::Charger => "10 号 Ultra 充电器",
        Role::Camera => "摄像头 / 门铃",
        Role::Other => "其他设备",
    }
}

fn short_path(p: &str, keep: usize) -> String {
    let chars: Vec<char> = p.chars().collect();
    if chars.len() <= keep {
        p.to_string()
    } else {
        let tail: String = chars[chars.len() - keep..].iter().collect();
        format!("…{tail}")
    }
}

fn page_head(title: &str, subtitle: &str, right: AnyElement, compact: bool) -> AnyElement {
    h_flex()
        .w_full()
        .flex_none()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .child(
            v_flex()
                .gap(px(2.))
                .min_w(px(0.))
                .child(
                    div()
                        .text_size(px(if compact { 16. } else { 18. }))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_string()),
                )
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(ink3())
                        .truncate()
                        .child(subtitle.to_string()),
                ),
        )
        .child(right)
        .into_any_element()
}

fn kpi_row(label: &str, value: String, tone: Rgba) -> AnyElement {
    h_flex()
        .items_start()
        .justify_between()
        .gap(px(12.))
        .py(px(6.))
        .border_t_1()
        .border_color(line())
        .child(
            div()
                .text_size(px(11.5))
                .text_color(ink3())
                .whitespace_nowrap()
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(tone)
                .text_right()
                .child(value),
        )
        .into_any_element()
}

/// 撑满父容器剩余高度的曲线/柱状图，用于健康页 2×2 图表卡；悬停时显示该位置的读数。
fn chart_fill(
    values: Vec<f32>,
    color: Rgba,
    bars: bool,
    empty_hint: &str,
    key: &'static str,
    hover: Option<charts::HoverBind>,
    tip_for: impl Fn(usize) -> charts::ChartTip,
) -> AnyElement {
    if values.len() >= 2 {
        div()
            .size_full()
            .child(charts::sparkline(
                key,
                values,
                color,
                bars,
                hover,
                charts::TipStyle::follow(),
                tip_for,
            ))
            .into_any_element()
    } else {
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .child(
                div()
                    .text_size(px(11.5))
                    .text_color(ink3())
                    .child(empty_hint.to_string()),
            )
            .into_any_element()
    }
}

fn charger_tip(text: &str) -> AnyElement {
    h_flex()
        .items_start()
        .gap(px(6.))
        .child(div().size(px(4.)).rounded_full().bg(ink3()).mt(px(5.)))
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .text_size(px(11.5))
                .line_height(relative(1.5))
                .text_color(ink3())
                .child(text.to_string()),
        )
        .into_any_element()
}

fn fmt_steps(v: f32) -> String {
    model::fmt_int(v.round().max(0.0) as u64)
}

/// 取所选天数窗口内、且大于 0 的 (日期标签, 数值)；步数为 0 的天不画空柱。标签用于悬停读数。
fn health_points(series: &[(String, f32)], days: u32, positive: bool) -> Vec<(String, f32)> {
    let mut pts: Vec<(String, f32)> = series
        .iter()
        .filter(|(_, v)| !positive || *v > 0.0)
        .cloned()
        .collect();
    let n = days as usize;
    if pts.len() > n {
        pts = pts.split_off(pts.len() - n);
    }
    pts
}

fn health_metric(
    label: &str,
    value: &str,
    unit: &str,
    sub: &str,
    tone: Rgba,
    first: bool,
    compact: bool,
) -> AnyElement {
    v_flex()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .justify_center()
        .gap(px(1.))
        .px(px(if compact { 10. } else { 14. }))
        .when(!first, |s| s.border_l_1().border_color(line()))
        .child(
            h_flex()
                .items_center()
                .gap(px(6.))
                .child(ui::dot(tone, 6.))
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ink2())
                        .whitespace_nowrap()
                        .child(label.to_string()),
                ),
        )
        .child(
            h_flex()
                .items_end()
                .gap(px(3.))
                .child(ui::big_number(
                    value,
                    if compact { 23. } else { 28. },
                    1.12,
                    ink(),
                ))
                .child(ui::unit_text(unit, 11., ink2())),
        )
        .child(
            div()
                .w_full()
                .text_size(px(if compact { 10. } else { 11. }))
                .text_color(ink3())
                .truncate()
                .child(sub.to_string()),
        )
        .into_any_element()
}

fn health_chart_card(
    title: &str,
    subtitle: &str,
    stats: &str,
    values: Vec<f32>,
    color: Rgba,
    bars: bool,
    compact: bool,
    empty_hint: &str,
    key: &'static str,
    hover: Option<charts::HoverBind>,
    tip_for: impl Fn(usize) -> charts::ChartTip,
) -> AnyElement {
    ui::panel()
        .flex_1()
        .min_w(px(0.))
        .h_full()
        .px(px(if compact { 12. } else { 16. }))
        .pt(px(if compact { 9. } else { 12. }))
        .pb(px(if compact { 6. } else { 10. }))
        .child(
            h_flex()
                .items_start()
                .justify_between()
                .gap(px(8.))
                .flex_none()
                .child(
                    v_flex()
                        .gap(px(1.))
                        .min_w(px(0.))
                        .child(
                            div()
                                .text_size(px(13.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .child(title.to_string()),
                        )
                        .when(!compact, |s| {
                            s.child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .whitespace_nowrap()
                                    .child(subtitle.to_string()),
                            )
                        }),
                )
                .child(
                    div()
                        .pt(px(2.))
                        .text_size(px(if compact { 10.5 } else { 11.5 }))
                        .text_color(ink3())
                        .whitespace_nowrap()
                        .child(stats.to_string()),
                ),
        )
        .child(
            div()
                .flex_1()
                .min_h(px(0.))
                .mt(px(if compact { 4. } else { 8. }))
                .w_full()
                .child(chart_fill(values, color, bars, empty_hint, key, hover, tip_for)),
        )
        .into_any_element()
}

impl InstrumentApp {
    // ───────────────────────── 设备页 ─────────────────────────

    pub(crate) fn page_devices(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let live = snap.live;
        let subtitle = if live {
            format!(
                "真实设备 · {} 台 · {} 在线 · 来自小米账号设备列表",
                snap.devices.len(),
                snap.online_count()
            )
        } else {
            format!("演示快照 · {} 台设备 · 2026-12-01", snap.devices.len())
        };
        let refresh = h_flex()
            .items_center()
            .gap(px(8.))
            .child(if live {
                ui::tag("真实设备", okg(), green_soft())
            } else {
                ui::tag("演示数据", am(), rgba(0xC27A001A))
            })
            .child(
                ui::action_button("devices-refresh-2", "刷新", false)
                    .h(px(if compact { 30. } else { 32. }))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.refresh(cx);
                    })),
            )
            .into_any_element();

        let mut rows: Vec<AnyElement> = Vec::new();
        for (i, d) in snap.devices.iter().enumerate() {
            let selected = i == self.state.selected_device;
            let role = d.role();
            let (mut image, mut contain) = dev_asset(role);
            // 未适配的「其他设备」：优先显示从米家官方解析并缓存的设备图片，取不到才回退 MI 图标。
            if role == Role::Other {
                if let Some(p) = d.image_path.as_ref().filter(|p| !p.trim().is_empty()) {
                    image = PathBuf::from(p);
                    contain = true;
                }
            }
            let tone = match role {
                Role::Station => cy(),
                Role::Plug => am(),
                Role::Band => rose(),
                Role::Charger => okg(),
                Role::Camera => orange(),
                Role::Other => ink3(),
            };
            let thumb = if contain {
                div()
                    .size(px(if compact { 38. } else { 42. }))
                    .flex_none()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(line())
                    .bg(device_tile())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(image)
                            .w(px(30.))
                            .h(px(30.))
                            .object_fit(ObjectFit::Contain),
                    )
            } else {
                div()
                    .size(px(if compact { 38. } else { 42. }))
                    .flex_none()
                    .rounded(px(8.))
                    .border_1()
                    .border_color(line())
                    .bg(device_tile())
                    .overflow_hidden()
                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
            };
            rows.push(
                h_flex()
                    .id(("device-row", i))
                    .relative()
                    .h(px(if compact { 58. } else { 64. }))
                    .w_full()
                    .items_center()
                    .gap(px(10.))
                    .px(px(10.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(if selected { orange_line() } else { rgba(0x00000000) })
                    .bg(if selected { orange_soft() } else { rgba(0x00000000) })
                    .cursor_pointer()
                    .hover(|s| s.bg(if selected { orange_soft() } else { hover() }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        let is_cam = this
                            .state
                            .snapshot
                            .devices
                            .get(i)
                            .map(|d| d.role() == Role::Camera)
                            .unwrap_or(false);
                        let new_cam_did = this
                            .state
                            .snapshot
                            .devices
                            .get(i)
                            .map(|d| d.did.clone())
                            .unwrap_or_default();
                        // 切到非摄像头设备时停止预览，释放摄像机的唯一 P2P 会话。
                        // 在同一页面从一台摄像头切到另一台时，也要先停掉旧摄像头的画面源。
                        if !is_cam
                            || (this.state.camera.is_active()
                                && this.state.camera.did != new_cam_did)
                        {
                            this.stop_camera_preview();
                        }
                        this.state.selected_device = i;
                        if is_cam {
                            this.ensure_camera_selected();
                        }
                        // 选中通用设备（Role::Other）时自动读取规格 / 适配档 / 读数。
                        this.ensure_selected_generic();
                        cx.notify();
                    }))
                    .when(selected, |s| {
                        s.child(
                            div()
                                .absolute()
                                .left(px(0.))
                                .top(px(14.))
                                .bottom(px(14.))
                                .w(px(2.5))
                                .rounded(px(1.25))
                                .bg(orange()),
                        )
                    })
                    .child(thumb)
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(7.))
                                    .child(
                                        div()
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(ink())
                                            .truncate()
                                            .child(d.name.clone()),
                                    )
                                    .child(ui::tag(
                                        role_label(role),
                                        tone,
                                        match role {
                                            Role::Station => cy_soft(),
                                            Role::Plug => rgba(0xC27A001A),
                                            Role::Band => rose_soft(),
                                            Role::Charger => green_soft(),
                                            Role::Camera => orange_soft(),
                                            Role::Other => hover(),
                                        },
                                    )),
                            )
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(
                                        div()
                                            .font_family(FONT_MONO)
                                            .text_size(px(10.))
                                            .text_color(ink3())
                                            .truncate()
                                            .child(d.model.clone()),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.))
                                            .text_color(ink3())
                                            .whitespace_nowrap()
                                            .child(format!("· {}", d.place())),
                                    ),
                            ),
                    )
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .flex_none()
                            .child(ui::dot(if d.online { okg() } else { ink3() }, 6.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(if d.online { okg() } else { ink3() })
                                    .child(if d.online { "在线" } else { "离线" }),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.))
                                    .text_color(ink3())
                                    .child(if d.firmware.is_empty() {
                                        "—".to_string()
                                    } else {
                                        d.firmware.clone()
                                    }),
                            ),
                    )
                    .into_any_element(),
            );
        }

        let selected = snap
            .devices
            .get(self.state.selected_device)
            .or_else(|| snap.devices.first())
            .cloned();
        // 真实会话里选中的是「其他设备」时，右侧换成通用设备页（列表让出宽度）。
        let generic_selected = selected
            .as_ref()
            .map(|d| {
                d.role() == Role::Other
                    && (snap.live || self.state.generic.did == d.did)
            })
            .unwrap_or(false);
        let camera_selected = selected
            .as_ref()
            .map(|d| d.role() == Role::Camera)
            .unwrap_or(false);
        let detail_wide = generic_selected || camera_selected;
        let list_panel = ui::panel()
            .when(detail_wide, |s| {
                s.w(px(380.)).flex_none()
            })
            .when(!detail_wide, |s| s.flex_1())
            .min_w(px(0.))
            .h_full()
            .child(
                h_flex()
                    .h(px(40.))
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .px(px(14.))
                    .border_b_1()
                    .border_color(line())
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("设备列表"),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(ink3())
                            .child(format!(
                                "{} 台 · {} 在线",
                                snap.devices.len(),
                                snap.online_count()
                            )),
                    ),
            )
            .when(snap.devices.is_empty(), |s| {
                s.child(
                    v_flex()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(ui::empty_block(
                            if self.state.loading {
                                "正在读取设备列表…"
                            } else {
                                "还没有设备"
                            },
                            snap.devices_error
                                .as_deref()
                                .unwrap_or("登录成功并完成首次同步后，这里会列出你账号下的设备。"),
                        )),
                )
            })
            .when(!snap.devices.is_empty(), |s| {
                s.child(
                    v_flex()
                        .id("devices-scroll")
                        .p(px(7.))
                        .gap(px(3.))
                        .flex_1()
                        .min_h(px(0.))
                        .overflow_y_scroll()
                        .children(rows),
                )
            });

        let detail_panel: AnyElement = if let Some(d) = selected.as_ref() {
            if d.role() == Role::Camera {
                self.camera_device_panel(d, cx, compact)
            } else if d.role() == Role::Other && (snap.live || self.state.generic.did == d.did) {
                self.generic_device_panel(d, cx, compact)
            } else {
            let role = d.role();
            let (image, contain) = dev_asset(role);
            let (reading, tone) = self.device_reading_live(d);
            let big_thumb = if contain {
                div()
                    .size(px(84.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(line())
                    .bg(device_tile())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(image)
                            .w(px(60.))
                            .h(px(60.))
                            .object_fit(ObjectFit::Contain),
                    )
            } else {
                div()
                    .size(px(84.))
                    .rounded(px(12.))
                    .border_1()
                    .border_color(line())
                    .bg(device_tile())
                    .overflow_hidden()
                    .child(img(image).size_full().object_fit(ObjectFit::Cover))
            };
            let target = match role {
                Role::Band => Page::Health,
                Role::Station | Role::Plug | Role::Charger => Page::Energy,
                Role::Camera => Page::Devices,
                Role::Other => Page::Overview,
            };
            v_flex()
                .w(px(if compact { 276. } else { 304. }))
                .h_full()
                .flex_none()
                .px(px(16.))
                .pt(px(15.))
                .gap(px(9.))
                .child(
                    h_flex()
                        .items_center()
                        .gap(px(12.))
                        .child(big_thumb)
                        .child(
                            v_flex()
                                .min_w(px(0.))
                                .gap(px(3.))
                                .child(
                                    div()
                                        .text_size(px(16.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .truncate()
                                        .child(d.name.clone()),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.5))
                                        .text_color(ink3())
                                        .truncate()
                                        .child(d.model.clone()),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(5.))
                                        .child(ui::dot(if d.online { okg() } else { ink3() }, 6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .text_color(if d.online { okg() } else { ink3() })
                                                .child(if d.online { "在线" } else { "离线" }),
                                        ),
                                ),
                        ),
                )
                .child(
                    v_flex()
                        .mt(px(2.))
                        .gap(px(0.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(ink3())
                                .child(if role == Role::Band {
                                    "今日步数"
                                } else {
                                    "当前读数"
                                }),
                        )
                        .child(
                            h_flex()
                                .items_end()
                                .gap(px(4.))
                                .child(ui::big_number(&reading.0, 34., 1.12, ink()))
                                .child(ui::unit_text(&reading.1, 12., ink2())),
                        ),
                )
                .child(
                    v_flex()
                        .flex_1()
                        .gap(px(0.))
                        .child(kpi_row("设备类型", role_label(role).to_string(), ink2()))
                        .child(kpi_row("位置", d.place(), ink2()))
                        .child(kpi_row(
                            "固件",
                            if d.firmware.is_empty() {
                                "—".into()
                            } else {
                                d.firmware.clone()
                            },
                            ink2(),
                        ))
                        .child(kpi_row(
                            "数据来源",
                            if snap.live {
                                match role {
                                    Role::Band => "健康云端".into(),
                                    Role::Charger => "BLE / 本机桥".into(),
                                    _ => "云端 MIoT".into(),
                                }
                            } else {
                                "演示快照".into()
                            },
                            tone,
                        ))
                        .child(kpi_row(
                            "设备 ID（短）",
                            {
                                let short: String = d.did.chars().take(8).collect();
                                if short.is_empty() {
                                    "—".into()
                                } else {
                                    format!("…{short}")
                                }
                            },
                            ink2(),
                        )),
                )
                .child(
                    ui::action_button("device-open-target", "打开对应页面", true).on_click(
                        cx.listener(move |this, _: &ClickEvent, _window, cx| {
                            this.state.go(target);
                            cx.notify();
                        }),
                    ),
                )
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(ink3())
                        .line_height(relative(1.5))
                        .child("设备 ID 仅用于本机排查；界面不展示完整 DID / MAC / IP。"),
                )
                .into_any_element()
            }
        } else {
            ui::panel()
                .w(px(if compact { 276. } else { 304. }))
                .h_full()
                .flex_none()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .px(px(20.))
                        .text_size(px(12.))
                        .text_color(ink3())
                        .child("选择左侧设备查看详情"),
                )
                .into_any_element()
        };

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(10.))
            .child(page_head("设备", &subtitle, refresh, compact))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .gap(px(10.))
                    .child(list_panel)
                    .child(detail_panel),
            )
            .into_any_element()
    }

    fn device_reading_live(&self, d: &model::DeviceRecord) -> ((String, String), Rgba) {
        let snap = &self.state.snapshot;
        if !snap.live && d.did.starts_with("demo-") {
            return self.device_reading_demo(d);
        }
        match d.role() {
            Role::Station => {
                if snap.station.is_some() {
                    ((format!("{:.1}", self.state.station_w()), "W".into()), cy())
                } else {
                    (("—".into(), "W".into()), cy())
                }
            }
            Role::Plug => {
                if snap.plug.is_some() {
                    ((format!("{:.1}", self.state.plug_w()), "W".into()), am())
                } else {
                    (("—".into(), "W".into()), am())
                }
            }
            Role::Band => {
                if snap.health.is_some() {
                    ((self.state.band_steps().to_string(), "步".into()), rose())
                } else {
                    (("—".into(), "步".into()), rose())
                }
            }
            Role::Charger => {
                if let Some(c) = snap.charger.as_ref().filter(|c| c.ok && c.connected) {
                    ((format!("{:.1}", c.total_power), "W".into()), okg())
                } else {
                    (("—".into(), "W".into()), okg())
                }
            }
            Role::Camera | Role::Other => (("—".into(), String::new()), ink3()),
        }
    }

    fn device_reading_demo(&self, d: &model::DeviceRecord) -> ((String, String), Rgba) {
        match d.role() {
            Role::Station => ((format!("{:.1}", self.state.station_w()), "W".into()), cy()),
            Role::Plug => ((format!("{:.1}", self.state.plug_w()), "W".into()), am()),
            Role::Band => ((self.state.band_steps().to_string(), "步".into()), rose()),
            Role::Charger => (
                (
                    format!(
                        "{:.1}",
                        self.state
                            .snapshot
                            .charger
                            .as_ref()
                            .map(|c| c.total_power)
                            .unwrap_or(0.0)
                    ),
                    "W".into(),
                ),
                okg(),
            ),
            Role::Camera | Role::Other => (("—".into(), String::new()), ink3()),
        }
    }

    // ───────────────────────── 健康页 ─────────────────────────

    pub(crate) fn page_health(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let live = snap.live;
        let days = self.state.health_days;
        let loading_health = self.state.health_loading;
        let health = snap.health.as_ref();

        // 7 / 30 / 90 天范围切换：演示模式本地切片，真实模式向健康云端按天数重拉。
        let mut range_children: Vec<AnyElement> = Vec::new();
        for d in [7u32, 30, 90] {
            let active = days == d;
            range_children.push(
                div()
                    .id(("health-range", d))
                    .h(px(26.))
                    .px(px(10.))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.5))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { ink() } else { ink2() })
                    .when(active, |s| s.bg(card_solid()))
                    .hover(|s| s.bg(card_solid()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if this.state.health_days != d {
                            this.state.health_days = d;
                            if this.state.snapshot.live {
                                this.state.health_loading = true;
                                this.backend.send(backend::Cmd::LoadHealth { days: d });
                            }
                            cx.notify();
                        }
                    }))
                    .child(format!("{d} 天"))
                    .into_any_element(),
            );
        }
        let range_bar = h_flex()
            .items_center()
            .gap(px(1.))
            .p(px(2.))
            .rounded(px(7.))
            .bg(rgba(0x0000000B))
            .children(range_children);
        let refresh = h_flex()
            .items_center()
            .gap(px(8.))
            .child(range_bar)
            .child(
                ui::action_button("health-refresh", "刷新", false)
                    .h(px(if compact { 30. } else { 32. }))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.refresh(cx);
                    })),
            )
            .into_any_element();

        let updated = health.and_then(|h| h.updated);
        let subtitle = if live {
            if loading_health {
                format!("小米运动健康云端 · 近 {days} 天 · 读取中…")
            } else if health.is_some() {
                match updated {
                    Some(ts) => format!(
                        "小米运动健康云端 · 近 {days} 天 · 更新于 {}",
                        model::fmt_local_time(ts)
                    ),
                    None => format!("小米运动健康云端 · 近 {days} 天"),
                }
            } else {
                "小米运动健康云端 · 等待同步".to_string()
            }
        } else {
            format!("演示健康快照 · 2026-12-01 · 近 {days} 天 · 步数 / 心率 / 睡眠 / 体重")
        };
        let header = page_head("健康", &subtitle, refresh, compact);

        let Some(h) = health else {
            let detail = if self.state.loading || loading_health {
                "正在从小米运动健康云端读取步数、心率、睡眠与体重…".to_string()
            } else {
                snap.health_error
                    .clone()
                    .unwrap_or_else(|| "登录后会读取手环健康数据".into())
            };
            return v_flex()
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .gap(px(10.))
                .child(header)
                .child(
                    ui::panel()
                        .flex_1()
                        .items_center()
                        .justify_center()
                        .child(ui::empty_block("还没有健康数据", &detail)),
                )
                .into_any_element();
        };

        let steps_pts = health_points(&h.steps_series, days, true);
        let heart_pts = health_points(&h.heart_series, days, true);
        let sleep_pts = health_points(&h.sleep_series, days, true);
        let weight_pts = health_points(&h.weight_series, days, true);
        let steps_values: Vec<f32> = steps_pts.iter().map(|(_, v)| *v).collect();
        let heart_values: Vec<f32> = heart_pts.iter().map(|(_, v)| *v).collect();
        let sleep_values: Vec<f32> = sleep_pts.iter().map(|(_, v)| *v).collect();
        let weight_values: Vec<f32> = weight_pts.iter().map(|(_, v)| *v).collect();

        // 每张图的悬停绑定与读数：日期标签 + 对应单位的数值。
        let steps_bind = (steps_pts.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-health-steps", steps_pts.len()));
        let heart_bind = (heart_pts.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-health-heart", heart_pts.len()));
        let sleep_bind = (sleep_pts.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-health-sleep", sleep_pts.len()));
        let weight_bind = (weight_pts.len() >= 2)
            .then(|| self.chart_bind(cx, "chart-health-weight", weight_pts.len()));
        let steps_tip_pts = steps_pts.clone();
        let steps_tip = move |i: usize| {
            let (label, v) = steps_tip_pts
                .get(i)
                .cloned()
                .unwrap_or_else(|| (String::new(), 0.0));
            charts::ChartTip::single_colored(label, format!("{} 步", fmt_steps(v)), cy())
        };
        let heart_tip_pts = heart_pts.clone();
        let heart_tip = move |i: usize| {
            let (label, v) = heart_tip_pts
                .get(i)
                .cloned()
                .unwrap_or_else(|| (String::new(), 0.0));
            charts::ChartTip::single_colored(label, format!("{:.0} bpm", v), rose())
        };
        let sleep_tip_pts = sleep_pts.clone();
        let sleep_tip = move |i: usize| {
            let (label, v) = sleep_tip_pts
                .get(i)
                .cloned()
                .unwrap_or_else(|| (String::new(), 0.0));
            charts::ChartTip::single_colored(label, format!("{:.1} h", v), rgb(0x7B61FF))
        };
        let weight_tip_pts = weight_pts.clone();
        let weight_tip = move |i: usize| {
            let (label, v) = weight_tip_pts
                .get(i)
                .cloned()
                .unwrap_or_else(|| (String::new(), 0.0));
            charts::ChartTip::single_colored(label, format!("{:.1} kg", v), okg())
        };

        let sum = |v: &[f32]| -> f32 { v.iter().sum() };
        let avg = |v: &[f32]| -> f32 {
            if v.is_empty() {
                0.0
            } else {
                sum(v) / v.len() as f32
            }
        };
        let max = |v: &[f32]| -> f32 { v.iter().cloned().fold(0.0f32, f32::max) };
        let min = |v: &[f32]| -> f32 { v.iter().cloned().fold(f32::INFINITY, f32::min) };

        let steps_sum = sum(&steps_values);
        let steps_avg = avg(&steps_values);
        let heart_avg = avg(&heart_values);
        let heart_max = max(&heart_values);
        let sleep_avg = avg(&sleep_values);
        let sleep_last = sleep_values.last().copied().unwrap_or(0.0);
        let weight_avg = avg(&weight_values);
        let weight_min = if weight_values.is_empty() {
            0.0
        } else {
            min(&weight_values)
        };
        let weight_max = max(&weight_values);

        let goal = 8000.0f32;
        let pct = (h.today_steps as f32 / goal * 100.0).max(0.0);
        let steps_today_text = fmt_steps(h.today_steps as f32);
        let heart_now_text = h
            .heart
            .map(|v| format!("{:.0}", v))
            .unwrap_or_else(|| "—".into());
        let sleep_now_text = h
            .sleep_hours
            .map(|v| format!("{:.1}", v))
            .unwrap_or_else(|| "—".into());
        let weight_now_text = h
            .weight
            .map(|v| format!("{:.1}", v))
            .unwrap_or_else(|| "—".into());

        let strip = h_flex()
            .h(px(if compact { 78. } else { 88. }))
            .w_full()
            .flex_none()
            .rounded(px(11.))
            .border_1()
            .border_color(line())
            .bg(card())
            .overflow_hidden()
            .child(health_metric(
                "今日步数",
                &steps_today_text,
                "步",
                &format!("目标 8000 步 · 完成 {:.0}%", pct),
                orange(),
                true,
                compact,
            ))
            .child(health_metric(
                "最近心率",
                &heart_now_text,
                "bpm",
                &if heart_values.is_empty() {
                    "等待心率记录".into()
                } else {
                    format!("区间均值 {:.0} bpm", heart_avg)
                },
                rose(),
                false,
                compact,
            ))
            .child(health_metric(
                "最近睡眠",
                &sleep_now_text,
                "h",
                &if sleep_values.is_empty() {
                    "等待睡眠记录".into()
                } else {
                    format!("区间均值 {:.1} h", sleep_avg)
                },
                rgb(0x7B61FF),
                false,
                compact,
            ))
            .child(health_metric(
                "体重",
                &weight_now_text,
                "kg",
                &if weight_values.is_empty() {
                    "等待体重记录".into()
                } else {
                    format!("区间 {:.1}–{:.1} kg", weight_min, weight_max)
                },
                okg(),
                false,
                compact,
            ));

        let steps_stats = if steps_values.is_empty() {
            "—".into()
        } else {
            format!(
                "合计 {} · 日均 {}",
                fmt_steps(steps_sum),
                fmt_steps(steps_avg)
            )
        };
        let heart_stats = if heart_values.is_empty() {
            "—".into()
        } else {
            format!("均值 {:.0} · 最高 {:.0} bpm", heart_avg, heart_max)
        };
        let sleep_stats = if sleep_values.is_empty() {
            "—".into()
        } else {
            format!("均值 {:.1} h · 最近 {:.1} h", sleep_avg, sleep_last)
        };
        let weight_stats = if weight_values.is_empty() {
            "—".into()
        } else {
            format!(
                "均值 {:.1} kg · 区间 {:.1}–{:.1}",
                weight_avg, weight_min, weight_max
            )
        };

        let grid = v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .gap(px(if compact { 8. } else { 10. }))
                    .child(health_chart_card(
                        "步数 / 日",
                        &format!("每日步数 · 近 {days} 天 · {} 天有记录", steps_pts.len()),
                        &steps_stats,
                        steps_values,
                        cy(),
                        true,
                        compact,
                        "暂无步数记录 · 佩戴手环记录活动后会显示",
                        "chart-health-steps",
                        steps_bind,
                        steps_tip,
                    ))
                    .child(health_chart_card(
                        "心率日均 / bpm",
                        &format!("日均心率 · 近 {days} 天 · {} 天有记录", heart_pts.len()),
                        &heart_stats,
                        heart_values,
                        rose(),
                        false,
                        compact,
                        "暂无心率记录 · 佩戴手环后会显示",
                        "chart-health-heart",
                        heart_bind,
                        heart_tip,
                    )),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .gap(px(if compact { 8. } else { 10. }))
                    .child(health_chart_card(
                        "睡眠 / 晚 · 小时",
                        &format!("每夜睡眠 · 近 {days} 天 · {} 晚有记录", sleep_pts.len()),
                        &sleep_stats,
                        sleep_values,
                        rgb(0x7B61FF),
                        true,
                        compact,
                        "暂无睡眠记录 · 佩戴手环入睡后会显示",
                        "chart-health-sleep",
                        sleep_bind,
                        sleep_tip,
                    ))
                    .child(health_chart_card(
                        "体重 / kg",
                        &format!("体重测量 · 近 {days} 天 · {} 次记录", weight_pts.len()),
                        &weight_stats,
                        weight_values,
                        okg(),
                        false,
                        compact,
                        "暂无体重记录 · 在小米运动健康中称重后会显示",
                        "chart-health-weight",
                        weight_bind,
                        weight_tip,
                    )),
            );

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(header)
            .child(strip)
            .child(grid)
            .into_any_element()
    }

    // ───────────────────────── 能源页 ─────────────────────────

    pub(crate) fn page_energy(&self, cx: &mut Context<Self>, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let live = snap.live;
        let subtitle = if live {
            let charger_text = snap
                .charger
                .as_ref()
                .filter(|c| c.ok && c.connected)
                .map(|c| format!("{:.1} W", c.total_power))
                .unwrap_or_else(|| "— W".into());
            format!(
                "站 + 插座 {:.1} W · 充电站 {:.1} W · 插座 {:.1} W · 10 号 Ultra {}",
                self.state.total_w(),
                self.state.station_w(),
                self.state.plug_w(),
                charger_text
            )
        } else {
            "演示快照 · 充电站 / 插座 / 10 号 Ultra 读数".to_string()
        };
        let refresh = h_flex()
            .items_center()
            .gap(px(8.))
            .child(if live {
                ui::tag("真实设备", okg(), green_soft())
            } else {
                ui::tag("演示数据", am(), rgba(0xC27A001A))
            })
            .child(
                ui::action_button("energy-refresh", "刷新", false)
                    .h(px(if compact { 30. } else { 32. }))
                    .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.refresh(cx);
                    })),
            )
            .into_any_element();
        let header = page_head("能源", &subtitle, refresh, compact);

        let left = v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(self.flow_card(cx, compact))
            .child(self.chart_card(cx, compact));

        let right = v_flex()
            .w(px(if compact { 292. } else { 318. }))
            .h_full()
            .flex_none()
            .gap(px(if compact { 8. } else { 10. }))
            .child(self.plug_card(cx))
            .child(self.charger_card(compact));

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(10.))
            .child(header)
            .child(h_flex().flex_1().min_h(px(0.)).w_full().gap(px(10.)).child(left).child(right))
            .into_any_element()
    }

    fn charger_card(&self, compact: bool) -> AnyElement {
        let snap = &self.state.snapshot;
        let live = snap.live;
        let c = snap.charger.as_ref();
        let dev = snap.device_by_role(Role::Charger);
        let subtitle = if live {
            dev.map(|d| format!("BLE 直连 · {}", d.model))
                .unwrap_or_else(|| "BLE 直连 · 等待设备列表".into())
        } else {
            "BLE 直连 · 10 号 Ultra".to_string()
        };
        let (status_text, status_color, status_bg) = if let Some(c) = c {
            if c.ok && c.connected {
                ("已连接", okg(), green_soft())
            } else if c.ok {
                ("未连接", am(), rgba(0xC27A001A))
            } else {
                ("不可用", danger(), danger_soft())
            }
        } else if self.state.loading {
            ("探测中", ink3(), hover())
        } else if live {
            ("不可用", danger(), danger_soft())
        } else {
            ("演示", am(), rgba(0xC27A001A))
        };
        let available = c.map(|c| c.ok && c.connected).unwrap_or(false);
        let power_text = c
            .filter(|_| available)
            .map(|c| format!("{:.1}", c.total_power))
            .unwrap_or_else(|| "—".into());
        let ports_text = c
            .filter(|_| available)
            .map(|c| format!("{} / {} 口在输出", c.active_ports, c.total_ports))
            .unwrap_or_else(|| {
                if c.is_some() {
                    "—".into()
                } else {
                    "等待 BLE 探测".into()
                }
            });
        let fw_text = c
            .and_then(|c| {
                if c.firmware.is_empty() {
                    None
                } else {
                    Some(c.firmware.clone())
                }
            })
            .or_else(|| dev.map(|d| d.firmware.clone()).filter(|f| !f.is_empty()))
            .unwrap_or_else(|| "—".into());
        let msg = c
            .map(|c| {
                if c.ok {
                    c.message.clone()
                } else {
                    "蓝牙直连失败".into()
                }
            })
            .or_else(|| snap.charger_error.clone())
            .unwrap_or_default();

        ui::panel()
            .flex_1()
            .min_h(px(0.))
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 11. } else { 13. }))
            .pb(px(if compact { 9. } else { 11. }))
            .child(
                h_flex()
                    .items_start()
                    .justify_between()
                    .gap(px(8.))
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .min_w(px(0.))
                            .child(
                                div()
                                    .text_size(px(13.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("10 号 Ultra 充电器"),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(subtitle),
                            ),
                    )
                    .child(ui::tag(status_text, status_color, status_bg)),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .mt(px(if compact { 6. } else { 9. }))
                    .flex_none()
                    .child(
                        div()
                            .size(px(if compact { 54. } else { 64. }))
                            .flex_none()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(line())
                            .bg(device_tile())
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                img(ui::asset("charger-ultra.png"))
                                    .w(px(if compact { 42. } else { 50. }))
                                    .h(px(if compact { 42. } else { 50. }))
                                    .object_fit(ObjectFit::Contain),
                            ),
                    )
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .child("实时总功率"),
                            )
                            .child(
                                h_flex()
                                    .items_end()
                                    .gap(px(4.))
                                    .child(ui::big_number(
                                        &power_text,
                                        if compact { 30. } else { 38. },
                                        1.08,
                                        ink(),
                                    ))
                                    .child(ui::unit_text("W", 12., ink2())),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(ports_text),
                            ),
                    ),
            )
            .child(
                v_flex()
                    .mt(px(if compact { 6. } else { 10. }))
                    .gap(px(0.))
                    .flex_none()
                    .child(kpi_row(
                        "蓝牙链路",
                        if c.map(|c| c.ok && c.connected).unwrap_or(false) {
                            "已连接（BLE / 本机桥）".into()
                        } else {
                            "未连接".into()
                        },
                        if c.map(|c| c.ok && c.connected).unwrap_or(false) {
                            okg()
                        } else {
                            ink2()
                        },
                    ))
                    .child(kpi_row("固件", fw_text, ink2()))
                    .when(!msg.is_empty(), |s| s.child(kpi_row("诊断", msg, danger()))),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .justify_center()
                    .gap(px(6.))
                    .mt(px(6.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(line())
                    .child(charger_tip("四口共享功率；切换场景会立即重新排布端口余量。"))
                    .child(charger_tip("BLE 直连依赖本机蓝牙，设备需在范围内。"))
                    .child(charger_tip("读数以最近一次刷新回读为准。")),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(11.))
                    .line_height(relative(1.5))
                    .text_color(ink3())
                    .child("BLE 直连 · 仅本机读取，不经过第三方。"),
            )
            .into_any_element()
    }

    // ───────────────────────── 设置页 ─────────────────────────

    fn toggle_row(
        &self,
        cx: &mut Context<Self>,
        id: &'static str,
        title: &str,
        desc: &str,
        on: bool,
        accent: Rgba,
        field: SettingField,
    ) -> AnyElement {
        let mica_supported = self.state.mica_supported && !self.state.mica_env_off;
        let supported = field != SettingField::Mica || mica_supported;
        // Mica 的实际生效状态是 mica_active（还要受环境变量强制不透明约束），
        // 不能只看 settings.mica 让开关显示为开、窗口却是纯色。
        let effective_on = if field == SettingField::Mica {
            self.state.mica_active
        } else {
            on
        };
        let title_for_toast = title.to_string();
        h_flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .py(px(9.))
            .border_t_1()
            .border_color(line())
            .child(
                v_flex()
                    .flex_1()
                    .min_w(px(0.))
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(px(12.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(if supported { ink() } else { ink3() })
                            .child(title.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(11.5))
                            .line_height(relative(1.5))
                            .text_color(ink3())
                            .child(desc.to_string()),
                    ),
            )
            .child(
                div()
                    .id(id)
                    .flex_none()
                    .cursor_pointer()
                    .rounded(px(9.))
                    .opacity(if supported { 1.0 } else { 0.5 })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        if field == SettingField::Mica && !this.state.mica_supported {
                            this.state.toast =
                                Some("当前系统不支持 Mica（需要 Windows 11 22H2+）".into());
                            cx.notify();
                            return;
                        }
                        if field == SettingField::Mica && this.state.mica_env_off {
                            this.state.toast = Some(
                                "MIHOME_GPUI_NO_MICA 已强制不透明背景，当前会话不启用 Mica".into(),
                            );
                            cx.notify();
                            return;
                        }
                        let live = this.state.snapshot.live;
                        let mica_supported = this.state.mica_supported;
                        let remember_now;
                        {
                            let s = &mut this.state.settings;
                            match field {
                                SettingField::Mica => {
                                    s.mica = !s.mica;
                                    let active = s.mica && mica_supported;
                                    this.state.mica_active = active;
                                    window.set_background_appearance(if active {
                                        WindowBackgroundAppearance::MicaBackdrop
                                    } else {
                                        WindowBackgroundAppearance::Opaque
                                    });
                                    apply_dwm_backdrop(window, active);
                                }
                                SettingField::AutoRestore => s.auto_restore = !s.auto_restore,
                                SettingField::Remember => s.remember_session = !s.remember_session,
                                SettingField::Encrypt => s.encrypt_session = !s.encrypt_session,
                                SettingField::AiEnabled => s.ai_enabled = !s.ai_enabled,
                                SettingField::AutoUpdate => s.auto_update = !s.auto_update,
                            }
                            remember_now = s.remember_session;
                        }
                        match backend::save_settings_view(&this.state.settings) {
                            Ok(()) => {
                                match field {
                                    SettingField::Mica => {
                                        this.state.toast = Some(format!(
                                            "已保存设置 · {title_for_toast} 立即生效"
                                        ));
                                    }
                                    SettingField::AutoRestore => {
                                        this.state.toast = Some(format!(
                                            "已保存设置 · {title_for_toast} 下次启动生效（不会删除已保存的会话）"
                                        ));
                                    }
                                    SettingField::AiEnabled => {
                                        this.state.toast = Some(if this.state.settings.ai_enabled {
                                            "已开启 AI 自适应 · 通用设备页可让 AI 生成适配界面".into()
                                        } else {
                                            "已关闭 AI 自适应 · 通用设备页仍使用规则基线".into()
                                        });
                                    }
                                    SettingField::AutoUpdate => {
                                        this.state.toast = Some(if this.state.settings.auto_update {
                                            "已开启自动更新 · 进入设置页会自动检查 GitHub Releases".into()
                                        } else {
                                            "已关闭自动更新 · 仍可手动点「检查更新」".into()
                                        });
                                        if this.state.settings.auto_update
                                            && !this.state.update_checked_once
                                        {
                                            this.state.update_checked_once = true;
                                            this.state.update.phase =
                                                mihome_app::update::UpdatePhase::Checking;
                                            this.backend.send(backend::Cmd::CheckUpdate);
                                        }
                                    }
                                    SettingField::Remember | SettingField::Encrypt => {
                                        if live {
                                            // 真实会话：立即写入 / 移除当前 session.json，完成后由
                                            // SessionPolicyApplied 事件刷新真实状态并提示。
                                            this.backend.send(backend::Cmd::ApplySessionPolicy {
                                                remember: remember_now,
                                                reason: if field == SettingField::Remember {
                                                    backend::SessionPolicyReason::Remember
                                                } else {
                                                    backend::SessionPolicyReason::Encrypt
                                                },
                                            });
                                            this.state.toast =
                                                Some("正在更新本机会话文件…".into());
                                        } else {
                                            // 演示视图不读写账号数据：只保存设置，下次真实登录时生效。
                                            this.state.toast = Some(format!(
                                                "已保存设置 · {title_for_toast} 下次真实登录生效"
                                            ));
                                        }
                                    }
                                }
                            }
                            Err(e) => {
                                this.state.toast = Some(format!("保存设置失败：{e}"));
                            }
                        }
                        cx.notify();
                    }))
                    .child(ui::switch_visual(effective_on, accent)),
            )
            .into_any_element()
    }

    // ───────────────────────── 通用设备页（Role::Other） ─────────────────────────

    // ───────────────────────── 摄像头设备页 ─────────────────────────

    /// Role::Camera 的详情区：本机 go2rtc 画面源 + 约 1 fps 快照预览。
    /// 真实取流只在用户点「开始预览」后启动；演示模式只展示占位说明。
    pub(crate) fn camera_device_panel(
        &self,
        d: &model::DeviceRecord,
        cx: &mut Context<Self>,
        compact: bool,
    ) -> AnyElement {
        let live = self.state.snapshot.live;
        let c = &self.state.camera;
        let same = c.did == d.did;
        let starting = same && c.starting;
        let running = same && c.running;
        let error = if same { c.error.clone() } else { None };
        let warn = if same { c.warn.clone() } else { None };
        let frame = if same && running { c.frame_path.clone() } else { None };
        let frame_seq = if same { c.frame_seq } else { 0 };
        let has_web = same && running && c.web_url.is_some();
        let kind_label = d.camera_kind().map(|k| k.label()).unwrap_or("摄像头");
        let tool_ready = backend::camera_tool_available();
        let lan_ready = mihome_app::camera::valid_lan_ip(&d.local_ip).is_some();

        let mut tags = h_flex().items_center().gap(px(6.)).flex_none();
        if !live {
            tags = tags.child(ui::tag("演示数据", am(), rgba(0xC27A001A)));
        } else {
            tags = tags.child(ui::tag(kind_label, orange(), orange_soft()));
            tags = tags.child(if d.online {
                ui::tag("在线", okg(), green_soft())
            } else {
                ui::tag("离线", ink2(), hover())
            });
        }
        let cam_thumb: AnyElement = {
            let size = if compact { 38. } else { 44. };
            let img_src = if live && same {
                c.image_path
                    .as_ref()
                    .map(PathBuf::from)
                    .unwrap_or_else(|| ui::asset("camera.png"))
            } else {
                ui::asset("camera.png")
            };
            div()
                .size(px(size))
                .flex_none()
                .rounded(px(9.))
                .border_1()
                .border_color(line())
                .bg(device_tile())
                .flex()
                .items_center()
                .justify_center()
                .child(
                    img(img_src)
                        .w(px(size - 8.))
                        .h(px(size - 8.))
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        };
        let head = h_flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w(px(0.))
                    .child(cam_thumb)
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(d.name.clone()),
                                    )
                                    .child(tags),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.5))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(format!(
                                        "{} · {}",
                                        d.model,
                                        if d.firmware.is_empty() { "—" } else { d.firmware.as_str() }
                                    )),
                            )
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_none()
                    .child(if running {
                        ui::tag("预览运行中", okg(), green_soft())
                    } else if starting {
                        ui::tag("画面源启动中…", am(), rgba(0xC27A001A))
                    } else {
                        ui::tag("未开始预览", ink2(), hover())
                    }),
            );

        let mut panel = ui::panel()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .px(px(if compact { 12. } else { 16. }))
            .pt(px(if compact { 10. } else { 14. }))
            .pb(px(if compact { 10. } else { 12. }))
            .gap(px(if compact { 6. } else { 8. }))
            .child(head);

        if live {
            let preflight = h_flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .child(if tool_ready {
                    ui::tag("go2rtc 1.11.0 就绪", okg(), green_soft())
                } else {
                    ui::tag("缺少 go2rtc", danger(), danger_soft())
                })
                .child(if lan_ready {
                    ui::tag("已上报局域网地址", cy(), cy_soft())
                } else {
                    ui::tag("未上报可用局域网地址", am(), rgba(0xC27A001A))
                })
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(ink3())
                        .child("画面只在 127.0.0.1 流转，不上传到第三方"),
                );
            panel = panel.child(preflight);
        }

        let preview: AnyElement = if let Some(path) = frame {
            div()
                .size_full()
                .child(
                    img(PathBuf::from(path))
                        .size_full()
                        .object_fit(ObjectFit::Contain),
                )
                .into_any_element()
        } else {
            let (title, sub) = if !live {
                (
                    "演示模式 · 摄像头预览占位".to_string(),
                    "真实会话里，「开始预览」会启动本机 go2rtc 画面源（仅 127.0.0.1），约每秒刷新一帧快照；完整实时画面可在默认浏览器打开 go2rtc 自带播放器。演示模式不启动子进程、不访问任何摄像机。".to_string(),
                )
            } else if let Some(err) = &error {
                (
                    "画面源未启动".to_string(),
                    err.lines().take(2).collect::<Vec<_>>().join(" "),
                )
            } else if starting {
                (
                    "正在启动本机画面源…".to_string(),
                    "定位 go2rtc、写入临时配置并等待 127.0.0.1 API 就绪；随后开始向摄像机发起 P2P 握手。".to_string(),
                )
            } else if running {
                (
                    "正在连接摄像机…".to_string(),
                    "首次 P2P 握手与首帧解码通常需要几秒；画面到达后会在这里以约每秒 1 帧刷新。".to_string(),
                )
            } else {
                (
                    "尚未开始预览".to_string(),
                    "点击「开始预览」后才会启动本机 go2rtc（小米 P2P 握手）并读取快照；停止预览、切到别的设备或退出登录都会结束子进程并删除含令牌的临时配置。".to_string(),
                )
            };
            let title_color = if live && error.is_some() {
                rgb(0xFF9A8C)
            } else {
                rgb(0xE6EAF0)
            };
            v_flex()
                .size_full()
                .items_center()
                .justify_center()
                .gap(px(8.))
                .px(px(if compact { 18. } else { 34. }))
                .child(if live && !starting && !running && error.is_none() {
                    img(ui::asset("camera.png"))
                        .size(px(if compact { 40. } else { 52. }))
                        .opacity(0.85)
                        .into_any_element()
                } else {
                    div()
                        .size(px(if compact { 40. } else { 52. }))
                        .rounded(px(12.))
                        .bg(rgba(0xFFFFFF14))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().text_size(px(20.)).text_color(rgb(0xE6EAF0)).child("▶"))
                        .into_any_element()
                })
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(title_color)
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .line_height(relative(1.55))
                        .text_color(rgb(0x9AA3B2))
                        .child(sub),
                )
                .into_any_element()
        };
        let canvas = div()
            .flex_1()
            .min_h(px(if compact { 190. } else { 260. }))
            .w_full()
            .rounded(px(10.))
            .overflow_hidden()
            .border_1()
            .border_color(line())
            .bg(rgb(0x14161B))
            .child(preview);
        panel = panel.child(canvas);

        if live {
            if let Some(err) = &error {
                panel = panel.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(danger_soft())
                        .text_size(px(11.))
                        .line_height(relative(1.5))
                        .text_color(danger())
                        .child(err.clone()),
                );
            }
        }
        if live && running {
            if let Some(w) = &warn {
                panel = panel.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .line_height(relative(1.5))
                        .text_color(am())
                        .child(w.clone()),
                );
            }
            if frame_seq > 0 {
                panel = panel.child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(11.))
                                .text_color(ink2())
                                .child(format!("快照 #{frame_seq} · 约每秒 1 帧")),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .text_color(ink3())
                                .child("完整实时画面请点「在浏览器打开实时画面」"),
                        ),
                );
            }
        }

        let primary_label = if !live {
            "开始预览"
        } else if starting {
            "正在启动…"
        } else if error.is_some() {
            "重试预览"
        } else {
            "开始预览"
        };
        let mut actions = h_flex().flex_none().items_center().gap(px(8.));
        if running {
            actions = actions
                .child(
                    ui::action_button("camera-stop", "停止预览", false).on_click(cx.listener(
                        |this, _: &ClickEvent, _window, cx| {
                            this.stop_camera_preview();
                            this.state.toast =
                                Some("已停止摄像头预览，画面源进程已结束".into());
                            cx.notify();
                        },
                    )),
                )
                .when(has_web, |s| {
                    s.child(
                        ui::action_button("camera-open-browser", "在浏览器打开实时画面", true)
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.open_camera_in_browser();
                                cx.notify();
                            })),
                    )
                });
        } else if starting {
            actions = actions.child(
                ui::action_button("camera-stop", "取消启动", false).on_click(cx.listener(
                    |this, _: &ClickEvent, _window, cx| {
                        this.stop_camera_preview();
                        this.state.toast = Some("已取消摄像头预览".into());
                        cx.notify();
                    },
                )),
            );
        } else {
            let mut btn = ui::action_button("camera-start", primary_label, live);
            if !live {
                btn = btn.opacity(0.55);
            }
            actions = actions.child(btn.on_click(cx.listener(
                |this, _: &ClickEvent, _window, cx| {
                    this.start_camera_preview(cx);
                },
            )));
        }
        if live && !running && !starting && d.online {
            actions = actions.child(
                div()
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child(if !tool_ready {
                        format!("缺少 assets/tools/{}", mihome_app::camera::go2rtc_binary_name())
                    } else if !lan_ready {
                        "未上报可用局域网地址，无法取流".to_string()
                    } else {
                        "启动后需数秒完成首帧握手".to_string()
                    }),
            );
        }
        panel = panel.child(actions);

        panel
            .child(
                div()
                    .flex_none()
                    .text_size(px(10.5))
                    .line_height(relative(1.5))
                    .text_color(ink3())
                    .child("取流：本机 go2rtc（MIT）经小米 P2P 握手取得摄像机画面，云端接口不返回视频流；本页只提供快照预览与浏览器实时播放，不含云台 / 录像 / 对讲。停止预览、切换设备或退出登录都会结束 go2rtc 并删除含令牌的临时配置。"),
            )
            .into_any_element()
    }

    fn generic_send_prop(
        &mut self,
        ctl: &mihome_app::profile::Control,
        value: serde_json::Value,
        cx: &mut Context<Self>,
    ) {
        if self.state.generic.write_busy {
            return;
        }
        // 演示模式：只在本地更新演示读数，不发送后台命令、不访问网络 / 账号。
        if !self.state.snapshot.live {
            let label = ctl.label.clone();
            let text = match ctl.widget {
                mihome_app::profile::Widget::Toggle => match &value {
                    serde_json::Value::Bool(b) => (if *b { "开" } else { "关" }).to_string(),
                    other => other.to_string(),
                },
                mihome_app::profile::Widget::Segmented => ctl
                    .options
                    .iter()
                    .find(|o| generic_values_equal(&o.value, &value))
                    .map(|o| o.label.clone())
                    .unwrap_or_else(|| value.to_string()),
                _ => {
                    let mut s = value.to_string();
                    if let Some(u) = ctl.unit.as_ref().filter(|u| !u.trim().is_empty()) {
                        s.push_str(&format!(" {}", friendly_unit(u)));
                    }
                    s
                }
            };
            self.state.generic.values.insert(ctl.prop.clone(), value);
            self.state.toast = Some(format!("演示模式 · 「{label}」已更新为 {text}"));
            cx.notify();
            return;
        }
        let Some((a, b)) = ctl.prop.trim().split_once('.') else {
            return;
        };
        let (Ok(siid), Ok(piid)) = (a.parse::<u32>(), b.parse::<u32>()) else {
            return;
        };
        self.state.generic.write_busy = true;
        self.backend.send(backend::Cmd::GenericSetProp { siid, piid, value });
        cx.notify();
    }

    /// Role::Other 的详情区：AI / 规则适配档驱动的通用控制面板。
    /// 只有 `online && 已读到值 && 没有写入 / 生成中` 时才允许操作；
    /// 缺失的读数显示「—」而不是 0。
    pub(crate) fn generic_device_panel(
        &self,
        d: &model::DeviceRecord,
        cx: &mut Context<Self>,
        compact: bool,
    ) -> AnyElement {
        use mihome_app::profile::Widget;

        let g = &self.state.generic;
        let same = g.did == d.did;
        let profile = if same { g.profile.as_ref() } else { None };
        let loading = !same || g.loading;
        let online = d.online;
        let ai_on = self.state.settings.ai_enabled;
        let demo = !self.state.snapshot.live;
        let is_ai = profile.map(|p| p.is_ai()).unwrap_or(false);
        let generating = same && g.generating;
        let busy = same && g.write_busy;
        let values_loaded = same && g.values_loaded;
        let writable_now = online && !busy && !generating && !loading && values_loaded;

        // ── 头部：名称 / 型号 / 来源徽标 / 重新读取 ──
        let mut head_tags = h_flex().items_center().gap(px(6.)).flex_none();
        if loading {
            head_tags = head_tags.child(ui::tag("读取中…", ink2(), hover()));
        } else if demo && profile.is_some() {
            head_tags = head_tags.child(ui::tag("演示适配档", am(), rgba(0xC27A001A)));
        } else if is_ai {
            head_tags = head_tags.child(ui::tag("AI 适配 · 未真机验证", am(), rgba(0xC27A001A)));
        } else if profile.is_some() {
            head_tags = head_tags.child(ui::tag("规则基线", cy(), cy_soft()));
        }
        if !online {
            head_tags = head_tags.child(ui::tag("离线 · 只读", ink2(), hover()));
        }
        let head_thumb: AnyElement = {
            let size = if compact { 38. } else { 44. };
            if same {
                if let Some(p) = g.image_path.as_ref() {
                    div()
                        .size(px(size))
                        .flex_none()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(line())
                        .bg(device_tile())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(PathBuf::from(p))
                                .w(px(size - 8.))
                                .h(px(size - 8.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                } else {
                    div()
                        .size(px(size))
                        .flex_none()
                        .rounded(px(9.))
                        .border_1()
                        .border_color(line())
                        .bg(device_tile())
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            img(ui::asset("mi-logo.png"))
                                .w(px(size - 14.))
                                .h(px(size - 14.))
                                .object_fit(ObjectFit::Contain),
                        )
                        .into_any_element()
                }
            } else {
                div()
                    .size(px(size))
                    .flex_none()
                    .rounded(px(9.))
                    .border_1()
                    .border_color(line())
                    .bg(device_tile())
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        img(ui::asset("mi-logo.png"))
                            .w(px(size - 14.))
                            .h(px(size - 14.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .into_any_element()
            }
        };
        let head = h_flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(10.))
                    .min_w(px(0.))
                    .child(head_thumb)
                    .child(
                        v_flex()
                            .min_w(px(0.))
                            .gap(px(2.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(16.))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .truncate()
                                            .child(d.name.clone()),
                                    )
                                    .child(head_tags),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.5))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(format!(
                                        "{} · {}",
                                        d.model,
                                        if d.firmware.is_empty() { "—" } else { d.firmware.as_str() }
                                    )),
                            )
                            .when_some(
                                same.then(|| g.image_path.as_ref()).flatten(),
                                |s, _| {
                                    s.child(
                                        div()
                                            .text_size(px(10.))
                                            .text_color(ink3())
                                            .child("官方设备图 · 米家"),
                                    )
                                },
                            ),
                    ),
            )
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .flex_none()
                    .when(profile.is_some() && same, |s| {
                        s.child(
                            ui::action_button(
                                "generic-json-toggle",
                                if g.show_json { "收起 JSON" } else { "查看 JSON" },
                                false,
                            )
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state.generic.show_json = !this.state.generic.show_json;
                                cx.notify();
                            })),
                        )
                    })
                    .child(
                        ui::action_button("generic-reload", "重新读取", false).on_click(
                            cx.listener(|this, _: &ClickEvent, _window, cx| {
                                if !this.state.snapshot.live {
                                    this.state.toast = Some(
                                        "演示视图不会请求网络，演示适配档保持不变".into(),
                                    );
                                    cx.notify();
                                    return;
                                }
                                this.load_selected_generic();
                                cx.notify();
                            }),
                        ),
                    ),
            );

        let mut panel = ui::panel()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .px(px(if compact { 12. } else { 16. }))
            .pt(px(if compact { 10. } else { 14. }))
            .pb(px(if compact { 10. } else { 12. }))
            .gap(px(if compact { 6. } else { 8. }))
            .child(head);

        // ── AI 适配行 ──
        let ai_badge = if demo {
            ui::tag("演示数据", am(), rgba(0xC27A001A))
        } else if ai_on {
            ui::tag(
                &format!(
                    "{} · {}",
                    self.state.settings.ai_model,
                    if self.state.settings.ai_key_saved { "Key 已存" } else { "无 Key" }
                ),
                okg(),
                green_soft(),
            )
        } else {
            ui::tag("AI 未开启", ink3(), hover())
        };
        let mut ai_row = h_flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(10.))
            .py(px(7.))
            .rounded(px(8.))
            .bg(rgba(0x00000006));
        let ai_left = v_flex()
            .gap(px(2.))
            .min_w(px(0.))
            .child(
                h_flex()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("AI 动态适配"),
                    )
                    .child(ai_badge),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .text_color(ink3())
                    .child(if demo {
                        "演示模式不调用 AI：下面是按演示规格生成的通用页示例；真实账号下可让 AI 重新组织这台设备的界面。".to_string()
                    } else if generating {
                        "正在请求 AI 读取规格并生成界面（只发送规格与设备名，不发送账号 / DID）…".to_string()
                    } else if ai_on {
                        "AI 只生成界面布局与标签；会按 MIoT 规格校验，写不进去的属性自动降级为只读。".to_string()
                    } else {
                        "到设置页开启「AI 自适应」并填写接口与模型后，可让 AI 为这台设备重新组织界面。".to_string()
                    }),
            );
        let mut ai_actions = h_flex().items_center().gap(px(6.)).flex_none();
        if ai_on {
            let label = if generating {
                "AI 生成中…"
            } else if is_ai {
                "AI 重新生成"
            } else {
                "AI 生成界面"
            };
            let can_click = !generating && profile.is_some() && same && !loading;
            let mut btn = ui::action_button("generic-ai-generate", label, can_click);
            if !can_click {
                btn = btn.opacity(0.55);
            }
            ai_actions = ai_actions.child(btn.on_click(cx.listener(
                |this, _: &ClickEvent, _window, cx| {
                    if this.state.generic.generating || this.state.generic.loading {
                        return;
                    }
                    if !this.state.snapshot.live {
                        this.state.toast = Some(
                            "演示模式不调用 AI；登录真实账号后可在通用设备页让 AI 生成适配界面"
                                .into(),
                        );
                        cx.notify();
                        return;
                    }
                    if this.state.generic.profile.is_none() {
                        this.state.toast =
                            Some("设备规格尚未就绪，暂时无法生成；请先解决上方错误".into());
                        cx.notify();
                        return;
                    }
                    this.state.generic.generating = true;
                    this.state.generic.adapt_error = None;
                    this.backend.send(backend::Cmd::GenerateGenericProfile);
                    cx.notify();
                },
            )));
        } else {
            ai_actions = ai_actions.child(
                ui::action_button("generic-go-settings", "去设置开启", false).on_click(
                    cx.listener(|this, _: &ClickEvent, _window, cx| {
                        this.state.go(Page::Settings);
                        cx.notify();
                    }),
                ),
            );
        }
        ai_row = ai_row.child(ai_left).child(ai_actions);
        panel = panel.child(ai_row);

        // ── 官方插件（米家 RN bundle）参考摘要 ──
        let plugin_view = if same { g.plugin.as_ref() } else { None };
        let plugin_loading = same && g.plugin_loading;
        let plugin_err = if same { g.plugin_error.clone() } else { None };
        let plugin_badge = if demo {
            ui::tag("演示模式不下载", ink2(), hover())
        } else if plugin_loading {
            ui::tag("获取中…", am(), rgba(0xC27A001A))
        } else if let Some(p) = plugin_view {
            ui::tag(&format!("v{} 已缓存", p.info.version), okg(), green_soft())
        } else if plugin_err.is_some() {
            ui::tag("获取失败", danger(), danger_soft())
        } else {
            ui::tag("未获取", ink2(), hover())
        };
        let plugin_sub = if demo {
            "演示模式不访问插件接口。真实会话下可动态获取官方插件包，解包 main.bundle 提取页面 / 属性引用 / 中文文案作为 AI 适配参考（不执行插件代码）。".to_string()
        } else if plugin_loading {
            "正在调用 /v2/plugin/fetch_plugin 查询元数据并下载官方 Android 插件包，校验 MD5 后解包提取摘要…".to_string()
        } else if let Some(p) = plugin_view {
            let mut s = format!(
                "package {} · {} 个页面 / {} 个属性引用 / {} 条中文文案 · main.bundle {:.1} MB；摘要已缓存，AI 重新生成时作为命名 / 分组参考",
                if p.package_path.is_empty() { "—" } else { p.package_path.as_str() },
                p.page_names.len(),
                p.prop_refs.len(),
                p.labels.len(),
                p.bundle_bytes as f64 / 1_048_576.0
            );
            if !p.labels.is_empty() {
                s.push_str(&format!(" · 文案样本：{}", p.labels.iter().take(4).cloned().collect::<Vec<_>>().join(" / ")));
            }
            s
        } else if let Some(e) = &plugin_err {
            e.clone()
        } else {
            "动态获取米家官方插件包，解包 main.bundle 提取页面名 / 属性引用 / 官方中文文案，作为 AI 适配的参考；只缓存到本机数据目录，不执行插件代码，最终读写仍以 MIoT 规格为准。".to_string()
        };
        let did_fetch = d.did.clone();
        let model_fetch = d.model.clone();
        let mut plugin_btn = ui::action_button(
            "generic-fetch-plugin",
            if plugin_loading {
                "获取中…"
            } else if plugin_view.is_some() {
                "重新获取插件"
            } else {
                "获取官方插件"
            },
            false,
        );
        if plugin_loading || !same {
            plugin_btn = plugin_btn.opacity(0.55);
        }
        panel = panel.child(
            h_flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .px(px(10.))
                .py(px(7.))
                .rounded(px(8.))
                .bg(rgba(0x00000006))
                .child(
                    v_flex()
                        .flex_1()
                        .min_w(px(0.))
                        .gap(px(2.))
                        .child(
                            h_flex()
                                .items_center()
                                .gap(px(6.))
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("官方插件"),
                                )
                                .child(plugin_badge),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .line_height(relative(1.45))
                                .text_color(if plugin_err.is_some() && !demo && !plugin_loading {
                                    danger()
                                } else {
                                    ink3()
                                })
                                .child(plugin_sub),
                        ),
                )
                .child(
                    plugin_btn.on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if !this.state.snapshot.live {
                            this.state.toast =
                                Some("演示模式不访问插件接口；真实会话下可获取官方插件".into());
                            cx.notify();
                            return;
                        }
                        if this.state.generic.plugin_loading {
                            return;
                        }
                        this.state.generic.plugin_loading = true;
                        this.state.generic.plugin_error = None;
                        this.backend.send(backend::Cmd::FetchOfficialPlugin {
                            did: did_fetch.clone(),
                            model: model_fetch.clone(),
                        });
                        cx.notify();
                    })),
                ),
        );

        if same && !generating {
            if let Some(err) = &g.adapt_error {
                panel = panel.child(
                    div()
                        .flex_none()
                        .px(px(10.))
                        .py(px(6.))
                        .rounded(px(7.))
                        .bg(danger_soft())
                        .text_size(px(11.))
                        .line_height(relative(1.5))
                        .text_color(danger())
                        .child(format!("AI 适配未生效，已保留当前界面：{err}")),
                );
            }
        }

        // ── 主体 ──
        let mut body = v_flex().flex_1().min_h(px(0.)).w_full().gap(px(6.));
        if loading {
            body = body
                .items_center()
                .justify_center()
                .child(ui::empty_block(
                    "正在读取设备规格…",
                    "按设备 model 从 home.miot-spec.com / miot-spec.org 拉取并缓存；随后生成规则基线适配档并读取属性。",
                ));
        } else if let Some(err) = &g.spec_error {
            body = body.items_center().justify_center().child(ui::empty_block(
                "这台设备暂时无法生成通用页",
                &format!("{err}\n只支持有标准 MIoT 规格的设备；不会凭空猜测属性，也不会向设备发送任何写入。"),
            ));
        } else if let Some(p) = profile {
            if let Some(verr) = &g.values_error {
                body = body.child(
                    div()
                        .flex_none()
                        .text_size(px(11.))
                        .text_color(danger())
                        .child(verr.clone()),
                );
            }
            if p.notes.len() > 0 {
                let notes: String = p
                    .notes
                    .iter()
                    .take(2)
                    .cloned()
                    .collect::<Vec<_>>()
                    .join("；");
                body = body.child(
                    div()
                        .flex_none()
                        .text_size(px(10.5))
                        .text_color(ink3())
                        .child(format!("校验说明：{notes}")),
                );
            }

            // 可滚动的内容区：分区 + 控件 + 可选 JSON。
            let mut content = v_flex()
                .id("generic-scroll")
                .flex_1()
                .min_h(px(0.))
                .w_full()
                .gap(px(6.))
                .overflow_y_scroll();
            let mut row_idx = 0usize;
            for sec in &p.sections {
                content = content.child(
                    h_flex()
                        .flex_none()
                        .items_center()
                        .gap(px(6.))
                        .mt(px(2.))
                        .child(
                            div()
                                .text_size(px(11.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(ink2())
                                .child(sec.title.clone()),
                        )
                        .child(
                            div()
                                .text_size(px(10.))
                                .text_color(ink3())
                                .child(format!("{} 项", sec.controls.len())),
                        ),
                );
                for ctl in &sec.controls {
                    let idx = row_idx;
                    row_idx += 1;
                    let label = ctl.label.clone();
                    let prop = ctl.prop.clone();
                    let cur_val = g.values.get(&prop).cloned();
                    let row_bg = if ctl.primary { orange_soft() } else { rgba(0xFFFFFF8C) };
                    let row = match ctl.widget {
                        Widget::Readout => {
                            let text = match &cur_val {
                                Some(v) => format_generic_value(v, ctl.decimals, ctl.unit.as_deref()),
                                None => ("—".to_string(), String::new()),
                            };
                            let has_val = cur_val.is_some();
                            h_flex()
                                .w_full()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(10.))
                                .py(px(if compact { 5. } else { 7. }))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(line())
                                .bg(row_bg)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .text_color(ink2())
                                        .child(label),
                                )
                                .child(
                                    h_flex()
                                        .items_end()
                                        .gap(px(4.))
                                        .child(
                                            div()
                                                .font_family(FONT_NUM)
                                                .text_size(px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if has_val { ink() } else { ink3() })
                                                .child(text.0),
                                        )
                                        .when(!text.1.is_empty(), |s| {
                                            s.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(ink3())
                                                    .pb(px(2.))
                                                    .child(text.1),
                                            )
                                        }),
                                )
                                .into_any_element()
                        }
                        Widget::Toggle => {
                            let on = cur_val.as_ref().and_then(|v| v.as_bool());
                            let can = writable_now && on.is_some();
                            let ctl2 = ctl.clone();
                            let next = !on.unwrap_or(false);
                            let right = if let Some(on) = on {
                                div()
                                    .id(("generic-toggle", idx))
                                    .flex_none()
                                    .cursor_pointer()
                                    .rounded(px(10.))
                                    .opacity(if can { 1.0 } else { 0.45 })
                                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                        if !this.state.generic.writable_now(true) {
                                            return;
                                        }
                                        let online_now = this
                                            .state
                                            .snapshot
                                            .devices
                                            .get(this.state.selected_device)
                                            .map(|d| d.online)
                                            .unwrap_or(false);
                                        if !online_now {
                                            return;
                                        }
                                        this.generic_send_prop(&ctl2, serde_json::json!(next), cx);
                                    }))
                                    .child(ui::switch_visual(on, if can { orange() } else { rgba(0x8E92A066) }))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_none()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .child("— 未读到")
                                    .into_any_element()
                            };
                            h_flex()
                                .w_full()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(10.))
                                .py(px(if compact { 5. } else { 7. }))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(line())
                                .bg(row_bg)
                                .child(
                                    div()
                                        .text_size(px(12.))
                                        .font_weight(if ctl.primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                        .text_color(ink())
                                        .child(label),
                                )
                                .child(right)
                                .into_any_element()
                        }
                        Widget::Segmented => {
                            let cur = cur_val.as_ref();
                            let ctl_click = ctl.clone();
                            let mut segs: Vec<AnyElement> = Vec::new();
                            for (oi, opt) in ctl.options.iter().enumerate() {
                                let active = cur.map(|v| generic_values_equal(v, &opt.value)).unwrap_or(false);
                                let can = writable_now && cur.is_some();
                                let ctl3 = ctl_click.clone();
                                let val = opt.value.clone();
                                let mut pill = div()
                                    .id(("generic-seg", idx * 16 + oi))
                                    .h(px(if compact { 24. } else { 26. }))
                                    .px(px(if compact { 7. } else { 9. }))
                                    .rounded(px(6.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .whitespace_nowrap()
                                    .text_size(px(11.5))
                                    .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                    .text_color(if active { ink() } else { ink2() })
                                    .bg(if active { card_solid() } else { rgba(0x00000000) })
                                    .when(active, |s| s.border_1().border_color(orange_line()))
                                    .when(can, |s| s.cursor_pointer().hover(|h| h.bg(card_solid())))
                                    .opacity(if can || active { 1.0 } else { 0.55 });
                                pill = pill.on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    let online_now = this
                                        .state
                                        .snapshot
                                        .devices
                                        .get(this.state.selected_device)
                                        .map(|d| d.online)
                                        .unwrap_or(false);
                                    if !online_now || !this.state.generic.writable_now(online_now) {
                                        return;
                                    }
                                    if !this.state.generic.values.contains_key(&ctl3.prop) {
                                        return;
                                    }
                                    this.generic_send_prop(&ctl3, val.clone(), cx);
                                }));
                                segs.push(pill.child(opt.label.clone()).into_any_element());
                            }
                            h_flex()
                                .w_full()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(10.))
                                .py(px(if compact { 5. } else { 7. }))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(line())
                                .bg(row_bg)
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(12.))
                                        .font_weight(if ctl.primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                        .text_color(ink())
                                        .child(label),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(1.))
                                        .p(px(2.))
                                        .rounded(px(7.))
                                        .bg(rgba(0x0000000B))
                                        .children(segs),
                                )
                                .into_any_element()
                        }
                        Widget::Stepper => {
                            let cur = cur_val.as_ref().and_then(|v| v.as_f64());
                            let step = ctl.step.unwrap_or(1.0);
                            let lo = ctl.min.unwrap_or(f64::MIN);
                            let hi = ctl.max.unwrap_or(f64::MAX);
                            let decimals = ctl.decimals.unwrap_or(0).min(4);
                            let can = writable_now && cur.is_some();
                            let ctl_m = ctl.clone();
                            let ctl_p = ctl.clone();
                            let v_minus = cur.map(|c| round_generic(c - step, decimals));
                            let v_plus = cur.map(|c| round_generic(c + step, decimals));
                            let minus_ok = can && v_minus.map(|v| v >= lo - 1e-9).unwrap_or(false);
                            let plus_ok = can && v_plus.map(|v| v <= hi + 1e-9).unwrap_or(false);
                            let minus = div()
                                .id(("generic-minus", idx))
                                .size(px(if compact { 24. } else { 26. }))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(line2())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if minus_ok { ink() } else { ink3() })
                                .opacity(if minus_ok { 1.0 } else { 0.45 })
                                .when(minus_ok, |s| s.cursor_pointer().hover(|h| h.bg(wht())))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    let online_now = this
                                        .state
                                        .snapshot
                                        .devices
                                        .get(this.state.selected_device)
                                        .map(|d| d.online)
                                        .unwrap_or(false);
                                    let Some(cur) = this.state.generic.number_value(&ctl_m.prop) else {
                                        return;
                                    };
                                    if !online_now || !this.state.generic.writable_now(online_now) {
                                        return;
                                    }
                                    let nd = ctl_m.decimals.unwrap_or(0).min(4);
                                    let nv = round_generic(cur - ctl_m.step.unwrap_or(1.0), nd);
                                    if nv < ctl_m.min.unwrap_or(f64::MIN) - 1e-9 {
                                        return;
                                    }
                                    this.generic_send_prop(&ctl_m, generic_number_payload(nv, nd), cx);
                                }))
                                .child("−");
                            let plus = div()
                                .id(("generic-plus", idx))
                                .size(px(if compact { 24. } else { 26. }))
                                .rounded(px(6.))
                                .border_1()
                                .border_color(line2())
                                .flex()
                                .items_center()
                                .justify_center()
                                .text_size(px(14.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if plus_ok { ink() } else { ink3() })
                                .opacity(if plus_ok { 1.0 } else { 0.45 })
                                .when(plus_ok, |s| s.cursor_pointer().hover(|h| h.bg(wht())))
                                .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                    let online_now = this
                                        .state
                                        .snapshot
                                        .devices
                                        .get(this.state.selected_device)
                                        .map(|d| d.online)
                                        .unwrap_or(false);
                                    let Some(cur) = this.state.generic.number_value(&ctl_p.prop) else {
                                        return;
                                    };
                                    if !online_now || !this.state.generic.writable_now(online_now) {
                                        return;
                                    }
                                    let nd = ctl_p.decimals.unwrap_or(0).min(4);
                                    let nv = round_generic(cur + ctl_p.step.unwrap_or(1.0), nd);
                                    if nv > ctl_p.max.unwrap_or(f64::MAX) + 1e-9 {
                                        return;
                                    }
                                    this.generic_send_prop(&ctl_p, generic_number_payload(nv, nd), cx);
                                }))
                                .child("+");
                            let val_text = match cur {
                                Some(v) => format!("{:.*}", decimals as usize, v),
                                None => "—".to_string(),
                            };
                            h_flex()
                                .w_full()
                                .flex_none()
                                .items_center()
                                .justify_between()
                                .gap(px(10.))
                                .px(px(10.))
                                .py(px(if compact { 5. } else { 7. }))
                                .rounded(px(8.))
                                .border_1()
                                .border_color(line())
                                .bg(row_bg)
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .font_weight(if ctl.primary { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                                .text_color(ink())
                                                .child(label),
                                        )
                                        .when_some(ctl.unit.clone(), |s, u| {
                                            s.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(ink3())
                                                    .child(friendly_unit(&u)),
                                            )
                                        }),
                                )
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(minus)
                                        .child(
                                            div()
                                                .min_w(px(if compact { 38. } else { 46. }))
                                                .text_center()
                                                .font_family(FONT_NUM)
                                                .text_size(px(15.))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(if cur.is_some() { ink() } else { ink3() })
                                                .child(val_text),
                                        )
                                        .child(plus)
                                        .when_some(ctl.max.or(ctl.min), |s, _| s.child(
                                            div()
                                                .ml(px(4.))
                                                .text_size(px(10.))
                                                .text_color(ink3())
                                                .whitespace_nowrap()
                                                .child(format!(
                                                    "{:.0}–{:.0}",
                                                    ctl.min.unwrap_or(0.0),
                                                    ctl.max.unwrap_or(0.0)
                                                )),
                                        )),
                                )
                                .into_any_element()
                        }
                    };
                    content = content.child(row);
                }
            }

            if g.show_json {
                let raw = serde_json::to_string_pretty(p).unwrap_or_default();
                content = content.child(
                    div()
                        .flex_none()
                        .mt(px(4.))
                        .p(px(10.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(line())
                        .bg(rgba(0x00000006))
                        .child(
                            div()
                                .font_family(FONT_MONO)
                                .text_size(px(10.5))
                                .line_height(relative(1.5))
                                .text_color(ink2())
                                .child(raw),
                        ),
                );
            }
            body = body.child(content);
        } else {
            body = body.items_center().justify_center().child(ui::empty_block(
                "还没有适配档",
                "点击「重新读取」重试；规则基线不需要 AI，只要设备有标准 MIoT 规格即可。",
            ));
        }
        panel = panel.child(body);

        // ── 一键 Issue 兜底卡片：即使系统拦截自动打开，也给出链接 / 路径与复制 / 重试按钮 ──
        // 按钮一律把 OS 调用（ShellExecute / explorer.exe / 剪贴板）派发给后台线程执行，
        // 绝不在 UI 主线程直接调用——那正是最初 c0000409 崩溃 / 卡死的根因。
        if let Some(url) = g.issue_url.clone() {
            let note = g.issue_note.clone().unwrap_or_default();
            let zip = g.issue_zip.clone();
            let open_url = url.clone();
            let copy_url = url.clone();
            let reveal_zip = zip.clone();
            let copy_zip = zip.clone();
            let mut actions = h_flex()
                .items_center()
                .gap(px(8.))
                .flex_none()
                .child(
                    ui::action_button("issue-reopen", "打开浏览器", false).on_click(
                        cx.listener(move |this, _: &ClickEvent, _w, _cx| {
                            this.backend
                                .send(backend::Cmd::IssueOpenUrl { url: open_url.clone() });
                        }),
                    ),
                )
                .child(
                    ui::action_button("issue-copy-url", "复制链接", false).on_click(
                        cx.listener(move |this, _: &ClickEvent, _w, _cx| {
                            this.backend
                                .send(backend::Cmd::IssueCopy { text: copy_url.clone() });
                        }),
                    ),
                );
            if let Some(z) = reveal_zip {
                actions = actions.child(
                    ui::action_button("issue-reveal", "打开文件夹", false).on_click(
                        cx.listener(move |this, _: &ClickEvent, _w, _cx| {
                            this.backend
                                .send(backend::Cmd::IssueReveal { path: z.clone() });
                        }),
                    ),
                );
            }
            if let Some(z) = copy_zip {
                actions = actions.child(
                    ui::action_button("issue-copy-zip", "复制路径", false).on_click(
                        cx.listener(move |this, _: &ClickEvent, _w, _cx| {
                            this.backend
                                .send(backend::Cmd::IssueCopy { text: z.clone() });
                        }),
                    ),
                );
            }
            let card = v_flex()
                .gap(px(6.))
                .flex_none()
                .p(px(12.))
                .rounded(px(10.))
                .border_1()
                .border_color(line())
                .bg(hover())
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(ink2())
                        .child("Issue 诊断结果（自动打不开时看这里）"),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(ink3())
                        .line_height(relative(1.5))
                        .child(note),
                )
                .child(actions);
            panel = panel.child(card);
        }

        let issue_model = d.model.clone();
        let issue_firmware = d.firmware.clone();
        let issue_online = d.online;
        panel
            .child(
                h_flex()
                    .flex_none()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(0.))
                            .text_size(px(10.5))
                            .line_height(relative(1.5))
                            .text_color(ink3())
                            .child(if demo {
                                "演示模式：内置演示规格生成的适配档示例，不代表真实设备。这里的开关 / 档位 / 步进只更新本机演示读数；真实会话才会读取规格、调用 AI 并写回设备。"
                            } else if profile.map(|p| p.is_ai()).unwrap_or(false) {
                                "AI 仅生成界面布局与中文标签，已在后台按 MIoT 规格逐项校验；写入只开放可写属性，并等待设备回读。该适配档未在真机验证。"
                            } else {
                                "规则基线：按 MIoT 属性的 key / 格式 / 读写权限确定性生成，不联网也能用。缺失读数显示「—」，不补 0；写入后以设备回读为准。"
                            }),
                    )
                    .child(
                        ui::action_button("generic-open-issue", "未适配？提 Issue", false).on_click(
                            cx.listener(move |this, _: &ClickEvent, _window, cx| {
                                this.open_unadapted_issue(&issue_model, &issue_firmware, issue_online, cx);
                            }),
                        ),
                    ),
            )
            .into_any_element()
    }

    /// 为当前未适配 / 适配不完整的通用设备生成诊断包并打开 GitHub 新建 Issue。
    ///
    /// 诊断包写入 `<数据目录>/issue-reports/<model>-<时间戳>/issue-diagnostics.zip`（同目录保留散文件）：
    /// `issue.md`（完整正文 + 完整 profile JSON）、`profile.json`、`spec.json`（公开规格缓存）、
    /// `plugin/`（已下载的官方插件原包与解包文件）。URL 正文按长度自适应降级，完整内容始终在附件里。
    ///
    /// 关键：导出（文件 IO + 打包）与打开浏览器 / 资源管理器 / 剪贴板都是阻塞或会泵消息的 OS 调用，
    /// 不能在主线程 / 事件派发（App 可变借用）里同步执行——会卡住界面并让后台轮询的 this.update
    /// 撞上同一借用 panic。这里只在主线程克隆必要数据，其余交给后台线程，完成后经 Cmd 回发 Notice。
    pub(crate) fn open_unadapted_issue(
        &mut self,
        model: &str,
        firmware: &str,
        online: bool,
        cx: &mut Context<Self>,
    ) {
        let g = &self.state.generic;
        let data_dir = std::path::PathBuf::from(backend::data_dir());
        let model = model.to_string();
        let firmware = firmware.to_string();
        let profile = g.profile.clone();
        let plugin = g.plugin.clone();
        let spec_error = g.spec_error.clone();
        let adapt_error = g.adapt_error.clone();
        let plugin_error = g.plugin_error.clone();
        let dry_run = std::env::var_os("MIHOME_ISSUE_DRY_RUN").is_some();
        let backend = self.backend.clone();

        self.state.toast = Some("正在生成诊断包并打开浏览器 / 资源管理器…".into());
        cx.notify();

        let spawned = std::thread::Builder::new()
            .name("mihome-issue-export".into())
            .spawn(move || {
                let out = run_issue_export(
                    &data_dir,
                    &model,
                    &firmware,
                    online,
                    profile.as_ref(),
                    plugin.as_ref(),
                    spec_error.as_deref(),
                    adapt_error.as_deref(),
                    plugin_error.as_deref(),
                    dry_run,
                );
                // 卡片先出现（含剪贴板结果），保证「点了有反应」。
                backend.send(backend::Cmd::IssueExportDone {
                    url: out.url.clone(),
                    zip: out.zip.clone(),
                    note: out.note.clone(),
                });
                // 再在本后台线程尽力打开浏览器 / 资源管理器。ShellExecuteExW 在浏览器卡死时
                // 可能阻塞,但这里已不在 UI 线程、且卡片已显示,阻塞不影响程序响应。
                if !dry_run {
                    if let Some(zip) = out.zip.clone() {
                        let (opened, be) = model::launch_browser_url(&out.url);
                        let (revealed, re) = model::reveal_in_explorer(&zip);
                        // 诊断日志写进 bundle 目录,便于在用户会话里区分「没调用/失败/被拦截」。
                        if let Some(dir) = std::path::Path::new(&zip).parent() {
                            let _ = std::fs::write(
                                dir.join("launch-debug.txt"),
                                format!(
                                    "url_len={}\nzip={}\nbrowser_opened={opened} err={be}\nreveal_ok={revealed} err={re}\ndesktop={}\n",
                                    out.url.len(),
                                    zip,
                                    model::desktop_probe()
                                ),
                            );
                        }
                        let browser_note = if opened {
                            "已在浏览器打开 GitHub 新建 Issue"
                        } else {
                            "未能自动打开浏览器（点「打开浏览器」重试或复制链接粘贴）"
                        };
                        let folder_note = if revealed {
                            "资源管理器已定位诊断包"
                        } else {
                            "诊断包在 issue-reports/ 目录（点「复制路径」）"
                        };
                        backend.send(backend::Cmd::IssueExportDone {
                            url: out.url.clone(),
                            zip: Some(zip),
                            note: format!("{browser_note} · {folder_note}"),
                        });
                    }
                }
            });
        if spawned.is_err() {
            self.state.toast = Some("无法启动诊断包导出线程，请稍后重试".into());
            cx.notify();
        }
    }

    // ───────────────────────── AI 类型预设 + 获取可用模型（独立按钮） ─────────────────────────

    /// 切换「类型预设」下拉：只选择服务商类型（接口地址 / 固定本地 Key），不填写模型。
    pub(crate) fn toggle_ai_presets(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ai_presets_open = !self.ai_presets_open;
        if self.ai_presets_open {
            self.available_models_open = false;
            self.preset_search_input
                .update(cx, |s, cx| s.set_value("", window, cx));
            let handle = self.preset_search_input.read(cx).focus_handle(cx);
            window.focus(&handle, cx);
        }
        cx.notify();
    }

    /// 独立按钮「获取可用模型」：按当前接口地址 / API Key 请求 `GET {base_url}/models`，
    /// 打开可输入筛选的模型列表（Magpie、Ollama、DeepSeek 等 OpenAI 兼容服务通用）。
    pub(crate) fn fetch_ai_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.available_models_loading {
            return;
        }
        let base_url = self.ai_url_input.read(cx).value().trim().to_string();
        if base_url.is_empty() {
            self.state.toast = Some("请先填写接口地址，或点「预设 ▾」选择服务商类型".into());
            cx.notify();
            return;
        }
        let api_key = self.ai_key_input.read(cx).value().trim().to_string();
        self.ai_presets_open = false;
        self.available_models_open = true;
        self.available_models_loading = true;
        self.available_models_error = None;
        self.available_models.clear();
        self.preset_search_input
            .update(cx, |s, cx| s.set_value("", window, cx));
        let handle = self.preset_search_input.read(cx).focus_handle(cx);
        window.focus(&handle, cx);
        self.backend.send(backend::Cmd::FetchAvailableModels {
            base_url,
            api_key,
        });
        cx.notify();
    }

    /// 应用服务商类型预设：只更新接口地址（及 Magpie 的固定 Key `magpie`），**不改动模型**。
    pub(crate) fn apply_provider_preset(
        &mut self,
        base_url: &str,
        suggested_key: &str,
        provider: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let base_url = base_url.trim();
        if base_url.is_empty() {
            return;
        }
        self.ai_url_input
            .update(cx, |s, cx| s.set_value(base_url, window, cx));
        if suggested_key == model::MAGPIE_API_KEY {
            self.ai_key_input
                .update(cx, |s, cx| s.set_value(model::MAGPIE_API_KEY, window, cx));
        }
        self.ai_presets_open = false;
        // 接口地址变了：之前拉取的可用模型列表不再对应当前类型，收起并清空。
        self.available_models_open = false;
        self.available_models.clear();
        self.available_models_error = None;
        self.save_ai_settings(cx, window);
        if self.state.settings.ai_base_url == base_url {
            self.state.toast = Some(format!(
                "已选择类型预设：{provider}（只填接口地址 / Key，不填模型；点「获取可用模型」拉取模型列表）"
            ));
        }
        cx.notify();
    }

    /// 从已获取的可用模型列表里选中一个模型：只更新模型输入框并保存。
    pub(crate) fn apply_ai_model_choice(
        &mut self,
        model_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let model_id = model_id.trim();
        if model_id.is_empty() {
            return;
        }
        self.ai_model_input
            .update(cx, |s, cx| s.set_value(model_id, window, cx));
        self.available_models_open = false;
        self.save_ai_settings(cx, window);
        if self.state.settings.ai_model == model_id {
            self.state.toast = Some(format!("已选择模型：{model_id}（配置已保存）"));
        }
        cx.notify();
    }

    /// 筛选框回车：模型列表打开时应用首个匹配模型；类型预设打开时应用首个匹配类型。
    pub(crate) fn apply_first_ai_preset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = self.preset_search_input.read(cx).value().trim().to_string();
        if self.available_models_open {
            let hit = self
                .available_models
                .iter()
                .find(|m| {
                    model::preset_matches(
                        &format!(
                            "magpie 本地网关 127.0.0.1:3425 {} {} {}",
                            m.id, m.name, m.provider
                        ),
                        &query,
                    )
                })
                .map(|m| m.id.clone());
            if let Some(id) = hit {
                self.apply_ai_model_choice(&id, window, cx);
            } else {
                self.state.toast = Some(
                    "没有匹配的可用模型；请先点「获取可用模型」，或直接在模型输入框手动填写模型 ID"
                        .into(),
                );
                cx.notify();
            }
            return;
        }
        if self.ai_presets_open {
            let hit = model::AI_PROVIDER_PRESETS
                .iter()
                .find(|p| {
                    model::preset_matches(
                        &format!(
                            "provider type preset {} {} {} {}",
                            p.provider, p.base_url, p.note, p.suggested_key
                        ),
                        &query,
                    )
                })
                .copied();
            if let Some(p) = hit {
                self.apply_provider_preset(p.base_url, p.suggested_key, p.provider, window, cx);
            } else {
                self.state.toast =
                    Some("没有匹配的类型预设；可直接手动填写接口地址与模型 ID".into());
                cx.notify();
            }
        }
    }

    /// 记录某个触发行的窗口坐标（left, top, right, bottom）到 `cell`，供根级下拉浮层定位。
    /// 用绝对定位铺满所在（relative）行的透明 canvas 抓取 bounds，不影响布局。
    fn anchor_canvas(&self, cell: Rc<Cell<(f32, f32, f32, f32)>>) -> AnyElement {
        canvas(
            move |b, _w, _cx| {
                let l = b.origin.x.as_f32();
                let t = b.origin.y.as_f32();
                let r = l + b.size.width.as_f32();
                let bo = t + b.size.height.as_f32();
                cell.set((l, t, r, bo));
            },
            |_b, _w, _win, _cx| {},
        )
        .absolute()
        .top(px(0.))
        .left(px(0.))
        .right(px(0.))
        .bottom(px(0.))
        .into_any_element()
    }

    /// 把「可用模型」/「类型预设」下拉渲染为根级浮层：脱离设置右列的滚动容器，
    /// 滚轮只翻浮层内部列表，不会再带动整段一起翻动。点击浮层外部区域收起。
    pub(crate) fn ai_dropdown_overlay(
        &self,
        vp: Size<Pixels>,
        compact: bool,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (is_models, (l, t, r, b)) = if self.available_models_open {
            (true, self.ai_model_anchor.get())
        } else if self.ai_presets_open {
            (false, self.ai_preset_anchor.get())
        } else {
            return None;
        };
        // 触发行首帧尚未测量（全 0）时先不渲染，避免闪现在左上角。
        if r <= 0. || b <= 0. {
            return None;
        }
        let panel = if is_models {
            self.ai_available_models_panel(compact, cx)
        } else {
            self.ai_preset_dropdown(compact, cx)
        };
        let vw = vp.width.as_f32();
        let vh = vp.height.as_f32();
        let width = (r - l)
            .max(if compact { 250. } else { 316. })
            .min((vw - 16.0).max(160.0));
        let left = l.max(8.0).min((vw - width - 8.0).max(8.0));
        let est_h = if is_models { 340. } else { 320. };
        // 下方放不下且上方更宽敞时向上翻转，避免超出窗口底部。
        let place_above = b + est_h > vh - 8.0 && t > est_h;
        let overlay_id = if is_models { "ai-models-overlay" } else { "ai-preset-overlay" };
        let surface_id = if is_models { "ai-models-surface" } else { "ai-preset-surface" };
        let surface = div()
            .id(surface_id)
            .occlude()
            .absolute()
            .left(px(left))
            .w(px(width))
            .when(place_above, |d| d.bottom(px(vh - t + 4.0)))
            .when(!place_above, |d| d.top(px(b + 4.0)))
            .child(panel);
        // 背景捕获层与浮层是兄弟节点：点击浮层不会冒泡到捕获层（不会误关闭 / 不影响输入框）。
        Some(
            div()
                .id(overlay_id)
                .occlude()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .child(
                    div()
                        .id(format!("{overlay_id}-catch"))
                        .absolute()
                        .top(px(0.))
                        .left(px(0.))
                        .right(px(0.))
                        .bottom(px(0.))
                        .bg(rgba(0x00000000))
                        .on_click(cx.listener(|this, _: &ClickEvent, _w, cx| {
                            this.available_models_open = false;
                            this.ai_presets_open = false;
                            cx.notify();
                        })),
                )
                .child(surface)
                .into_any_element(),
        )
    }

    /// 「类型」行：显示当前服务商类型 + 预设下拉开关；预设只填类型，不填模型。
    fn ai_provider_preset_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let base = self.ai_url_input.read(cx).value().trim().to_string();
        let current = model::AI_PROVIDER_PRESETS
            .iter()
            .find(|p| p.base_url == base)
            .map(|p| p.provider)
            .unwrap_or("自定义接口");
        h_flex()
            .relative()
            .items_center()
            .gap(px(8.))
            .py(px(4.))
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(ink2())
                    .child("类型"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .truncate()
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child(format!("{current} · 预设只填接口地址")),
            )
            .child(
                ui::action_button(
                    "ai-preset-toggle",
                    if self.ai_presets_open { "收起 ▴" } else { "预设 ▾" },
                    false,
                )
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.toggle_ai_presets(window, cx);
                })),
            )
            .child(self.anchor_canvas(self.ai_preset_anchor.clone()))
            .into_any_element()
    }

    /// 类型预设下拉：只列服务商类型（Magpie / DeepSeek / OpenAI / Ollama 等），可输入文字筛选。
    /// 选中后只填接口地址（及 Magpie 固定 Key），绝不填写模型；模型由独立的「获取可用模型」按钮拉取。
    fn ai_preset_dropdown(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let query = self.preset_search_input.read(cx).value().trim().to_string();
        let active_url = self.ai_url_input.read(cx).value().trim().to_string();
        let matches: Vec<model::AiProviderPreset> = model::AI_PROVIDER_PRESETS
            .iter()
            .filter(|p| {
                model::preset_matches(
                    &format!(
                        "provider type preset {} {} {} {}",
                        p.provider, p.base_url, p.note, p.suggested_key
                    ),
                    &query,
                )
            })
            .copied()
            .collect();
        let mut rows: Vec<AnyElement> = Vec::new();
        for (idx, p) in matches.iter().enumerate() {
            let p = *p;
            let is_active = active_url == p.base_url;
            rows.push(
                h_flex()
                    .id(("ai-provider-preset", idx))
                    .w_full()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .bg(if is_active { orange_soft() } else { rgba(0x00000000) })
                    .hover(|s| s.bg(if is_active { orange_soft() } else { hover() }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w(px(0.))
                            .gap(px(1.))
                            .child(
                                h_flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .child(ui::tag(p.provider, orange(), orange_soft()))
                                    .when(is_active, |h| {
                                        h.child(ui::tag("当前类型", okg(), green_soft()))
                                    }),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(format!("{} · {}", p.base_url, p.note)),
                            ),
                    )
                    .when(is_active, |h| {
                        h.child(div().text_size(px(11.)).text_color(orange()).child("✓"))
                    })
                    .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                        this.apply_provider_preset(p.base_url, p.suggested_key, p.provider, window, cx);
                    }))
                    .into_any_element(),
            );
        }
        if rows.is_empty() {
            rows.push(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child("没有匹配的类型预设；可直接手动填写接口地址与模型 ID。")
                    .into_any_element(),
            );
        }
        v_flex()
            .w_full()
            .gap(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(line())
            .bg(rgb(0xFFFFFF))
            .p(px(6.))
            .child(
                div()
                    .flex_none()
                    .px(px(4.))
                    .text_size(px(10.))
                    .text_color(ink3())
                    .child(format!(
                        "服务商类型预设（{} 个）· 只填接口地址 / 固定 Key，不填模型",
                        model::AI_PROVIDER_PRESETS.len()
                    )),
            )
            .child(Input::new(&self.preset_search_input).w_full().h(px(28.)))
            .child(
                div()
                    .id("ai-provider-preset-scroll")
                    .w_full()
                    .max_h(px(if compact { 132. } else { 200. }))
                    .overflow_y_scroll()
                    .child(v_flex().w_full().gap(px(2.)).children(rows)),
            )
            .child(
                div()
                    .px(px(4.))
                    .text_size(px(10.))
                    .text_color(ink3())
                    .child("输入文字筛选类型（如 magpie / deepseek / ollama）；回车应用第一个匹配项。选好类型后点「获取可用模型」。"),
            )
            .into_any_element()
    }

    /// 「模型」行：模型输入框 + 独立的「获取可用模型」按钮。
    fn ai_model_row(&self, cx: &mut Context<Self>) -> AnyElement {
        let loading = self.available_models_loading;
        h_flex()
            .relative()
            .items_center()
            .gap(px(8.))
            .py(px(4.))
            .child(
                div()
                    .w(px(64.))
                    .flex_none()
                    .text_size(px(11.5))
                    .text_color(ink2())
                    .child("模型"),
            )
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .child(Input::new(&self.ai_model_input).w_full().h(px(30.))),
            )
            .child(
                ui::action_button(
                    "ai-fetch-models",
                    if loading { "获取中…" } else { "获取可用模型" },
                    false,
                )
                .when(loading, |b| b.opacity(0.55))
                .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                    this.fetch_ai_models(window, cx);
                })),
            )
            .child(self.anchor_canvas(self.ai_model_anchor.clone()))
            .into_any_element()
    }

    /// 「获取可用模型」按钮展开的模型列表：数据来自 `GET {base_url}/models`，输入文字实时筛选。
    fn ai_available_models_panel(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let query = self.preset_search_input.read(cx).value().trim().to_string();
        let active_model = self.ai_model_input.read(cx).value().trim().to_string();
        let base = self.ai_url_input.read(cx).value().trim().to_string();
        let endpoint = if base.is_empty() {
            "{接口地址}/models".to_string()
        } else {
            format!("{}/models", base.trim_end_matches('/'))
        };
        let matches: Vec<&model::RemoteModel> = self
            .available_models
            .iter()
            .filter(|m| {
                model::preset_matches(
                    &format!(
                        "magpie 本地网关 127.0.0.1:3425 {} {} {}",
                        m.id, m.name, m.provider
                    ),
                    &query,
                )
            })
            .collect();
        let max_show = if compact { 24 } else { 60 };
        let shown = matches.len().min(max_show);

        let mut rows: Vec<AnyElement> = Vec::new();
        if self.available_models_loading && self.available_models.is_empty() {
            rows.push(
                div()
                    .px(px(8.))
                    .py(px(8.))
                    .text_size(px(11.))
                    .text_color(ink3())
                    .child(format!("正在请求 {endpoint} …"))
                    .into_any_element(),
            );
        } else if let Some(err) = &self.available_models_error {
            rows.push(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(danger_soft())
                    .text_size(px(10.5))
                    .line_height(relative(1.5))
                    .text_color(danger())
                    .child(err.clone())
                    .into_any_element(),
            );
        }
        if !self.available_models.is_empty() && !self.available_models_loading {
            for (idx, m) in matches.iter().take(shown).enumerate() {
                let is_active = active_model == m.id;
                let id = m.id.clone();
                let name = if m.name.trim().is_empty() { m.id.clone() } else { m.name.clone() };
                let provider = m.provider.clone();
                rows.push(
                    h_flex()
                        .id(("ai-available-model", idx))
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .px(px(8.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .bg(if is_active { orange_soft() } else { rgba(0x00000000) })
                        .hover(|s| s.bg(if is_active { orange_soft() } else { hover() }))
                        .child(
                            v_flex()
                                .flex_1()
                                .min_w(px(0.))
                                .gap(px(1.))
                                .child(
                                    h_flex()
                                        .items_center()
                                        .gap(px(6.))
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .truncate()
                                                .child(name),
                                        )
                                        .when(is_active, |h| {
                                            h.child(ui::tag("当前", okg(), green_soft()))
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(10.))
                                        .text_color(ink3())
                                        .truncate()
                                        .child(if provider.is_empty() {
                                            id.clone()
                                        } else {
                                            format!("{id} · {provider}")
                                        }),
                                ),
                        )
                        .when(is_active, |h| {
                            h.child(div().text_size(px(11.)).text_color(orange()).child("✓"))
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                            this.apply_ai_model_choice(&id, window, cx);
                        }))
                        .into_any_element(),
                );
            }
            if matches.len() > shown {
                rows.push(
                    div()
                        .px(px(8.))
                        .py(px(4.))
                        .text_size(px(10.))
                        .text_color(ink3())
                        .child(format!(
                            "还有 {} 个匹配项，继续输入文字可缩小范围（共 {} 个可用模型）",
                            matches.len() - shown,
                            self.available_models.len()
                        ))
                        .into_any_element(),
                );
            } else if matches.is_empty() {
                rows.push(
                    div()
                        .px(px(8.))
                        .py(px(6.))
                        .text_size(px(10.5))
                        .text_color(ink3())
                        .child("没有匹配筛选词的可用模型；可清空筛选或直接手动输入模型 ID。")
                        .into_any_element(),
                );
            }
        } else if !self.available_models_loading && self.available_models_error.is_none() && self.available_models.is_empty() {
            rows.push(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(10.5))
                    .text_color(ink3())
                    .child("该服务返回了 0 个模型；可直接在模型输入框手动填写模型 ID。")
                    .into_any_element(),
            );
        }

        let status = if self.available_models_loading {
            format!("正在请求 {endpoint} …")
        } else if self.available_models_error.is_some() {
            format!("GET {endpoint}")
        } else if !self.available_models.is_empty() {
            format!(
                "共 {} 个可用模型 · 当前筛选匹配 {} 个 · 已显示 {} 个 · 输入支持空格分隔多关键词（如 qwen 7b）",
                self.available_models.len(),
                matches.len(),
                shown
            )
        } else {
            format!("GET {endpoint}")
        };

        v_flex()
            .w_full()
            .gap(px(4.))
            .rounded(px(8.))
            .border_1()
            .border_color(line())
            .bg(rgb(0xFFFFFF))
            .p(px(6.))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(6.))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(6.))
                            .child(ui::tag("可用模型", orange(), orange_soft()))
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(10.))
                                    .text_color(ink3())
                                    .truncate()
                                    .child(endpoint.clone()),
                            ),
                    )
                    .child(
                        ui::action_button("ai-models-close", "收起", false).on_click(cx.listener(
                            |this, _: &ClickEvent, _window, cx| {
                                this.available_models_open = false;
                                cx.notify();
                            },
                        )),
                    ),
            )
            .child(Input::new(&self.preset_search_input).w_full().h(px(28.)))
            .child(
                div()
                    .px(px(4.))
                    .text_size(px(10.))
                    .text_color(if self.available_models_error.is_some() { am() } else { ink3() })
                    .child(status),
            )
            .child(
                div()
                    .id("ai-available-models-scroll")
                    .w_full()
                    .max_h(px(if compact { 128. } else { 208. }))
                    .overflow_y_scroll()
                    .child(v_flex().w_full().gap(px(2.)).children(rows)),
            )
            .child(
                div()
                    .px(px(4.))
                    .text_size(px(10.))
                    .text_color(ink3())
                    .child("输入文字筛选可用模型；回车应用第一个匹配项，点击即选中并保存。列表来自当前接口的 OpenAI 兼容 GET /models。"),
            )
            .into_any_element()
    }

    /// 设置页 AI 配置保存：接口 / 模型写 settings.json，API Key 走 DPAPI 加密文件。
    pub(crate) fn save_ai_settings(&mut self, cx: &mut Context<Self>, window: &mut Window) {
        let url = self.ai_url_input.read(cx).value().trim().to_string();
        let model = self.ai_model_input.read(cx).value().trim().to_string();
        let key = self.ai_key_input.read(cx).value().trim().to_string();
        let plugin_key = self.plugin_key_input.read(cx).value().trim().to_string();
        let changed = url != self.state.settings.ai_base_url
            || model != self.state.settings.ai_model
            || plugin_key != self.state.settings.plugin_access_key
            || !key.is_empty();
        if !changed {
            return;
        }
        self.state.settings.ai_base_url = url;
        self.state.settings.ai_model = model;
        self.state.settings.plugin_access_key = plugin_key.clone();
        let mut msg = String::new();
        match backend::save_settings_view(&self.state.settings) {
            Ok(()) => {
                msg.push_str("AI 配置已保存");
                if !plugin_key.is_empty() {
                    msg.push_str(" · 可选插件 key 已保存");
                }
            }
            Err(e) => msg = format!("保存 AI 配置失败：{e}"),
        }
        if !key.is_empty() {
            match backend::save_ai_api_key(&key) {
                Ok(()) => {
                    msg.push_str(" · API Key 已用 DPAPI 加密保存");
                    self.ai_key_input
                        .update(cx, |s, cx| s.set_value("", window, cx));
                }
                Err(e) => msg = format!("{msg} · 保存 API Key 失败：{e}"),
            }
        }
        let fresh = backend::load_settings_view();
        self.state.settings.ai_base_url = fresh.ai_base_url;
        self.state.settings.ai_model = fresh.ai_model;
        self.state.settings.ai_key_saved = fresh.ai_key_saved;
        self.state.settings.plugin_access_key = fresh.plugin_access_key;
        if !msg.is_empty() {
            self.state.toast = Some(msg);
        }
    }

    pub(crate) fn page_settings(
        &self,
        cx: &mut Context<Self>,
        compact: bool,
        window: &mut Window,
    ) -> AnyElement {
        let s = &self.state.settings;
        let live = self.state.snapshot.live;
        let smooth = |text: &str| div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(text.to_string());

        let appearance = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .flex_none()
                    .child(
                        v_flex()
                            .gap(px(2.))
                            .child(smooth("外观"))
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .child(if self.state.mica_supported && !self.state.mica_env_off {
                                        "Windows 11 22H2+ · 系统云母材质，切换立即生效"
                                    } else if self.state.mica_supported {
                                        "MIHOME_GPUI_NO_MICA 已强制不透明背景（本次运行不启用 Mica）"
                                    } else {
                                        "当前系统不支持 Mica，使用不透明浅色渐变"
                                    }),
                            ),
                    )
                    .child(ui::tag(
                        if self.state.mica_active { "Mica 生效中" } else { "不透明底" },
                        if self.state.mica_active { okg() } else { ink2() },
                        if self.state.mica_active { green_soft() } else { hover() },
                    )),
            )
            .child(self.toggle_row(
                cx,
                "set-mica",
                "Mica 云母背景",
                "让窗口底色透出系统桌面材质；Win10 或远程会话下会自动退回纯色。",
                s.mica,
                orange(),
                SettingField::Mica,
            ))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .py(px(9.))
                    .border_t_1()
                    .border_color(line())
                    .child(
                        v_flex()
                            .gap(px(1.))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("主题"),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .text_color(ink3())
                                    .child("方向 01 目前只实现浅色仪表台；深色主题列在后续迭代。"),
                            ),
                    )
                    .child(ui::tag("浅色", ink2(), hover())),
            );

        let startup = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(smooth("启动与会话"))
                    .child(
                        div()
                            .text_size(px(11.5))
                            .text_color(ink3())
                            .child("由本机协议层统一读写"),
                    ),
            )
            .child(self.toggle_row(
                cx,
                "set-auto-restore",
                "启动时自动恢复登录",
                "使用已保存的凭证静默换票并读取设备；关闭后下次启动停在登录页，但不会删除已保存的会话，重新开启仍可恢复。",
                s.auto_restore,
                okg(),
                SettingField::AutoRestore,
            ))
            .child(self.toggle_row(
                cx,
                "set-remember",
                "记住登录会话",
                "开启时把会话写入本机；关闭会立即移除当前 session.json，下次启动需重新登录（本次运行不受影响）。",
                s.remember_session,
                okg(),
                SettingField::Remember,
            ))
            .child(self.toggle_row(
                cx,
                "set-encrypt",
                "DPAPI 加密会话",
                "使用当前 Windows 用户加密 session.json；切换会立即按新方式重写当前会话（关闭则明文保存，不建议）。",
                s.encrypt_session,
                okg(),
                SettingField::Encrypt,
            ));

        // 电量监控自动刷新：关 / 3 / 5 / 10 / 30 秒。只重读充电站与插座功率，不重拉健康与 BLE。
        let auto_secs = s.power_refresh_secs;
        let mut auto_children: Vec<AnyElement> = Vec::new();
        for opt in [0u32, 3, 5, 10, 30] {
            let active = auto_secs == opt;
            auto_children.push(
                div()
                    .id(("set-power-seg", opt))
                    .h(px(if compact { 22. } else { 24. }))
                    .px(px(if compact { 6. } else { 8. }))
                    .rounded(px(5.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_size(px(11.))
                    .font_weight(if active {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::NORMAL
                    })
                    .text_color(if active { ink() } else { ink2() })
                    .when(active, |st| st.bg(card_solid()))
                    .hover(|st| st.bg(card_solid()))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _window, cx| {
                        if this.state.settings.power_refresh_secs != opt {
                            this.state.settings.power_refresh_secs = opt;
                            // 从改动的这一刻重新计时，避免刚打开就立刻触发。
                            this.state.last_power_poll = Some(std::time::Instant::now());
                            this.state.power_poll_failed = false;
                            match backend::save_settings_view(&this.state.settings) {
                                Ok(()) => {
                                    this.state.toast = Some(if opt == 0 {
                                        "已关闭电量监控自动刷新".into()
                                    } else {
                                        format!("电量监控自动刷新 · 每 {opt} 秒")
                                    });
                                }
                                Err(e) => {
                                    this.state.toast = Some(format!("保存设置失败：{e}"));
                                }
                            }
                            cx.notify();
                        }
                    }))
                    .child(if opt == 0 {
                        "关".to_string()
                    } else {
                        format!("{opt} 秒")
                    })
                    .into_any_element(),
            );
        }
        let monitor = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .gap(px(10.))
                    .child(smooth("电量监控"))
                    .child(
                        h_flex()
                            .items_center()
                            .gap(px(1.))
                            .p(px(2.))
                            .rounded(px(7.))
                            .bg(rgba(0x0000000B))
                            .children(auto_children),
                    ),
            )
            .child(
                div()
                    .mt(px(4.))
                    .text_size(px(11.5))
                    .line_height(relative(1.5))
                    .text_color(ink3())
                    .child(if auto_secs == 0 {
                        "自动刷新已关闭：只有点「刷新」时才会重读设备数据。".to_string()
                    } else {
                        format!(
                            "每 {auto_secs} 秒只重读充电站与插座功率并累积曲线；不重拉设备列表、健康与 BLE 设备。"
                        )
                    }),
            );

        // 自动更新：查询 GitHub Releases 新版本，一键下载并用更新器替换重启（仅 Windows）。
        let upd = self.state.update.clone();
        use mihome_app::update::UpdatePhase as UP;
        let phase_tag = match upd.phase {
            UP::Idle => ui::tag("未检查", ink2(), hover()),
            UP::Checking => ui::tag("检查中…", am(), orange_soft()),
            UP::UpToDate => ui::tag("已是最新", okg(), green_soft()),
            UP::Available => ui::tag("发现新版本", orange(), orange_soft()),
            UP::Downloading => ui::tag("下载中…", orange(), orange_soft()),
            UP::Ready => ui::tag("即将重启", okg(), green_soft()),
            UP::Failed => ui::tag("失败", danger(), danger_soft()),
        };
        let size_mb = upd.size as f64 / 1024.0 / 1024.0;
        let status_text = match upd.phase {
            UP::Idle => format!(
                "当前版本 {}。可自动或手动检查 GitHub Releases（只访问 api.github.com，不上传任何本机数据）。",
                upd.current
            ),
            UP::Checking => format!("正在检查 GitHub Releases（当前 {}）…", upd.current),
            UP::UpToDate => format!("当前 {} 已是最新版本。", upd.current),
            UP::Available => format!(
                "发现新版本 {}（当前 {}）· 安装包 {}{}",
                upd.latest.clone().unwrap_or_default(),
                upd.current,
                upd.asset_name.clone().unwrap_or_else(|| "mihome-gpui.exe".into()),
                if upd.size > 0 { format!(" · 约 {size_mb:.1} MB") } else { String::new() }
            ),
            UP::Downloading => {
                if upd.total > 0 {
                    let pct = (upd.downloaded as f64 / upd.total as f64 * 100.0).min(100.0);
                    format!(
                        "正在下载新版本 {}… {:.0}%（{:.1} / {:.1} MB）",
                        upd.latest.clone().unwrap_or_default(),
                        pct,
                        upd.downloaded as f64 / 1024.0 / 1024.0,
                        upd.total as f64 / 1024.0 / 1024.0
                    )
                } else {
                    format!(
                        "正在下载新版本 {}… 已下载 {:.1} MB",
                        upd.latest.clone().unwrap_or_default(),
                        upd.downloaded as f64 / 1024.0 / 1024.0
                    )
                }
            }
            UP::Ready => "新版本已下载，正在重启以完成更新…".to_string(),
            UP::Failed => format!(
                "检查 / 下载失败：{}",
                upd.error.clone().unwrap_or_else(|| "未知错误".into())
            ),
        };
        let busy = matches!(upd.phase, UP::Checking | UP::Downloading | UP::Ready);
        let can_download = matches!(upd.phase, UP::Available | UP::Failed) && upd.url.is_some();
        let progress = if upd.total > 0 {
            (upd.downloaded as f32 / upd.total as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let update = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(smooth("自动更新"))
                    .child(phase_tag),
            )
            .child(self.toggle_row(
                cx,
                "set-auto-update",
                "自动检查更新",
                "开启后进入设置页会自动检查一次 GitHub Releases；关闭后仍可手动检查。",
                s.auto_update,
                orange(),
                SettingField::AutoUpdate,
            ))
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(11.5))
                    .line_height(relative(1.5))
                    .text_color(ink3())
                    .child(status_text),
            )
            .when(matches!(upd.phase, UP::Downloading), |p| {
                p.child(
                    div()
                        .mt(px(6.))
                        .w_full()
                        .h(px(6.))
                        .rounded(px(3.))
                        .bg(rgba(0x00000012))
                        .child(
                            div()
                                .h_full()
                                .rounded(px(3.))
                                .bg(orange())
                                .w(relative(progress)),
                        ),
                )
            })
            .child(
                h_flex()
                    .mt(px(8.))
                    .items_center()
                    .gap(px(8.))
                    .child(
                        ui::action_button("check-update", if busy && !can_download { "处理中…" } else { "检查更新" }, false)
                            .when(busy, |b| b.opacity(0.55))
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.check_update(cx);
                            })),
                    )
                    .when(can_download, |h| {
                        h.child(
                            ui::action_button("download-update", "下载并更新", true)
                                .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.download_update(cx);
                                })),
                        )
                    }),
            );

        // AI 自适应：通用设备页的可选增强层。配置只在回车 / 失焦时保存；Key 单独 DPAPI 加密。
        let ai_panel = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(smooth("AI 自适应"))
                    .child(if s.ai_enabled {
                        ui::tag("已开启", okg(), green_soft())
                    } else {
                        ui::tag("未开启", ink2(), hover())
                    }),
            )
            .child(self.toggle_row(
                cx,
                "set-ai-enabled",
                "启用 AI 适配（通用设备页）",
                "开启后可在「其他设备」页让 AI 读取 MIoT 规格生成界面；规则基线不依赖 AI，始终可用。",
                s.ai_enabled,
                orange(),
                SettingField::AiEnabled,
            ))
            .when(s.ai_enabled, |p| {
                p.child(
                    v_flex()
                        .mt(px(4.))
                        .gap(px(0.))
                        .child(self.ai_provider_preset_row(cx))
                        .child(ai_input_row("接口地址", &self.ai_url_input))
                        .child(self.ai_model_row(cx))
                        .child(ai_input_row("API Key", &self.ai_key_input))
                        .child(ai_input_row("插件 key", &self.plugin_key_input)),
                )
                .child(
                    h_flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .pt(px(2.))
                        .child(
                            div()
                                .flex_1()
                                .min_w(px(0.))
                                .text_size(px(10.5))
                                .line_height(relative(1.45))
                                .text_color(ink3())
                                .child(if s.ai_key_saved {
                                    "AI Key 已用 DPAPI 加密保存（ai_key.bin）；留空保持不变。插件 key 是可选附加项，官方插件接口不需要它（通常留空即可）；如需透传可填或设环境变量 MIHOME_PLUGIN_ACCESS_KEY。回车或失焦保存。"
                                } else {
                                    "AI Key 仅存本机 ai_key.bin；本地 Ollama 可留空。插件 key 是可选附加项，官方插件接口不需要它（通常留空即可）；如需透传可填或设环境变量 MIHOME_PLUGIN_ACCESS_KEY。只发送规格、设备名与可选的插件摘要给 AI，不发送 DID / 账号 / Cookie。"
                                }),
                        )
                        .child(
                            ui::action_button("set-ai-clear-key", "清除 Key", false).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    match backend::clear_ai_api_key() {
                                        Ok(()) => {
                                            this.state.settings.ai_key_saved = false;
                                            this.ai_key_input.update(cx, |st, cx| {
                                                st.set_value("", window, cx)
                                            });
                                            this.state.toast =
                                                Some("已清除保存的 AI API Key".into());
                                        }
                                        Err(e) => {
                                            this.state.toast =
                                                Some(format!("清除 AI API Key 失败：{e}"));
                                        }
                                    }
                                    cx.notify();
                                }),
                            ),
                        ),
                )
            });

        let session_panel = ui::panel()
            .flex_1()
            .min_h(px(0.))
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 9. } else { 12. }))
            .child(
                h_flex()
                    .items_center()
                    .justify_between()
                    .child(smooth("当前会话与账号"))
                    .child(if live {
                        ui::tag("已登录", okg(), green_soft())
                    } else {
                        ui::tag("演示视图", am(), rgba(0xC27A001A))
                    }),
            )
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ink())
                    .child(if live {
                        "真实小米账号会话"
                    } else {
                        "未连接小米账号"
                    }),
            )
            .child(
                div()
                    .mt(px(3.))
                    .text_size(px(11.5))
                    .line_height(relative(1.55))
                    .text_color(ink3())
                    .child(if live {
                        let file = self.state.session_file;
                        let storage: String = if !file.saved {
                            if s.remember_session {
                                "会话尚未写入本机（登录 / 恢复完成后会保存）".into()
                            } else {
                                "当前未保存到本机（已关闭「记住登录会话」）".into()
                            }
                        } else if file.encrypted {
                            "DPAPI 已保护 · 绑定当前 Windows 用户".into()
                        } else {
                            "当前为明文 JSON（建议开启 DPAPI 加密）".into()
                        };
                        format!(
                            "会话文件：{}\n{}",
                            short_path(&backend::session_path(), 30),
                            storage
                        )
                    } else {
                        "登录后这里会显示真实会话文件；演示视图不会读取或写入账号数据。".to_string()
                    }),
            )
            .child(div().flex_1())
            .child(
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(if live {
                        ui::action_button("set-logout", "退出登录", false)
                            .on_click(cx.listener(
                                |this, _: &ClickEvent, _window, cx| {
                                    this.state.logout_confirm = true;
                                    cx.notify();
                                },
                            ))
                            .into_any_element()
                    } else {
                        ui::action_button("set-go-login", "去登录真实账号", true)
                            .on_click(cx.listener(|this, _: &ClickEvent, _window, cx| {
                                this.state.back_to_login("");
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .when(live, |s| {
                        s.child(
                            ui::action_button("set-refresh-session", "刷新设备", true).on_click(
                                cx.listener(|this, _: &ClickEvent, _window, cx| {
                                    this.refresh(cx);
                                }),
                            ),
                        )
                    }),
            );

        let about = ui::panel()
            .flex_none()
            .px(px(if compact { 14. } else { 16. }))
            .pt(px(if compact { 10. } else { 13. }))
            .pb(px(if compact { 8. } else { 11. }))
            .child(smooth("关于"))
            .child(
                v_flex()
                    .mt(px(6.))
                    .gap(px(0.))
                    .child(kpi_row(
                        "GPUI 版",
                        format!("mihome-gpui {}", backend::app_version()),
                        ink2(),
                    ))
                    .child(kpi_row("协议层", "mihome_app 0.4.0（本机协议库）".into(), ink2()))
                    .child(kpi_row(
                        "系统",
                        if self.state.mica_supported {
                            "Windows 11 22H2+ · 支持 Mica".into()
                        } else {
                            "Mica 不可用 · 使用不透明底".into()
                        },
                        ink2(),
                    ))
                    .child(kpi_row(
                        "数据目录",
                        short_path(&backend::data_dir(), if compact { 24 } else { 32 }),
                        ink2(),
                    )),
            )
            .child(
                div()
                    .mt(px(6.))
                    .text_size(px(11.))
                    .line_height(relative(1.5))
                    .text_color(ink3())
                    .child("非官方客户端；与小米 / 米家官方无关。会话与设置只保存在本机，请勿同时运行多个实例登录同一账号。"),
            );

        let left = v_flex()
            .flex_1()
            .min_w(px(0.))
            .h_full()
            .gap(px(if compact { 8. } else { 10. }))
            .child(appearance)
            .child(startup)
            .child(monitor)
            .child(update);
        let mut right = v_flex()
            .id("settings-right-scroll")
            .w(px(if compact { 300. } else { 336. }))
            .h_full()
            .flex_none()
            .gap(px(if compact { 8. } else { 10. }))
            // AI 面板展开（尤其类型预设 / 可用模型列表打开时）右列会变高：
            // 允许滚轮滚动以看到下方 API Key / 插件 key / 会话 / 关于，避免卡片互相挤压。
            .when(self.state.settings.ai_enabled, |v| v.overflow_y_scroll())
            .child(ai_panel)
            .child(session_panel);
        // 紧凑窗口 + AI 面板展开时，右列高度不足以同时容纳「关于」；此时省略它，
        // 把空间留给会话面板（完整说明仍可在 1440×900 窗口查看）。
        if !(compact && s.ai_enabled) {
            right = right.child(about);
        }
        let _ = window;

        v_flex()
            .flex_1()
            .min_h(px(0.))
            .w_full()
            .gap(px(10.))
            .child(page_head(
                "设置",
                if live {
                    "真实会话 · 外观与会话策略保存在 settings.json"
                } else {
                    "演示视图 · 外观与会话策略保存在 settings.json"
                },
                h_flex()
                    .items_center()
                    .gap(px(8.))
                    .child(if self.state.mica_active {
                        ui::tag("Mica 云母", okg(), green_soft())
                    } else {
                        ui::tag("不透明背景", ink2(), hover())
                    })
                    .into_any_element(),
                compact,
            ))
            .child(
                h_flex()
                    .flex_1()
                    .min_h(px(0.))
                    .w_full()
                    .gap(px(10.))
                    .child(left)
                    .child(right),
            )
            .into_any_element()
    }
}

// ───────────────────────── 通用设备页的小工具 ─────────────────────────

/// 读数格式化：数字按 decimals 补小数位，布尔显示 是/否，单位作为第二个返回值（单独小字显示）。
fn format_generic_value(
    v: &serde_json::Value,
    decimals: Option<u8>,
    unit: Option<&str>,
) -> (String, String) {
    let d = decimals.unwrap_or(0).min(4) as usize;
    let unit_text = friendly_unit(unit.unwrap_or(""));
    match v {
        serde_json::Value::Bool(b) => ((if *b { "是" } else { "否" }).to_string(), unit_text),
        serde_json::Value::Number(n) => {
            let txt = if let Some(f) = n.as_f64() {
                format!("{:.*}", d, f)
            } else {
                n.to_string()
            };
            (txt, unit_text)
        }
        serde_json::Value::String(s) => (s.clone(), unit_text),
        _ => ("—".into(), String::new()),
    }
}

/// MIoT 规格里的单位是英文枚举（celsius / percentage / hours…），界面统一转成符号显示。
fn friendly_unit(unit: &str) -> String {
    match unit.trim() {
        "" | "none" | "unitless" => String::new(),
        "celsius" => "°C".into(),
        "fahrenheit" => "°F".into(),
        "kelvin" => "K".into(),
        "percentage" => "%".into(),
        "hours" => "h".into(),
        "minutes" => "min".into(),
        "seconds" => "s".into(),
        "days" => "天".into(),
        "weeks" => "周".into(),
        "months" => "月".into(),
        "years" => "年".into(),
        "watts" => "W".into(),
        "kilowatts" => "kW".into(),
        "kilowatt-hours" => "kWh".into(),
        "volts" => "V".into(),
        "millivolts" => "mV".into(),
        "amperes" => "A".into(),
        "milliamperes" => "mA".into(),
        "hertz" => "Hz".into(),
        "liters" => "L".into(),
        "milliliters" => "mL".into(),
        "cubic-meters" => "m³".into(),
        "cubic-meters-per-hour" => "m³/h".into(),
        "liters-per-minute" => "L/min".into(),
        "micrograms-per-cubic-meter" => "μg/m³".into(),
        "milligrams-per-cubic-meter" => "mg/m³".into(),
        "parts-per-million" => "ppm".into(),
        "lux" => "lx".into(),
        "decibels" => "dB".into(),
        "pascal" => "Pa".into(),
        "kilopascal" => "kPa".into(),
        "meters-per-second" => "m/s".into(),
        "kilometers-per-hour" => "km/h".into(),
        "meters" => "m".into(),
        "centimeters" => "cm".into(),
        "millimeters" => "mm".into(),
        "kilometers" => "km".into(),
        "grams" => "g".into(),
        "kilograms" => "kg".into(),
        "pounds" => "lb".into(),
        "degrees" => "°".into(),
        other => other.to_string(),
    }
}

#[cfg(test)]
mod unit_symbol_tests {
    use super::friendly_unit;

    #[test]
    fn miot_unit_codes_become_display_symbols() {
        assert_eq!(friendly_unit("celsius"), "°C");
        assert_eq!(friendly_unit("percentage"), "%");
        assert_eq!(friendly_unit("hours"), "h");
        assert_eq!(friendly_unit("micrograms-per-cubic-meter"), "μg/m³");
        assert_eq!(friendly_unit("watts"), "W");
        assert_eq!(friendly_unit("none"), "");
        assert_eq!(friendly_unit(""), "");
        assert_eq!(friendly_unit("custom-unit"), "custom-unit");
    }
}

fn generic_values_equal(a: &serde_json::Value, b: &serde_json::Value) -> bool {
    match (a.as_f64(), b.as_f64()) {
        (Some(x), Some(y)) => (x - y).abs() < 1e-9,
        _ => a == b,
    }
}

fn round_generic(v: f64, decimals: u8) -> f64 {
    let m = 10f64.powi(decimals.min(4) as i32);
    (v * m).round() / m
}

/// 步进控件写回的值：整数用 i64，避免把 26.0 发给只接受 uint 的属性。
fn generic_number_payload(v: f64, decimals: u8) -> serde_json::Value {
    let r = round_generic(v, decimals);
    if decimals == 0 || (r.fract().abs() < 1e-9) {
        serde_json::json!(r as i64)
    } else {
        serde_json::json!(r)
    }
}

fn ai_input_row(label: &str, input: &Entity<InputState>) -> AnyElement {
    h_flex()
        .items_center()
        .gap(px(8.))
        .py(px(4.))
        .child(
            div()
                .w(px(64.))
                .flex_none()
                .text_size(px(11.5))
                .text_color(ink2())
                .child(label.to_string()),
        )
        .child(
            div()
                .flex_1()
                .min_w(px(0.))
                .child(Input::new(input).w_full().h(px(30.))),
        )
        .into_any_element()
}

/// GPUI 的 `set_background_appearance(Opaque)` 在 Win11 上走旧的
/// SetWindowCompositionAttribute，不会清除 DWMWA_SYSTEMBACKDROP_TYPE。
/// 设置页运行时关闭 Mica 时，再直接写一次 DWM 属性，确保云母真正消失。
fn apply_dwm_backdrop(window: &Window, mica: bool) {
    #[cfg(windows)]
    {
        use raw_window_handle::RawWindowHandle;
        use std::ffi::c_void;
        #[link(name = "dwmapi")]
        extern "system" {
            fn DwmSetWindowAttribute(
                hwnd: *mut c_void,
                attr: u32,
                value: *const c_void,
                size: u32,
            ) -> i32;
        }
        if let Ok(handle) = raw_window_handle::HasWindowHandle::window_handle(window) {
            if let RawWindowHandle::Win32(w) = handle.as_raw() {
                let hwnd = w.hwnd.get() as *mut c_void;
                // DWMSBT_NONE = 1, DWMSBT_MAINWINDOW = 2；DWMWA_SYSTEMBACKDROP_TYPE = 38
                let value: i32 = if mica { 2 } else { 1 };
                unsafe {
                    DwmSetWindowAttribute(
                        hwnd,
                        38,
                        &value as *const i32 as *const c_void,
                        std::mem::size_of::<i32>() as u32,
                    );
                }
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, mica);
    }
}

/// 一键 Issue 的重活：读缓存 → 打包诊断 zip → 打开浏览器 / 资源管理器 / 写剪贴板。
/// 全程在后台线程执行，返回一句给界面显示的轻提示。所有 OS 调用都不在主线程，
/// 因此不会卡住界面，也不会与后台轮询的 this.update 抢 App 可变借用。
/// 一键 Issue 后台线程的结构化结果，回发给界面显示兜底卡片。
struct IssueOutcome {
    url: String,
    zip: Option<String>,
    note: String,
}

fn run_issue_export(
    data_dir: &std::path::Path,
    model: &str,
    firmware: &str,
    online: bool,
    profile: Option<&mihome_app::profile::Profile>,
    plugin: Option<&mihome_app::plugin::PluginDigest>,
    spec_error: Option<&str>,
    adapt_error: Option<&str>,
    plugin_error: Option<&str>,
    dry_run: bool,
) -> IssueOutcome {
    // 规格缓存（公开数据）：既用于正文统计，也作为 spec.json 附件
    let spec_cache = data_dir
        .join("cache")
        .join(format!("spec-{}.json", mihome_app::diagnostics::safe_attachment_name(model)));
    let spec_bytes = std::fs::read(&spec_cache).ok();
    let spec_summary = spec_bytes
        .as_ref()
        .and_then(|b| serde_json::from_slice::<serde_json::Value>(b).ok())
        .map(|v| model::IssueSpecSummary::from_spec(&v));

    let profile_pretty = profile.and_then(|p| serde_json::to_string_pretty(p).ok());

    // 已下载的官方插件文件：原 zip + 解包出的 project.json / main.bundle / digest.json
    let mut plugin_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut attachment_names: Vec<String> = vec!["issue.md".into()];
    if profile_pretty.is_some() {
        attachment_names.push("profile.json".into());
    }
    if spec_bytes.is_some() {
        attachment_names.push("spec.json".into());
    }
    if let Some(p) = plugin {
        let rel_dir = std::path::Path::new(&p.bundle_file)
            .parent()
            .map(|x| x.to_path_buf())
            .unwrap_or_default();
        let plugin_dir = data_dir.join(&rel_dir);
        for (disk_name, arc_name) in [
            ("plugin.zip", "plugin/plugin.zip"),
            ("project.json", "plugin/project.json"),
            ("main.bundle", "plugin/main.bundle"),
            ("digest.json", "plugin/digest.json"),
        ] {
            if let Ok(bytes) = std::fs::read(plugin_dir.join(disk_name)) {
                plugin_files.push((arc_name.to_string(), bytes));
                attachment_names.push(arc_name.to_string());
            }
        }
    }

    // 先按「已导出」生成完整正文并打包；导出失败时 URL 会如实改为不承诺附件。
    let report_full = model::IssueReport {
        app_version: env!("CARGO_PKG_VERSION"),
        model,
        firmware,
        role: "其他设备（通用设备页）",
        online: Some(online),
        spec_error,
        spec_summary: spec_summary.as_ref(),
        profile,
        adapt_error,
        plugin,
        plugin_error,
        attachment_names: &attachment_names,
        attachments_exported: true,
    };
    let full_body = model::build_unadapted_issue_body(&report_full, profile_pretty.as_deref(), true);
    let mut entries: Vec<mihome_app::diagnostics::ZipEntry> =
        vec![("issue.md".into(), full_body.clone().into_bytes())];
    if let Some(j) = &profile_pretty {
        entries.push(("profile.json".into(), j.as_bytes().to_vec()));
    }
    if let Some(b) = &spec_bytes {
        entries.push(("spec.json".into(), b.clone()));
    }
    entries.extend(plugin_files.iter().cloned());
    let reports_root = data_dir.join("issue-reports");
    let export_result = mihome_app::diagnostics::export_issue_bundle(
        &reports_root,
        model,
        mihome_app::store::now_ms(),
        &entries,
    );
    let exported_ok = export_result.is_ok();

    // 预填 URL 用加长模板（设备信息 / 现象与复现 / MIoT 规格 / 适配档与逐控件清单 / 官方插件 /
    // 附件 / 隐私），不再用精简版。此前"超长 URL 被浏览器静默拒绝"是误判：真因是工作区低完整性
    // 标签把 exe 降成 Low，导致 ShellExecute 返回成功却打不开（已用 icacls 修复）。
    // unadapted_issue_url_for_report 仍以 ISSUE_URL_SOFT_LIMIT(7600) 为软上限，控件特别多时自动
    // 降级到计数版 / 精简版；完整正文（含 profile JSON）始终写入 issue.md 并已复制到剪贴板。
    let report_url = model::IssueReport {
        app_version: env!("CARGO_PKG_VERSION"),
        model,
        firmware,
        role: "其他设备（通用设备页）",
        online: Some(online),
        spec_error,
        spec_summary: spec_summary.as_ref(),
        profile,
        adapt_error,
        plugin,
        plugin_error,
        attachment_names: &attachment_names,
        attachments_exported: exported_ok,
    };
    let url = model::unadapted_issue_url_for_report(model, &report_url);

    let files_note = if attachment_names.len() > 1 {
        attachment_names.join(" / ")
    } else {
        "仅 issue.md".to_string()
    };

    match &export_result {
        Ok(zip) => {
            let zip_str = zip.to_string_lossy().into_owned();
            if dry_run {
                if let Some(dir) = zip.parent() {
                    let _ = std::fs::write(dir.join("issue-url.txt"), &url);
                }
                return IssueOutcome {
                    url,
                    zip: Some(zip_str),
                    note: format!("dry-run：诊断包已导出（{files_note}），未打开浏览器 / 资源管理器"),
                };
            }
            // 复制「完整正文」到剪贴板（快、稳,先做）：浏览器打开的是短链接预填页,用户把剪贴板
            // 里的完整诊断正文粘贴进 issue 正文即可,附件 zip 里也有一份。
            let copied = model::copy_text_to_clipboard(&full_body);
            // 关键：浏览器 / 资源管理器**不在这里打开**。ShellExecuteExW 在浏览器卡死时可能长时间
            // 阻塞,若在此等待,卡片与剪贴板结果都会被拖住 → 用户看着像"点了没反应"。改为先返回让
            // 卡片出现,再由调用线程在后台尽力打开(见 open_unadapted_issue)。
            let body_note = if copied {
                "完整正文已复制到剪贴板 → 粘贴到 issue 正文"
            } else {
                "完整正文见诊断包 issue.md"
            };
            IssueOutcome {
                url,
                zip: Some(zip_str),
                note: format!("诊断包已导出（附件：{files_note}）· {body_note} · 正在尝试打开浏览器 / 资源管理器…"),
            }
        }
        Err(e) => IssueOutcome {
            url,
            zip: None,
            note: format!("诊断包导出失败：{e}"),
        },
    }
}
