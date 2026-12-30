//! Capture sources and clients shared by tests. The packets they carry come from
//! `fetcher_core::testutil`.
use crate::capture::{CaptureError, DatagramSource, Poll, TimedDatagram};
use crate::frame::Direction;
pub use fetcher_core::testutil::*;
use live_import_contract::{ServerMessage, parse_and_validate_server_message};
use std::collections::VecDeque;
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;
use tungstenite::{Message, WebSocket, client::IntoClientRequest};

/// Thread-safe boolean flag readable by tests after the source moves into `run`.
#[derive(Clone, Default)]
pub struct Flag(Arc<AtomicBool>);

impl Flag {
    pub fn get(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub fn set(&self, value: bool) {
        self.0.store(value, Ordering::Release);
    }
}

/// A datagram source that replays a script, then ends. Records whether it
/// was finished, so tests can check cleanup after the source was moved away.
pub struct ScriptedSource {
    steps: VecDeque<Result<Poll, CaptureError>>,
    losses: VecDeque<(usize, String)>,
    polls: usize,
    finish_error: Option<&'static str>,
    finished: Flag,
}

impl ScriptedSource {
    pub fn new(steps: impl IntoIterator<Item = Result<Poll, CaptureError>>) -> Self {
        Self {
            steps: steps.into_iter().collect(),
            losses: VecDeque::new(),
            polls: 0,
            finish_error: None,
            finished: Flag::default(),
        }
    }

    /// The fixture's datagrams, all arriving at its anchor time.
    pub fn fixture() -> Self {
        Self::new(datagrams(&fixture()).into_iter().map(Ok))
    }

    /// Report capture loss after at least `poll_count` calls to `poll()`.
    #[must_use]
    pub fn with_loss_after(mut self, poll_count: usize, detail: impl Into<String>) -> Self {
        self.losses.push_back((poll_count, detail.into()));
        self
    }

    /// Fail `finish` with a backend error carrying `message`.
    #[must_use]
    pub fn failing_finish(mut self, message: &'static str) -> Self {
        self.finish_error = Some(message);
        self
    }

    /// Becomes `true` once the source is finished.
    pub fn finished(&self) -> Flag {
        self.finished.clone()
    }
}

impl DatagramSource for ScriptedSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        self.polls += 1;
        self.steps.pop_front().unwrap_or(Ok(Poll::Ended))
    }

    fn take_capture_loss(&mut self) -> Option<String> {
        if self
            .losses
            .front()
            .is_some_and(|(after, _)| self.polls >= *after)
        {
            return self.losses.pop_front().map(|(_, detail)| detail);
        }
        None
    }

    fn finish(&mut self) -> Result<(), CaptureError> {
        self.finished.set(true);
        self.finish_error
            .map_or(Ok(()), |message| Err(CaptureError::Backend(message.into())))
    }
}

/// Interactive source driven by a test thread while `run` executes concurrently.
pub struct ChannelSource {
    rx: mpsc::Receiver<TimedDatagram>,
    finished: Flag,
}

impl ChannelSource {
    pub fn pair() -> (mpsc::Sender<TimedDatagram>, Self) {
        let (tx, rx) = mpsc::channel();
        let source = Self {
            rx,
            finished: Flag::default(),
        };
        (tx, source)
    }

    pub fn finished(&self) -> Flag {
        self.finished.clone()
    }
}

impl DatagramSource for ChannelSource {
    fn poll(&mut self) -> Result<Poll, CaptureError> {
        match self.rx.recv_timeout(Duration::from_millis(20)) {
            Ok(datagram) => Ok(Poll::Datagram(datagram)),
            Err(mpsc::RecvTimeoutError::Disconnected) => Ok(Poll::Ended),
            Err(mpsc::RecvTimeoutError::Timeout) => Ok(Poll::Idle),
        }
    }

    fn finish(&mut self) -> Result<(), CaptureError> {
        self.finished.set(true);
        Ok(())
    }
}

/// The fixture's datagrams as polled from a source, all at its anchor time.
pub fn datagrams(fixture: &Fixture) -> Vec<Poll> {
    fixture
        .datagrams
        .iter()
        .map(|datagram| {
            Poll::Datagram(TimedDatagram {
                direction: datagram.direction,
                timestamp: fixture.anchor,
                payload: datagram.payload.clone(),
            })
        })
        .collect()
}

/// A backend failure, as when the capture driver disconnects.
pub fn disconnected() -> CaptureError {
    CaptureError::Backend("disconnected".into())
}

/// The builder's packets as a capture source would deliver them.
pub trait SessionPolls {
    fn incoming_poll(anchor: i64, payload: Vec<u8>) -> Poll;
    fn complete_polls(
        &mut self,
        uid: Option<u32>,
        disc_uid: u32,
        wengine_uid: u32,
    ) -> [Result<Poll, CaptureError>; 5];
}

impl SessionPolls for LiveSessionBuilder {
    fn incoming_poll(anchor: i64, payload: Vec<u8>) -> Poll {
        Poll::Datagram(TimedDatagram {
            direction: Direction::Incoming,
            timestamp: anchor,
            payload,
        })
    }

    fn complete_polls(
        &mut self,
        uid: Option<u32>,
        disc_uid: u32,
        wengine_uid: u32,
    ) -> [Result<Poll, CaptureError>; 5] {
        let anchor = self.anchor;
        self.complete_packets(uid, disc_uid, wengine_uid)
            .map(|payload| Ok(Self::incoming_poll(anchor, payload)))
    }
}

pub fn connect_client(
    addr: SocketAddr,
    path: &str,
    origin: Option<&str>,
) -> Result<WebSocket<TcpStream>, tungstenite::Error> {
    let stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    let mut req = format!("ws://{addr}{path}").into_client_request()?;
    if let Some(origin) = origin {
        req.headers_mut().insert("Origin", origin.parse().unwrap());
    }
    match tungstenite::client(req, stream) {
        Ok((ws, _)) => Ok(ws),
        Err(tungstenite::HandshakeError::Failure(err)) => Err(err),
        Err(tungstenite::HandshakeError::Interrupted(_)) => {
            panic!("blocking client handshake unexpectedly interrupted")
        }
    }
}

pub fn recv_server_msg(ws: &mut WebSocket<TcpStream>) -> ServerMessage {
    loop {
        match ws.read().unwrap() {
            Message::Text(text) => {
                return parse_and_validate_server_message(text.as_str()).unwrap_or_else(|e| {
                    panic!("server emitted invalid contract message: {e}: {text}")
                });
            }
            Message::Ping(_) | Message::Pong(_) => continue,
            other => panic!("expected text message, got {other:?}"),
        }
    }
}
