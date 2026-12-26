//! 总览之外的四页：设备 / 健康 / 能源 / 设置。
//! 全部由同一份 `Snapshot` 驱动（真实或演示），紧凑窗口下也保持可读。

use std::path::PathBuf;

use gpui_kit::component::{h_flex, v_flex};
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
}

fn dev_asset(role: Role) -> (PathBuf, bool) {
    match role {
        Role::Station => (ui::asset("station-screen.webp"), false),
        Role::Plug => (ui::asset("plug.png"), true),
        Role::Band => (ui::asset("band-face.webp"), false),
        Role::Charger => (ui::asset("charger-ultra.png"), true),
        Role::Other => (ui::asset("mi-logo.png"), true),
    }
}

fn role_label(role: Role) -> &'static str {
    match role {
        Role::Station => "桌面充电站",
        Role::Plug => "计量插座",
        Role::Band => "智能手环",
        Role::Charger => "10 号 Ultra 充电器",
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
            "演示快照 · 4 台设备 · 2026-12-01".to_string()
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
            let (image, contain) = dev_asset(role);
            let tone = match role {
                Role::Station => cy(),
                Role::Plug => am(),
                Role::Band => rose(),
                Role::Charger => okg(),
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
                        this.state.selected_device = i;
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

        let list_panel = ui::panel()
            .flex_1()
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

        let selected = snap
            .devices
            .get(self.state.selected_device)
            .or_else(|| snap.devices.first());
        let detail_panel: AnyElement = if let Some(d) = selected {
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
            Role::Other => (("—".into(), String::new()), ink3()),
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
            Role::Other => (("—".into(), String::new()), ink3()),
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
            .child(monitor);
        let right = v_flex()
            .w(px(if compact { 300. } else { 336. }))
            .h_full()
            .flex_none()
            .gap(px(if compact { 8. } else { 10. }))
            .child(session_panel)
            .child(about);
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
