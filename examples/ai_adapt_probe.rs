//! 真实 AI 适配链路探针（走与应用后台 `Cmd::GenerateGenericProfile` 相同的
//! `spec_for → ai::generate_profile → validate_profile` 路径）。
//!
//! 默认对未预置的「其他设备」型号跑本机 Magpie 网关的
//! `wukefenggao/deepseek-v4.1-flash`（OpenAI 兼容入口 `http://127.0.0.1:3425/v1`，
//! 本地 Key `magpie`）。可用环境变量覆盖：
//! `MIHOME_AI_BASE_URL` / `MIHOME_AI_MODEL` / `MIHOME_AI_KEY`；
//! 用 `MIHOME_AI_PROBE_MODELS="model:设备名:固件,model:设备名:固件"` 自定义设备列表。

use mihome_app::{ai, profile, spec};
use std::time::{Duration, Instant};

#[tokio::main]
async fn main() {
    let base_url = std::env::var("MIHOME_AI_BASE_URL")
        .unwrap_or_else(|_| "http://127.0.0.1:3425/v1".into());
    let model = std::env::var("MIHOME_AI_MODEL")
        .unwrap_or_else(|_| "wukefenggao/deepseek-v4.1-flash".into());
    let api_key = std::env::var("MIHOME_AI_KEY").unwrap_or_else(|_| "magpie".into());
    let raw_list = std::env::var("MIHOME_AI_PROBE_MODELS").unwrap_or_else(|_| {
        [
            "zhimi.airpurifier.mb3:书房空气净化器:2.1.8",
            "yunmi.waterpuri.lx9:厨房净水器:3.0.6",
            "miaomiaoce.sensor_ht.t6:卧室温湿度计:1.0.7",
        ]
        .join(",")
    });
    let devices: Vec<(String, String, String)> = raw_list
        .split(',')
        .filter_map(|item| {
            let mut parts = item.split(':');
            let m = parts.next()?.trim();
            let name = parts.next()?.trim();
            let fw = parts.next().unwrap_or("").trim();
            if m.is_empty() || name.is_empty() {
                None
            } else {
                Some((m.to_string(), name.to_string(), fw.to_string()))
            }
        })
        .collect();

    println!("endpoint = {base_url}");
    println!("model    = {model}");
    println!("devices  = {}", devices.len());
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(180))
        .build()
        .expect("build http client");
    let out_dir = std::path::PathBuf::from("tmp").join("magpie-ai-test");
    let _ = std::fs::create_dir_all(&out_dir);
    let mut ok_count = 0usize;
    for (device_model, name, firmware) in &devices {
        println!("\n=== {name} ({device_model} / {firmware}) ===");
        let spec = match spec::spec_for(&client, device_model).await {
            Ok(v) => v,
            Err(e) => {
                println!("SPEC_ERR {e}");
                continue;
            }
        };
        let prop_count: usize = spec["services"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .map(|s| s["props"].as_array().map(|p| p.len()).unwrap_or(0))
                    .sum()
            })
            .unwrap_or(0);
        let rule = profile::rule_profile(&spec, firmware, name);
        let rule_controls: usize = rule.sections.iter().map(|s| s.controls.len()).sum();
        println!(
            "spec: {} props / {} services; rule baseline: {} controls in {} sections",
            prop_count,
            spec["services"].as_array().map(|a| a.len()).unwrap_or(0),
            rule_controls,
            rule.sections.len()
        );
        let started = Instant::now();
        match ai::generate_profile(&client, &base_url, &model, &api_key, &spec, name, firmware, None, None).await {
            Ok(outcome) => {
                ok_count += 1;
                let p = &outcome.profile;
                let controls: usize = p.sections.iter().map(|s| s.controls.len()).sum();
                println!(
                    "OK attempts={} elapsed={:.1}s source={} title={:?} sections={} controls={}",
                    outcome.attempts,
                    started.elapsed().as_secs_f64(),
                    p.source,
                    p.title,
                    p.sections.len(),
                    controls
                );
                if !p.notes.is_empty() {
                    println!("notes: {:?}", p.notes);
                }
                for sec in &p.sections {
                    println!("  [{}]", sec.title);
                    for c in &sec.controls {
                        let range = match (c.min, c.max, c.step) {
                            (Some(lo), Some(hi), step) => format!(" range={lo}..{hi} step={step:?}"),
                            _ => String::new(),
                        };
                        let options = if c.options.is_empty() {
                            String::new()
                        } else {
                            format!(
                                " options={}",
                                c.options
                                    .iter()
                                    .map(|o| format!("{}:{}", o.value, o.label))
                                    .collect::<Vec<_>>()
                                    .join(" / ")
                            )
                        };
                        println!(
                            "    {} {:?} {:?} primary={}{}{}{}",
                            c.prop,
                            c.widget,
                            c.label,
                            c.primary,
                            range,
                            c.unit.as_ref().map(|u| format!(" unit={u}")).unwrap_or_default(),
                            options
                        );
                    }
                }
                let file = out_dir.join(format!("{}.profile.json", device_model.replace('.', "_")));
                match serde_json::to_string_pretty(p) {
                    Ok(raw) => {
                        let _ = std::fs::write(&file, raw);
                        println!("saved: {}", file.display());
                    }
                    Err(e) => println!("serialize err: {e}"),
                }
            }
            Err(e) => println!("AI_ERR elapsed={:.1}s {e}", started.elapsed().as_secs_f64()),
        }
    }
    println!("\nSUMMARY ok={ok_count}/{}", devices.len());
    if ok_count == 0 {
        std::process::exit(1);
    }
}
