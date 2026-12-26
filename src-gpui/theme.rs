//! 方向 01「原生仪器台」的语义色与字族。
//! 颜色遵循 `brand-spec.md`：小米橙 + Argus 式语义标识色，字面颜色只出现在这里。

use gpui_kit::{Rgba, rgb, rgba};

pub fn ink() -> Rgba { rgb(0x1B1C22) }
pub fn ink2() -> Rgba { rgb(0x5B5F6D) }
pub fn ink3() -> Rgba { rgb(0x8E92A0) }
pub fn line() -> Rgba { rgba(0x00000013) }
pub fn line2() -> Rgba { rgba(0x00000021) }
pub fn hover() -> Rgba { rgba(0x0000000B) }
pub fn card() -> Rgba { rgba(0xFFFFFF9E) }
pub fn card_solid() -> Rgba { rgb(0xFFFFFF) }
pub fn window_top() -> Rgba { rgb(0xF3F5F7) }
pub fn window_bottom() -> Rgba { rgb(0xE8ECEF) }
pub fn wht() -> Rgba { rgb(0xFFFFFF) }

pub fn orange() -> Rgba { rgb(0xFF6A00) }
#[allow(dead_code)]
pub fn orange_ink() -> Rgba { rgb(0xC94E00) }
pub fn orange_soft() -> Rgba { rgba(0xFF6A001C) }
pub fn orange_line() -> Rgba { rgba(0xFF6A0030) }

pub fn cy() -> Rgba { rgb(0x0A8BBD) }
pub fn cy_soft() -> Rgba { rgba(0x0A8BBD1C) }
pub fn cy_line() -> Rgba { rgba(0x0A8BBD47) }

pub fn am() -> Rgba { rgb(0xC27A00) }

pub fn rose() -> Rgba { rgb(0xD6336C) }
pub fn rose_soft() -> Rgba { rgba(0xD6336C1A) }

pub fn okg() -> Rgba { rgb(0x1F9D55) }
pub fn green_soft() -> Rgba { rgba(0x1F9D551F) }
pub fn green_line() -> Rgba { rgba(0x1F9D5540) }
pub fn danger() -> Rgba { rgb(0xC42B1C) }
pub fn danger_soft() -> Rgba { rgba(0xC42B1C14) }
pub fn mica_tint() -> Rgba { rgba(0xF2F5F7B0) }

pub fn device_tile() -> Rgba { rgb(0xF5F6F7) }
pub fn band_tile() -> Rgba { rgb(0xF0F2F4) }

pub const FONT_UI: &str = "Microsoft YaHei UI";
pub const FONT_NUM: &str = "Segoe UI";
pub const FONT_MONO: &str = "Cascadia Mono";
