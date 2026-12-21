//! Just enough protobuf for the Galaxy communication protocol: a field reader and writer.
//! Message layouts follow the public `gog_protocols` definitions.

/// A decoded field value.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Val<'a> {
    Varint(u64),
    Fixed64(u64),
    Fixed32(u32),
    Bytes(&'a [u8]),
}

/// Fields of one message, in wire order.
#[derive(Debug, Default)]
pub(crate) struct Fields<'a>(pub(crate) Vec<(u32, Val<'a>)>);

fn varint(buf: &[u8], pos: &mut usize) -> Option<u64> {
    let mut out = 0u64;
    for shift in (0..64).step_by(7) {
        let b = *buf.get(*pos)?;
        *pos += 1;
        out |= u64::from(b & 0x7f) << shift;
        if b & 0x80 == 0 {
            return Some(out);
        }
    }
    None
}

impl<'a> Fields<'a> {
    pub fn decode(buf: &'a [u8]) -> Option<Fields<'a>> {
        let mut out = Vec::new();
        let mut pos = 0;
        while pos < buf.len() {
            let key = varint(buf, &mut pos)?;
            let field = u32::try_from(key >> 3).ok()?;
            let v = match key & 7 {
                0 => Val::Varint(varint(buf, &mut pos)?),
                1 => {
                    let b = buf.get(pos..pos + 8)?;
                    pos += 8;
                    Val::Fixed64(u64::from_le_bytes(b.try_into().ok()?))
                }
                2 => {
                    let len = usize::try_from(varint(buf, &mut pos)?).ok()?;
                    let b = buf.get(pos..pos.checked_add(len)?)?;
                    pos += len;
                    Val::Bytes(b)
                }
                5 => {
                    let b = buf.get(pos..pos + 4)?;
                    pos += 4;
                    Val::Fixed32(u32::from_le_bytes(b.try_into().ok()?))
                }
                _ => return None,
            };
            out.push((field, v));
        }
        Some(Fields(out))
    }

    fn last(&self, field: u32) -> Option<Val<'a>> {
        self.0
            .iter()
            .rev()
            .find(|(f, _)| *f == field)
            .map(|(_, v)| *v)
    }

    /// Integer field (varint or fixed).
    pub fn u64(&self, field: u32) -> Option<u64> {
        match self.last(field)? {
            Val::Varint(v) | Val::Fixed64(v) => Some(v),
            Val::Fixed32(v) => Some(u64::from(v)),
            Val::Bytes(_) => None,
        }
    }

    pub fn u32(&self, field: u32) -> Option<u32> {
        self.u64(field).map(|v| v as u32)
    }

    /// `int32` (negative values are sign-extended varints).
    pub fn i32(&self, field: u32) -> Option<i32> {
        self.u64(field).map(|v| v as i64 as i32)
    }

    pub fn f32(&self, field: u32) -> Option<f32> {
        match self.last(field)? {
            Val::Fixed32(v) => Some(f32::from_bits(v)),
            _ => None,
        }
    }

    pub fn str(&self, field: u32) -> Option<&'a str> {
        match self.last(field)? {
            Val::Bytes(b) => std::str::from_utf8(b).ok(),
            _ => None,
        }
    }
}

/// Message builder.
#[derive(Debug, Default)]
pub(crate) struct Writer(Vec<u8>);

impl Writer {
    pub fn new() -> Self {
        Writer(Vec::new())
    }

    fn raw_varint(&mut self, mut v: u64) {
        while v >= 0x80 {
            self.0.push((v as u8) | 0x80);
            v >>= 7;
        }
        self.0.push(v as u8);
    }

    fn key(&mut self, field: u32, wire: u8) {
        self.raw_varint((u64::from(field) << 3) | u64::from(wire));
    }

    pub fn varint(&mut self, field: u32, v: u64) -> &mut Self {
        self.key(field, 0);
        self.raw_varint(v);
        self
    }

    pub fn int32(&mut self, field: u32, v: i32) -> &mut Self {
        self.varint(field, v as i64 as u64)
    }

    pub fn bool(&mut self, field: u32, v: bool) -> &mut Self {
        self.varint(field, u64::from(v))
    }

    pub fn fixed64(&mut self, field: u32, v: u64) -> &mut Self {
        self.key(field, 1);
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn fixed32(&mut self, field: u32, v: u32) -> &mut Self {
        self.key(field, 5);
        self.0.extend_from_slice(&v.to_le_bytes());
        self
    }

    pub fn float(&mut self, field: u32, v: f32) -> &mut Self {
        self.fixed32(field, v.to_bits())
    }

    pub fn bytes(&mut self, field: u32, v: &[u8]) -> &mut Self {
        self.key(field, 2);
        self.raw_varint(v.len() as u64);
        self.0.extend_from_slice(v);
        self
    }

    pub fn string(&mut self, field: u32, v: &str) -> &mut Self {
        self.bytes(field, v.as_bytes())
    }

    pub fn finish(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.0)
    }
}

/// `gog.protocols.pb.Header`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Header {
    pub sort: u32,
    pub kind: u32,
    pub size: u32,
    pub oseq: Option<u32>,
    /// Extension 100: the `oseq` this message answers.
    pub rseq: Option<u32>,
    /// Extension 101: status code (absent = 200).
    pub code: Option<u32>,
}

impl Header {
    pub fn decode(buf: &[u8]) -> Option<Header> {
        let f = Fields::decode(buf)?;
        Some(Header {
            sort: f.u32(1)?,
            kind: f.u32(2)?,
            size: f.u32(3).unwrap_or(0),
            oseq: f.u32(4),
            rseq: f.u32(100),
            code: f.u32(101),
        })
    }

    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.varint(1, u64::from(self.sort))
            .varint(2, u64::from(self.kind))
            .varint(3, u64::from(self.size));
        if let Some(o) = self.oseq {
            w.varint(4, u64::from(o));
        }
        if let Some(r) = self.rseq {
            w.varint(100, u64::from(r));
        }
        if let Some(c) = self.code {
            w.varint(101, u64::from(c));
        }
        w.finish()
    }
}

/// A whole frame: big-endian `u16` header length, header, payload.
pub(crate) fn frame(header: &Header, payload: &[u8]) -> Vec<u8> {
    let mut h = header.clone();
    h.size = payload.len() as u32;
    let hb = h.encode();
    let mut out = Vec::with_capacity(2 + hb.len() + payload.len());
    out.extend_from_slice(&(hb.len() as u16).to_be_bytes());
    out.extend_from_slice(&hb);
    out.extend_from_slice(payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_all_wire_types() {
        let buf = Writer::new()
            .varint(1, 300)
            .int32(2, -5)
            .fixed64(3, 0x0200_0000_0000_0001)
            .float(4, 1.5)
            .string(5, "héllo")
            .bool(6, true)
            .finish();
        let f = Fields::decode(&buf).unwrap();
        assert_eq!(f.u64(1), Some(300));
        assert_eq!(f.i32(2), Some(-5));
        assert_eq!(f.u64(3), Some(0x0200_0000_0000_0001));
        assert_eq!(f.f32(4), Some(1.5));
        assert_eq!(f.str(5), Some("héllo"));
        assert_eq!(f.u64(6), Some(1));
        assert_eq!(f.u64(9), None);
        assert!(Fields::decode(&[0x0a, 0x05, 1]).is_none(), "truncated");
    }

    #[test]
    fn header_and_frame() {
        let h = Header {
            sort: 1,
            kind: 4,
            size: 0,
            oseq: None,
            rseq: Some(7),
            code: None,
        };
        let f = frame(&h, b"abc");
        let hl = u16::from_be_bytes([f[0], f[1]]) as usize;
        let back = Header::decode(&f[2..2 + hl]).unwrap();
        assert_eq!(back.size, 3);
        assert_eq!(back.rseq, Some(7));
        assert_eq!(&f[2 + hl..], b"abc");
    }
}
