//! `cargo run --release -p plume-server --example ludusavi_bench -- manifest.yaml`
use plume_server::ludusavi::LudusaviIndex;

fn rss_kb() -> u64 {
    std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("VmHWM"))
                .and_then(|l| l.split_whitespace().nth(1)?.parse().ok())
        })
        .unwrap_or(0)
}

fn main() {
    let path = std::env::args().nth(1).expect("manifest path");
    let bytes = std::fs::read(path).unwrap();
    let t = std::time::Instant::now();
    let idx = LudusaviIndex::from_yaml(&bytes).unwrap();
    println!(
        "{} entries in {:?}, peak RSS {} MiB",
        idx.len(),
        t.elapsed(),
        rss_kb() / 1024
    );
}
