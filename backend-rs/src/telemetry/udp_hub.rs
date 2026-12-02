use std::collections::HashSet;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};

use crate::config::store::ConfigStore;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UdpHubTarget {
    pub label: String,
    pub address: SocketAddrV4,
}

fn local_ipv4_addresses() -> HashSet<Ipv4Addr> {
    let mut out = HashSet::from([Ipv4Addr::LOCALHOST, Ipv4Addr::UNSPECIFIED]);
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        if sock.connect("8.8.8.8:80").is_ok() {
            if let Ok(SocketAddr::V4(addr)) = sock.local_addr() {
                out.insert(*addr.ip());
            }
        }
    }
    out
}

fn is_self_target(ip: Ipv4Addr, port: u16, listen_port: u16, local_ips: &HashSet<Ipv4Addr>) -> bool {
    if port != listen_port {
        return false;
    }
    ip.is_loopback() || ip.is_unspecified() || local_ips.contains(&ip)
}

fn parse_target_entry(entry: &str) -> Result<(String, u16), String> {
    let item = entry.trim();
    if item.is_empty() {
        return Err("empty target".to_string());
    }
    let (host, port_text) = if let Some((h, p)) = item.rsplit_once(':') {
        let h_trimmed = h.trim();
        let host = if h_trimmed.is_empty() {
            "127.0.0.1".to_string()
        } else {
            h_trimmed.to_string()
        };
        (host, p.trim())
    } else {
        ("127.0.0.1".to_string(), item)
    };

    let port_f = port_text
        .parse::<f64>()
        .ok()
        .filter(|f| f.is_finite())
        .ok_or_else(|| format!("invalid UDP hub target port: {entry:?}"))?;
    let port_i = port_f as i64;
    if !(1..=65535).contains(&port_i) {
        return Err(format!("UDP hub target port out of range: {entry:?}"));
    }
    Ok((host, port_i as u16))
}

pub fn parse_udp_hub_targets(
    raw_targets: Option<&str>,
    listen_port: u16,
) -> Result<Vec<UdpHubTarget>, String> {
    let Some(raw) = raw_targets else {
        return Ok(Vec::new());
    };
    let mut targets = Vec::new();
    let mut seen: HashSet<SocketAddrV4> = HashSet::new();
    let local_ips = local_ipv4_addresses();

    for entry in raw.split(|c: char| c.is_whitespace() || c == ',' || c == ';') {
        if entry.is_empty() {
            continue;
        }
        let (host, port) = parse_target_entry(entry)?;
        let resolved_ip = if let Ok(ip) = host.parse::<Ipv4Addr>() {
            ip
        } else {
            let addrs: Vec<SocketAddr> = (host.as_str(), port)
                .to_socket_addrs()
                .map_err(|_| format!("invalid UDP hub target host: {host:?}"))?
                .collect();
            addrs
                .into_iter()
                .find_map(|sa| match sa {
                    SocketAddr::V4(v4) => Some(*v4.ip()),
                    SocketAddr::V6(v6) => {
                        if let IpAddr::V4(v4) = IpAddr::V6(*v6.ip()) {
                            Some(v4)
                        } else {
                            None
                        }
                    }
                })
                .ok_or_else(|| format!("invalid UDP hub target host: {host:?}"))?
        };

        if is_self_target(resolved_ip, port, listen_port, &local_ips) {
            return Err(format!(
                "UDP hub target loops back to the telemetry input: {entry:?}"
            ));
        }

        let addr = SocketAddrV4::new(resolved_ip, port);
        if seen.insert(addr) {
            targets.push(UdpHubTarget {
                label: format!("{host}:{port}"),
                address: addr,
            });
        }
    }

    Ok(targets)
}

struct HubInner {
    sock: Option<UdpSocket>,
    cached_spec: Option<(bool, String, u16)>,
    targets: Vec<UdpHubTarget>,
    packets_forwarded: u64,
    last_error: String,
}

pub struct UdpTelemetryHub {
    config: Arc<ConfigStore>,
    inner: Mutex<HubInner>,
}

impl UdpTelemetryHub {
    pub fn new(config: Arc<ConfigStore>) -> Self {
        Self {
            config,
            inner: Mutex::new(HubInner {
                sock: None,
                cached_spec: None,
                targets: Vec::new(),
                packets_forwarded: 0,
                last_error: String::new(),
            }),
        }
    }

    fn refresh_targets_locked(&self, g: &mut HubInner, listen_port: u16) {
        let enabled = self.config.get_bool("udp_hub_enabled", false);
        let raw_targets = self.config.get_str("udp_hub_targets", "").trim().to_string();
        let spec = (enabled, raw_targets.clone(), listen_port);
        if g.cached_spec.as_ref() == Some(&spec) {
            return;
        }
        g.cached_spec = Some(spec);

        if !enabled || raw_targets.is_empty() {
            g.targets.clear();
            g.last_error.clear();
            return;
        }

        match parse_udp_hub_targets(Some(&raw_targets), listen_port) {
            Ok(t) => {
                g.targets = t;
                g.last_error.clear();
            }
            Err(e) => {
                g.targets.clear();
                g.last_error = e;
            }
        }
    }

    pub fn forward(&self, raw_packet: &[u8], listen_port: u16) -> usize {
        if raw_packet.is_empty() {
            return 0;
        }
        let mut g = self.inner.lock().expect("UdpTelemetryHub lock poisoned");
        self.refresh_targets_locked(&mut g, listen_port);
        if g.targets.is_empty() {
            return 0;
        }

        if g.sock.is_none() {
            match UdpSocket::bind("0.0.0.0:0") {
                Ok(s) => {
                    let _ = s.set_broadcast(true);
                    g.sock = Some(s);
                }
                Err(e) => {
                    g.last_error = e.to_string();
                    return 0;
                }
            }
        }

        let targets = g.targets.clone();
        let mut sent = 0usize;
        let mut last_err: Option<String> = None;
        if let Some(sock) = g.sock.as_ref() {
            for target in &targets {
                match sock.send_to(raw_packet, target.address) {
                    Ok(_) => sent += 1,
                    Err(e) => last_err = Some(e.to_string()),
                }
            }
        }
        if let Some(err) = last_err {
            g.last_error = err;
        }
        g.packets_forwarded += sent as u64;
        sent
    }

    pub fn packets_forwarded(&self) -> u64 {
        self.inner
            .lock()
            .expect("UdpTelemetryHub lock poisoned")
            .packets_forwarded
    }

    pub fn last_error(&self) -> String {
        self.inner
            .lock()
            .expect("UdpTelemetryHub lock poisoned")
            .last_error
            .clone()
    }

    pub fn close(&self) {
        let mut g = self.inner.lock().expect("UdpTelemetryHub lock poisoned");
        g.sock = None;
    }
}
