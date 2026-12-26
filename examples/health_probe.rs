// 用已保存的会话 cookie 验证健康数据协议（无界面）。
//   cargo run --release --example health_probe -- ..\rea-mihome\tools\_src\cloud\mihealth.properties 30
use mihome_app::health::Health;
use std::collections::BTreeMap;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().unwrap_or_else(|| {
        r"..\rea-mihome\tools\_src\cloud\mihealth.properties".to_string()
    });
    let days: u32 = args.next().and_then(|s| s.parse().ok()).unwrap_or(30);

    let text = std::fs::read_to_string(&path).expect("读取会话文件失败");
    let mut cookies: BTreeMap<String, String> = BTreeMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((k, v)) = line.split_once('=') {
            if let Some(name) = k.strip_prefix("cookie.") {
                cookies.insert(name.to_string(), v.to_string());
            }
        }
    }
    println!("cookies: {}", cookies.keys().cloned().collect::<Vec<_>>().join(","));

    let mut h = Health::with_cookies(&cookies);
    match h.summary(days).await {
        Ok(v) => {
            println!("{}", serde_json::to_string_pretty(&v).unwrap_or_default());
            println!("--- steps days={}", v["steps"].as_array().map(|a| a.len()).unwrap_or(0));
        }
        Err(e) => {
            println!("ERR {e}");
            println!("log: {:?}", h.log);
        }
    }
}
