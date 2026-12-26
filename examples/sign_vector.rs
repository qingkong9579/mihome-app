use mihome_app::health::zi4_params;
use std::collections::BTreeMap;

fn main() {
    let mut e = BTreeMap::new();
    e.insert("data".to_string(), r#"{"key":"steps","start_time":1,"end_time":2,"reverse":true}"#.to_string());
    let p = zi4_params("GET", "/app/v1/data/get_fitness_data_by_time", &e, "AAAAAAAAAAAAAAAA", "MC/unachfs5v9t+GYyONgA==");
    for (k, v) in &p {
        println!("{} = {}", k, v);
    }
}
