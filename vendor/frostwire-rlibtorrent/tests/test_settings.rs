//! Settings: generated names agree with libtorrent, typed accessors, presets, errors.

use rlibtorrent::settings::{self, kind_of, names_of, SettingKind};
use rlibtorrent::{Error, SettingsPack};

#[test]
fn test_every_generated_constant_names_a_real_setting_of_the_right_kind() {
    for (group, kind) in [
        (settings::strings::ALL, SettingKind::Str),
        (settings::ints::ALL, SettingKind::Int),
        (settings::bools::ALL, SettingKind::Bool),
    ] {
        for name in group {
            assert_eq!(kind_of(name), Some(kind), "{name}");
        }
    }
}

#[test]
fn test_generated_constants_cover_every_libtorrent_setting() {
    for (group, kind) in [
        (settings::strings::ALL, SettingKind::Str),
        (settings::ints::ALL, SettingKind::Int),
        (settings::bools::ALL, SettingKind::Bool),
    ] {
        let mut native = names_of(kind);
        native.sort();
        let mut generated: Vec<String> = group.iter().map(|s| s.to_string()).collect();
        generated.sort();
        assert_eq!(
            generated, native,
            "{kind:?}: regenerate with tools/gen_settings.py"
        );
    }
}

#[test]
fn test_set_and_get_round_trip_for_each_kind() {
    let mut p = SettingsPack::new();
    p.set_str(settings::strings::USER_AGENT, "rlt-test/1")
        .unwrap();
    p.set_int(settings::ints::UPLOAD_RATE_LIMIT, 123_456)
        .unwrap();
    p.set_bool(settings::bools::ENABLE_DHT, false).unwrap();
    assert_eq!(
        p.get_str(settings::strings::USER_AGENT).unwrap(),
        "rlt-test/1"
    );
    assert_eq!(
        p.get_int(settings::ints::UPLOAD_RATE_LIMIT).unwrap(),
        123_456
    );
    assert!(!p.get_bool(settings::bools::ENABLE_DHT).unwrap());
    assert!(p.has(settings::ints::UPLOAD_RATE_LIMIT).unwrap());
}

#[test]
fn test_unknown_names_and_wrong_types_are_invalid_arguments_or_errors() {
    let mut p = SettingsPack::new();
    assert!(p.set_int("no_such_setting", 1).is_err());
    assert!(p.set_bool(settings::ints::UPLOAD_RATE_LIMIT, true).is_err());
    assert!(matches!(
        p.has("no_such_setting"),
        Err(Error::InvalidArgument(_))
    ));
    assert!(matches!(
        p.set_str("a\0b", "x"),
        Err(Error::InvalidArgument(_))
    ));
}

#[test]
fn test_presets_differ_from_defaults() {
    let default = SettingsPack::new();
    let small = SettingsPack::min_memory_usage();
    let big = SettingsPack::high_performance_seed();
    let key = settings::ints::CONNECTIONS_LIMIT;
    assert!(small.get_int(key).unwrap() <= default.get_int(key).unwrap());
    assert!(big.get_int(key).unwrap() >= default.get_int(key).unwrap());
}

#[test]
fn test_clone_is_independent() {
    let mut a = SettingsPack::new();
    let b = a.clone();
    a.set_int(settings::ints::UPLOAD_RATE_LIMIT, 77).unwrap();
    assert_ne!(b.get_int(settings::ints::UPLOAD_RATE_LIMIT).unwrap(), 77);
}

/// The I2P `has_*` helpers report whether the pack holds a value, so applying it would change the setting
/// (jlibtorrent `hasI2pHostname`, `hasI2pPort`, `hasAllowI2pMixed`).
#[test]
fn test_i2p_presence_helpers_follow_the_pack_contents() {
    // A pack read from a session holds every value.
    let session = rlibtorrent::Session::new(&SettingsPack::new()).unwrap();
    let mut p = session.settings().unwrap();
    assert!(p.has_i2p_hostname() && p.has_i2p_port() && p.has_allow_i2p_mixed());
    p.clear();
    assert!(!p.has_i2p_hostname() && !p.has_i2p_port() && !p.has_allow_i2p_mixed());
    p.set_int(settings::ints::I2P_PORT, 7656).unwrap();
    assert!(p.has_i2p_port() && !p.has_i2p_hostname());
    p.set_str(settings::strings::I2P_HOSTNAME, "127.0.0.1")
        .unwrap();
    p.set_bool(settings::bools::ALLOW_I2P_MIXED, true).unwrap();
    assert!(p.has_i2p_hostname() && p.has_allow_i2p_mixed());
}
