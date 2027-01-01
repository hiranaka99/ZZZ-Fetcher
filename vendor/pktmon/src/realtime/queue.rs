//! Packets waiting for the app, limited by size. The native callback must
//! not wait, so a packet beyond the limit is refused instead.
use std::{
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};

use crate::Packet;

/// Roughly what a waiting packet takes besides its bytes.
const OVERHEAD: usize = 128;

fn size(packet: &Packet) -> usize {
    packet.payload.to_vec().len() + OVERHEAD
}

#[derive(Debug)]
pub(super) struct Sender {
    packets: mpsc::Sender<Packet>,
    waiting: Arc<AtomicUsize>,
    limit: usize,
}

#[derive(Debug)]
pub(super) struct Receiver {
    packets: mpsc::Receiver<Packet>,
    waiting: Arc<AtomicUsize>,
}

/// A queue for up to `limit` bytes.
pub(super) fn queue(limit: usize) -> (Sender, Receiver) {
    let (sender, receiver) = mpsc::channel();
    let waiting = Arc::new(AtomicUsize::new(0));
    (
        Sender {
            packets: sender,
            waiting: Arc::clone(&waiting),
            limit,
        },
        Receiver {
            packets: receiver,
            waiting,
        },
    )
}

impl Sender {
    /// False if the queue is full. The packet is lost then.
    pub(super) fn send(&self, packet: Packet) -> bool {
        let size = size(&packet);
        if self.waiting.fetch_add(size, Ordering::Relaxed) + size > self.limit {
            self.waiting.fetch_sub(size, Ordering::Relaxed);
            return false;
        }
        // Fails only during shutdown, when nobody misses the packet.
        let _ = self.packets.send(packet);
        true
    }
}

impl Receiver {
    fn taken(&self, packet: Packet) -> Packet {
        self.waiting.fetch_sub(size(&packet), Ordering::Relaxed);
        packet
    }

    pub(super) fn recv(&self) -> Result<Packet, mpsc::RecvError> {
        self.packets.recv().map(|packet| self.taken(packet))
    }

    pub(super) fn recv_timeout(&self, timeout: Duration) -> Result<Packet, mpsc::RecvTimeoutError> {
        self.packets
            .recv_timeout(timeout)
            .map(|packet| self.taken(packet))
    }

    pub(super) fn try_recv(&self) -> Result<Packet, mpsc::TryRecvError> {
        self.packets.try_recv().map(|packet| self.taken(packet))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PacketPayload;

    fn packet(length: usize) -> Packet {
        Packet {
            component_id: 1,
            payload: PacketPayload::Ethernet(vec![0; length]),
        }
    }

    #[test]
    fn a_full_queue_refuses_packets_until_some_are_taken() {
        let (sender, receiver) = queue(2 * (100 + OVERHEAD));
        for _ in 0..3 {
            assert!(sender.send(packet(100)));
            assert!(sender.send(packet(100)));
            assert!(!sender.send(packet(0)));
            assert_eq!(receiver.recv().unwrap(), packet(100));
            assert!(!sender.send(packet(101)));
            assert!(sender.send(packet(100)));
            assert_eq!(receiver.try_recv().unwrap(), packet(100));
            assert_eq!(receiver.recv_timeout(Duration::ZERO).unwrap(), packet(100));
            assert!(receiver.try_recv().is_err());
        }
        assert_eq!(receiver.waiting.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn a_packet_after_the_app_stopped_reading_is_no_loss() {
        let (sender, receiver) = queue(1000);
        drop(receiver);
        assert!(sender.send(packet(1)));
    }
}
