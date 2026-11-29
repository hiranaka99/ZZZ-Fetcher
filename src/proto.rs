//! Minimal strict protobuf wire-format parser producing an unknown-field tree,
//! plus the per-field XOR de-obfuscation driven by the `nap.json` protocol dump.
//!
//! ZZZ messages are protobuf with individual scalar fields XORed against
//! per-field constants (and nested messages recursively). We never need typed
//! access to whole messages — only specific field numbers from the datamine —
//! so an unknown-field tree is exactly the right representation.

use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};
use std::sync::LazyLock;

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
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn remaining(&self) -> usize {
        self.data.len() - self.pos
    }

    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.pos.checked_add(n)?;
        if end > self.data.len() {
            return None;
        }
        let out = &self.data[self.pos..end];
        self.pos = end;
        Some(out)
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
    let mut cur = Cursor::new(data);
    let mut out = Vec::new();
    parse_level(&mut cur, &mut out, None, 0)?;
    if cur.remaining() != 0 {
        return Err(ProtoError::TruncatedField);
    }
    Ok(out)
}

fn parse_level(
    cur: &mut Cursor,
    out: &mut Vec<UfsField>,
    group: Option<u32>,
    depth: usize,
) -> Result<(), ProtoError> {
    if depth > 100 {
        return Err(ProtoError::NestingLimit);
    }
    loop {
        if cur.remaining() == 0 {
            return if group.is_some() {
                Err(ProtoError::UnterminatedGroup)
            } else {
                Ok(())
            };
        }

        let (number, wire_type) = cur.read_tag()?;
        match wire_type {
            0 => out.push(UfsField {
                number,
                value: FieldValue::Varint(cur.read_varint()?),
            }),
            1 => {
                let b = cur.take(8).ok_or(ProtoError::TruncatedField)?;
                out.push(UfsField {
                    number,
                    value: FieldValue::Fixed64(u64::from_le_bytes(b.try_into().unwrap())),
                });
            }
            2 => {
                let len =
                    usize::try_from(cur.read_varint()?).map_err(|_| ProtoError::TruncatedField)?;
                let b = cur.take(len).ok_or(ProtoError::TruncatedField)?;
                out.push(UfsField {
                    number,
                    value: FieldValue::Bytes(b.to_vec()),
                });
            }
            3 => {
                let mut nested = Vec::new();
                parse_level(cur, &mut nested, Some(number), depth + 1)?;
                out.push(UfsField {
                    number,
                    value: FieldValue::Group(nested),
                });
            }
            4 => {
                return match group {
                    Some(expected) if expected == number => Ok(()),
                    Some(_) => Err(ProtoError::MismatchedGroup),
                    None => Err(ProtoError::UnexpectedEndGroup),
                };
            }
            5 => {
                let b = cur.take(4).ok_or(ProtoError::TruncatedField)?;
                out.push(UfsField {
                    number,
                    value: FieldValue::Fixed32(u32::from_le_bytes(b.try_into().unwrap())),
                });
            }
            wt => return Err(ProtoError::BadWireType(wt)),
        }
    }
}

/// Test-only encoder for wire-format round trips and synthetic messages.
#[cfg(test)]
pub fn serialize(fields: &[UfsField]) -> Vec<u8> {
    let mut out = Vec::new();
    for f in fields {
        write_field(&mut out, f);
    }
    out
}

#[cfg(test)]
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

#[cfg(test)]
pub(crate) fn write_tag(out: &mut Vec<u8>, number: u32, wire_type: u8) {
    write_varint(out, ((number as u64) << 3) | wire_type as u64);
}

#[cfg(test)]
pub(crate) fn write_varint(out: &mut Vec<u8>, mut v: u64) {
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

    /// The varint value of a field truncated to `u32`, if this is one.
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
// Protocol entries (nap.json) and per-field XOR transform
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
pub struct ProtoField {
    pub number: u32,
    #[serde(rename = "type")]
    pub ty: String,
    #[serde(rename = "xor_value")]
    pub xor_value: Option<u32>,
    #[serde(default)]
    pub is_native_type: bool,
    #[serde(default)]
    pub is_enum: bool,
}

#[derive(Debug, Deserialize)]
pub struct ProtoEntry {
    #[serde(default)]
    pub cmd_id: Option<u16>,
    pub name: String,
    #[serde(default)]
    pub fields: Vec<ProtoField>,
}

impl ProtoEntry {
    /// The field carrying a response's status code: its only `int32`.
    ///
    /// The upstream datamine does not name this field, so the rule lives here
    /// and `cargo xtask update-assets` rejects any asset refresh in which an
    /// inventory response stops having exactly one `int32`.
    #[must_use]
    pub fn status_field(&self) -> Option<u32> {
        let mut candidates = self.fields.iter().filter(|f| f.ty == "int32");
        match (candidates.next(), candidates.next()) {
            (Some(status), None) => Some(status.number),
            _ => None,
        }
    }
}

/// The full protocol table loaded from `assets/nap.json`.
#[derive(Debug)]
pub struct Protocol {
    entries: Vec<ProtoEntry>,
    by_cmd: BTreeMap<u16, usize>,
    by_name: HashMap<String, usize>,
}

impl Protocol {
    /// The embedded protocol table, parsed once (`nap.json` is about 2 MB).
    #[must_use]
    pub fn get() -> &'static Self {
        static PROTOCOL: LazyLock<Protocol> = LazyLock::new(|| {
            let entries: Vec<ProtoEntry> =
                serde_json::from_str(include_str!("../assets/nap.json")).expect("invalid nap.json");
            let mut by_cmd = BTreeMap::new();
            let mut by_name = HashMap::new();
            for (i, e) in entries.iter().enumerate() {
                if let Some(cmd) = e.cmd_id {
                    by_cmd.insert(cmd, i);
                }
                by_name.insert(e.name.clone(), i);
            }
            Protocol {
                entries,
                by_cmd,
                by_name,
            }
        });
        &PROTOCOL
    }

    #[must_use]
    pub fn entry_by_cmd(&self, cmd: u16) -> Option<&ProtoEntry> {
        self.by_cmd.get(&cmd).map(|&i| &self.entries[i])
    }

    #[must_use]
    pub fn entry_by_name(&self, name: &str) -> Option<&ProtoEntry> {
        self.by_name.get(name).map(|&i| &self.entries[i])
    }
}

/// Apply the per-field XOR de-obfuscation in place.
///
/// Mirrors `xorProtoFields` from the reference scanner: scalar fields are
/// XORed with their `xor_value`; nested message fields are parsed, recursed
/// into (by type name) and retained as decoded message fields.
pub fn apply_xor(
    fields: &mut [UfsField],
    proto: &Protocol,
    entry: &ProtoEntry,
) -> Result<(), ProtoError> {
    transform(fields, proto, entry, 0)
}

fn transform(
    fields: &mut [UfsField],
    proto: &Protocol,
    entry: &ProtoEntry,
    depth: usize,
) -> Result<(), ProtoError> {
    if depth > 100 {
        return Err(ProtoError::NestingLimit);
    }
    for f in fields.iter_mut() {
        let Some(nf) = entry.fields.iter().find(|nf| nf.number == f.number) else {
            continue;
        };

        if !nf.is_native_type && !nf.is_enum {
            let FieldValue::Bytes(bytes) = &f.value else {
                return Err(ProtoError::Schema(format!(
                    "{}.{}: expected message",
                    entry.name, f.number
                )));
            };
            let nested_entry = proto
                .entry_by_name(&nf.ty)
                .ok_or_else(|| ProtoError::Schema(format!("missing type {}", nf.ty)))?;
            let mut nested = parse_strict(bytes)?;
            transform(&mut nested, proto, nested_entry, depth + 1)?;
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
        let mut v = Vec::new();
        write_tag(&mut v, 1, 2);
        write_varint(&mut v, 100); // claims 100 bytes, provides none
        assert!(parse_strict(&v).is_err());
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
        let mut v = Vec::new();
        write_tag(&mut v, 1, 3); // start group
        assert!(parse_strict(&v).is_err());
    }

    #[test]
    fn parses_group_roundtrip() {
        let mut v = Vec::new();
        write_tag(&mut v, 1, 3); // start group 1
        write_tag(&mut v, 2, 0);
        write_varint(&mut v, 9);
        write_tag(&mut v, 1, 4); // end group 1
        let fields = parse_strict(&v).unwrap();
        assert_eq!(fields.len(), 1);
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
        let proto = Protocol::get();

        let dm = crate::assets::Datamine::get();
        let cmd_entry = proto.entry_by_cmd(dm.cmd_get_avatar_data_sc_rsp).unwrap();
        let agent_type = &cmd_entry
            .fields
            .iter()
            .find(|f| f.number == dm.agent_data.agents)
            .unwrap()
            .ty;
        let agent_entry = proto.entry_by_name(agent_type).expect("agent type");
        let xor = |number| {
            u64::from(
                agent_entry
                    .fields
                    .iter()
                    .find(|f| f.number == number)
                    .unwrap()
                    .xor_value
                    .unwrap(),
            )
        };

        let mut agent_bytes = Vec::new();
        write_tag(&mut agent_bytes, dm.agent_info.id, 0);
        write_varint(&mut agent_bytes, 1021 ^ xor(dm.agent_info.id));
        write_tag(&mut agent_bytes, dm.agent_info.level, 0);
        write_varint(&mut agent_bytes, 60 ^ xor(dm.agent_info.level));

        let mut body = Vec::new();
        write_tag(&mut body, dm.agent_data.agents, 2);
        write_varint(&mut body, agent_bytes.len() as u64);
        body.extend_from_slice(&agent_bytes);

        let mut fields = parse_strict(&body).unwrap();
        apply_xor(&mut fields, proto, cmd_entry).unwrap();

        let FieldValue::Message(agent_fields) = &fields
            .iter()
            .find(|f| f.number == dm.agent_data.agents)
            .unwrap()
            .value
        else {
            panic!("expected retained message")
        };
        assert_eq!(get_varint(agent_fields, dm.agent_info.id), Some(1021));
        assert_eq!(get_varint(agent_fields, dm.agent_info.level), Some(60));
    }

    #[test]
    fn protocol_loads() {
        let proto = Protocol::get();
        let dm = crate::assets::Datamine::get();
        for cmd in [
            dm.cmd_get_equip_data_sc_rsp,
            dm.cmd_get_weapon_data_sc_rsp,
            dm.cmd_get_avatar_data_sc_rsp,
            dm.cmd_player_get_token_sc_rsp,
        ] {
            let entry = proto.entry_by_cmd(cmd).expect("inventory/login command");
            for field in &entry.fields {
                assert!(!field.ty.is_empty());
                if !field.is_native_type && !field.is_enum {
                    assert!(proto.entry_by_name(&field.ty).is_some());
                }
            }
        }
    }

    #[test]
    fn malformed_nested_message_is_an_error() {
        let proto = Protocol::get();
        let dm = crate::assets::Datamine::get();
        let entry = proto.entry_by_cmd(dm.cmd_get_avatar_data_sc_rsp).unwrap();
        let mut fields = vec![UfsField {
            number: dm.agent_data.agents,
            value: FieldValue::Bytes(vec![0xff]),
        }];
        assert!(apply_xor(&mut fields, proto, entry).is_err());
        let mut fields = vec![UfsField {
            number: dm.agent_data.agents,
            value: FieldValue::Varint(1),
        }];
        assert!(apply_xor(&mut fields, proto, entry).is_err());
    }
}
