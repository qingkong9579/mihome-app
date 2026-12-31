//! 米家设备 · 原生仪器台（Rust + GPUI Kit）。
//! 运行：在仓库根目录 `.\\src-gpui\\run.ps1`，或
//! `cargo run --manifest-path src-gpui/Cargo.toml`。详见 src-gpui/README.md。
//!
//! 原生窗口直接复用根库 `mihome_app` 的协议层；未登录时可进入内置演示快照。

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod backend;
mod charts;
#[allow(dead_code)]
mod icons;
mod model;
mod pages;
mod theme;
mod ui;

use gpui_kit::component::TitleBar;
use gpui_kit::*;

fn main() {
    let settings = backend::load_settings_view();
    let mica_supported = backend::supports_mica();
    // 自动化截图/远程会话可用 MIHOME_GPUI_NO_MICA=1 强制退回不透明；
    // 正常启动仍以设置里的 mica 开关为准。
    let use_mica = mica_supported
        && settings.mica
        && std::env::var("MIHOME_GPUI_NO_MICA").is_err();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::centered(
                    None,
                    size(px(1440.), px(900.)),
                    cx,
                )),
                window_min_size: Some(size(px(1000.), px(680.))),
                window_background: if use_mica {
                    WindowBackgroundAppearance::MicaBackdrop
                } else {
                    WindowBackgroundAppearance::Opaque
                },
                app_id: Some("mihome.gpui".into()),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, move |window, cx| {
                window.set_window_title("米家设备 · 原生仪器台");
                cx.new(move |cx| ui::InstrumentApp::new(window, cx, use_mica))
            })
            .detach_and_log_err(cx);
        });
}
