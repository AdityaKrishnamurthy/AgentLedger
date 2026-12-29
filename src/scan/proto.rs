//! Just enough protobuf to read Antigravity's conversation blobs: walk the
//! top-level fields of a message without a schema.

#[derive(Clone, Copy)]
pub enum Val<'a> {
    Int(u64),
    Bytes(&'a [u8]),
}

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let mut r = 0u64;
    let mut shift = 0;
    loop {
        let x = *b.get(*i)?;
        *i += 1;
        if shift < 64 {
            r |= ((x & 0x7f) as u64) << shift;
        }
        if x < 0x80 {
            return Some(r);
        }
        shift += 7;
        if shift > 70 {
            return None;
        }
    }
}

/// Every (field number, value) pair of `b`, or `None` if it is not a
/// well-formed message.
pub fn fields(b: &[u8]) -> Option<Vec<(u32, Val<'_>)>> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let key = varint(b, &mut i)?;
        let (num, wt) = ((key >> 3) as u32, key & 7);
        if num == 0 {
            return None;
        }
        match wt {
            0 => out.push((num, Val::Int(varint(b, &mut i)?))),
            1 => i = i.checked_add(8).filter(|&e| e <= b.len())?,
            2 => {
                let len = varint(b, &mut i)? as usize;
                let end = i.checked_add(len).filter(|&e| e <= b.len())?;
                out.push((num, Val::Bytes(&b[i..end])));
                i = end;
            }
            5 => i = i.checked_add(4).filter(|&e| e <= b.len())?,
            _ => return None,
        }
    }
    Some(out)
}

pub struct Msg<'a>(pub Vec<(u32, Val<'a>)>);

impl<'a> Msg<'a> {
    pub fn parse(b: &'a [u8]) -> Option<Msg<'a>> {
        fields(b).map(Msg)
    }

    pub fn int(&self, n: u32) -> u64 {
        self.0
            .iter()
            .find_map(|(k, v)| match v {
                Val::Int(x) if *k == n => Some(*x),
                _ => None,
            })
            .unwrap_or(0)
    }

    pub fn all_bytes(&self, n: u32) -> impl Iterator<Item = &'a [u8]> + '_ {
        self.0.iter().filter_map(move |(k, v)| match v {
            Val::Bytes(b) if *k == n => Some(*b),
            _ => None,
        })
    }

    pub fn bytes(&self, n: u32) -> Option<&'a [u8]> {
        self.all_bytes(n).next()
    }

    pub fn msg(&self, n: u32) -> Option<Msg<'a>> {
        self.bytes(n).and_then(Msg::parse)
    }

    pub fn text(&self, n: u32) -> Option<&'a str> {
        self.bytes(n)
            .and_then(|b| std::str::from_utf8(b).ok())
            .filter(|s| !s.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_ints_strings_and_nested_messages() {
        // {1: 150, 2: "hi", 3: {1: 7}}
        let b = [
            0x08, 0x96, 0x01, 0x12, 0x02, b'h', b'i', 0x1a, 0x02, 0x08, 0x07,
        ];
        let m = Msg::parse(&b).unwrap();
        assert_eq!(m.int(1), 150);
        assert_eq!(m.text(2), Some("hi"));
        assert_eq!(m.msg(3).unwrap().int(1), 7);
        assert!(Msg::parse(&[0x12, 0x09, 0x01]).is_none());
    }
}
