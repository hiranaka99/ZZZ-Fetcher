//! ZZZ message framing: fixed 12-byte header + optional extra head + XORed body.
//!
//! Header layout (verified against AleXu224/zzz_packet_capture):
//! ```text
//! offset size field
//!      0   u32  magic bytes (raw, unused)
//!      4   u16  commandId    (big-endian on the wire)
//!      6   u16  headLength   (big-endian; extra header bytes after the fixed 12)
//!      8   u32  bodyLength   (big-endian)
//! ```
//! The protobuf body starts at `12 + headLength` and is XORed with the current
//! session pad (4096 bytes, MT19937_64). Before auth completes, bodies use the
//! region's *initial* pad.

use crate::crypto::mt64;
use crate::proto::{Protocol, UfsField, apply_xor, parse_strict};
use thiserror::Error;

pub const HEADER_SIZE: usize = 12;

#[derive(Debug, Error)]
pub enum MessageError {
    #[error("body failed strict protobuf parse after pad XOR")]
    BadProto,
    #[error("protobuf schema transform failed: {0}")]
    Schema(#[from] crate::proto::ProtoError),
}

/// A structurally split (still-XORed) game message.
#[derive(Debug)]
pub struct RawFrame {
    pub cmd: u16,
    /// The body bytes, still obfuscated with the active pad.
    pub body: Vec<u8>,
}

/// A decoded game message ready for field extraction.
#[derive(Debug)]
pub struct Message {
    pub cmd: u16,
    /// Decoded + de-XORed top-level protobuf fields (nap.json transform applied).
    pub fields: Vec<UfsField>,
}

/// Split a reassembled KCP payload into its command and raw (XORed) body.
#[must_use]
pub fn split_frame(payload: &[u8]) -> Option<RawFrame> {
    if payload.len() < HEADER_SIZE {
        return None;
    }
    let cmd = u16::from_be_bytes([payload[4], payload[5]]);
    let head_length = u16::from_be_bytes([payload[6], payload[7]]) as usize;
    let body_length = u32::from_be_bytes(payload[8..12].try_into().unwrap()) as usize;

    let start = HEADER_SIZE + head_length;
    if payload.len() < start + body_length {
        return None;
    }
    Some(RawFrame {
        cmd,
        body: payload[start..start + body_length].to_vec(),
    })
}

/// XOR a raw body with `pad` and parse it as strict protobuf.
fn decode_body(body: &[u8], pad: &[u8; mt64::PAD_SIZE]) -> Result<Vec<UfsField>, MessageError> {
    let mut dec = body.to_vec();
    mt64::xor_with_pad(&mut dec, pad);
    parse_strict(&dec).map_err(|_| MessageError::BadProto)
}

/// Decode a raw frame with the given pad. Returns `None` for unknown commands
/// (the body is still validated as protobuf), `Some(Message)` otherwise.
pub fn decode_frame(
    frame: &RawFrame,
    pad: &[u8; mt64::PAD_SIZE],
    proto: &Protocol,
) -> Result<Option<Message>, MessageError> {
    let Some(entry) = proto.entry_by_cmd(frame.cmd) else {
        decode_body(&frame.body, pad)?; // validate only
        return Ok(None);
    };

    let mut fields = decode_body(&frame.body, pad)?;
    apply_xor(&mut fields, proto, entry)?;

    Ok(Some(Message {
        cmd: frame.cmd,
        fields,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{write_tag, write_varint};

    /// Build a framed message: 12-byte header + body XORed with `pad`.
    fn frame(cmd: u16, head_length: u16, body: &[u8], pad: &[u8; mt64::PAD_SIZE]) -> Vec<u8> {
        let mut p = vec![0u8; HEADER_SIZE];
        p[0..4].copy_from_slice(b"ZZZ!"); // magic (unused)
        p[4..6].copy_from_slice(&cmd.to_be_bytes());
        p[6..8].copy_from_slice(&head_length.to_be_bytes());
        p[8..12].copy_from_slice(&(body.len() as u32).to_be_bytes());
        if head_length != 0 {
            p.extend(std::iter::repeat_n(0xAA, head_length as usize));
        }
        let mut xored = body.to_vec();
        mt64::xor_with_pad(&mut xored, pad);
        p.extend_from_slice(&xored);
        p
    }

    #[test]
    fn splits_frame() {
        let pad = mt64::generate_pad(1, true);
        let body = b"some protobuf bytes";
        let payload = frame(4528, 0, body, &pad);

        let raw = split_frame(&payload).unwrap();
        assert_eq!(raw.cmd, 4528);
        assert_eq!(raw.body.len(), body.len());

        // headLength shifts the body start.
        let payload = frame(4528, 4, body, &pad);
        let raw = split_frame(&payload).unwrap();
        assert_eq!(raw.cmd, 4528);
        assert_eq!(raw.body.len(), body.len());
    }

    #[test]
    fn decodes_known_command() {
        let proto = Protocol::load();
        let pad = mt64::generate_pad(0xDEAD_BEEF_CAFE_F00Du64, true);

        let dm = crate::assets::Datamine::load();
        let entry = proto.entry_by_cmd(dm.cmd_get_avatar_data_sc_rsp).unwrap();
        let field = entry
            .fields
            .iter()
            .find(|f| f.is_native_type && !f.repeated)
            .unwrap();
        let mut body = Vec::new();
        write_tag(&mut body, field.number, 0);
        write_varint(&mut body, 42 ^ u64::from(field.xor_value.unwrap()));

        let payload = frame(dm.cmd_get_avatar_data_sc_rsp, 0, &body, &pad);
        let raw = split_frame(&payload).unwrap();
        let msg = decode_frame(&raw, &pad, &proto)
            .unwrap()
            .expect("known cmd");
        assert_eq!(msg.cmd, dm.cmd_get_avatar_data_sc_rsp);
        assert_eq!(
            crate::proto::get_varint(&msg.fields, field.number),
            Some(42)
        );
    }

    #[test]
    fn unknown_command_still_validates() {
        let proto = Protocol::load();
        let pad = mt64::generate_pad(1, true);

        // Pick an absent command; IDs can become assigned in later game versions.
        let unknown_cmd = (0..=u16::MAX)
            .find(|&cmd| proto.entry_by_cmd(cmd).is_none())
            .expect("protocol has an unassigned command ID");
        let mut body = Vec::new();
        write_tag(&mut body, 1, 0);
        write_varint(&mut body, 7);
        let payload = frame(unknown_cmd, 0, &body, &pad);
        let raw = split_frame(&payload).unwrap();
        assert!(decode_frame(&raw, &pad, &proto).unwrap().is_none());

        // Garbage body fails strict parse.
        let garbage = [0xFFu8; 16];
        let payload = frame(unknown_cmd, 0, &garbage, &pad);
        let raw = split_frame(&payload).unwrap();
        assert!(matches!(
            decode_frame(&raw, &pad, &proto),
            Err(MessageError::BadProto)
        ));
    }

    #[test]
    fn wrong_pad_fails_parse() {
        let proto = Protocol::load();
        let pad_a = mt64::generate_pad(1, true);
        let pad_b = mt64::generate_pad(2, true);

        let mut body = Vec::new();
        write_tag(&mut body, 13, 0);
        write_varint(&mut body, 5u64 ^ 1710);
        let payload = frame(2613, 0, &body, &pad_a);
        let raw = split_frame(&payload).unwrap();

        // Decoding with the wrong pad almost certainly breaks the varint
        // stream; assert we do not silently accept it.
        match decode_frame(&raw, &pad_b, &proto) {
            Ok(Some(m)) => {
                // If it happened to parse, the field must be garbage.
                assert_ne!(crate::proto::get_varint(&m.fields, 13), Some(5));
            }
            other => assert!(matches!(other, Err(MessageError::BadProto))),
        }
    }

    #[test]
    fn short_payload_is_none() {
        assert!(split_frame(&[0u8; 10]).is_none());
        assert!(split_frame(b"").is_none());
    }
}
