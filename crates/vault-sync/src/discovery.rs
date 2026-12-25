//! UDP broadcast peer discovery on the LAN.
//!
//! Announcers broadcast a small JSON datagram to `255.255.255.255:42424`
//! every 2 seconds; discoverers listen for a bounded window and dedupe by
//! device id. (JSON is fine here — this is unauthenticated discovery
//! metadata, not the sync wire protocol.)

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// UDP port for discovery broadcasts.
pub const DISCOVERY_PORT: u16 = 42424;

#[derive(Serialize, Deserialize)]
struct Announce {
    v: u32,
    device_id: String,
    device_name: String,
    tcp_port: u16,
}

/// A discovered peer ready to connect to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    pub device_id: String,
    pub device_name: String,
    /// Source IP with the advertised TCP port.
    pub addr: SocketAddr,
    pub tcp_port: u16,
}

fn announce_payload(device_id: &str, device_name: &str, tcp_port: u16) -> Result<Vec<u8>> {
    serde_json::to_vec(&Announce {
        v: 1,
        device_id: device_id.to_string(),
        device_name: device_name.to_string(),
        tcp_port,
    })
    .map_err(|e| Error::Protocol(format!("serialize announce: {e}")))
}

/// Send a single discovery broadcast advertising `tcp_port`.
pub fn announce_once(tcp_port: u16, device_id: &str, device_name: &str) -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    let payload = announce_payload(device_id, device_name, tcp_port)?;
    socket.send_to(&payload, ("255.255.255.255", DISCOVERY_PORT))?;
    Ok(())
}

/// Broadcast presence every 2 seconds until `stop` is set. `port` is the
/// TCP sync port being advertised. Blocks; run on its own thread.
pub fn announce_loop(
    port: u16,
    device_id: &str,
    device_name: &str,
    stop: Arc<AtomicBool>,
) -> Result<()> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    let payload = announce_payload(device_id, device_name, port)?;
    while !stop.load(Ordering::SeqCst) {
        socket.send_to(&payload, ("255.255.255.255", DISCOVERY_PORT))?;
        // Sleep in slices so stop is responsive.
        for _ in 0..20 {
            if stop.load(Ordering::SeqCst) {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Ok(())
}

/// Listen for discovery broadcasts for `timeout`, returning deduped peers.
/// Note: std-only sockets have no SO_REUSEADDR here, so only one discoverer
/// can bind the discovery port at a time on a host.
pub fn discover(timeout: Duration) -> Result<Vec<Peer>> {
    let socket = UdpSocket::bind(("0.0.0.0", DISCOVERY_PORT))?;
    socket.set_read_timeout(Some(Duration::from_millis(200)))?;
    let deadline = Instant::now() + timeout;
    let mut peers: BTreeMap<String, Peer> = BTreeMap::new();
    let mut buf = [0u8; 2048];
    while Instant::now() < deadline {
        match socket.recv_from(&mut buf) {
            Ok((n, src)) => {
                let announce: Announce = match serde_json::from_slice(&buf[..n]) {
                    Ok(a) => a,
                    Err(_) => continue,
                };
                if announce.v != 1 {
                    continue;
                }
                let addr = SocketAddr::new(src.ip(), announce.tcp_port);
                peers.insert(
                    announce.device_id.clone(),
                    Peer {
                        device_id: announce.device_id,
                        device_name: announce.device_name,
                        addr,
                        tcp_port: announce.tcp_port,
                    },
                );
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(e) => return Err(Error::Io(e)),
        }
    }
    Ok(peers.into_values().collect())
}
