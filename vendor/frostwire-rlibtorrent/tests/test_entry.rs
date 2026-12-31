//! Bencode: round trips, canonical form, and hostile input.

use rlibtorrent::Entry;

#[test]
fn test_round_trip_of_every_kind() {
    let e = Entry::dict()
        .with("n", Entry::Int(-42))
        .with("s", Entry::string("spam"))
        .with("raw", Entry::Bytes(vec![0, 255, 7]))
        .with(
            "l",
            Entry::List(vec![Entry::Int(1), Entry::string("x"), Entry::dict()]),
        );
    let bytes = e.encode();
    assert_eq!(Entry::decode(&bytes).unwrap(), e);
    assert_eq!(e.get("n").and_then(Entry::as_int), Some(-42));
    assert_eq!(
        e.get("raw").and_then(Entry::as_bytes),
        Some(&[0u8, 255, 7][..])
    );
    assert_eq!(e.get("raw").and_then(Entry::as_str), None);
    assert_eq!(
        e.get("l").and_then(Entry::as_list).map(<[Entry]>::len),
        Some(3)
    );
    assert!(e.as_dict().is_some());
    assert!(e.get("missing").is_none());
}

#[test]
fn test_dictionary_keys_are_sorted_when_encoding() {
    let e = Entry::dict()
        .with("b", Entry::Int(2))
        .with("a", Entry::Int(1));
    assert_eq!(e.encode(), b"d1:ai1e1:bi2ee");
}

#[test]
fn test_rejects_malformed_input_without_panicking() {
    for bad in [
        &b""[..],
        b"i",
        b"ie",
        b"i-e",
        b"i-0e",
        b"i03e",
        b"i1",
        b"l",
        b"d",
        b"d1:a",
        b"5:abc",
        b"-1:a",
        b"03:abc",
        b"x",
        b"i99999999999999999999e",
        b"4294967296:a",
        b"l1:a",
        b"d1:ai1e",
        b"i1ei2e",
        b"1:",
        b"99999999999999999999999:a",
    ] {
        assert!(
            Entry::decode(bad).is_err(),
            "{:?} should be rejected",
            String::from_utf8_lossy(bad)
        );
    }
}

#[test]
fn test_nesting_depth_is_limited() {
    let mut deep = vec![b'l'; rlibtorrent::entry::MAX_DEPTH + 50];
    deep.extend(vec![b'e'; rlibtorrent::entry::MAX_DEPTH + 50]);
    assert!(Entry::decode(&deep).is_err());
    let mut ok = vec![b'l'; 20];
    ok.extend(vec![b'e'; 20]);
    assert!(Entry::decode(&ok).is_ok());
}

#[test]
fn test_decode_prefix_reports_consumed_bytes() {
    let (e, used) = Entry::decode_prefix(b"i7eTRAILING").unwrap();
    assert_eq!((e, used), (Entry::Int(7), 3));
    assert!(Entry::decode(b"i7eX").is_err());
}

#[test]
fn test_with_on_a_non_dictionary_is_a_no_op() {
    assert_eq!(Entry::Int(1).with("a", Entry::Int(2)), Entry::Int(1));
}

/// `Display` renders every kind readably, nests, and falls back to hex for binary strings.
#[test]
fn test_display_renders_nested_entries_readably() {
    assert_eq!(Entry::Int(-7).to_string(), "-7");
    assert_eq!(Entry::string("hi").to_string(), "\"hi\"");
    assert_eq!(Entry::Bytes(vec![1, 255]).to_string(), "0x01ff");
    assert_eq!(Entry::List(vec![]).to_string(), "[]");
    assert_eq!(Entry::dict().to_string(), "{}");
    let nested = Entry::dict().with(
        "a",
        Entry::List(vec![Entry::dict().with("b", Entry::Int(1))]),
    );
    assert_eq!(nested.to_string(), "{\"a\": [{\"b\": 1}]}");
}
