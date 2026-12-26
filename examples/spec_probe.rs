use mihome_app::spec;

#[tokio::main]
async fn main() {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(25))
        .build()
        .unwrap();
    for m in [
        "yeelink.light.bslamp2",
        "yutai.plug.v1",
        "xiaomi.aircondition.mt6",
        "zhimi.airpurifier.mb3",
        "roborock.vacuum.a27",
        "lumi.lock.aq1",
        "miwear.watch.p67tc",
        "xiaomi.wifispeaker.l05b",
        "miaomiaoce.sensor_ht.t6",
        "yunmi.waterpuri.lx9",
    ] {
        match spec::spec_for(&client, m).await {
            Ok(v) => {
                let n: usize = v["services"]
                    .as_array()
                    .map(|a| a.iter().map(|s| s["props"].as_array().map(|p| p.len()).unwrap_or(0)).sum())
                    .unwrap_or(0);
                println!("OK   {m:<28} props={n:<3} urn={}", v["urn"].as_str().unwrap_or(""));
            }
            Err(e) => println!("FAIL {m:<28} {e}"),
        }
    }
}
