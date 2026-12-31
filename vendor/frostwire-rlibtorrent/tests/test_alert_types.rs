//! The generated alert type table agrees with libtorrent's own ids and names.

use rlibtorrent::alert::{native_num_alert_types, native_type_name, type_name, ALERT_TYPES};

#[test]
fn test_every_generated_alert_id_has_the_same_name_in_libtorrent() {
    for (id, name) in ALERT_TYPES {
        assert_eq!(
            native_type_name(*id),
            *name,
            "id {id}: regenerate with tools/gen_alert_types.py"
        );
    }
}

#[test]
fn test_ids_are_unique_and_below_the_native_count() {
    let mut seen = std::collections::HashSet::new();
    for (id, _) in ALERT_TYPES {
        assert!(seen.insert(*id));
        assert!(*id < native_num_alert_types());
    }
}

#[test]
fn test_type_name_lookup() {
    assert_eq!(type_name(ALERT_TYPES[0].0), Some(ALERT_TYPES[0].1));
    assert_eq!(type_name(-1), None);
}
