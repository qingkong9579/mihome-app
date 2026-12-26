#[tokio::main]
async fn main() {
    match mihome_app::ble::state(None, true).await {
        Ok(v) => println!("{}", serde_json::to_string_pretty(&v).unwrap()),
        Err(e) => println!("ERR {e}"),
    }
}
