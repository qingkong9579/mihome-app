//! 充电站自检：先静默恢复登录（用保存的 passToken 换新票），再读一次充电站。
//!
//! `cargo run --example station_probe`            读一次
//! `cargo run --example station_probe -- no-restore`  不恢复，直接读（旧票会 401）

use mihome_app::{auth, station, App};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let app = App::new();
    let sess = auth::do_session(&app);
    println!(
        "session: {}",
        serde_json::to_string(&sess).unwrap_or_default()
    );
    if sess.get("logged_in").and_then(|v| v.as_bool()) != Some(true) {
        println!("未登录，先跑 App 登录或 --selftest");
        std::process::exit(2);
    }

    if !args.iter().any(|a| a == "no-restore") {
        match auth::do_restore(&app).await {
            Ok(v) => println!("restore: {}", serde_json::to_string(&v).unwrap_or_default()),
            Err(e) => println!("restore 失败（继续试读）: {e}"),
        }
    }

    match station::state(&app, None).await {
        Ok(v) => {
            let ports = v
                .get("ports")
                .and_then(|p| p.as_array())
                .map(|a| {
                    a.iter()
                        .map(|p| {
                            format!(
                                "{:<5} {:<6} {:>6} W  {}  {}",
                                p.get("name").and_then(|x| x.as_str()).unwrap_or(""),
                                p.get("status_name").and_then(|x| x.as_str()).unwrap_or(""),
                                p.get("power").and_then(|x| x.as_f64()).unwrap_or(0.0),
                                p.get("protocol_name")
                                    .and_then(|x| x.as_str())
                                    .unwrap_or("-"),
                                match p.get("voltage") {
                                    Some(serde_json::Value::Number(n)) => format!(
                                        "{:.1} V / {:.2} A",
                                        n.as_f64().unwrap_or(0.0),
                                        p.get("current").and_then(|c| c.as_f64()).unwrap_or(0.0)
                                    ),
                                    _ => "—".to_string(),
                                }
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n  ")
                })
                .unwrap_or_default();
            println!(
                "\n设备: {}  ({})  fw {}  在线={}\n总功率: {} W\n场景: {}\n端口:\n  {}",
                v.get("name").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("model").and_then(|x| x.as_str()).unwrap_or(""),
                v.get("firmware").and_then(|x| x.as_str()).unwrap_or("-"),
                v.get("online").and_then(|x| x.as_bool()).unwrap_or(false),
                v.get("total_power").and_then(|x| x.as_f64()).unwrap_or(0.0),
                v.get("scene")
                    .and_then(|s| s.get("name"))
                    .and_then(|x| x.as_str())
                    .unwrap_or("-"),
                ports
            );
            let sc = v.get("screen").cloned().unwrap_or_default();
            println!(
                "屏幕: 背光 {} · 熄屏 {} · 屏保 {} · 轮播 {} · 主题 {} · 提示音 {}",
                sc.get("backlight").cloned().unwrap_or_default(),
                sc.get("screen_off_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("-"),
                sc.get("screensaver_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("-"),
                sc.get("slide_time_name")
                    .and_then(|x| x.as_str())
                    .unwrap_or("-"),
                sc.get("theme_name").and_then(|x| x.as_str()).unwrap_or("-"),
                sc.get("beep").cloned().unwrap_or_default(),
            );
            println!(
                "\n完整 JSON:\n{}",
                serde_json::to_string_pretty(&v).unwrap_or_default()
            );
        }
        Err(e) => {
            println!("ERR {e}");
            std::process::exit(1);
        }
    }
}
