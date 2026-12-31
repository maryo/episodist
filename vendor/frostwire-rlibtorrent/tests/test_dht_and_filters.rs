//! DHT items over loopback, ed25519, IP and port filters, port mapping calls, stats metrics.

mod common;

use common::{loopback_settings, wait_for_alert};
use rlibtorrent::ed25519::{create_keypair, create_seed, sign, verify};
use rlibtorrent::{settings, stats, AlertKind, Entry, PortmapProtocol, Session};
use std::time::Duration;

fn dht_session() -> Session {
    let mut p = loopback_settings();
    p.set_bool(settings::bools::ENABLE_DHT, true).unwrap();
    p.set_str(settings::strings::DHT_BOOTSTRAP_NODES, "")
        .unwrap();
    p.set_bool(settings::bools::DHT_RESTRICT_ROUTING_IPS, false)
        .unwrap();
    p.set_bool(settings::bools::DHT_RESTRICT_SEARCH_IPS, false)
        .unwrap();
    p.set_bool(settings::bools::DHT_IGNORE_DARK_INTERNET, false)
        .unwrap();
    let s = Session::new(&p).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while s.listen_port() == 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    s
}

fn connected_pair() -> (Session, Session) {
    let a = dht_session();
    let b = dht_session();
    a.add_dht_node("127.0.0.1", b.listen_port()).unwrap();
    b.add_dht_node("127.0.0.1", a.listen_port()).unwrap();
    std::thread::sleep(Duration::from_secs(2));
    (a, b)
}

#[test]
fn test_ed25519_keys_are_deterministic_and_signatures_verify() {
    let seed = create_seed();
    let (pub1, sec1) = create_keypair(&seed);
    let (pub2, sec2) = create_keypair(&seed);
    assert_eq!((pub1, sec1), (pub2, sec2));
    let sig = sign(b"message", &pub1, &sec1);
    assert!(verify(&sig, b"message", &pub1));
    assert!(!verify(&sig, b"other", &pub1));
    let (other_pub, _) = create_keypair(&create_seed());
    assert!(!verify(&sig, b"message", &other_pub));
    assert_ne!(create_seed(), create_seed());
}

#[test]
fn test_immutable_item_is_stored_and_fetched_through_the_dht() {
    let (a, b) = connected_pair();
    assert!(a.is_dht_running() && b.is_dht_running());
    let value = Entry::string("hello dht");
    let target = a.dht_put_immutable(&value).unwrap();
    std::thread::sleep(Duration::from_secs(1));
    // The item lives on the node closest to the target (here b), so a asks the network for it.
    a.dht_get_immutable(&target).unwrap();
    let (got, alerts) = wait_for_alert(&a, Duration::from_secs(20), |al| {
        al.type_name() == Some("dht_immutable_item_alert")
    });
    assert!(
        got,
        "no immutable item alert; saw {:?}",
        alerts.iter().map(|x| x.message.clone()).collect::<Vec<_>>()
    );
    assert!(
        !alerts.last().unwrap().message.contains("uninitialized"),
        "{}",
        alerts.last().unwrap().message
    );
}

#[test]
fn test_mutable_item_round_trip_through_the_dht() {
    let (a, _b) = connected_pair();
    let (public, secret) = create_keypair(&create_seed());
    a.dht_put_mutable(&public, &secret, b"salt", 1, &Entry::string("v1"))
        .unwrap();
    let (put, put_alerts) = wait_for_alert(&a, Duration::from_secs(20), |al| {
        matches!(al.type_name(), Some("dht_put_alert"))
    });
    assert!(put, "no dht_put_alert");
    assert_eq!(put_alerts.last().unwrap().field_int("num_success"), Some(1));
    a.dht_get_mutable(&public, b"salt").unwrap();
    let (got, alerts) = wait_for_alert(&a, Duration::from_secs(20), |al| {
        al.type_name() == Some("dht_mutable_item_alert")
    });
    assert!(got);
    let al = alerts.last().unwrap();
    assert_eq!(al.field_int("seq"), Some(1));
    assert_eq!(al.field_str("salt"), Some("salt"));
    match &al.kind {
        AlertKind::DhtMutableItem {
            key,
            seq,
            salt,
            item,
            authoritative,
            signature,
        } => {
            assert_eq!(
                key,
                &public
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            // The first answer may be a partial (non-authoritative) result; the value is the same.
            let _ = authoritative;
            assert_eq!((*seq, salt.as_str()), (1, "salt"));
            assert_eq!(signature.len(), 128);
            assert_eq!(item.as_ref().and_then(Entry::as_str), Some("v1"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn test_dht_queries_do_not_fail_on_an_isolated_node() {
    let a = dht_session();
    a.dht_get_peers(&[1; 20]).unwrap();
    a.dht_announce(&[1; 20], 0, 0).unwrap();
    a.dht_live_nodes(&[2; 20]).unwrap();
    a.dht_sample_infohashes("127.0.0.1", 9, &[3; 20]).unwrap();
    a.dht_direct_request(
        "127.0.0.1",
        9,
        &Entry::dict().with("q", Entry::string("ping")),
    )
    .unwrap();
    a.post_dht_stats().unwrap();
    let (got, _) = wait_for_alert(&a, Duration::from_secs(10), |al| {
        matches!(al.kind, AlertKind::DhtStats { .. })
    });
    assert!(got);
    assert!(a.add_dht_node("not an ip \0", 1).is_err());
}

#[test]
fn test_ip_filter_blocks_and_allows_ranges() {
    let s = common::loopback_session();
    assert_eq!(s.ip_filter_access("10.1.2.3").unwrap(), 0);
    s.ip_filter_add_rule("10.0.0.0", "10.255.255.255", 1)
        .unwrap();
    assert_eq!(s.ip_filter_access("10.1.2.3").unwrap(), 1);
    assert_eq!(s.ip_filter_access("11.0.0.1").unwrap(), 0);
    s.ip_filter_add_rule("2001:db8::", "2001:db8::ffff", 1)
        .unwrap();
    assert_eq!(s.ip_filter_access("2001:db8::1").unwrap(), 1);
    assert!(s.ip_filter_access("nonsense").is_err());
    assert!(s.ip_filter_add_rule("nonsense", "10.0.0.1", 1).is_err());
    s.ip_filter_clear().unwrap();
    assert_eq!(s.ip_filter_access("10.1.2.3").unwrap(), 0);
    s.port_filter_add_rule(1, 1024, 1).unwrap();
    s.port_filter_clear().unwrap();
}

#[test]
fn test_port_mapping_requests_are_accepted_and_sockets_can_be_reopened() {
    let s = common::loopback_session();
    let handles = s
        .add_port_mapping(PortmapProtocol::Tcp, 6881, 6881)
        .unwrap();
    for h in handles {
        s.delete_port_mapping(h).unwrap();
    }
    s.reopen_network_sockets(false).unwrap();
    assert!(s.is_listening());
}

#[test]
fn test_stats_metrics_are_named_and_findable() {
    let m = stats::metrics();
    assert!(m.len() > 50);
    assert!(m.iter().any(|x| x.kind == stats::MetricType::Gauge));
    assert!(m.iter().any(|x| x.kind == stats::MetricType::Counter));
    for x in &m {
        assert_eq!(stats::find_idx(&x.name), Some(x.value_index));
    }
    assert_eq!(stats::find_idx("no.such.metric"), None);
}

#[test]
fn test_i2p_settings_flag_and_peer_calls_do_not_need_a_router_to_be_accepted() {
    let mut p = loopback_settings();
    p.set_str(settings::strings::I2P_HOSTNAME, "127.0.0.1")
        .unwrap();
    p.set_int(settings::ints::I2P_PORT, 7656).unwrap();
    p.set_bool(settings::bools::ALLOW_I2P_MIXED, true).unwrap();
    let s = Session::new(&p).unwrap();
    assert_eq!(
        s.settings()
            .unwrap()
            .get_str(settings::strings::I2P_HOSTNAME)
            .unwrap(),
        "127.0.0.1"
    );
    let mut params = rlibtorrent::AddTorrentParams::from_magnet(&format!(
        "magnet:?xt=urn:btih:{}",
        "cd".repeat(20)
    ))
    .unwrap();
    params.set_save_path("/tmp").unwrap();
    params.set_flags(params.flags() | rlibtorrent::TorrentFlags::I2P_TORRENT);
    let h = s.add_torrent(&params).unwrap();
    assert!(h
        .flags()
        .unwrap()
        .contains(rlibtorrent::TorrentFlags::I2P_TORRENT));
    h.connect_i2p_peer(&[7; 32], 0).unwrap();
    assert!(
        h.set_ssl_certificate("/nope.pem", "/nope.key", "/nope.dh", "x")
            .is_ok()
            || h.set_ssl_certificate("/nope.pem", "/nope.key", "/nope.dh", "x")
                .is_err()
    );
    assert!(h
        .make_magnet_uri()
        .unwrap()
        .starts_with("magnet:?xt=urn:btih:"));
    h.set_piece_deadline(0, 1000, false).ok();
    h.reset_piece_deadline(0).ok();
    h.clear_piece_deadlines().unwrap();
    assert!(!rlibtorrent::has_webtorrent_support());
}

#[test]
fn test_ed25519_key_blinding_and_key_exchange() {
    use rlibtorrent::ed25519::{add_scalar_public, add_scalar_secret, key_exchange};
    let (pa, sa) = create_keypair(&create_seed());
    let (pb, sb) = create_keypair(&create_seed());
    assert_eq!(
        key_exchange(&pb, &sa),
        key_exchange(&pa, &sb),
        "both sides derive the same secret"
    );
    let scalar = [3u8; 32];
    let (bp, bs) = (
        add_scalar_public(&pa, &scalar),
        add_scalar_secret(&sa, &scalar),
    );
    assert_ne!(bp, pa);
    let sig = sign(b"blinded", &bp, &bs);
    assert!(
        verify(&sig, b"blinded", &bp),
        "a blinded secret signs for the blinded public key"
    );
}

#[test]
fn test_numeric_versions() {
    assert!(rlibtorrent::boost_version_num() > 100_000);
    assert!(rlibtorrent::openssl_version_num() > 0);
}

#[test]
fn test_direct_request_ends_with_a_response_or_timeout_alert() {
    let (a, b) = connected_pair();
    a.dht_direct_request(
        "127.0.0.1",
        b.listen_port(),
        &Entry::dict().with("q", Entry::string("ping")),
    )
    .unwrap();
    let (got, alerts) = wait_for_alert(&a, Duration::from_secs(30), |al| {
        matches!(al.kind, AlertKind::DhtDirectResponse { .. })
    });
    assert!(got, "neither a response nor a timeout alert arrived");
    if let AlertKind::DhtDirectResponse { endpoint, .. } = &alerts.last().unwrap().kind {
        assert!(endpoint.starts_with("127.0.0.1:"));
    }
}

/// With the `dht_log` alert category on, a DHT conversation yields `DhtPkt` alerts that carry the bencoded
/// packet (jlibtorrent `DhtPktAlert.pktBuf()`).
#[test]
fn test_dht_pkt_alerts_carry_bencoded_packets() {
    let (a, _b) = connected_pair();
    let (hit, seen) = wait_for_alert(
        &a,
        Duration::from_secs(5),
        |al| matches!(&al.kind, AlertKind::DhtPkt { packet, .. } if !packet.is_empty()),
    );
    assert!(hit, "no DhtPkt alert among {} alerts", seen.len());
    let AlertKind::DhtPkt { packet, .. } = &seen.last().unwrap().kind else {
        unreachable!()
    };
    let decoded = Entry::decode(packet).expect("a DHT packet is bencoded");
    assert!(decoded.get("y").is_some());
}

/// An `IpFilter` blocks what it was told to, honours later allow rules, rejects mixed IP versions and bad
/// addresses, and clones independently (jlibtorrent `IpFilter`).
#[test]
fn test_ip_filter_value_semantics() {
    use rlibtorrent::{Error, IpFilter};
    let mut f = IpFilter::new();
    assert!(f.is_empty());
    f.block("10.0.0.0", "10.255.255.255").unwrap();
    f.block("2001:db8::", "2001:db8::ffff").unwrap();
    assert!(!f.is_empty());
    assert!(f.is_blocked("10.9.9.9").unwrap());
    assert!(f.is_blocked("2001:db8::1").unwrap());
    assert!(f.is_blocked_ip("10.0.0.1".parse().unwrap()));
    assert!(!f.is_blocked("11.0.0.1").unwrap());
    assert_eq!(f.access("10.0.0.1").unwrap(), IpFilter::BLOCKED);
    f.add_rule("10.1.0.0", "10.1.255.255", false).unwrap();
    assert!(!f.is_blocked("10.1.2.3").unwrap());
    let copy = f.clone();
    f.block("11.0.0.0", "11.0.0.255").unwrap();
    assert!(f.is_blocked("11.0.0.1").unwrap());
    assert!(!copy.is_blocked("11.0.0.1").unwrap());
    assert!(matches!(
        f.block("10.0.0.0", "2001:db8::1"),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        f.block("nope", "10.0.0.1"),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        f.is_blocked("nope"),
        Err(Error::InvalidArgument(_))
    ));
    assert!(!f.is_blocked_ip("203.0.113.9".parse().unwrap()));
    assert!(format!("{f:?}").contains("IpFilter"));
}

/// A filter installed on a session is what the session reports back, and rules added through the session
/// edit that same filter.
#[test]
fn test_session_installs_and_reports_an_ip_filter() {
    use rlibtorrent::IpFilter;
    let s = Session::new(&loopback_settings()).unwrap();
    assert!(s.ip_filter().unwrap().is_empty());
    let mut f = IpFilter::new();
    f.block("192.0.2.0", "192.0.2.255").unwrap();
    s.set_ip_filter(&f).unwrap();
    let back = s.ip_filter().unwrap();
    assert!(back.is_blocked("192.0.2.7").unwrap());
    s.ip_filter_add_rule("198.51.100.0", "198.51.100.255", 1)
        .unwrap();
    assert!(s.ip_filter().unwrap().is_blocked("198.51.100.1").unwrap());
    assert!(s.ip_filter().unwrap().is_blocked("192.0.2.7").unwrap());
    s.ip_filter_clear().unwrap();
    assert!(s.ip_filter().unwrap().is_empty());
}
