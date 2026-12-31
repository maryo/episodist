//! Looking at the local network: interfaces, routes and the gateway (jlibtorrent `EnumNet`, `IpInterface`,
//! `IpRoute`).
//!
//! libtorrent uses the same enumeration to decide which addresses to listen on and where the router is for
//! port mapping (UPnP, NAT-PMP). It is available directly: `enum_net::enum_interfaces` lists the configured
//! addresses of the machine, `enum_routes` reads the routing table and `get_gateway` finds the gateway an
//! interface uses with libtorrent's own rule. Unlike jlibtorrent's `EnumNet` the functions need no session.
//!
//! On some platforms (recent Android versions for example) the routing table cannot be read, and
//! `enum_routes` returns an error; the example handles that. It needs no network.
//!
//! ```text
//! cargo run -p frostwire-rlibtorrent --example network_info
//! ```

use rlibtorrent::enum_net::{enum_interfaces, enum_routes, get_gateway};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let interfaces = enum_interfaces()?;
    println!("{} interface address(es):", interfaces.len());
    for i in &interfaces {
        println!(
            "  {:<8} {:<40} netmask {:<40} preferred {}",
            i.name, i.interface_address, i.netmask, i.preferred
        );
    }

    match enum_routes() {
        Ok(routes) => {
            println!("{} route(s):", routes.len());
            for r in routes.iter().take(10) {
                println!(
                    "  {:<8} {} via {} (mtu {})",
                    r.name, r.destination, r.gateway, r.mtu
                );
            }
            println!("gateways by interface:");
            for i in interfaces
                .iter()
                .filter(|i| !i.interface_address.is_loopback())
            {
                match get_gateway(i, &routes)? {
                    Some(gw) => println!("  {} ({}) -> {gw}", i.name, i.interface_address),
                    None => println!("  {} ({}) has no gateway", i.name, i.interface_address),
                }
            }
        }
        Err(e) => println!("the routing table is not available here: {e}"),
    }
    Ok(())
}
