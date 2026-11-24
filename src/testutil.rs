//! Fixtures shared by tests across modules.
use crate::frame::UdpDatagram;

/// The independent Python/.NET capture in `tests/fixtures/inventory.json`:
/// a login followed by one response per inventory section.
pub struct Fixture {
    /// Unix seconds at which the fixture's client seeded its random key.
    pub anchor: i64,
    pub datagrams: Vec<UdpDatagram>,
    /// The ZOD export the capture must produce.
    pub expected: serde_json::Value,
}

pub fn fixture() -> Fixture {
    let fixture: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
    let datagrams = fixture["packets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|packet| {
            let hex = packet.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            crate::frame::to_datagram(&bytes).unwrap()
        })
        .collect();
    Fixture {
        anchor: fixture["anchor"].as_i64().unwrap(),
        datagrams,
        expected: fixture["expected"].clone(),
    }
}
