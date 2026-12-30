//! Minimal strict protobuf wire-format parser producing an unknown-field tree,
//! plus the per-field XOR de-obfuscation driven by the protocol pair's schemas.
//!
//! ZZZ messages are protobuf with individual scalar fields XORed against
//! per-field constants (and nested messages recursively). We never need typed
//! access to whole messages — only specific field numbers from the datamine —
//! so an unknown-field tree is exactly the right representation.

use protocol_pair::{MessageSchema, ProtocolPair};

// ---------------------------------------------------------------------------
// Wire format
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum FieldValue {
    Varint(u64),
    Fixed32(u32),
    Fixed64(u64),
    Bytes(Vec<u8>),
    Message(Vec<UfsField>),
    Group(Vec<UfsField>),
}

#[derive(Debug, Clone)]
pub struct UfsField {
    pub number: u32,
    pub value: FieldValue,
}

#[derive(Debug, thiserror::Error)]
pub enum ProtoError {
    #[error("truncated varint")]
    TruncatedVarint,
    #[error("varint too long")]
    VarintTooLong,
    #[error("truncated field data")]
    TruncatedField,
    #[error("invalid wire type {0}")]
    BadWireType(u8),
    #[error("unexpected end-group at top level")]
    UnexpectedEndGroup,
    #[error("unterminated group")]
    UnterminatedGroup,
    #[error("invalid protobuf field tag")]
    InvalidTag,
    #[error("end-group field does not match start-group")]
    MismatchedGroup,
    #[error("protobuf nesting limit exceeded")]
    NestingLimit,
    #[error("protocol schema error: {0}")]
    Schema(String),
}

struct Cursor<'a> {
    remaining: &'a [u8],
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let (prefix, rest) = self.remaining.split_at_checked(n)?;
        self.remaining = rest;
        Some(prefix)
    }

    fn read_varint(&mut self) -> Result<u64, ProtoError> {
        let mut result: u64 = 0;
        for shift in (0..=63).step_by(7) {
            let b = self.take(1).ok_or(ProtoError::TruncatedVarint)?[0];
            if shift == 63 && b > 1 {
                return Err(ProtoError::VarintTooLong);
            }
            result |= ((b & 0x7F) as u64) << shift;
            if b & 0x80 == 0 {
                return Ok(result);
            }
        }
        Err(ProtoError::VarintTooLong)
    }

    fn read_tag(&mut self) -> Result<(u32, u8), ProtoError> {
        let v = u32::try_from(self.read_varint()?).map_err(|_| ProtoError::InvalidTag)?;
        if v >> 3 == 0 {
            return Err(ProtoError::InvalidTag);
        }
        Ok((v >> 3, (v & 0x7) as u8))
    }
}

/// Strictly parse a protobuf message into an unknown-field tree.
///
/// Fails on truncated data, overlong varints, length overruns, unbalanced
/// groups and invalid wire types — mirroring how the reference scanner uses
/// `UnknownFieldSet::ParseFromArray` as a validity check.
pub fn parse_strict(data: &[u8]) -> Result<Vec<UfsField>, ProtoError> {
    parse_level(&mut Cursor { remaining: data }, None, 0)
}

/// Parse a proto3 packed repeated varint byte slice into raw `u64` values.
pub fn parse_packed_varints(data: &[u8]) -> Result<Vec<u64>, ProtoError> {
    let mut cur = Cursor { remaining: data };
    let mut values = Vec::new();
    while !cur.remaining.is_empty() {
        values.push(cur.read_varint()?);
    }
    Ok(values)
}

fn parse_level(
    cur: &mut Cursor,
    group: Option<u32>,
    depth: usize,
) -> Result<Vec<UfsField>, ProtoError> {
    if depth > 100 {
        return Err(ProtoError::NestingLimit);
    }
    let mut out = Vec::new();
    while !cur.remaining.is_empty() {
        let (number, wire_type) = cur.read_tag()?;
        let value = match wire_type {
            0 => FieldValue::Varint(cur.read_varint()?),
            1 => {
                let b = cur.take(8).ok_or(ProtoError::TruncatedField)?;
                FieldValue::Fixed64(u64::from_le_bytes(b.try_into().unwrap()))
            }
            2 => {
                let len =
                    usize::try_from(cur.read_varint()?).map_err(|_| ProtoError::TruncatedField)?;
                let b = cur.take(len).ok_or(ProtoError::TruncatedField)?;
                FieldValue::Bytes(b.to_vec())
            }
            3 => FieldValue::Group(parse_level(cur, Some(number), depth + 1)?),
            4 => {
                return match group {
                    Some(expected) if expected == number => Ok(out),
                    Some(_) => Err(ProtoError::MismatchedGroup),
                    None => Err(ProtoError::UnexpectedEndGroup),
                };
            }
            5 => {
                let b = cur.take(4).ok_or(ProtoError::TruncatedField)?;
                FieldValue::Fixed32(u32::from_le_bytes(b.try_into().unwrap()))
            }
            wt => return Err(ProtoError::BadWireType(wt)),
        };
        out.push(UfsField { number, value });
    }
    if group.is_some() {
        Err(ProtoError::UnterminatedGroup)
    } else {
        Ok(out)
    }
}

/// Test-only encoder for wire-format round trips and synthetic messages.
#[cfg(any(test, feature = "testutil"))]
pub fn serialize(fields: &[UfsField]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        write_field(&mut out, f);
    }
    out
}

#[cfg(any(test, feature = "testutil"))]
fn write_field(out: &mut Vec<u8>, f: &UfsField) {
    match &f.value {
        FieldValue::Varint(v) => {
            write_tag(out, f.number, 0);
            write_varint(out, *v);
        }
        FieldValue::Fixed64(v) => {
            write_tag(out, f.number, 1);
            out.extend_from_slice(&v.to_le_bytes());
        }
        FieldValue::Bytes(b) => {
            write_tag(out, f.number, 2);
            write_varint(out, b.len() as u64);
            out.extend_from_slice(b);
        }
        FieldValue::Message(fields) => {
            let bytes = serialize(fields);
            write_tag(out, f.number, 2);
            write_varint(out, bytes.len() as u64);
            out.extend_from_slice(&bytes);
        }
        FieldValue::Group(nested) => {
            write_tag(out, f.number, 3);
            for nf in nested {
                write_field(out, nf);
            }
            write_tag(out, f.number, 4);
        }
        FieldValue::Fixed32(v) => {
            write_tag(out, f.number, 5);
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

#[cfg(any(test, feature = "testutil"))]
pub fn write_tag(out: &mut Vec<u8>, number: u32, wire_type: u8) {
    write_varint(out, ((number as u64) << 3) | wire_type as u64);
}

#[cfg(any(test, feature = "testutil"))]
pub fn write_varint(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

// ---------------------------------------------------------------------------
// Field extraction helpers
// ---------------------------------------------------------------------------

impl UfsField {
    /// Nested fields retained from either schema messages or legacy wire groups.
    pub fn as_message(&self) -> Option<&[UfsField]> {
        match &self.value {
            FieldValue::Message(fields) | FieldValue::Group(fields) => Some(fields),
            _ => None,
        }
    }
    /// The raw bytes of a length-delimited field, if this is one.
    #[must_use]
    pub fn as_bytes(&self) -> Option<&[u8]> {
        match &self.value {
            FieldValue::Bytes(b) => Some(b),
            _ => None,
        }
    }

    /// The varint value of a field, if this is one.
    #[must_use]
    pub fn as_varint(&self) -> Option<u64> {
        match &self.value {
            FieldValue::Varint(v) => Some(*v),
            _ => None,
        }
    }

    /// The varint value if it fits in a `u32`.
    #[must_use]
    pub fn as_u32(&self) -> Option<u32> {
        self.as_varint().and_then(|v| u32::try_from(v).ok())
    }
}

/// First varint field with the given number.
#[must_use]
#[cfg(test)]
pub fn get_varint(fields: &[UfsField], number: u32) -> Option<u64> {
    fields
        .iter()
        .find(|f| f.number == number)
        .and_then(|f| f.as_varint())
}

// ---------------------------------------------------------------------------
// Per-field XOR transform
// ---------------------------------------------------------------------------

/// Apply the per-field XOR de-obfuscation in place.
///
/// Mirrors `xorProtoFields` from the reference scanner: scalar fields are
/// XORed with their `xor_value`; nested message fields are parsed, recursed
/// into (by type name) and retained as decoded message fields.
pub fn apply_xor(
    fields: &mut [UfsField],
    pair: &ProtocolPair,
    schema: &MessageSchema,
) -> Result<(), ProtoError> {
    transform(fields, pair, schema, 0)
}

fn transform(
    fields: &mut [UfsField],
    pair: &ProtocolPair,
    schema: &MessageSchema,
    depth: usize,
) -> Result<(), ProtoError> {
    if depth > 100 {
        return Err(ProtoError::NestingLimit);
    }
    for f in fields.iter_mut() {
        let Some(nf) = schema.field(f.number) else {
            continue;
        };

        if nf.is_message() {
            let FieldValue::Bytes(bytes) = &f.value else {
                return Err(ProtoError::Schema(format!(
                    "{}.{}: expected message",
                    schema.name, f.number
                )));
            };
            let nested_schema = pair
                .schema_by_name(&nf.ty)
                .ok_or_else(|| ProtoError::Schema(format!("missing type {}", nf.ty)))?;
            let mut nested = parse_strict(bytes)?;
            transform(&mut nested, pair, nested_schema, depth + 1)?;
            f.value = FieldValue::Message(nested);
        } else if let Some(x) = nf.xor_value {
            match &mut f.value {
                FieldValue::Varint(v) => *v ^= x as u64,
                FieldValue::Fixed32(v) => *v ^= x,
                FieldValue::Fixed64(v) => *v ^= x as u64,
                _ => {}
            }
        }
    }
    Ok(())
}

/// Decode one entry of a `map<uint32, value_type>` field, which [`apply_xor`]
/// leaves as raw bytes. An omitted key or value has its protobuf default.
pub fn map_entry(
    bytes: &[u8],
    pair: &ProtocolPair,
    value_type: &str,
) -> Result<(u32, Vec<UfsField>), ProtoError> {
    let schema = pair
        .schema_by_name(value_type)
        .ok_or_else(|| ProtoError::Schema(format!("missing type {value_type}")))?;
    let (mut key, mut value) = (0, Vec::new());
    for field in parse_strict(bytes)? {
        match field.number {
            1 => {
                key = field
                    .as_u32()
                    .ok_or_else(|| ProtoError::Schema("expected uint32 map key".into()))?;
            }
            2 => {
                let bytes = field
                    .as_bytes()
                    .ok_or_else(|| ProtoError::Schema("expected message map value".into()))?;
                value = parse_strict(bytes)?;
                apply_xor(&mut value, pair, schema)?;
            }
            _ => {}
        }
    }
    Ok((key, value))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_varints() {
        // field 1 (varint) = 150, field 2 (varint) = 4078
        let mut v = Vec::new();
        write_tag(&mut v, 1, 0);
        write_varint(&mut v, 150);
        write_tag(&mut v, 2, 0);
        write_varint(&mut v, 4078);

        let fields = parse_strict(&v).unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(get_varint(&fields, 1), Some(150));
        assert_eq!(get_varint(&fields, 2), Some(4078));
    }

    #[test]
    fn parses_64bit_varint() {
        let mut v = Vec::new();
        write_tag(&mut v, 3, 0);
        write_varint(&mut v, u64::MAX);
        let fields = parse_strict(&v).unwrap();
        assert_eq!(get_varint(&fields, 3), Some(u64::MAX));
        assert_eq!(fields[0].as_u32(), None);
    }

    #[test]
    fn parses_nested_message() {
        // outer: field 10 (message) containing {field 5 varint = 7}
        let mut inner = Vec::new();
        write_tag(&mut inner, 5, 0);
        write_varint(&mut inner, 7);
        let mut outer = Vec::new();
        write_tag(&mut outer, 10, 2);
        write_varint(&mut outer, inner.len() as u64);
        outer.extend_from_slice(&inner);

        let fields = parse_strict(&outer).unwrap();
        assert_eq!(fields.len(), 1);
        let bytes = fields[0].as_bytes().expect("length-delimited");
        let nested = parse_strict(bytes).unwrap();
        assert_eq!(get_varint(&nested, 5), Some(7));
    }

    #[test]
    fn rejects_truncated_varint() {
        let data = [0x08u8, 0x80]; // tag field1 varint, continuation bit set, no more bytes
        assert!(parse_strict(&data).is_err());
    }

    #[test]
    fn rejects_invalid_field_numbers_and_overflowing_varints() {
        assert!(parse_strict(&[0, 0]).is_err(), "field zero is invalid");
        let mut invalid_tag = Vec::new();
        write_varint(&mut invalid_tag, 1u64 << 32);
        invalid_tag.push(0);
        assert!(parse_strict(&invalid_tag).is_err());
        let mut overflow = vec![8];
        overflow.extend_from_slice(&[0xff; 9]);
        overflow.push(2);
        assert!(parse_strict(&overflow).is_err());
    }

    #[test]
    fn rejects_mismatched_and_excessively_nested_groups() {
        assert!(parse_strict(&[0x0b, 0x14]).is_err());
        let mut deep = vec![0x0b; 101];
        deep.extend_from_slice(&[0x0c; 101]);
        assert!(parse_strict(&deep).is_err());
    }

    #[test]
    fn rejects_length_overrun() {
        for len in [100, u64::MAX] {
            let mut v = Vec::new();
            write_tag(&mut v, 1, 2);
            write_varint(&mut v, len);
            assert!(matches!(parse_strict(&v), Err(ProtoError::TruncatedField)));
        }
    }

    #[test]
    fn rejects_bad_wire_type() {
        let data = [0x0eu8, 0x01]; // field 1, wire type 6
        assert!(matches!(
            parse_strict(&data),
            Err(ProtoError::BadWireType(6))
        ));
    }

    #[test]
    fn rejects_unbalanced_group() {
        assert!(matches!(
            parse_strict(&[0x0b]),
            Err(ProtoError::UnterminatedGroup)
        ));
        assert!(matches!(
            parse_strict(&[0x0c]),
            Err(ProtoError::UnexpectedEndGroup)
        ));
    }

    #[test]
    fn parses_group_roundtrip() {
        let mut v = Vec::new();
        write_tag(&mut v, 1, 3); // start group 1
        write_tag(&mut v, 2, 0);
        write_varint(&mut v, 9);
        write_tag(&mut v, 1, 4); // end group 1
        write_tag(&mut v, 3, 0);
        write_varint(&mut v, 7);
        let fields = parse_strict(&v).unwrap();
        assert_eq!(fields.len(), 2);
        assert_eq!(get_varint(&fields, 3), Some(7));
        match &fields[0].value {
            FieldValue::Group(nested) => assert_eq!(get_varint(nested, 2), Some(9)),
            other => panic!("expected group, got {other:?}"),
        }
        // re-serialization is stable
        let reser = serialize(&fields);
        assert_eq!(reser, v);
    }

    #[test]
    fn fixed32_and_64() {
        let mut v = Vec::new();
        write_tag(&mut v, 1, 5);
        v.extend_from_slice(&0xDEAD_BEEFu32.to_le_bytes());
        write_tag(&mut v, 2, 1);
        v.extend_from_slice(&0x1122_3344_5566_7788u64.to_le_bytes());
        let fields = parse_strict(&v).unwrap();
        assert!(matches!(&fields[0].value, FieldValue::Fixed32(0xDEAD_BEEF)));
        assert!(matches!(
            &fields[1].value,
            FieldValue::Fixed64(0x1122_3344_5566_7788)
        ));
    }

    #[test]
    fn xor_transform_scalars_and_nested() {
        let pair = crate::assets::embedded_pair();
        let agents = &pair.inventory().agents;
        let layout = &agents.layout;
        let rsp = pair.schema_by_cmd(agents.cmd).unwrap();
        let agent_schema = pair
            .schema_by_name(&rsp.field(agents.items_field).unwrap().ty)
            .expect("agent type");
        let xor = |number| u64::from(agent_schema.field(number).unwrap().xor_value.unwrap());

        let mut agent_bytes = Vec::new();
        write_tag(&mut agent_bytes, layout.id, 0);
        write_varint(&mut agent_bytes, 1021 ^ xor(layout.id));
        write_tag(&mut agent_bytes, layout.level, 0);
        write_varint(&mut agent_bytes, 60 ^ xor(layout.level));

        let mut body = Vec::new();
        write_tag(&mut body, agents.items_field, 2);
        write_varint(&mut body, agent_bytes.len() as u64);
        body.extend_from_slice(&agent_bytes);

        let mut fields = parse_strict(&body).unwrap();
        apply_xor(&mut fields, pair, rsp).unwrap();

        let FieldValue::Message(agent_fields) = &fields
            .iter()
            .find(|f| f.number == agents.items_field)
            .unwrap()
            .value
        else {
            panic!("expected retained message")
        };
        assert_eq!(get_varint(agent_fields, layout.id), Some(1021));
        assert_eq!(get_varint(agent_fields, layout.level), Some(60));
    }

    #[test]
    fn malformed_nested_message_is_an_error() {
        let pair = crate::assets::embedded_pair();
        let agents = &pair.inventory().agents;
        let rsp = pair.schema_by_cmd(agents.cmd).unwrap();
        let mut fields = vec![UfsField {
            number: agents.items_field,
            value: FieldValue::Bytes(vec![0xff]),
        }];
        assert!(apply_xor(&mut fields, pair, rsp).is_err());
        let mut fields = vec![UfsField {
            number: agents.items_field,
            value: FieldValue::Varint(1),
        }];
        assert!(apply_xor(&mut fields, pair, rsp).is_err());
    }

    #[test]
    fn xor_transform_skips_map_fields_in_player_sync() {
        let pair = crate::assets::embedded_pair();
        let sync = pair.player_sync().expect("bundled player sync layout");
        let sync_schema = pair.schema_by_cmd(sync.cmd).unwrap();
        let wengine_layout = &pair.inventory().wengines.layout;
        let bag_schema = pair
            .schema_by_name(&sync_schema.field(sync.bag_field).unwrap().ty)
            .unwrap();
        let wengine_schema = pair
            .schema_by_name(&bag_schema.field(sync.wengines_field).unwrap().ty)
            .unwrap();
        let xor = |num| u64::from(wengine_schema.field(num).unwrap().xor_value.unwrap());

        // Include map<uint32, ...> field #2 in bag alongside a real W-Engine entry.
        let map_entry = vec![
            UfsField {
                number: 1,
                value: FieldValue::Varint(1),
            },
            UfsField {
                number: 2,
                value: FieldValue::Varint(2),
            },
        ];
        let wengine = vec![
            UfsField {
                number: wengine_layout.id,
                value: FieldValue::Varint(12001 ^ xor(wengine_layout.id)),
            },
            UfsField {
                number: wengine_layout.uid,
                value: FieldValue::Varint(55 ^ xor(wengine_layout.uid)),
            },
        ];
        let bag = vec![
            UfsField {
                number: 2, // map<uint32, LFGBHAPILID>
                value: FieldValue::Bytes(serialize(&map_entry)),
            },
            UfsField {
                number: sync.wengines_field,
                value: FieldValue::Bytes(serialize(&wengine)),
            },
        ];
        let body = serialize(&[UfsField {
            number: sync.bag_field,
            value: FieldValue::Bytes(serialize(&bag)),
        }]);

        let mut fields = parse_strict(&body).unwrap();
        apply_xor(&mut fields, pair, sync_schema).unwrap();
        let bag_fields = fields[0].as_message().unwrap();
        let w_fields = bag_fields
            .iter()
            .find(|f| f.number == sync.wengines_field)
            .unwrap()
            .as_message()
            .unwrap();
        assert_eq!(get_varint(w_fields, wengine_layout.uid), Some(55));
    }
}
