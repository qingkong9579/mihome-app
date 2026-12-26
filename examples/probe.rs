//! 无界面自测：直接驱动协议层，不启动图形窗口。
//!
//! 用法：
//!   cargo run --example probe -- status
//!   cargo run --example probe -- pwd <账号> <密码> [验证码]
//!   cargo run --example probe -- devices
//!   cargo run --example probe -- qr            # 只验证二维码接口

use mihome_app::{auth, App};

#[tokio::main]
async fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mode = args.first().map(|s| s.as_str()).unwrap_or("status");
    let app = App::new();

    let r: Result<serde_json::Value, String> = match mode {
        "status" => Ok(auth::do_session(&app)),
        "devices" => auth::do_devices(&app).await,
        "qr" => auth::do_qr_start(&app).await,
        "pwd" => {
            let user = args.get(1).cloned().unwrap_or_default();
            let pass = args.get(2).cloned().unwrap_or_default();
            match auth::do_pwd_login(&app, &user, &pass).await {
                Ok(v) => {
                    if v.get("state").and_then(|s| s.as_str()) == Some("need_code") {
                        match args.get(3) {
                            Some(code) => auth::do_submit_code(&app, code).await,
                            None => {
                                println!("NEED_CODE {}", v);
                                return;
                            }
                        }
                    } else {
                        Ok(v)
                    }
                }
                Err(e) => Err(e),
            }
        }
        other => Err(format!("未知模式: {}", other)),
    };

    match r {
        Ok(v) => println!("OK {}", serde_json::to_string_pretty(&v).unwrap_or_default()),
        Err(e) => {
            println!("ERR {}", e);
            std::process::exit(2);
        }
    }
}
