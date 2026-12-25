//! Loopback benchmark: handshake, 1 KiB push, 10 MiB throughput, manifest
//! scan. Run: `cargo run -p vault-sync --example bench --release`
//! (numbers are loopback on this machine; LAN adds wire latency).

#![allow(clippy::print_stdout)]

use std::fs;
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use vault_sync::{
    Auth, SyncEvent, connect_and_sync, connect_live, scan_vault, serve_one, serve_one_live,
};

type BoxResult<T> = Result<T, Box<dyn std::error::Error>>;

fn temp_vault(tag: &str) -> BoxResult<PathBuf> {
    let dir = std::env::temp_dir().join(format!("vault-sync-bench-{}-{tag}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn pseudo_random_bytes(len: usize, seed: u64) -> Vec<u8> {
    let mut state = seed | 1;
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        state ^= state >> 12;
        state ^= state << 25;
        state ^= state >> 27;
        out.extend_from_slice(&state.wrapping_mul(0x2545_F491_4F6C_DD1D).to_le_bytes());
    }
    out.truncate(len);
    out
}

fn median(mut values: Vec<Duration>) -> Duration {
    values.sort();
    values[values.len() / 2]
}

fn one_shot(a: &Path, b: &Path, auth: Auth) -> BoxResult<Duration> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let root_a = a.to_path_buf();
    let auth_server = auth.clone();
    let server = std::thread::spawn(move || -> vault_sync::Result<()> {
        let (stream, _) = listener.accept()?;
        serve_one(stream, &root_a, "bench-desktop", auth_server)?;
        Ok(())
    });
    let started = Instant::now();
    connect_and_sync(addr, b, "bench-phone", auth)?;
    let elapsed = started.elapsed();
    server.join().map_err(|_| "server thread panicked")??;
    Ok(elapsed)
}

fn main() -> BoxResult<()> {
    let a = temp_vault("a")?;
    let b = temp_vault("b")?;
    let token = Auth::token([7u8; 32]);

    // Handshake + empty manifest sync (token mode), median of 20.
    let mut times = Vec::new();
    for _ in 0..20 {
        times.push(one_shot(&a, &b, token.clone())?);
    }
    println!("handshake+empty sync (token): median {:?}", median(times));

    // Pairing handshake (includes pairing-code stretching), median of 5.
    let mut times = Vec::new();
    for _ in 0..5 {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let root_a = a.clone();
        let server = std::thread::spawn(move || -> vault_sync::Result<()> {
            let (stream, _) = listener.accept()?;
            serve_one(stream, &root_a, "bench-desktop", Auth::pair("ABCD-EFGH"))?;
            Ok(())
        });
        let started = Instant::now();
        connect_and_sync(addr, &b, "bench-phone", Auth::pair("ABCD-EFGH"))?;
        times.push(started.elapsed());
        server.join().map_err(|_| "server thread panicked")??;
    }
    println!("handshake+empty sync (pair):  median {:?}", median(times));

    // 1 KiB changed-file push via one-shot reconnect sync, median of 50.
    fs::write(a.join("note.md"), vec![b'x'; 1024])?;
    one_shot(&a, &b, token.clone())?;
    let mut times = Vec::new();
    for i in 0..50u8 {
        fs::write(a.join("note.md"), vec![b'a' + (i % 26); 1024])?;
        times.push(one_shot(&a, &b, token.clone())?);
    }
    println!("1KiB push (one-shot sync):    median {:?}", median(times));

    // 1 KiB live edit -> visible on peer (includes 300ms poll + 500ms
    // debounce by design), median of 5.
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let addr = listener.local_addr()?;
    let (tx_a, _rx_a) = mpsc::channel::<SyncEvent>();
    let (tx_b, rx_b) = mpsc::channel::<SyncEvent>();
    let root_a = a.clone();
    let auth_server = token.clone();
    let server = std::thread::spawn(move || -> vault_sync::Result<vault_sync::LiveSession> {
        let (stream, _) = listener.accept()?;
        serve_one_live(stream, &root_a, "bench-desktop", auth_server, tx_a)
    });
    let live_b = connect_live(addr, &b, "bench-phone", token.clone(), tx_b)?;
    let live_a = server.join().map_err(|_| "server thread panicked")??;
    std::thread::sleep(Duration::from_millis(300));
    while rx_b.try_recv().is_ok() {}
    let mut times = Vec::new();
    for i in 0..5u8 {
        let started = Instant::now();
        fs::write(a.join("note.md"), vec![b'A' + i; 1024])?;
        loop {
            match rx_b.recv_timeout(Duration::from_secs(5)) {
                Ok(SyncEvent::RemoteChanged(p)) if p == "note.md" => break,
                Ok(_) => continue,
                Err(e) => return Err(Box::new(e)),
            }
        }
        times.push(started.elapsed());
    }
    println!(
        "1KiB live edit->visible:      median {:?} (poll+debounce bound)",
        median(times)
    );
    live_a.shutdown();
    live_b.shutdown();

    // 10 MiB file throughput (incompressible, chunked path).
    let data = pseudo_random_bytes(10 * 1024 * 1024, 3);
    fs::write(a.join("big.bin"), &data)?;
    let elapsed = one_shot(&a, &b, token)?;
    let mbps = data.len() as f64 / elapsed.as_secs_f64() / (1024.0 * 1024.0);
    println!("10MiB sync:                   {elapsed:?} = {mbps:.1} MiB/s");

    // Manifest scan of 1000 files.
    let scan_dir = temp_vault("scan")?;
    for i in 0..1000 {
        let dir = scan_dir.join(format!("dir{}", i % 20));
        fs::create_dir_all(&dir)?;
        fs::write(
            dir.join(format!("note{i}.md")),
            format!("# note {i}\n").repeat(20),
        )?;
    }
    let started = Instant::now();
    let manifest = scan_vault(&scan_dir)?;
    println!(
        "manifest scan 1000 files:     {:?} ({} files)",
        started.elapsed(),
        manifest.len()
    );

    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
    let _ = fs::remove_dir_all(&scan_dir);
    Ok(())
}
