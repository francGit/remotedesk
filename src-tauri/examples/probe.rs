//! Test client: connects to a running RemoteDesk host, authenticates and
//! reports the video it receives. Usage: probe <config.json of host> [wrong|ask]
use remotedesk_lib::proto::{self, Answer, Challenge, Input, Msg, Verdict};
use iroh::{endpoint::presets, Endpoint, SecretKey};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    let cfg: serde_json::Value = serde_json::from_slice(&std::fs::read(&args[1])?)?;
    let hex = cfg["secret_key"].as_str().unwrap();
    let mut b = [0u8; 32];
    for i in 0..32 { b[i] = u8::from_str_radix(&hex[i*2..i*2+2], 16)?; }
    let host = SecretKey::from_bytes(&b).public();
    let password = if args.get(2).map(|s| s == "wrong").unwrap_or(false) { "nope".to_string() } else if let Ok(p) = std::env::var("PROBE_PASSWORD") { p } else { cfg["password"].as_str().unwrap().to_string() };
    let ep = Endpoint::builder(presets::N0).alpns(vec![]).bind().await?;
    let code = remotedesk_lib::shortid::code_for(&host);
    println!("short id {}", remotedesk_lib::shortid::format(code));
    let t0 = std::time::Instant::now();
    let dht = remotedesk_lib::shortid::start()?;
    let found = remotedesk_lib::shortid::resolve(&dht, code).await;
    println!("dht resolve {:?} in {:?} matches={}", found.as_ref().map(|_| "ok"), t0.elapsed(), found.as_ref().map(|f| *f == host).unwrap_or(false));
    let t = std::time::Instant::now();
    let conn = ep.connect(host, proto::ALPN).await?;
    println!("connected in {:?}", t.elapsed());
    let (mut send, mut recv) = conn.open_bi().await?;
    send.write_all(&[proto::HELLO]).await?;
    let ch: Challenge = proto::read_msg(&mut recv).await?;
    let proof = proto::proof(&proto::password_key(&password), &ch.nonce, ep.id().as_bytes(), host.as_bytes());
    let ask = args.get(2).map(|s| s == "ask").unwrap_or(false);
    let t = std::time::Instant::now();
    proto::write_msg(&mut send, &Answer { proof, viewer_name: "probe".into(), ask }).await?;
    let v: Verdict = proto::read_msg(&mut recv).await?;
    println!("verdict {:?} host={} after {:?}", v, ch.host_name, t.elapsed());
    if !matches!(v, Verdict::Ok) { return Ok(()); }
    proto::write_msg(&mut send, &Msg::Input(Input::Quality { quality: std::env::var("PROBE_QUALITY").ok().and_then(|q| serde_json::from_value(serde_json::Value::String(q)).ok()).unwrap_or(proto::Quality::Low) })).await?;
    proto::write_msg(&mut send, &Msg::Chat("hola desde probe".into())).await?;
    let mut vs = conn.accept_uni().await?;
    let mut tag = [0u8;1]; vs.read_exact(&mut tag).await?;
    let mut frames = 0; let mut regions = 0; let mut bytes = 0usize; let start = std::time::Instant::now();
    while start.elapsed().as_secs() < 6 {
        let mut h = [0u8; 9];
        match tokio::time::timeout(std::time::Duration::from_secs(3), vs.read_exact(&mut h)).await { Ok(Ok(())) => {}, _ => break }
        let len = u32::from_le_bytes(h[5..9].try_into()?) as usize;
        let mut d = vec![0u8; len]; vs.read_exact(&mut d).await?;
        if frames == 5 { if std::env::var("PROBE_VIEW").is_ok() { proto::write_msg(&mut send, &Msg::Input(Input::View { x: 0.1, y: 0.1, w: 0.33, h: 0.33 })).await?; } }
        if h[0] & 2 != 0 && regions == 0 { println!("first region frame at #{frames}"); }
        if h[0] & 2 != 0 { regions += 1; }
        if frames == 0 { println!("first frame key={} {}x{} {} bytes", h[0]&1, u16::from_le_bytes([h[1],h[2]]), u16::from_le_bytes([h[3],h[4]]), len); }
        if let Ok(out) = std::env::var("PROBE_DUMP") { use std::io::Write; std::fs::OpenOptions::new().create(true).append(true).open(out)?.write_all(&d)?; }
        frames += 1; bytes += len;
    }
    let path = conn.paths().into_iter().find(|p| p.is_selected()).map(|p| if p.is_relay() {"relay"} else {"direct"});
    println!("frames={frames} regions={regions} bytes={bytes} path={path:?}");
    conn.close(0u32.into(), b"bye");
    ep.close().await;
    Ok(())
}
