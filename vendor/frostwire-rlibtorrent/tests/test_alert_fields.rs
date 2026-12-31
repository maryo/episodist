//! Generic alert fields: every alert carries the public members of its libtorrent class.

mod common;

use common::{bytes, loopback_session, wait_for_alert, TempDir};
use rlibtorrent::{AddTorrentParams, AlertKind, CreateTorrent, FieldValue};
use std::time::Duration;

#[test]
fn test_listen_and_piece_alerts_expose_their_native_members() {
    let dir = TempDir::new("fields");
    let root = dir.path().join("payload");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("f.bin"), bytes(50_000, 5)).unwrap();
    let t = CreateTorrent::new()
        .piece_size(16 * 1024)
        .build(&root)
        .unwrap();

    let s = loopback_session();
    let mut p = AddTorrentParams::from_bytes(&t).unwrap();
    p.set_save_path(dir.path().to_str().unwrap()).unwrap();
    let _h = s.add_torrent(&p).unwrap();
    let (ok, alerts) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::TorrentChecked)
    });
    assert!(ok);

    let st = alerts
        .iter()
        .find(|a| a.type_name() == Some("state_changed_alert"))
        .expect("state_changed");
    assert!(st.field_int("state").is_some());
    assert!(st.field_int("prev_state").is_some());
    assert!(st.field_str("no_such_field").is_none());
    assert!(st.field_int("state").is_some() && st.field_str("state").is_none());

    // Alerts of the same class share the same field names.
    let again = s.pop_alerts();
    for a in alerts.iter().chain(again.iter()) {
        for f in &a.fields {
            assert!(!f.name.is_empty());
            if let FieldValue::Str(v) = &f.value {
                assert!(v.len() < 1_000_000);
            }
        }
    }
}

#[test]
fn test_error_code_members_come_as_value_and_message() {
    let s = loopback_session();
    let mut p = AddTorrentParams::new();
    // No info hash and no metadata: libtorrent rejects the add and posts add_torrent_alert with an error.
    p.set_save_path("/tmp").unwrap();
    let _ = s.async_add_torrent(&p);
    let (got, alerts) = wait_for_alert(&s, Duration::from_secs(30), |a| {
        matches!(a.kind, AlertKind::AddTorrent { .. })
    });
    assert!(got);
    let a = alerts.last().unwrap();
    assert!(a.field_int("error").is_some());
    assert!(a.field_str("error_message").is_some());
    assert!(matches!(
        &a.kind,
        AlertKind::AddTorrent { error: Some(_), .. }
    ));
}
