//! LAN discovery over mDNS / DNS-SD (`_mukiraflow._udp.local.`).
//!
//! An announcement carries the device name, its listening port and its key
//! fingerprint (TXT `fp`, plus `v` for the protocol major). It is a *hint*
//! only: nothing is trusted because of it. Connecting still requires the
//! peer to prove the announced key in the TLS handshake, and a session
//! still requires pairing. A forged announcement can at worst send a dial
//! to the wrong address, where the handshake fails.
//!
//! mdns-sd runs its own thread; this wrapper keeps the latest resolved
//! address per fingerprint, and drops entries when a device says goodbye.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};

use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};

use crate::Fingerprint;

/// DNS-SD service type.
pub const SERVICE: &str = "_mukiraflow._udp.local.";

/// A device seen on the LAN.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub fingerprint: Fingerprint,
    pub name: String,
    pub addr: SocketAddr,
}

type Table = Arc<Mutex<HashMap<String, Found>>>;

/// Browses (and optionally announces) until [`Discovery::shutdown`].
pub struct Discovery {
    daemon: ServiceDaemon,
    /// Keyed by DNS-SD full name, so a goodbye removes the right entry.
    table: Table,
    me: Option<Fingerprint>,
}

impl std::fmt::Debug for Discovery {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Discovery")
            .field("me", &self.me)
            .finish_non_exhaustive()
    }
}

impl Discovery {
    /// Announce this device on `port` (if given) and browse for others.
    pub fn start(me: Fingerprint, name: &str, port: Option<u16>) -> Result<Self, String> {
        let daemon = ServiceDaemon::new().map_err(|e| e.to_string())?;
        if let Some(port) = port {
            let hex = me.to_hex();
            let instance = instance_name(name, &hex);
            // Host label from the key, so two machines with the same device
            // name never collide.
            let host = format!("mukiraflow-{}.local.", &hex[..12]);
            let props = [("fp", hex.as_str()), ("v", "1"), ("name", name)];
            let info = ServiceInfo::new(SERVICE, &instance, &host, "", port, &props[..])
                .map_err(|e| e.to_string())?
                .enable_addr_auto();
            daemon.register(info).map_err(|e| e.to_string())?;
        }
        let mut d = Self::browse_with(daemon)?;
        d.me = Some(me);
        Ok(d)
    }

    /// Browse without announcing (for `discover` and `pair <name>`).
    pub fn browse_only() -> Result<Self, String> {
        Self::browse_with(ServiceDaemon::new().map_err(|e| e.to_string())?)
    }

    fn browse_with(daemon: ServiceDaemon) -> Result<Self, String> {
        let rx = daemon.browse(SERVICE).map_err(|e| e.to_string())?;
        let table: Table = Arc::default();
        let t = table.clone();
        std::thread::Builder::new()
            .name("mf-mdns-browse".into())
            .spawn(move || {
                // Ends when the daemon shuts down and the channel closes.
                while let Ok(ev) = rx.recv() {
                    match ev {
                        ServiceEvent::ServiceResolved(info) => {
                            let fp = info
                                .txt_properties
                                .get_property_val_str("fp")
                                .and_then(Fingerprint::from_hex);
                            let name = info
                                .txt_properties
                                .get_property_val_str("name")
                                .unwrap_or("")
                                .to_owned();
                            let ips: Vec<IpAddr> =
                                info.addresses.iter().map(|a| a.to_ip_addr()).collect();
                            if let (Some(fingerprint), Some(ip)) = (fp, pick_ip(&ips)) {
                                let found = Found {
                                    fingerprint,
                                    name,
                                    addr: SocketAddr::new(ip, info.port),
                                };
                                if let Ok(mut t) = t.lock() {
                                    t.insert(info.fullname.clone(), found);
                                }
                            }
                        }
                        ServiceEvent::ServiceRemoved(_, fullname) => {
                            if let Ok(mut t) = t.lock() {
                                t.remove(&fullname);
                            }
                        }
                        _ => {}
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self {
            daemon,
            table,
            me: None,
        })
    }

    /// Everything currently announced, except this device.
    pub fn seen(&self) -> Vec<Found> {
        let Ok(t) = self.table.lock() else {
            return Vec::new();
        };
        let mut v: Vec<Found> = t
            .values()
            .filter(|f| Some(f.fingerprint) != self.me)
            .cloned()
            .collect();
        v.sort_by(|a, b| a.name.cmp(&b.name).then(a.addr.cmp(&b.addr)));
        v.dedup_by(|a, b| a.fingerprint == b.fingerprint);
        v
    }

    /// Announced address of a device, if it is on the LAN right now.
    pub fn addr_of(&self, fp: Fingerprint) -> Option<SocketAddr> {
        let t = self.table.lock().ok()?;
        t.values().find(|f| f.fingerprint == fp).map(|f| f.addr)
    }

    /// Withdraw the announcement (sends goodbye packets) and stop.
    pub fn shutdown(&self) {
        let _ = self.daemon.shutdown();
    }
}

/// DNS-SD instance label: the device name (≤ 63 bytes with the suffix),
/// suffixed with the key prefix so equal names stay distinct.
fn instance_name(name: &str, hex: &str) -> String {
    let clean: String = name
        .chars()
        .map(|c| if c == '.' { '-' } else { c })
        .collect();
    let mut base = String::new();
    for c in clean.chars() {
        if base.len() + c.len_utf8() > 46 {
            break;
        }
        base.push(c);
    }
    format!("{base} [{}]", &hex[..8])
}

/// Prefer a private IPv4 address; then any IPv4; then IPv6 (not
/// link-local, which would need a scope id).
fn pick_ip(ips: &[IpAddr]) -> Option<IpAddr> {
    let v4 = |p: fn(&std::net::Ipv4Addr) -> bool| {
        ips.iter().find_map(|ip| match ip {
            IpAddr::V4(a) if p(a) => Some(*ip),
            _ => None,
        })
    };
    v4(|a| a.is_private())
        .or_else(|| v4(|a| !a.is_loopback() && !a.is_link_local()))
        .or_else(|| {
            ips.iter()
                .find(|ip| matches!(ip, IpAddr::V6(a) if !a.is_loopback() && (a.segments()[0] & 0xffc0) != 0xfe80))
                .copied()
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instance_names_are_bounded_and_distinct() {
        let hex = "0123456789abcdef".repeat(4);
        let n = instance_name(&"é".repeat(40), &hex);
        assert!(n.len() <= 63, "{} bytes", n.len());
        assert!(n.ends_with(" [01234567]"));
        assert_eq!(instance_name("my.pc", &hex), "my-pc [01234567]");
    }

    #[test]
    fn prefers_private_ipv4() {
        let ips: Vec<IpAddr> = ["fe80::1", "2001:db8::5", "169.254.3.4", "192.168.1.7"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(pick_ip(&ips), Some("192.168.1.7".parse().unwrap()));
        let v6: Vec<IpAddr> = ["fe80::1", "2001:db8::5"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(pick_ip(&v6), Some("2001:db8::5".parse().unwrap()));
        assert_eq!(pick_ip(&[]), None);
    }
}
