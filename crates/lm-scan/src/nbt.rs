use flate2::read::GzDecoder;
use std::io::Read;
use std::path::Path;

const MAX_DEPTH: usize = 128;
const MAX_INFLATED: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub enum Nbt {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List(Vec<Nbt>),
    Compound(Vec<(String, Nbt)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Nbt {
    pub fn get(&self, key: &str) -> Option<&Nbt> {
        match self {
            Nbt::Compound(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Nbt::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Nbt::Byte(v) => Some(*v as i64),
            Nbt::Short(v) => Some(*v as i64),
            Nbt::Int(v) => Some(*v as i64),
            Nbt::Long(v) => Some(*v),
            _ => None,
        }
    }

    pub fn find<'a>(&'a self, key: &str, accept: fn(&Nbt) -> bool) -> Option<&'a Nbt> {
        self.find_depth(key, accept, 0)
    }

    fn find_depth<'a>(&'a self, key: &str, accept: fn(&Nbt) -> bool, depth: usize) -> Option<&'a Nbt> {
        if depth > MAX_DEPTH {
            return None;
        }
        match self {
            Nbt::Compound(entries) => {
                for (k, v) in entries {
                    if k == key && accept(v) {
                        return Some(v);
                    }
                }
                for (_, v) in entries {
                    if let Some(found) = v.find_depth(key, accept, depth + 1) {
                        return Some(found);
                    }
                }
                None
            }
            Nbt::List(items) => items
                .iter()
                .find_map(|v| v.find_depth(key, accept, depth + 1)),
            _ => None,
        }
    }
}

pub fn parse(bytes: &[u8]) -> Option<Nbt> {
    let mut r = Reader { buf: bytes, pos: 0 };
    if r.u8()? != 10 {
        return None;
    }
    r.string()?;
    r.payload(10, 0)
}

pub fn parse_maybe_gz(bytes: &[u8]) -> Option<Nbt> {
    if bytes.starts_with(&[0x1f, 0x8b]) {
        let mut out = Vec::with_capacity(bytes.len().saturating_mul(4).min(1 << 20));
        GzDecoder::new(bytes)
            .take(MAX_INFLATED)
            .read_to_end(&mut out)
            .ok()?;
        parse(&out)
    } else {
        parse(bytes)
    }
}

pub fn read_file(path: &Path) -> Option<Nbt> {
    let bytes = std::fs::read(path).ok()?;
    parse_maybe_gz(&bytes)
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        let slice = self.buf.get(self.pos..end)?;
        self.pos = end;
        Some(slice)
    }

    fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    fn u8(&mut self) -> Option<u8> {
        Some(self.take(1)?[0])
    }

    fn i16(&mut self) -> Option<i16> {
        Some(i16::from_be_bytes(self.take(2)?.try_into().ok()?))
    }

    fn i32(&mut self) -> Option<i32> {
        Some(i32::from_be_bytes(self.take(4)?.try_into().ok()?))
    }

    fn i64(&mut self) -> Option<i64> {
        Some(i64::from_be_bytes(self.take(8)?.try_into().ok()?))
    }

    fn len(&mut self, elem_size: usize) -> Option<usize> {
        let n = self.i32()?;
        if n < 0 {
            return Some(0);
        }
        let n = n as usize;
        if n.checked_mul(elem_size)? > self.remaining() {
            return None;
        }
        Some(n)
    }

    fn string(&mut self) -> Option<String> {
        let n = u16::from_be_bytes(self.take(2)?.try_into().ok()?) as usize;
        Some(decode_mutf8(self.take(n)?))
    }

    fn payload(&mut self, tag: u8, depth: usize) -> Option<Nbt> {
        if depth > MAX_DEPTH {
            return None;
        }
        Some(match tag {
            1 => Nbt::Byte(self.u8()? as i8),
            2 => Nbt::Short(self.i16()?),
            3 => Nbt::Int(self.i32()?),
            4 => Nbt::Long(self.i64()?),
            5 => Nbt::Float(f32::from_bits(self.i32()? as u32)),
            6 => Nbt::Double(f64::from_bits(self.i64()? as u64)),
            7 => {
                let n = self.len(1)?;
                Nbt::ByteArray(self.take(n)?.iter().map(|b| *b as i8).collect())
            }
            8 => Nbt::String(self.string()?),
            9 => {
                let elem = self.u8()?;
                let n = self.i32()?;
                if n <= 0 {
                    return Some(Nbt::List(Vec::new()));
                }
                let n = n as usize;
                let min = match elem {
                    0 => return None,
                    1 => 1,
                    2 => 2,
                    3 | 5 => 4,
                    4 | 6 => 8,
                    7 | 11 | 12 => 4,
                    8 => 2,
                    9 => 5,
                    10 => 1,
                    _ => return None,
                };
                if n.checked_mul(min)? > self.remaining() {
                    return None;
                }
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.payload(elem, depth + 1)?);
                }
                Nbt::List(items)
            }
            10 => {
                let mut entries = Vec::new();
                loop {
                    let t = self.u8()?;
                    if t == 0 {
                        break;
                    }
                    let name = self.string()?;
                    entries.push((name, self.payload(t, depth + 1)?));
                }
                Nbt::Compound(entries)
            }
            11 => {
                let n = self.len(4)?;
                let raw = self.take(n * 4)?;
                Nbt::IntArray(
                    raw.chunks_exact(4)
                        .map(|c| i32::from_be_bytes([c[0], c[1], c[2], c[3]]))
                        .collect(),
                )
            }
            12 => {
                let n = self.len(8)?;
                let raw = self.take(n * 8)?;
                Nbt::LongArray(
                    raw.chunks_exact(8)
                        .map(|c| i64::from_be_bytes([c[0], c[1], c[2], c[3], c[4], c[5], c[6], c[7]]))
                        .collect(),
                )
            }
            _ => return None,
        })
    }
}

pub fn decode_mutf8(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_owned();
    }
    let mut units: Vec<u16> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x80 {
            units.push(b as u16);
            i += 1;
        } else if b & 0xE0 == 0xC0 && i + 1 < bytes.len() && bytes[i + 1] & 0xC0 == 0x80 {
            units.push((((b & 0x1F) as u16) << 6) | (bytes[i + 1] & 0x3F) as u16);
            i += 2;
        } else if b & 0xF0 == 0xE0
            && i + 2 < bytes.len()
            && bytes[i + 1] & 0xC0 == 0x80
            && bytes[i + 2] & 0xC0 == 0x80
        {
            units.push(
                (((b & 0x0F) as u16) << 12)
                    | (((bytes[i + 1] & 0x3F) as u16) << 6)
                    | (bytes[i + 2] & 0x3F) as u16,
            );
            i += 3;
        } else if b & 0xF8 == 0xF0
            && i + 3 < bytes.len()
            && bytes[i + 1..i + 4].iter().all(|c| c & 0xC0 == 0x80)
        {
            let cp = (((b & 0x07) as u32) << 18)
                | (((bytes[i + 1] & 0x3F) as u32) << 12)
                | (((bytes[i + 2] & 0x3F) as u32) << 6)
                | (bytes[i + 3] & 0x3F) as u32;
            match char::from_u32(cp) {
                Some(c) => {
                    let mut buf = [0u16; 2];
                    units.extend_from_slice(c.encode_utf16(&mut buf));
                }
                None => units.push(0xFFFD),
            }
            i += 4;
        } else {
            units.push(0xFFFD);
            i += 1;
        }
    }
    String::from_utf16_lossy(&units)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(out: &mut Vec<u8>, s: &str) {
        out.extend((s.len() as u16).to_be_bytes());
        out.extend(s.as_bytes());
    }

    fn sample() -> Vec<u8> {
        let mut b = vec![10];
        name(&mut b, "");
        b.push(10);
        name(&mut b, "Data");
        b.push(8);
        name(&mut b, "LevelName");
        name(&mut b, "Wörld ☃");
        b.push(4);
        name(&mut b, "LastPlayed");
        b.extend(1_700_000_000_000i64.to_be_bytes());
        b.push(1);
        name(&mut b, "hardcore");
        b.push(1);
        b.push(2);
        name(&mut b, "s");
        b.extend((-5i16).to_be_bytes());
        b.push(5);
        name(&mut b, "f");
        b.extend(1.5f32.to_be_bytes());
        b.push(6);
        name(&mut b, "d");
        b.extend(2.5f64.to_be_bytes());
        b.push(7);
        name(&mut b, "ba");
        b.extend(3i32.to_be_bytes());
        b.extend([1u8, 2, 255]);
        b.push(11);
        name(&mut b, "ia");
        b.extend(2i32.to_be_bytes());
        b.extend(7i32.to_be_bytes());
        b.extend((-1i32).to_be_bytes());
        b.push(12);
        name(&mut b, "la");
        b.extend(1i32.to_be_bytes());
        b.extend(9i64.to_be_bytes());
        b.push(9);
        name(&mut b, "list");
        b.push(3);
        b.extend(2i32.to_be_bytes());
        b.extend(10i32.to_be_bytes());
        b.extend(20i32.to_be_bytes());
        b.push(9);
        name(&mut b, "emptylist");
        b.push(0);
        b.extend(0i32.to_be_bytes());
        b.push(10);
        name(&mut b, "Version");
        b.push(8);
        name(&mut b, "Name");
        name(&mut b, "1.20.1");
        b.push(0);
        b.push(0);
        b.push(0);
        b
    }

    #[test]
    fn parses_all_tag_types() {
        let root = parse(&sample()).expect("parse");
        let data = root.get("Data").expect("Data");
        assert_eq!(data.get("LevelName").and_then(Nbt::as_str), Some("Wörld ☃"));
        assert_eq!(data.get("LastPlayed").and_then(Nbt::as_i64), Some(1_700_000_000_000));
        assert_eq!(data.get("hardcore"), Some(&Nbt::Byte(1)));
        assert_eq!(data.get("s"), Some(&Nbt::Short(-5)));
        assert_eq!(data.get("f"), Some(&Nbt::Float(1.5)));
        assert_eq!(data.get("d"), Some(&Nbt::Double(2.5)));
        assert_eq!(data.get("ba"), Some(&Nbt::ByteArray(vec![1, 2, -1])));
        assert_eq!(data.get("ia"), Some(&Nbt::IntArray(vec![7, -1])));
        assert_eq!(data.get("la"), Some(&Nbt::LongArray(vec![9])));
        assert_eq!(
            data.get("list"),
            Some(&Nbt::List(vec![Nbt::Int(10), Nbt::Int(20)]))
        );
        assert_eq!(data.get("emptylist"), Some(&Nbt::List(vec![])));
        assert_eq!(
            data.get("Version").and_then(|v| v.get("Name")).and_then(Nbt::as_str),
            Some("1.20.1")
        );
    }

    #[test]
    fn find_searches_depth_first_with_type_filter() {
        let root = parse(&sample()).expect("parse");
        let found = root.find("Name", |n| matches!(n, Nbt::String(_)));
        assert_eq!(found.and_then(Nbt::as_str), Some("1.20.1"));
        assert!(root.find("Name", |n| matches!(n, Nbt::Long(_))).is_none());
        assert!(root.find("nope", |_| true).is_none());
    }

    #[test]
    fn every_truncation_returns_none_without_panic() {
        let full = sample();
        assert!(parse(&full).is_some());
        for cut in 0..full.len() {
            assert!(parse(&full[..cut]).is_none(), "cut {cut}");
        }
    }

    #[test]
    fn garbage_returns_none() {
        assert!(parse(&[]).is_none());
        assert!(parse(&[0xff; 64]).is_none());
        assert!(parse(&[1, 0, 0, 5]).is_none());
        let mut seed = 0x1234_5678u32;
        for _ in 0..2000 {
            let len = (seed % 96) as usize;
            let mut buf = vec![10u8, 0, 0];
            for _ in 0..len {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                buf.push((seed >> 24) as u8);
            }
            let _ = parse(&buf);
        }
    }

    #[test]
    fn huge_declared_lengths_are_rejected() {
        let mut b = vec![10];
        name(&mut b, "");
        b.push(7);
        name(&mut b, "a");
        b.extend(i32::MAX.to_be_bytes());
        assert!(parse(&b).is_none());

        let mut b = vec![10];
        name(&mut b, "");
        b.push(9);
        name(&mut b, "l");
        b.push(10);
        b.extend(i32::MAX.to_be_bytes());
        assert!(parse(&b).is_none());
    }

    #[test]
    fn deep_nesting_is_capped() {
        let mut b = vec![10];
        name(&mut b, "");
        for _ in 0..5000 {
            b.push(10);
            name(&mut b, "x");
        }
        assert!(parse(&b).is_none());
    }

    #[test]
    fn deep_list_nesting_is_capped() {
        let mut b = vec![10];
        name(&mut b, "");
        b.push(9);
        name(&mut b, "l");
        for _ in 0..5000 {
            b.push(9);
            b.extend(1i32.to_be_bytes());
        }
        assert!(parse(&b).is_none());
    }

    #[test]
    fn modified_utf8() {
        assert_eq!(decode_mutf8(b"abc"), "abc");
        assert_eq!(decode_mutf8(&[b'a', 0xC0, 0x80, b'b']), "a\0b");
        assert_eq!(decode_mutf8(&[0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80]), "\u{1F600}");
        assert_eq!(decode_mutf8(&[b'a', 0xFF, b'b']), "a\u{FFFD}b");
    }

    #[test]
    fn gzip_roundtrip() {
        use flate2::{Compression, write::GzEncoder};
        use std::io::Write;
        let mut enc = GzEncoder::new(Vec::new(), Compression::fast());
        enc.write_all(&sample()).expect("write");
        let gz = enc.finish().expect("finish");
        assert!(parse_maybe_gz(&gz).is_some());
        assert!(parse_maybe_gz(&gz[..gz.len() / 2]).is_none());
        assert!(parse_maybe_gz(&[0x1f, 0x8b, 1, 2, 3]).is_none());
    }
}
