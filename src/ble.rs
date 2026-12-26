//! 酷态科 10 号 Ultra（njcuk.fitting.ad1204）BLE 直连实现（Rust 版，替代 Python 后端）。
//!
//! 分层与 `rea-mihome\pctool\c10.py` 一一对应：
//!   BLE    : service 0xFE95；0x0010 auth、0x0019 明文通道、0x001A spec 写、0x001B spec 通知、0x0004 固件
//!   channel: [u16 0][u8 op] 控制帧 / [u16 idx][chunk] 数据帧；op 0=CTR start 1=CTR ack 2=SINGLE 3=SINGLE ack
//!   crypto : [u16 LE ctr][AES-CCM-32 ct||tag]；okm = HKDF-SHA256(bindkey, appRandom||devRandom, "mible-login-info", 64)
//!   spec   : [u16 (ver<<12|len)][u16 tid][u8 op][body]，op 0=SET 2=GET 3=RESP

use std::collections::{HashMap, VecDeque};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use btleplug::api::{Central, Characteristic, Manager as _, Peripheral as _, ScanFilter, WriteType};
use btleplug::platform::{Adapter, Manager, Peripheral};
use ccm::aead::{Aead, KeyInit};
use ccm::consts::{U12, U4};
use ccm::Ccm;
use hmac::{Hmac, Mac};
use serde_json::{json, Value};
use sha2::Sha256;
use tokio::sync::{mpsc, Mutex};
use uuid::Uuid;

type AesCcm = Ccm<aes::Aes128, U4, U12>;

const BINDKEY: [u8; 12] = [0x83, 0x80, 0x21, 0x82, 0x50, 0x92, 0x16, 0xe5, 0xf3, 0x2a, 0x96, 0x45];
const DEFAULT_MAC: &str = "3C:CD:73:38:14:C0";

const OP_CTR_START: u8 = 0;
const OP_CTR_ACK: u8 = 1;
const OP_SINGLE: u8 = 2;
const OP_SINGLE_ACK: u8 = 3;

const FT_APP_RANDOM: u8 = 11;
const FT_DEV_CONFIRM: u8 = 12;
const FT_DEV_RANDOM: u8 = 13;
const FT_APP_CONFIRM: u8 = 10;

fn uuid16(v: u16) -> Uuid {
    Uuid::parse_str(&format!("0000{:04x}-0000-1000-8000-00805f9b34fb", v)).unwrap()
}

fn ch_fw() -> Uuid { uuid16(0x0004) }
fn ch_auth() -> Uuid { uuid16(0x0010) }
fn ch_plain() -> Uuid { uuid16(0x0019) }
fn ch_spec_w() -> Uuid { uuid16(0x001A) }
fn ch_spec_n() -> Uuid { uuid16(0x001B) }

fn hkdf_sha256(ikm: &[u8], salt: &[u8], info: &[u8], len: usize) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(salt).expect("hmac");
    mac.update(ikm);
    let prk = mac.finalize().into_bytes();
    let mut out = Vec::with_capacity(len);
    let mut t: Vec<u8> = Vec::new();
    let mut i = 1u8;
    while out.len() < len {
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&prk).expect("hmac");
        mac.update(&t);
        mac.update(info);
        mac.update(&[i]);
        t = mac.finalize().into_bytes().to_vec();
        out.extend_from_slice(&t);
        i = i.wrapping_add(1);
    }
    out.truncate(len);
    out
}

fn hmac_sha256(key: &[u8], data: &[u8]) -> Vec<u8> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key).expect("hmac");
    mac.update(data);
    mac.finalize().into_bytes().to_vec()
}

/// 会话密钥与计数器。
#[derive(Clone)]
struct Sk {
    okm: Vec<u8>,
    w_ctr: u16,
    w_epoch: u16,
    r_ctr: u16,
    r_epoch: u16,
}

impl Sk {
    fn from_okm(okm: Vec<u8>) -> Self {
        Sk { okm, w_ctr: 0, w_epoch: 0, r_ctr: 0, r_epoch: 0 }
    }
    fn enc(&mut self, pt: &[u8]) -> Vec<u8> {
        let key = &self.okm[16..32];
        let mut nonce = [0u8; 12];
        nonce[0..4].copy_from_slice(&self.okm[36..40]);
        nonce[8..10].copy_from_slice(&self.w_ctr.to_le_bytes());
        nonce[10..12].copy_from_slice(&self.w_epoch.to_le_bytes());
        let c = AesCcm::new_from_slice(key).expect("key");
        let ct = c.encrypt((&nonce).into(), pt).expect("ccm enc");
        let mut out = self.w_ctr.to_le_bytes().to_vec();
        out.extend_from_slice(&ct);
        self.w_ctr = self.w_ctr.wrapping_add(1);
        out
    }
    fn dec(&mut self, frame: &[u8]) -> Option<Vec<u8>> {
        if frame.len() < 6 {
            return None;
        }
        let ctr = u16::from_le_bytes([frame[0], frame[1]]);
        let body = &frame[2..];
        if (self.r_ctr & 0x8000) != (ctr & 0x8000) {
            self.r_epoch = self.r_epoch.wrapping_add(1);
        }
        self.r_ctr = ctr;
        let key = &self.okm[0..16];
        let mut nonce = [0u8; 12];
        nonce[0..4].copy_from_slice(&self.okm[32..36]);
        nonce[8..10].copy_from_slice(&ctr.to_le_bytes());
        nonce[10..12].copy_from_slice(&self.r_epoch.to_le_bytes());
        let c = AesCcm::new_from_slice(key).expect("key");
        c.decrypt((&nonce).into(), body).ok()
    }
}

#[derive(Default)]
struct Chan {
    rx_frames: HashMap<u16, Vec<u8>>,
    rx_expect: u16,
    rx_apptype: u8,
}

/// 一条已建立的连接 + 通道/加密状态。
struct Link {
    p: Peripheral,
    chars: HashMap<Uuid, Characteristic>,
    rf: mpsc::UnboundedReceiver<(Uuid, Vec<u8>)>,
    sk: Option<Sk>,
    plain: Chan,
    spec: Chan,
    acks: VecDeque<(u8, Vec<u16>)>,
    events: VecDeque<(u8, Vec<u8>)>,
    spec_events: VecDeque<Vec<u8>>,
    auth_events: VecDeque<Vec<u8>>,
    mtu: usize,
    tid: u16,
    mac: String,
    firmware_cached: String,
    spec_payloads: VecDeque<Vec<u8>>,
}

impl Link {
    async fn write(&self, ch: Uuid, data: &[u8]) -> Result<(), String> {
        let c = self
            .chars
            .get(&ch)
            .ok_or_else(|| format!("characteristic {ch} not found"))?;
        if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
            eprintln!("[ble] -> {} {}", &ch.to_string()[4..8], hex(data));
        }
        let wt = if ch == ch_spec_w() || ch == ch_auth() {
            WriteType::WithResponse
        } else {
            WriteType::WithoutResponse
        };
        match self.p.write(c, data, wt).await {
            Ok(()) => Ok(()),
            Err(e) if wt == WriteType::WithResponse => self
                .p
                .write(c, data, WriteType::WithoutResponse)
                .await
                .map_err(|e2| format!("write: {e} / {e2}")),
            Err(e) => Err(format!("write: {e}")),
        }
    }

    fn frag(&self) -> usize {
        self.mtu.saturating_sub(5).max(8)
    }

    /// 读一帧通知并分派到对应的通道状态机。
    async fn pump(&mut self, deadline: Instant) -> Result<(), String> {
        loop {
            let left = deadline
                .checked_duration_since(Instant::now())
                .ok_or_else(|| "timeout".to_string())?;
            let got = tokio::time::timeout(left, self.rf.recv()).await;
            let (ch, data) = match got {
                Ok(Some(v)) => v,
                _ => return Err("timeout".into()),
            };
            self.dispatch(ch, data).await?;
            return Ok(());
        }
    }

    async fn dispatch(&mut self, ch: Uuid, data: Vec<u8>) -> Result<(), String> {
        if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
            eprintln!("[ble] <- {} {}", &ch.to_string()[4..8], hex(&data));
        }
        if ch == ch_auth() {
            self.auth_events.push_back(data);
            return Ok(());
        }
        if ch == ch_plain() {
            self.on_frame(true, ch_plain(), data).await?;
        } else if ch == ch_spec_w() {
            // 设备对 0x001A 写入的 ack 走 0x001A 通知（与 Python 版一致）
            self.on_frame(false, ch_spec_w(), data).await?;
        } else if ch == ch_spec_n() {
            self.on_frame(false, ch_spec_n(), data).await?;
            while let Some(payload) = self.spec_payloads.pop_front() {
                match self.sk.as_mut().and_then(|sk| sk.dec(payload.as_slice())) {
                    Some(pt) => self.spec_events.push_back(pt),
                    None => eprintln!("[ble] spec decrypt failed: {}", hex(&payload)),
                }
            }
        }
        Ok(())
    }

    async fn on_frame(&mut self, plain: bool, ack_ch: Uuid, data: Vec<u8>) -> Result<(), String> {
        if data.len() < 3 {
            return Ok(());
        }
        let first = u16::from_le_bytes([data[0], data[1]]);
        if first == 0 {
            let op = data[2];
            match op {
                OP_CTR_START => {
                    let app = *data.get(3).unwrap_or(&0);
                    let n = if data.len() >= 6 {
                        u16::from_le_bytes([data[4], data[5]])
                    } else {
                        1
                    };
                    let ch = ack_ch;
                    if plain {
                        self.plain.rx_apptype = app;
                        self.plain.rx_expect = n;
                        self.plain.rx_frames.clear();
                    } else {
                        self.spec.rx_apptype = app;
                        self.spec.rx_expect = n;
                        self.spec.rx_frames.clear();
                    }
                    self.write(ch, &[0, 0, OP_CTR_ACK, 1]).await?;
                }
                OP_CTR_ACK => {
                    let st = *data.get(3).unwrap_or(&0);
                    let mut seq = Vec::new();
                    let mut i = 4;
                    while i + 1 < data.len() {
                        seq.push(u16::from_le_bytes([data[i], data[i + 1]]));
                        i += 2;
                    }
                    self.acks.push_back((st, seq));
                }
                OP_SINGLE => {
                    let app = *data.get(3).unwrap_or(&0);
                    self.write(ack_ch, &[0, 0, OP_SINGLE_ACK, 0]).await?;
                    self.events.push_back((app, data.get(4..).unwrap_or(&[]).to_vec()));
                }
                OP_SINGLE_ACK => {
                    self.acks
                        .push_back((*data.get(3).unwrap_or(&0), Vec::new()));
                }
                _ => {}
            }
        } else {
            let ch = if plain { &mut self.plain } else { &mut self.spec };
            ch.rx_frames.insert(first, data[2..].to_vec());
            if ch.rx_expect == 0 {
                ch.rx_expect = 1;
            }
            if ch.rx_frames.len() >= ch.rx_expect as usize {
                let mut payload = Vec::new();
                let mut keys: Vec<u16> = ch.rx_frames.keys().copied().collect();
                keys.sort();
                for k in keys {
                    payload.extend_from_slice(&ch.rx_frames[&k]);
                }
                let app = ch.rx_apptype;
                ch.rx_frames.clear();
                ch.rx_expect = 0;
                self.write(ack_ch, &[0, 0, OP_CTR_ACK, 0]).await?;
                if plain {
                    self.events.push_back((app, payload));
                } else {
                    self.spec_payloads.push_back(payload);
                }
            }
        }
        Ok(())
    }

    async fn wait_ack(&mut self, deadline: Instant) -> Result<(u8, Vec<u16>), String> {
        loop {
            if let Some(a) = self.acks.pop_front() {
                return Ok(a);
            }
            self.pump(deadline).await?;
        }
    }

    async fn send_ctr(&mut self, plain: bool, app: u8, payload: &[u8]) -> Result<(), String> {
        let ch = if plain { ch_plain() } else { ch_spec_w() };
        let frag = self.frag();
        let chunks: Vec<Vec<u8>> = if payload.is_empty() {
            vec![Vec::new()]
        } else {
            payload.chunks(frag).map(|c| c.to_vec()).collect()
        };
        let mut start = vec![0u8, 0, OP_CTR_START, app];
        start.extend_from_slice(&(chunks.len() as u16).to_le_bytes());
        self.write(ch, &start).await?;
        let deadline = Instant::now() + Duration::from_secs(8);
        let dbg = std::env::var_os("MIHOME_BLE_DEBUG").is_some();
        let (st, _) = self.wait_ack(deadline).await?;
        if dbg { eprintln!("[ble] start ack={st} chunks={} len={}", chunks.len(), payload.len()); }
        if st != 1 {
            return Err(format!("channel start rejected (ack {st})"));
        }
        if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
            eprintln!("[ble] sending {} data frame(s) frag={}", chunks.len(), frag);
        }
        for (i, c) in chunks.iter().enumerate() {
            let mut f = (i as u16 + 1).to_le_bytes().to_vec();
            f.extend_from_slice(c);
            self.write(ch, &f).await?;
            if chunks.len() > 1 {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        }
        loop {
            let (st, seq) = self.wait_ack(deadline).await?;
            if dbg { eprintln!("[ble] data ack={st} seq={:?}", seq); }
            if st == 0 {
                return Ok(());
            }
            if st == 5 {
                for s in seq {
                    if s >= 1 && s as usize <= chunks.len() {
                        let mut f = s.to_le_bytes().to_vec();
                        f.extend_from_slice(&chunks[s as usize - 1]);
                        self.write(ch, &f).await?;
                    }
                }
                continue;
            }
            return Err(format!("data rejected (ack {st})"));
        }
    }

    async fn login(&mut self) -> Result<(), String> {
        let app_random: [u8; 16] = {
            let mut b = [0u8; 16];
            getrandom(&mut b);
            b
        };
        self.write(ch_auth(), &[0x24, 0, 0, 0]).await?;
        tokio::time::sleep(Duration::from_millis(60)).await;
        self.send_ctr(true, FT_APP_RANDOM, &app_random).await?;

        let deadline = Instant::now() + Duration::from_secs(25);
        let mut dev_random: Option<Vec<u8>> = None;
        let mut dev_confirm: Option<Vec<u8>> = None;
        while dev_random.is_none() || dev_confirm.is_none() {
            if Instant::now() > deadline {
                return Err("login handshake timeout".into());
            }
            self.pump(deadline).await?;
            while let Some((app, payload)) = self.events.pop_front() {
                if app == FT_DEV_RANDOM && payload.len() >= 16 {
                    dev_random = Some(payload[..16].to_vec());
                } else if app == FT_DEV_CONFIRM && payload.len() >= 32 {
                    dev_confirm = Some(payload[..32].to_vec());
                }
            }
        }
        let dr = dev_random.unwrap();
        let dc = dev_confirm.unwrap();
        let mut salt = app_random.to_vec();
        salt.extend_from_slice(&dr);
        let okm = hkdf_sha256(&BINDKEY, &salt, b"mible-login-info", 64);
        let mut rv = dr.clone();
        rv.extend_from_slice(&app_random);
        let expect = hmac_sha256(&okm[0..16], &rv);
        if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
            eprintln!("[ble] app_random={} dev_random={}", hex(&app_random), hex(&dr));
            eprintln!("[ble] dev_confirm={} expect={}", hex(&dc), hex(&expect));
        }
        if expect != dc {
            return Err("device confirmation mismatch".into());
        }
        let mut av = app_random.to_vec();
        av.extend_from_slice(&dr);
        let app_confirm = hmac_sha256(&okm[16..32], &av);
        if std::env::var_os("MIHOME_BLE_DEBUG").is_some() { eprintln!("[ble] confirm ok, sending app_confirm"); }
        self.send_ctr(true, FT_APP_CONFIRM, &app_confirm).await?;

        let deadline = Instant::now() + Duration::from_secs(6);
        loop {
            if let Some(res) = self.auth_events.pop_front() {
                if res.first() == Some(&0x21) {
                    self.sk = Some(Sk::from_okm(okm));
                    return Ok(());
                }
                return Err(format!("login rejected: {}", hex(&res)));
            }
            if Instant::now() > deadline {
                return Err("login auth reply timeout".into());
            }
            self.pump(deadline).await?;
        }
    }

    fn next_tid(&mut self) -> u16 {
        self.tid = self.tid.wrapping_add(1) & 0xFFFE;
        if self.tid == 0 {
            self.tid = 1;
        }
        self.tid
    }

    async fn spec_get(&mut self, props: &[(u8, u8)]) -> Result<Vec<(u8, u8, u16, u32, Vec<u8>)>, String> {
        let tid = self.next_tid();
        let mut body = vec![props.len() as u8];
        for (s, p) in props {
            body.push(*s);
            body.push(*p);
            body.push(0);
        }
        let total = 5 + body.len();
        let hdr = (2u16 << 12) | total as u16;
        let mut frame = hdr.to_le_bytes().to_vec();
        frame.extend_from_slice(&tid.to_le_bytes());
        frame.push(2);
        frame.extend_from_slice(&body);
        let enc = self.sk.as_mut().ok_or("not logged in")?.enc(&frame);
        self.send_ctr(false, 0, &enc).await?;

        let deadline = Instant::now() + Duration::from_secs(8);
        loop {
            if let Some(resp) = self.spec_events.pop_front() {
                return Ok(parse_resp(&resp));
            }
            if Instant::now() > deadline {
                return Err("spec response timeout".into());
            }
            self.pump(deadline).await?;
        }
    }

    async fn firmware(&self) -> String {
        let Some(c) = self.chars.get(&ch_fw()) else { return String::new() };
        match self.p.read(c).await {
            Ok(v) => String::from_utf8_lossy(&v).trim_matches('\0').trim().to_string(),
            Err(_) => String::new(),
        }
    }
}

fn getrandom(b: &mut [u8]) {
    use rand::RngCore;
    rand::rngs::OsRng.fill_bytes(b);
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{:02x}", x)).collect()
}

/// 解析 RESP 帧：`u8 count { u8 siid, u16 piid, u16 code, [u16 tl, value] }`。
fn parse_resp(frame: &[u8]) -> Vec<(u8, u8, u16, u32, Vec<u8>)> {
    let mut out = Vec::new();
    if frame.len() < 6 || frame[4] != 0x03 {
        return out;
    }
    let mut i = 5;
    let n = frame[i] as usize;
    i += 1;
    for _ in 0..n {
        if i + 5 > frame.len() {
            break;
        }
        let siid = frame[i];
        let piid = u16::from_le_bytes([frame[i + 1], frame[i + 2]]);
        let code = u16::from_le_bytes([frame[i + 3], frame[i + 4]]);
        i += 5;
        if code != 0 {
            out.push((siid, piid as u8, code, 0, Vec::new()));
            continue;
        }
        if i + 2 > frame.len() {
            break;
        }
        let tl = u16::from_le_bytes([frame[i], frame[i + 1]]);
        i += 2;
        let _t = tl >> 12;
        let l = (tl & 0x0FFF) as usize;
        let val = frame.get(i..i + l).unwrap_or(&[]).to_vec();
        i += l;
        let num = match l {
            1 => val[0] as u32,
            2 => u16::from_le_bytes([val[0], val[1]]) as u32,
            4 => u32::from_le_bytes([val[0], val[1], val[2], val[3]]),
            _ => 0,
        };
        out.push((siid, piid as u8, code, num, val));
    }
    out
}

/// 端口信息解码：u32 = [伏*0.1V][安*0.1A][协议][状态]（大端）。
fn port_info(v: u32) -> Value {
    let b = v.to_be_bytes();
    let volt = b[0] as f64 / 10.0;
    let cur = b[1] as f64 / 10.0;
    let proto = b[2];
    let status = b[3];
    json!({
        "voltage": volt,
        "current": cur,
        "power": (volt * cur * 10.0).round() / 10.0,
        "protocol": proto,
        "status": status,
        "on": status != 0,
    })
}

const POLL_PROPS: &[(u8, u8)] = &[
    (2, 1), (2, 2), (2, 3), (2, 4), (2, 5), (2, 6), (2, 7), (2, 15), (2, 13), (2, 21), (2, 19),
    (2, 20), (2, 17), (2, 18), (2, 16),
];

static LINK: OnceLock<Mutex<Option<Link>>> = OnceLock::new();

async fn connect(mac: &str) -> Result<Link, String> {
    let mgr = Manager::new().await.map_err(|e| format!("ble manager: {e}"))?;
    let adapters: Vec<Adapter> = mgr.adapters().await.map_err(|e| format!("adapters: {e}"))?;
    let adapter = adapters.into_iter().next().ok_or("没有可用的蓝牙适配器")?;
    adapter
        .start_scan(ScanFilter::default())
        .await
        .map_err(|e| format!("start_scan: {e}"))?;
    tokio::time::sleep(Duration::from_millis(800)).await;

    let want = mac.to_ascii_uppercase();
    let mut target: Option<Peripheral> = None;
    for _ in 0..20 {
        if let Ok(list) = adapter.peripherals().await {
            for p in list {
                let id = if let Ok(Some(props)) = p.properties().await {
                    props.address.to_string().to_ascii_uppercase()
                } else {
                    p.id().to_string().to_ascii_uppercase()
                };
                if id == want {
                    target = Some(p);
                    break;
                }
            }
        }
        if target.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(600)).await;
    }
    let p = target.ok_or_else(|| format!("未找到设备 {mac}（手机是否占着连接？）"))?;
    p.connect().await.map_err(|e| format!("connect: {e}"))?;
    p.discover_services().await.map_err(|e| format!("discover: {e}"))?;

    let mut chars: HashMap<Uuid, Characteristic> = HashMap::new();
    for c in p.characteristics() {
        let u = c.uuid;
        if u == ch_auth() || u == ch_plain() || u == ch_spec_w() || u == ch_spec_n() || u == ch_fw() {
            chars.insert(u, c);
        }
    }
    if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
        for c in p.characteristics() {
            let u = c.uuid.to_string();
            if u.starts_with("0000001") || u.starts_with("0000000") {
                eprintln!("[ble] char {} {:?}", &u[4..8], c.properties);
            }
        }
    }
    if chars.len() < 5 {
        return Err(format!("特征缺失（找到 {} 个）", chars.len()));
    }
    let (tx, rx) = mpsc::unbounded_channel::<(Uuid, Vec<u8>)>();
    for ch in [ch_auth(), ch_plain(), ch_spec_w(), ch_spec_n()] {
        let c = chars.get(&ch).cloned().unwrap();
        let _ = p.subscribe(&c).await;
    }
    {
        let p2 = p.clone();
        tokio::spawn(async move {
            use futures::StreamExt;
            let Ok(mut stream) = p2.notifications().await else { return };
            while let Some(n) = stream.next().await {
                let _ = tx.send((n.uuid, n.value));
            }
        });
    }
    let mtu = 247usize; // WinRT 协商 MTU（与 Python bleak 实测一致）
    let mut link = Link {
        p,
        chars,
        rf: rx,
        sk: None,
        plain: Chan::default(),
        spec: Chan::default(),
        acks: VecDeque::new(),
        events: VecDeque::new(),
        spec_events: VecDeque::new(),
        auth_events: VecDeque::new(),
        mtu,
        tid: 0,
        mac: mac.to_string(),
        firmware_cached: String::new(),
        spec_payloads: VecDeque::new(),
    };
    link.login().await?;
    // spec 版本交换（0x2005 ver=2 len=5, op 0xF0）
    let tid = link.next_tid();
    let mut vf = ((2u16 << 12) | 5u16).to_le_bytes().to_vec();
    vf.extend_from_slice(&tid.to_le_bytes());
    vf.push(0xF0);
    if let Some(sk) = link.sk.as_mut() {
        let enc = sk.enc(&vf);
        if let Err(e) = link.send_ctr(false, 0, &enc).await {
            eprintln!("[ble] version exchange send err: {e}");
        }
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            if link.pump(deadline).await.is_err() { break; }
            if link.spec_events.pop_front().is_some() { break; }
        }
    }
    let fw = link.firmware().await;
    link.firmware_cached = fw;
    Ok(link)
}

impl Link {
    fn status_json(&self, props: &[(u8, u8, u16, u32, Vec<u8>)]) -> Value {
        let mut ports = Vec::new();
        for (s, p) in [(2u8, 1u8), (2, 2), (2, 3), (2, 4)] {
            if let Some((_, _, _, num, _)) = props.iter().find(|(a, b, _, _, _)| *a == s && *b == p) {
                let info = port_info(*num);
                let name = match p {
                    1 => "C1",
                    2 => "C2",
                    3 => "C3",
                    _ => "USB-A",
                };
                ports.push(json!({
                    "index": p - 1,
                    "name": name,
                    "voltage": info["voltage"],
                    "current": info["current"],
                    "power": info["power"],
                    "protocol": info["protocol"],
                    "status": info["status"],
                    "status_name": match info["status"].as_u64().unwrap_or(0) {
                        0 => "idle", 1 => "working", 0x11 => "merged", _ => "?",
                    },
                    "on": info["on"],
                }));
            }
        }
        let total: f64 = ports
            .iter()
            .map(|p| p["power"].as_f64().unwrap_or(0.0))
            .sum();
        let active = ports.iter().filter(|p| p["on"].as_bool().unwrap_or(false)).count();
        let props_json: Vec<Value> = props
            .iter()
            .map(|(s, p, _, num, raw)| {
                json!({
                    "siid": s, "piid": p, "value": num,
                    "hex": raw.iter().map(|b| format!("{b:02x}")).collect::<String>(),
                })
            })
            .collect();
        json!({
            "source": "ble-rust",
            "link": "connected",
            "link_msg": "已连接",
            "mac": self.mac,
            "firmware": self.firmware_cached,
            "total_power": (total * 10.0).round() / 10.0,
            "active_ports": active,
            "ports": ports,
            "props": props_json,
        })
    }
}

/// 拉一次充电器状态；失败自动重连一次。
pub async fn state(mac: Option<&str>, force_reconnect: bool) -> Result<Value, String> {
    let mac = mac
        .map(|s| s.to_string())
        .or_else(|| std::env::var("MIHOME_C10_MAC").ok())
        .unwrap_or_else(|| DEFAULT_MAC.to_string());
    let m = LINK.get_or_init(|| Mutex::new(None));
    let mut guard = m.lock().await;
    if force_reconnect {
        if let Some(l) = guard.take() {
            let _ = l.p.disconnect().await;
        }
    }
    if guard.is_none() {
        *guard = Some(connect(&mac).await?);
    }
    let res = {
        let link = guard.as_mut().unwrap();
        let mut all = Vec::new();
        for p in POLL_PROPS {
            match link.spec_get(&[*p]).await {
                Ok(mut v) => all.append(&mut v),
                Err(e) => {
                    if std::env::var_os("MIHOME_BLE_DEBUG").is_some() {
                        eprintln!("[ble] prop {:?} 失败: {e}", p);
                    }
                }
            }
        }
        if all.is_empty() { Err("所有属性都读取失败".to_string()) } else { Ok(all) }
    };
    let props = match res {
        Ok(v) => v,
        Err(e) => {
            if let Some(o) = guard.take() {
                let _ = o.p.disconnect().await;
            }
            let mut fresh = connect(&mac).await?;
            let v = fresh
                .spec_get(POLL_PROPS)
                .await
                .map_err(|e2| format!("spec_get 失败：{e}；重连后仍失败：{e2}"))?;
            *guard = Some(fresh);
            v
        }
    };
    let link = guard.as_mut().unwrap();
    Ok(link.status_json(&props))
}
