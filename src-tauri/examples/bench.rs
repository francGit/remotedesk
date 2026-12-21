//! Mide el pipeline de video local (sin red): cuadros/s, bitrate y CPU.
//! Uso: cargo run --release --example bench -- [segundos] [Low|Auto|High]
use std::sync::{atomic::Ordering, Arc};
use std::time::{Duration, Instant};

use remotedesk_lib::{capture::{self, Controls}, proto::Quality};

fn cpu_secs() -> f64 {
    cpu_time::ProcessTime::now().as_duration().as_secs_f64()
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let secs: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(10);
    let q = match args.get(2).map(String::as_str) { Some("Low") => Quality::Low, Some("High") => Quality::High, _ => Quality::Auto };
    let controls = Arc::new(Controls::default());
    controls.set_quality(q);
    let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(1);
    let c = controls.clone();
    let worker = std::thread::spawn(move || capture::run(c, tx));
    let (mut frames, mut bytes, mut keys, mut first) = (0u32, 0usize, 0u32, None);
    let mut gaps = Vec::new();
    let start = Instant::now();
    let cpu0 = cpu_secs();
    let mut last = Instant::now();
    // BENCH_DUMP=archivo.h264 guarda el video para revisarlo con ffplay/ffprobe.
    let mut dump = std::env::var("BENCH_DUMP").ok().map(|p| std::fs::File::create(p).unwrap());
    while start.elapsed() < Duration::from_secs(secs) {
        let Some(f) = rx.blocking_recv() else { break };
        first.get_or_insert(start.elapsed());
        frames += 1;
        bytes += f.len();
        keys += (f[0] & 1) as u32;
        if let Some(d) = dump.as_mut() { std::io::Write::write_all(d, &f[if f[0] & 2 != 0 { 17 } else { 9 }..]).unwrap(); }
        // BENCH_VIEW=x,y,w,h simula zoom del visor a los 2 s.
        if start.elapsed() > Duration::from_secs(2) {
            if let Some(v) = std::env::var("BENCH_VIEW").ok().filter(|_| controls.view().is_none()) {
                let n: Vec<f32> = v.split(',').filter_map(|p| p.parse().ok()).collect();
                controls.set_view(n[0], n[1], n[2], n[3]);
            }
        }
        gaps.push(last.elapsed().as_secs_f64() * 1000.0);
        last = Instant::now();
        if frames == 1 { println!("tamaño {}x{}", u16::from_le_bytes([f[1], f[2]]), u16::from_le_bytes([f[3], f[4]])); }
    }
    let wall = start.elapsed().as_secs_f64();
    let cpu = cpu_secs() - cpu0;
    controls.stop.store(true, Ordering::Relaxed);
    drop(rx);
    let _ = worker.join();
    gaps.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |x: f64| gaps.get(((gaps.len() as f64 - 1.0) * x) as usize).copied().unwrap_or(0.0);
    println!(
        "{q:?}: {:.1} fps, {:.2} Mbit/s, keyframes={keys}, primer cuadro {:?}, CPU {:.0}% de un núcleo, intervalo p50={:.0}ms p95={:.0}ms",
        frames as f64 / wall, bytes as f64 * 8.0 / wall / 1e6, first.unwrap_or_default(), cpu / wall * 100.0, p(0.5), p(0.95)
    );
}
