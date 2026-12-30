//! ZZZ message framing: fixed 12-byte header + optional extra head + XORed body.
//!
//! Header layout (verified against AleXu224/zzz_packet_capture):
//! ```text
//! offset size field
//!      0   u32  magic bytes (checked when identifying incomplete frames)
//!      4   u16  commandId    (big-endian on the wire)
//!      6   u16  headLength   (big-endian; extra header bytes after the fixed 12)
//!      8   u32  bodyLength   (big-endian)
//! ```
//! The protobuf body starts at `12 + headLength` and is XORed with the current
//! session pad (4096 bytes, MT19937_64). Before auth completes, bodies use the
//! region's *initial* pad.

use crate::crypto::mt64;
use crate::proto::{UfsField, apply_xor, parse_strict};
use protocol_pair::ProtocolPair;
use thiserror::Error;

pub const HEADER_SIZE: usize = 12;

/// Identify a damaged multi-fragment frame only when its magic and declared
/// length (including the four-byte trailer) agree with the KCP countdown.
pub fn fragmented_command(first: &[u8], remaining: u8) -> Option<u16> {
    if first.len() < HEADER_SIZE || !first.starts_with(&0x01234567u32.to_be_bytes()) {
        return None;
    }
    let head = u16::from_be_bytes([first[6], first[7]]);
    let body = u32::from_be_bytes(first[8..12].try_into().unwrap());
    let length = (HEADER_SIZE + 4 + usize::from(head)).checked_add(body as usize)?;
    (remaining > 0 && length.div_ceil(first.len()) == usize::from(remaining) + 1)
        .then(|| u16::from_be_bytes([first[4], first[5]]))
}

#[derive(Debug, Error)]
pub enum MessageError {
    #[error("body failed strict protobuf parse after pad XOR")]
    BadProto,
    #[error("protobuf schema transform failed: {0}")]
    Schema(#[from] crate::proto::ProtoError),
}

/// A structurally split (still-XORed) game message.
#[derive(Debug, PartialEq, Eq)]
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
    pair: &ProtocolPair,
) -> Result<Option<Message>, MessageError> {
    let Some(schema) = pair.schema_by_cmd(frame.cmd) else {
        decode_body(&frame.body, pad)?; // validate only
        return Ok(None);
    };

    let mut fields = decode_body(&frame.body, pad)?;
    apply_xor(&mut fields, pair, schema)?;

    Ok(Some(Message {
        cmd: frame.cmd,
        fields,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::embedded_pair;
    use crate::proto::{write_tag, write_varint};

    /// Build a framed message: 12-byte header + body XORed with `pad`.
    fn frame(cmd: u16, head_length: u16, body: &[u8], pad: &[u8; mt64::PAD_SIZE]) -> Vec<u8> {
        let mut p = vec![0u8; HEADER_SIZE];
        p[0..4].copy_from_slice(b"ZZZ!"); // magic (unused)
        p[4..6].copy_from_slice(&cmd.to_be_bytes());
        p[6..8].copy_from_slice(&head_length.to_be_bytes());
        p[8..12].copy_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        if head_length != 0 {
            p.extend(std::iter::repeat_n(0xAA, head_length as usize));
        }
        let mut xored = body.to_vec();
        mt64::xor_with_pad(&mut xored, pad);
        p.extend_from_slice(&xored);
        p
    }

    #[test]
    fn fragmented_command_requires_a_matching_header_and_fragment_count() {
        let mut first = [0; 32];
        first[..4].copy_from_slice(&0x01234567u32.to_be_bytes());
        first[4..6].copy_from_slice(&1234u16.to_be_bytes());
        first[8..12].copy_from_slice(&60u32.to_be_bytes());
        assert_eq!(fragmented_command(&first, 2), Some(1234));
        assert_eq!(fragmented_command(&first, 1), None);
        assert_eq!(fragmented_command(&first[..11], 2), None);
        first[0] = 0xff;
        assert_eq!(fragmented_command(&first, 2), None);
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
        let pair = embedded_pair();
        let pad = mt64::generate_pad(0xDEAD_BEEF_CAFE_F00Du64, true);

        let agents = &pair.inventory().agents;
        let schema = pair.schema_by_cmd(agents.cmd).unwrap();
        let field = schema.field(agents.status_field).unwrap();
        let mut body = Vec::new();
        write_tag(&mut body, field.number, 0);
        write_varint(&mut body, 42 ^ u64::from(field.xor_value.unwrap()));

        let payload = frame(agents.cmd, 0, &body, &pad);
        let raw = split_frame(&payload).unwrap();
        let msg = decode_frame(&raw, &pad, pair).unwrap().expect("known cmd");
        assert_eq!(msg.cmd, agents.cmd);
        assert_eq!(
            crate::proto::get_varint(&msg.fields, field.number),
            Some(42)
        );
    }

    #[test]
    fn unknown_command_still_validates() {
        let pair = embedded_pair();
        let pad = mt64::generate_pad(1, true);

        // Pick an absent command; IDs can become assigned in later game versions.
        let unknown_cmd = (0..=u16::MAX)
            .find(|&cmd| pair.schema_by_cmd(cmd).is_none())
            .expect("protocol has an unassigned command ID");
        let mut body = Vec::new();
        write_tag(&mut body, 1, 0);
        write_varint(&mut body, 7);
        let payload = frame(unknown_cmd, 0, &body, &pad);
        let raw = split_frame(&payload).unwrap();
        assert!(decode_frame(&raw, &pad, pair).unwrap().is_none());

        // Garbage body fails strict parse.
        let garbage = [0xFFu8; 16];
        let payload = frame(unknown_cmd, 0, &garbage, &pad);
        let raw = split_frame(&payload).unwrap();
        assert!(matches!(
            decode_frame(&raw, &pad, pair),
            Err(MessageError::BadProto)
        ));
    }

    #[test]
    fn wrong_pad_fails_parse() {
        let pair = embedded_pair();
        let pad_a = mt64::generate_pad(1, true);
        let pad_b = mt64::generate_pad(2, true);

        let mut body = Vec::new();
        write_tag(&mut body, 13, 0);
        write_varint(&mut body, 5u64 ^ 1710);
        let payload = frame(2613, 0, &body, &pad_a);
        let raw = split_frame(&payload).unwrap();

        // Decoding with the wrong pad almost certainly breaks the varint
        // stream; assert we do not silently accept it.
        match decode_frame(&raw, &pad_b, pair) {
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
