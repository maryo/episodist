//! Network enumeration: [`enum_interfaces`], [`enum_routes`] and [`get_gateway`] with their value types
//! [`IpInterface`] and [`IpRoute`], the equivalent of jlibtorrent's `EnumNet` class (and its `IpInterface` and
//! `IpRoute`, the SWIG `ip_interface` and `ip_route`).
//!
//! libtorrent uses the same code to pick listen interfaces and find the gateway for port mapping.
//! jlibtorrent's methods take a `SessionManager` only to borrow its I/O context; these functions do not need a
//! session.
//!
//! ```
//! let interfaces = rlibtorrent::enum_net::enum_interfaces()?;
//! for i in &interfaces {
//!     println!("{} {} ({})", i.name, i.interface_address, i.netmask);
//! }
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

use crate::error::{Error, Result};
use crate::ffi_util::{cstring, take_bytes, take_string};
use rlibtorrent_sys as sys;
use std::net::IpAddr;

/// A local network interface address (jlibtorrent `EnumNet.IpInterface`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpInterface {
    /// The address assigned to the interface.
    pub interface_address: IpAddr,
    /// The netmask of that address.
    pub netmask: IpAddr,
    /// The device name, such as `en0` or `eth0`.
    pub name: String,
    /// A human readable name (the same as `name` except on Windows).
    pub friendly_name: String,
    /// A description of the adapter (empty where the platform has none).
    pub description: String,
    /// False for an address that is tentative, duplicate or deprecated.
    pub preferred: bool,
}

/// An entry of the routing table (jlibtorrent `EnumNet.IpRoute`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpRoute {
    /// The destination network.
    pub destination: IpAddr,
    /// The netmask of the destination.
    pub netmask: IpAddr,
    /// The next hop; unspecified for a directly connected network.
    pub gateway: IpAddr,
    /// The source address the system prefers for this route.
    pub source_hint: IpAddr,
    /// The device the route uses.
    pub name: String,
    /// The maximum transmission unit, 0 when unknown.
    pub mtu: i32,
}

impl IpInterface {
    fn to_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.interface_address,
            self.netmask,
            clean(&self.name),
            clean(&self.friendly_name),
            clean(&self.description),
            u8::from(self.preferred)
        )
    }

    fn from_line(line: &str) -> Result<Self> {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            [addr, mask, name, friendly, desc, preferred] => Ok(IpInterface {
                interface_address: parse_addr(addr)?,
                netmask: parse_addr(mask)?,
                name: (*name).to_string(),
                friendly_name: (*friendly).to_string(),
                description: (*desc).to_string(),
                preferred: *preferred == "1",
            }),
            _ => Err(Error::InvalidArgument(format!(
                "bad interface line: {line}"
            ))),
        }
    }
}

impl IpRoute {
    fn to_line(&self) -> String {
        format!(
            "{}\t{}\t{}\t{}\t{}\t{}",
            self.destination,
            self.netmask,
            self.gateway,
            self.source_hint,
            clean(&self.name),
            self.mtu
        )
    }

    fn from_line(line: &str) -> Result<Self> {
        let f: Vec<&str> = line.split('\t').collect();
        match f.as_slice() {
            [dest, mask, gateway, hint, name, mtu] => Ok(IpRoute {
                destination: parse_addr(dest)?,
                netmask: parse_addr(mask)?,
                gateway: parse_addr(gateway)?,
                source_hint: parse_addr(hint)?,
                name: (*name).to_string(),
                mtu: mtu.parse().map_err(|_| {
                    Error::InvalidArgument(format!("bad mtu in route line: {line}"))
                })?,
            }),
            _ => Err(Error::InvalidArgument(format!("bad route line: {line}"))),
        }
    }
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn parse_addr(s: &str) -> Result<IpAddr> {
    // libtorrent prints IPv6 addresses with a scope id (`fe80::1%en0`); std does not parse that suffix.
    let bare = s.split('%').next().unwrap_or(s);
    bare.parse()
        .map_err(|_| Error::InvalidArgument(format!("not an IP address: {s}")))
}

fn lines(bytes: Vec<u8>) -> Vec<String> {
    String::from_utf8_lossy(&bytes)
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// The configured IP interfaces of this machine (jlibtorrent `EnumNet.enumInterfaces`).
///
/// # Errors
///
/// [`Error::Libtorrent`] when the operating system refuses to list them.
pub fn enum_interfaces() -> Result<Vec<IpInterface>> {
    // SAFETY: no arguments; the returned buffer is owned by take_bytes.
    let bytes = take_bytes(unsafe { sys::rlt_enum_interfaces() });
    lines(bytes)
        .iter()
        .map(|l| IpInterface::from_line(l))
        .collect()
}

/// The routing table of this machine (jlibtorrent `EnumNet.enumRoutes`).
///
/// # Errors
///
/// [`Error::Libtorrent`] when the operating system refuses to list it (some platforms, such as recent
/// Android versions, do not allow reading the table).
pub fn enum_routes() -> Result<Vec<IpRoute>> {
    // SAFETY: no arguments; the returned buffer is owned by take_bytes.
    let bytes = take_bytes(unsafe { sys::rlt_enum_routes() });
    lines(bytes).iter().map(|l| IpRoute::from_line(l)).collect()
}

/// The gateway for an interface, found in `routes` with libtorrent's own rule (a default route that leaves
/// through the interface's device or network); `None` when there is none (jlibtorrent
/// `EnumNet.getGateway`).
///
/// # Errors
///
/// [`Error::InvalidArgument`] when an address cannot be passed to libtorrent.
///
/// ```
/// use rlibtorrent::enum_net::{get_gateway, IpInterface, IpRoute};
///
/// let iface = IpInterface {
///     interface_address: "192.168.1.20".parse()?,
///     netmask: "255.255.255.0".parse()?,
///     name: "eth0".into(),
///     friendly_name: "eth0".into(),
///     description: String::new(),
///     preferred: true,
/// };
/// let default_route = IpRoute {
///     destination: "0.0.0.0".parse()?,
///     netmask: "0.0.0.0".parse()?,
///     gateway: "192.168.1.1".parse()?,
///     source_hint: "0.0.0.0".parse()?,
///     name: "eth0".into(),
///     mtu: 1500,
/// };
/// assert_eq!(get_gateway(&iface, &[default_route])?, Some("192.168.1.1".parse()?));
/// assert_eq!(get_gateway(&iface, &[])?, None);
/// # Ok::<(), Box<dyn std::error::Error>>(())
/// ```
pub fn get_gateway(interface: &IpInterface, routes: &[IpRoute]) -> Result<Option<IpAddr>> {
    let line = cstring(&interface.to_line())?;
    let table: String = routes.iter().map(|r| r.to_line() + "\n").collect();
    let table = cstring(&table)?;
    // SAFETY: both arguments are valid C strings for the call; the result is null or owned by take_string.
    let p = unsafe { sys::rlt_get_gateway(line.as_ptr(), table.as_ptr()) };
    if p.is_null() {
        return Ok(None);
    }
    Ok(Some(parse_addr(&take_string(p))?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn iface(addr: &str) -> IpInterface {
        IpInterface {
            interface_address: addr.parse().unwrap(),
            netmask: "255.255.255.0".parse().unwrap(),
            name: "eth0".into(),
            friendly_name: "eth0".into(),
            description: "adapter".into(),
            preferred: true,
        }
    }

    /// Lines survive the text encoding used across the C boundary.
    #[test]
    fn test_interface_and_route_lines_round_trip() {
        let i = iface("10.0.0.2");
        assert_eq!(IpInterface::from_line(&i.to_line()).unwrap(), i);
        let r = IpRoute {
            destination: "::".parse().unwrap(),
            netmask: "::".parse().unwrap(),
            gateway: "fe80::1".parse().unwrap(),
            source_hint: "::".parse().unwrap(),
            name: "en0".into(),
            mtu: 1280,
        };
        assert_eq!(IpRoute::from_line(&r.to_line()).unwrap(), r);
    }

    /// Malformed lines and addresses are typed errors, and a scope id on an IPv6 address is ignored.
    #[test]
    fn test_bad_lines_are_rejected_and_scope_ids_are_ignored() {
        assert!(IpInterface::from_line("1.2.3.4\tx").is_err());
        assert!(IpRoute::from_line("a\tb\tc\td\te\tf").is_err());
        assert!(IpRoute::from_line("1.1.1.1\t1.1.1.1\t1.1.1.1\t1.1.1.1\tn\tmtu").is_err());
        assert_eq!(
            parse_addr("fe80::1%en0").unwrap(),
            "fe80::1".parse::<IpAddr>().unwrap()
        );
    }

    /// Tabs and newlines in names cannot break the line format.
    #[test]
    fn test_names_with_separators_are_flattened() {
        let mut i = iface("10.0.0.2");
        i.description = "a\tb\nc".into();
        let back = IpInterface::from_line(&i.to_line()).unwrap();
        assert_eq!(back.description, "a b c");
    }

    /// Without a default route there is no gateway; with one through the same device it is found, and an
    /// unusable route (other family) is not mistaken for one.
    #[test]
    fn test_gateway_follows_the_default_route() {
        let i = iface("192.168.1.20");
        let route = |dest: &str, gw: &str| IpRoute {
            destination: dest.parse().unwrap(),
            netmask: dest.parse().unwrap(),
            gateway: gw.parse().unwrap(),
            source_hint: "0.0.0.0".parse().unwrap(),
            name: "eth0".into(),
            mtu: 1500,
        };
        assert_eq!(get_gateway(&i, &[]).unwrap(), None);
        assert_eq!(
            get_gateway(&i, &[route("0.0.0.0", "192.168.1.1")]).unwrap(),
            Some("192.168.1.1".parse().unwrap())
        );
        assert_eq!(get_gateway(&i, &[route("::", "fe80::1")]).unwrap(), None);
    }

    /// The real machine lists a loopback interface; the routing table may be unavailable on some systems,
    /// so only its shape is checked.
    #[test]
    fn test_enumeration_of_this_machine() {
        let interfaces = enum_interfaces().unwrap();
        assert!(interfaces.iter().any(|i| i.interface_address.is_loopback()));
        if let Ok(routes) = enum_routes() {
            assert!(routes.iter().all(|r| r.mtu >= 0));
        }
    }
}
