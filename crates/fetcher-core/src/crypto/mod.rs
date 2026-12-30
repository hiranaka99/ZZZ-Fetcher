//! Session-key cryptography for the ZZZ game protocol.
//!
//! - `crandom` — .NET `System.Random` port (client random key is time-seeded)
//! - `mt64`    — MT19937_64 + 4096-byte XOR-pad generation
//! - `rsa`     — RSA-1024 decryption of the server random key (static client key)
//! - `session` — key recovery state machine: initial pads, server key extraction, brute force

pub mod crandom;
pub mod mt64;
pub mod rsa;
pub mod session;
