//! Bencode values: [`Entry`], the equivalent of jlibtorrent's `Entry` (and `BDecodeNode`, which decodes into an
//! [`Entry`] here). Bencode is the data format of `.torrent` files, resume data and DHT items.
//!
//! This module is plain safe Rust, no libtorrent involved. The decoder takes untrusted input (DHT
//! replies, torrent files), so it never panics, limits nesting depth and rejects non-canonical numbers;
//! it has a `cargo fuzz` target in `rlibtorrent/fuzz`.
//!
//! ```
//! use rlibtorrent::Entry;
//!
//! let e = Entry::decode(b"d3:cow3:moo4:spam4:eggse")?;
//! assert_eq!(e.get("cow").and_then(Entry::as_str), Some("moo"));
//! assert_eq!(e.encode(), b"d3:cow3:moo4:spam4:eggse");
//! # Ok::<(), rlibtorrent::Error>(())
//! ```

use crate::error::{Error, Result};
use std::collections::BTreeMap;

/// Maximum nesting depth the decoder accepts.
pub const MAX_DEPTH: usize = 100;

/// A bencoded value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entry {
    /// An integer (`i42e`).
    Int(i64),
    /// A byte string (`4:spam`); not necessarily UTF-8.
    Bytes(Vec<u8>),
    /// A list (`l...e`).
    List(Vec<Entry>),
    /// A dictionary (`d...e`), keys sorted as bencode requires.
    Dict(BTreeMap<Vec<u8>, Entry>),
}

/// A human readable rendering, for logs and examples: integers as numbers, byte strings as quoted text (or
/// `0x` and hex when they are not UTF-8), lists as `[a, b]` and dictionaries as `{"key": value}`.
///
/// ```
/// use rlibtorrent::Entry;
///
/// let e = Entry::dict()
///     .with("n", Entry::Int(42))
///     .with("raw", Entry::Bytes(vec![0xff, 0x00]))
///     .with("l", Entry::List(vec![Entry::string("a"), Entry::Int(-1)]));
/// assert_eq!(e.to_string(), r#"{"l": ["a", -1], "n": 42, "raw": 0xff00}"#);
/// ```
impl std::fmt::Display for Entry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        fn bytes(f: &mut std::fmt::Formatter<'_>, b: &[u8]) -> std::fmt::Result {
            match std::str::from_utf8(b) {
                Ok(s) => write!(f, "{s:?}"),
                Err(_) => {
                    f.write_str("0x")?;
                    b.iter().try_for_each(|x| write!(f, "{x:02x}"))
                }
            }
        }
        match self {
            Entry::Int(i) => write!(f, "{i}"),
            Entry::Bytes(b) => bytes(f, b),
            Entry::List(l) => {
                f.write_str("[")?;
                for (i, e) in l.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{e}")?;
                }
                f.write_str("]")
            }
            Entry::Dict(d) => {
                f.write_str("{")?;
                for (i, (k, v)) in d.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    bytes(f, k)?;
                    write!(f, ": {v}")?;
                }
                f.write_str("}")
            }
        }
    }
}

impl Entry {
    /// A byte string from text.
    pub fn string(s: &str) -> Entry {
        Entry::Bytes(s.as_bytes().to_vec())
    }

    /// An empty dictionary.
    pub fn dict() -> Entry {
        Entry::Dict(BTreeMap::new())
    }

    /// Inserts into a dictionary, returning `self`; a no-op on other kinds.
    pub fn with(mut self, key: &str, value: Entry) -> Entry {
        if let Entry::Dict(m) = &mut self {
            m.insert(key.as_bytes().to_vec(), value);
        }
        self
    }

    /// The integer, if this is one.
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Entry::Int(v) => Some(*v),
            _ => None,
        }
    }

    /// The bytes, if this is a byte string.
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Entry::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// The byte string as UTF-8 text, if it is one and valid.
    pub fn as_str(&self) -> Option<&str> {
        self.as_bytes().and_then(|b| std::str::from_utf8(b).ok())
    }

    /// The list items, if this is a list.
    pub fn as_list(&self) -> Option<&[Entry]> {
        match self {
            Entry::List(l) => Some(l),
            _ => None,
        }
    }

    /// The dictionary, if this is one.
    pub fn as_dict(&self) -> Option<&BTreeMap<Vec<u8>, Entry>> {
        match self {
            Entry::Dict(d) => Some(d),
            _ => None,
        }
    }

    /// A dictionary value by key.
    pub fn get(&self, key: &str) -> Option<&Entry> {
        self.as_dict().and_then(|d| d.get(key.as_bytes()))
    }

    /// Serialises to canonical bencode.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        self.encode_into(&mut out);
        out
    }

    fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Entry::Int(v) => out.extend_from_slice(format!("i{v}e").as_bytes()),
            Entry::Bytes(b) => {
                out.extend_from_slice(format!("{}:", b.len()).as_bytes());
                out.extend_from_slice(b);
            }
            Entry::List(l) => {
                out.push(b'l');
                l.iter().for_each(|e| e.encode_into(out));
                out.push(b'e');
            }
            Entry::Dict(d) => {
                out.push(b'd');
                for (k, v) in d {
                    out.extend_from_slice(format!("{}:", k.len()).as_bytes());
                    out.extend_from_slice(k);
                    v.encode_into(out);
                }
                out.push(b'e');
            }
        }
    }

    /// Parses a complete bencoded value; trailing bytes are an error.
    pub fn decode(data: &[u8]) -> Result<Entry> {
        let (e, used) = Self::decode_prefix(data)?;
        if used != data.len() {
            return Err(Error::Libtorrent(format!(
                "bencode: {} trailing bytes",
                data.len() - used
            )));
        }
        Ok(e)
    }

    /// Parses one value from the front of `data` and returns it with the number of bytes consumed.
    pub fn decode_prefix(data: &[u8]) -> Result<(Entry, usize)> {
        let mut p = Parser { data, pos: 0 };
        let e = p.value(0)?;
        Ok((e, p.pos))
    }
}

struct Parser<'a> {
    data: &'a [u8],
    pos: usize,
}

fn fail<T>(msg: &str) -> Result<T> {
    Err(Error::Libtorrent(format!("bencode: {msg}")))
}

impl Parser<'_> {
    fn peek(&self) -> Option<u8> {
        self.data.get(self.pos).copied()
    }

    fn value(&mut self, depth: usize) -> Result<Entry> {
        if depth > MAX_DEPTH {
            return fail("nesting too deep");
        }
        match self.peek() {
            Some(b'i') => self.int(),
            Some(b'l') => {
                self.pos += 1;
                let mut items = Vec::new();
                while self.peek() != Some(b'e') {
                    if self.peek().is_none() {
                        return fail("unterminated list");
                    }
                    items.push(self.value(depth + 1)?);
                }
                self.pos += 1;
                Ok(Entry::List(items))
            }
            Some(b'd') => {
                self.pos += 1;
                let mut map = BTreeMap::new();
                while self.peek() != Some(b'e') {
                    if self.peek().is_none() {
                        return fail("unterminated dictionary");
                    }
                    let key = self.bytes()?;
                    let value = self.value(depth + 1)?;
                    map.insert(key, value);
                }
                self.pos += 1;
                Ok(Entry::Dict(map))
            }
            Some(b'0'..=b'9') => Ok(Entry::Bytes(self.bytes()?)),
            Some(_) => fail("unexpected byte"),
            None => fail("unexpected end of input"),
        }
    }

    fn digits(&mut self, terminator: u8) -> Result<&[u8]> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == terminator {
                let s = &self.data[start..self.pos];
                self.pos += 1;
                return Ok(s);
            }
            if !(c.is_ascii_digit() || c == b'-') {
                return fail("invalid number");
            }
            self.pos += 1;
        }
        fail("unterminated number")
    }

    fn int(&mut self) -> Result<Entry> {
        self.pos += 1;
        let s = self.digits(b'e')?;
        let text = std::str::from_utf8(s)
            .map_err(|_| Error::Libtorrent("bencode: invalid number".into()))?;
        let canonical = !(text.is_empty()
            || text == "-"
            || text == "-0"
            || (text.len() > 1 && text.starts_with('0'))
            || text.starts_with("-0"));
        if !canonical {
            return fail("non-canonical integer");
        }
        text.parse::<i64>()
            .map(Entry::Int)
            .map_err(|_| Error::Libtorrent("bencode: integer out of range".into()))
    }

    fn bytes(&mut self) -> Result<Vec<u8>> {
        let s = self.digits(b':')?;
        if s.is_empty() || s.contains(&b'-') || (s.len() > 1 && s[0] == b'0') {
            return fail("invalid string length");
        }
        let len: usize = std::str::from_utf8(s)
            .ok()
            .and_then(|t| t.parse().ok())
            .ok_or_else(|| Error::Libtorrent("bencode: invalid string length".into()))?;
        let end = self.pos.checked_add(len).filter(|e| *e <= self.data.len());
        match end {
            Some(end) => {
                let b = self.data[self.pos..end].to_vec();
                self.pos = end;
                Ok(b)
            }
            None => fail("string longer than the input"),
        }
    }
}
