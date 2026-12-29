//! The phone app's access to the downloading process: who may reach it from the local network
//! (as Cast Relay has it: local networks only, never the internet's, or the addresses set), and
//! the phones paired with it (each with a key it sends along).
// SPDX-License-Identifier: GPL-3.0-or-later
// The address rules come from Cast Relay (MIT, by the same author).

use std::net::IpAddr;
use std::path::PathBuf;

/// A phone paired: its name (as it says) and its key.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
pub struct Device {
    pub name: String,
    pub key: String,
    /// When it was paired (seconds since 1970)
    pub since: u64,
}

fn devices_file() -> Option<PathBuf> {
    crate::download::work_dir().and_then(|d| d.parent().map(|p| p.join("devices.json")))
}

/// The phones paired.
pub fn devices() -> Vec<Device> {
    devices_file().and_then(|f| std::fs::read_to_string(f).ok()).and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(list: &[Device]) {
    if let Some(f) = devices_file() {
        let _ = std::fs::write(f, serde_json::to_string_pretty(list).unwrap_or_default());
    }
}

/// A phone paired now: its key (32 random bytes, hex), to be sent with every request.
pub fn pair(name: &str) -> String {
    let key = random_hex(32);
    let mut list = devices();
    list.push(Device { name: name.chars().take(60).collect(), key: key.clone(), since: now() });
    save(&list);
    key
}

/// A phone no longer paired.
pub fn forget(key: &str) {
    let mut list = devices();
    list.retain(|d| d.key != key);
    save(&list);
}

/// The phone a key is of.
pub fn device_of(key: &str) -> Option<Device> {
    let key = key.trim();
    devices().into_iter().find(|d| !key.is_empty() && constant_eq(d.key.as_bytes(), key.as_bytes()))
}

/// The same bytes, told in the same time whatever they are (a key guessed is not told by it).
fn constant_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |d, (x, y)| d | (x ^ y)) == 0
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Random bytes as hex, from the system's source.
pub fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    fill_random(&mut buf);
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(windows)]
fn fill_random(buf: &mut [u8]) {
    #[link(name = "bcrypt")]
    unsafe extern "system" {
        fn BCryptGenRandom(alg: isize, buf: *mut u8, len: u32, flags: u32) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 2;
    unsafe { BCryptGenRandom(0, buf.as_mut_ptr(), buf.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
}

#[cfg(not(windows))]
fn fill_random(buf: &mut [u8]) {
    use std::io::Read as _;
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = f.read_exact(buf);
    }
}

/// A pairing code shown in the window (six digits), for a few minutes: a phone that sends it
/// back is paired.
pub fn pairing_code() -> String {
    let mut b = [0u8; 4];
    fill_random(&mut b);
    format!("{:06}", u32::from_le_bytes(b) % 1_000_000)
}

/// The clients allowed: the addresses and ranges set ("192.168.1.0/24"); none set: local networks.
pub fn allowed(ip: IpAddr, set: &[String]) -> bool {
    let ip = match ip {
        IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
        _ => ip,
    };
    let nets: Vec<(IpAddr, u8)> = set
        .iter()
        .flat_map(|s| s.split(','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .filter_map(|s| {
            let (a, len) = s.split_once('/').unwrap_or((s, ""));
            let a: IpAddr = a.trim().parse().ok()?;
            let max = if a.is_ipv4() { 32 } else { 128 };
            let len = if len.is_empty() { max } else { len.trim().parse().ok().filter(|l| *l <= max)? };
            Some((a, len))
        })
        .collect();
    if nets.is_empty() { local(ip) } else { nets.iter().any(|(n, len)| in_net(ip, *n, *len)) }
}

fn in_net(ip: IpAddr, net: IpAddr, len: u8) -> bool {
    let (a, b) = match (ip, net) {
        (IpAddr::V4(a), IpAddr::V4(b)) => (u128::from(u32::from(a)) << 96, u128::from(u32::from(b)) << 96),
        (IpAddr::V6(a), IpAddr::V6(b)) => (u128::from(a), u128::from(b)),
        _ => return false,
    };
    len == 0 || (a ^ b) >> (128 - u32::from(len)) == 0
}

/// An address on a local network: private, shared (CGNAT), link-local or loopback.
pub fn local(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => {
            let o = v.octets();
            v.is_private() || v.is_link_local() || v.is_loopback() || (o[0] == 100 && (64..128).contains(&o[1]))
        }
        IpAddr::V6(v) => {
            if let Some(v4) = v.to_ipv4_mapped() {
                return local(v4.into());
            }
            let s = v.segments()[0];
            v.is_loopback() || (s & 0xfe00) == 0xfc00 || (s & 0xffc0) == 0xfe80
        }
    }
}

/// The address a phone scans to pair (as a QR code): this computer's address and port, the
/// code, and its name ("episodist://pair?h=192.168.1.10&p=8471&c=123456&n=DESKTOP").
pub fn pairing_link(port: u16, code: &str) -> String {
    let host = local_addresses().first().map(|a| a.to_string()).unwrap_or_default();
    let name = std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_default();
    let name: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '_' }).collect();
    format!("episodist://pair?h={host}&p={port}&c={code}&n={name}")
}

/// A QR code's modules (true: dark), row by row; its side.
pub fn qr(text: &str) -> Option<(Vec<bool>, usize)> {
    let code = qrcode::QrCode::with_error_correction_level(text.as_bytes(), qrcode::EcLevel::M).ok()?;
    let side = code.width();
    let modules = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    Some((modules, side))
}

/// This computer's addresses on its local networks (for the phone to reach it), best first.
pub fn local_addresses() -> Vec<IpAddr> {
    // the address a packet to the internet would go from (no packet is sent)
    let mut out = Vec::new();
    if let Ok(s) = std::net::UdpSocket::bind("0.0.0.0:0")
        && s.connect("192.0.2.1:9").is_ok()
        && let Ok(a) = s.local_addr()
        && local(a.ip())
        && !a.ip().is_loopback()
    {
        out.push(a.ip());
    }
    out
}

/// The router's settings page, when it answers on the web: its address on the home network (the
/// default gateway), asked for its first page (any answer, a redirect to its login too). None: no
/// gateway, or it does not answer.
pub fn router_page() -> Option<String> {
    let gateway = default_gateway()?;
    let answers = |port: u16| -> bool {
        use std::io::{Read, Write};
        let Ok(mut s) = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::new(gateway.into(), port), std::time::Duration::from_secs(2)) else { return false };
        if port == 443 {
            // (TLS: that it takes the connection is enough)
            return true;
        }
        let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(3)));
        if s.write_all(format!("GET / HTTP/1.0\r\nHost: {gateway}\r\n\r\n").as_bytes()).is_err() {
            return false;
        }
        let mut b = [0u8; 12];
        s.read(&mut b).is_ok_and(|n| n >= 5 && &b[..5] == b"HTTP/")
    };
    if answers(80) {
        Some(format!("http://{gateway}/"))
    } else if answers(443) {
        Some(format!("https://{gateway}/"))
    } else {
        None
    }
}

/// The default gateway (IPv4): where traffic to the internet goes, the home router.
#[cfg(windows)]
fn default_gateway() -> Option<std::net::Ipv4Addr> {
    use windows::Win32::NetworkManagement::IpHelper::{GetBestRoute, MIB_IPFORWARDROW};
    let mut row = MIB_IPFORWARDROW::default();
    // (the route to an address out on the internet)
    let to = u32::from_ne_bytes([1, 1, 1, 1]);
    let r = unsafe { GetBestRoute(to, None, &mut row) };
    if r != 0 {
        return None;
    }
    let hop = std::net::Ipv4Addr::from(row.dwForwardNextHop.to_ne_bytes());
    (!hop.is_unspecified()).then_some(hop)
}

#[cfg(not(windows))]
fn default_gateway() -> Option<std::net::Ipv4Addr> {
    // /proc/net/route: the default route (destination 0), its gateway in hex, little-endian
    let t = std::fs::read_to_string("/proc/net/route").ok()?;
    t.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.get(1) == Some(&"00000000")).then(|| u32::from_str_radix(f.get(2)?, 16).ok()).flatten().map(|g| std::net::Ipv4Addr::from(g.to_le_bytes()))
    })
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_may_reach_it() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        assert!(allowed(ip("192.168.1.20"), &[]));
        assert!(allowed(ip("10.0.0.5"), &[]));
        assert!(allowed(ip("100.80.1.1"), &[]));
        assert!(!allowed(ip("8.8.8.8"), &[]));
        assert!(!allowed(ip("2a00:1450::1"), &[]));
        assert!(allowed(ip("fd00::1"), &[]));
        assert!(allowed(ip("192.168.1.20"), &["192.168.1.0/24".into()]));
        assert!(!allowed(ip("192.168.2.20"), &["192.168.1.0/24".into()]));
        assert!(constant_eq(b"abc", b"abc") && !constant_eq(b"abc", b"abd") && !constant_eq(b"abc", b"ab"));
        assert_eq!(random_hex(4).len(), 8);
        assert_eq!(pairing_code().len(), 6);
    }
}
