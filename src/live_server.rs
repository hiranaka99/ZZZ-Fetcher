//! Loopback WebSocket server for Live Import v1.

use crate::assets::{self, Specialty};
use crate::crypto::session::{
    AccountIdentity as InternalAccount, UnverifiableReason as InternalUnverifiableReason,
    VerifiedAccount as InternalVerified,
};
use crate::export::{
    InventoryDelta, Rarity as ExportRarity, Slot as ExportSlot, Stat as ExportStat, ValidatedAgent,
    ValidatedDisc, ValidatedInventory, ValidatedWengine,
};
use crate::inventory::{LiveEvent, LiveHealth, OutOfDateReason as InternalOutOfDateReason};
use live_import_contract::{
    AccountIdentity, CLOSE_GOING_AWAY, CLOSE_INCOMPATIBLE_VERSION, CLOSE_UNSUPPORTED_DATA,
    ClientMessage, ContractError, DeltaMessage, ENDPOINT_PATH, ErrorCode, ErrorMessage,
    HelloMessage, LeaseMessage, LeaseRole, LiveAgent, LiveDisc, LiveSubstat, LiveWengine,
    OutOfDateReason, PROTOCOL_VERSION, PongMessage, Rarity, SectionDelta, ServerMessage,
    SessionState, Slot, SnapshotMessage, Specialty as ContractSpecialty, Stat, StatusMessage,
    UnverifiableAccount, UnverifiableReason, VerifiedAccount, is_allowed_origin,
    parse_and_validate_client_message, validate_server_message,
};
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{self, ErrorKind};
use std::net::{Ipv4Addr, Shutdown, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::http::{HeaderValue, StatusCode, header};
use tungstenite::protocol::CloseFrame;
use tungstenite::protocol::frame::Utf8Bytes;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Message, WebSocket};

const SERVER_NAME: &str = "ZZZ-Fetcher";
const CLIENT_QUEUE_CAPACITY: usize = 64;
const CLIENT_READ_POLL: Duration = Duration::from_millis(15);
const CLIENT_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const CLIENT_WRITE_TIMEOUT: Duration = Duration::from_millis(100);
const CLIENT_STALL_TIMEOUT: Duration = Duration::from_millis(500);
const SHUTDOWN_GRACE_PERIOD: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LiveConnectionStatus {
    pub endpoint: String,
    pub active_origin: Option<String>,
    #[cfg(test)]
    pub active_client_id: Option<String>,
    pub standby_clients: usize,
    pub published_seq: u64,
    #[cfg(test)]
    pub capture_session: u64,
    #[cfg(test)]
    pub state: SessionState,
}

enum ClientOutbound {
    Text(String),
    CloseGoingAway,
}

struct RegisteredClient {
    id: String,
    origin: String,
    tx: mpsc::SyncSender<ClientOutbound>,
    stream: TcpStream,
    evicted: Arc<AtomicBool>,
}

enum CoordinatorCmd {
    ClientConnected {
        origin: String,
        tx: mpsc::SyncSender<ClientOutbound>,
        stream: TcpStream,
        evicted: Arc<AtomicBool>,
        reply: mpsc::Sender<String>,
    },
    ClientMessage {
        client_id: String,
        message: ClientMessage,
    },
    ClientDisconnected {
        client_id: String,
    },
    Publish(LiveEvent),
    GetStatus(mpsc::Sender<LiveConnectionStatus>),
    Shutdown,
}

#[derive(Default)]
struct StreamRegistry {
    next_conn_id: u64,
    streams: HashMap<u64, TcpStream>,
    handles: Vec<JoinHandle<()>>,
}

impl StreamRegistry {
    fn register(&mut self, stream: TcpStream) -> u64 {
        self.next_conn_id += 1;
        let id = self.next_conn_id;
        self.streams.insert(id, stream);
        id
    }

    fn remove(&mut self, id: u64) {
        self.streams.remove(&id);
    }

    fn push_handle(&mut self, handle: JoinHandle<()>) {
        self.handles.retain(|h| !h.is_finished());
        self.handles.push(handle);
    }

    fn drain_for_shutdown(&mut self) -> (Vec<TcpStream>, Vec<JoinHandle<()>>) {
        let streams = self.streams.drain().map(|(_, s)| s).collect();
        let handles = std::mem::take(&mut self.handles);
        (streams, handles)
    }
}

struct ServerRuntime {
    accept_thread: JoinHandle<()>,
    coordinator_thread: JoinHandle<()>,
    registry: Arc<Mutex<StreamRegistry>>,
}

pub struct LiveServer {
    local_addr: SocketAddr,
    #[cfg(test)]
    endpoint: String,
    cmd_tx: mpsc::Sender<CoordinatorCmd>,
    cached_status: Arc<Mutex<LiveConnectionStatus>>,
    stop: Arc<AtomicBool>,
    runtime: Option<ServerRuntime>,
}

impl LiveServer {
    #[cfg(test)]
    pub fn bind(port: u16, run_id: String) -> io::Result<Self> {
        Self::bind_with_origins(port, run_id, Vec::new())
    }

    /// Binds the loopback server. Browsers may connect from the built-in
    /// origins and from `extra_origins`, each matched exactly.
    pub fn bind_with_origins(
        port: u16,
        run_id: String,
        extra_origins: Vec<String>,
    ) -> io::Result<Self> {
        if run_id.trim().is_empty() {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "run_id must be non-empty",
            ));
        }

        let bind_addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
        let listener = TcpListener::bind(bind_addr).map_err(|err| {
            io::Error::new(
                err.kind(),
                format!("cannot bind Live Import server at {bind_addr}: {err}"),
            )
        })?;
        let local_addr = listener.local_addr()?;
        let endpoint = format!("ws://{local_addr}/ws");

        let initial_status = LiveConnectionStatus {
            endpoint: endpoint.clone(),
            active_origin: None,
            #[cfg(test)]
            active_client_id: None,
            standby_clients: 0,
            published_seq: 0,
            #[cfg(test)]
            capture_session: 0,
            #[cfg(test)]
            state: SessionState::WaitingForLogin,
        };
        let cached_status = Arc::new(Mutex::new(initial_status));
        let stop = Arc::new(AtomicBool::new(false));
        let registry = Arc::new(Mutex::new(StreamRegistry::default()));
        let (cmd_tx, cmd_rx) = mpsc::channel();

        let coordinator_status = Arc::clone(&cached_status);
        let coordinator_endpoint = endpoint.clone();
        let coordinator_thread = thread::Builder::new()
            .name("live-import-coordinator".into())
            .spawn(move || {
                run_coordinator(run_id, coordinator_endpoint, cmd_rx, coordinator_status);
            })
            .map_err(|err| {
                io::Error::other(format!("failed to spawn live-import coordinator: {err}"))
            })?;

        let accept_stop = Arc::clone(&stop);
        let accept_cmd_tx = cmd_tx.clone();
        let accept_registry = Arc::clone(&registry);
        let extra_origins: Arc<[String]> = extra_origins.into();
        let accept_thread = match thread::Builder::new()
            .name("live-import-accept".into())
            .spawn(move || {
                run_accept(
                    listener,
                    accept_stop,
                    accept_cmd_tx,
                    accept_registry,
                    extra_origins,
                );
            }) {
            Ok(handle) => handle,
            Err(err) => {
                stop.store(true, Ordering::Release);
                let _ = cmd_tx.send(CoordinatorCmd::Shutdown);
                let _ = coordinator_thread.join();
                return Err(io::Error::other(format!(
                    "failed to spawn live-import acceptor: {err}"
                )));
            }
        };

        Ok(Self {
            local_addr,
            #[cfg(test)]
            endpoint,
            cmd_tx,
            cached_status,
            stop,
            runtime: Some(ServerRuntime {
                accept_thread,
                coordinator_thread,
                registry,
            }),
        })
    }

    #[cfg(test)]
    #[must_use]
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    #[cfg(test)]
    #[must_use]
    pub fn endpoint(&self) -> String {
        self.endpoint.clone()
    }

    #[must_use]
    pub fn status(&self) -> LiveConnectionStatus {
        let (tx, rx) = mpsc::channel();
        if self.cmd_tx.send(CoordinatorCmd::GetStatus(tx)).is_ok()
            && let Ok(status) = rx.recv()
        {
            return status;
        }
        self.cached_status
            .lock()
            .expect("live status mutex poisoned")
            .clone()
    }

    pub fn publish(&self, event: LiveEvent) {
        let _ = self.cmd_tx.send(CoordinatorCmd::Publish(event));
    }

    pub fn shutdown(mut self) {
        self.shutdown_inner();
    }

    fn shutdown_inner(&mut self) {
        let Some(runtime) = self.runtime.take() else {
            return;
        };
        self.stop.store(true, Ordering::Release);
        let _ = TcpStream::connect_timeout(&self.local_addr, Duration::from_millis(200));
        let _ = runtime.accept_thread.join();
        let _ = self.cmd_tx.send(CoordinatorCmd::Shutdown);
        let _ = runtime.coordinator_thread.join();

        let (streams, handles) = runtime
            .registry
            .lock()
            .expect("stream registry mutex poisoned")
            .drain_for_shutdown();

        let deadline = Instant::now() + SHUTDOWN_GRACE_PERIOD;
        while handles.iter().any(|h| !h.is_finished()) && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(5));
        }
        for stream in streams {
            let _ = stream.shutdown(Shutdown::Both);
        }
        for handle in handles {
            let _ = handle.join();
        }
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

fn run_accept(
    listener: TcpListener,
    stop: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<CoordinatorCmd>,
    registry: Arc<Mutex<StreamRegistry>>,
    extra_origins: Arc<[String]>,
) {
    while !stop.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, _peer)) => {
                if stop.load(Ordering::Acquire) {
                    drop(stream);
                    break;
                }
                let Ok(reg_stream) = stream.try_clone() else {
                    continue;
                };
                let conn_id = registry
                    .lock()
                    .expect("stream registry mutex poisoned")
                    .register(reg_stream);

                let client_stop = Arc::clone(&stop);
                let client_cmd_tx = cmd_tx.clone();
                let client_registry = Arc::clone(&registry);
                let client_origins = Arc::clone(&extra_origins);
                match thread::Builder::new()
                    .name(format!("live-import-client-{conn_id}"))
                    .spawn(move || {
                        handle_connection(
                            stream,
                            conn_id,
                            client_stop,
                            client_cmd_tx,
                            client_registry,
                            &client_origins,
                        );
                    }) {
                    Ok(handle) => {
                        registry
                            .lock()
                            .expect("stream registry mutex poisoned")
                            .push_handle(handle);
                    }
                    Err(err) => {
                        tracing::warn!("failed to spawn live-import client handler: {err}");
                        registry
                            .lock()
                            .expect("stream registry mutex poisoned")
                            .remove(conn_id);
                    }
                }
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(err) => {
                if !stop.load(Ordering::Acquire) {
                    tracing::warn!("live-import accept failed: {err}");
                }
                break;
            }
        }
    }
}

struct RegistryGuard {
    conn_id: u64,
    registry: Arc<Mutex<StreamRegistry>>,
}

impl Drop for RegistryGuard {
    fn drop(&mut self) {
        self.registry
            .lock()
            .expect("stream registry mutex poisoned")
            .remove(self.conn_id);
    }
}

fn http_error_response(
    status: StatusCode,
    message: &'static str,
) -> tungstenite::handshake::server::ErrorResponse {
    tungstenite::http::Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
        .header(header::CONTENT_LENGTH, message.len())
        .header(header::CONNECTION, "close")
        .body(Some(message.to_owned()))
        .expect("static HTTP error response is valid")
}

fn single_allowed_origin(
    headers: &tungstenite::http::HeaderMap<HeaderValue>,
    extra_origins: &[String],
) -> Option<String> {
    let mut origins = headers.get_all(header::ORIGIN).iter();
    let first = origins.next()?;
    if origins.next().is_some() {
        return None;
    }
    let origin = first.to_str().ok()?;
    (is_allowed_origin(origin) || extra_origins.iter().any(|extra| extra == origin))
        .then(|| origin.to_owned())
}

struct UpgradeCheck<'a> {
    verified_origin: &'a mut Option<String>,
    extra_origins: &'a [String],
}

impl tungstenite::handshake::server::Callback for UpgradeCheck<'_> {
    #[allow(clippy::result_large_err)] // tungstenite::Callback ErrorResponse size is fixed by the crate API.
    fn on_request(
        self,
        req: &tungstenite::handshake::server::Request,
        resp: tungstenite::handshake::server::Response,
    ) -> Result<
        tungstenite::handshake::server::Response,
        tungstenite::handshake::server::ErrorResponse,
    > {
        let Some(origin) = single_allowed_origin(req.headers(), self.extra_origins) else {
            return Err(http_error_response(StatusCode::FORBIDDEN, "Forbidden"));
        };
        if req.uri().path() != ENDPOINT_PATH || req.uri().query().is_some() {
            return Err(http_error_response(StatusCode::NOT_FOUND, "Not Found"));
        }
        *self.verified_origin = Some(origin);
        Ok(resp)
    }
}

fn handle_connection(
    stream: TcpStream,
    conn_id: u64,
    stop: Arc<AtomicBool>,
    cmd_tx: mpsc::Sender<CoordinatorCmd>,
    registry: Arc<Mutex<StreamRegistry>>,
    extra_origins: &[String],
) {
    let _guard = RegistryGuard { conn_id, registry };
    let _ = stream.set_nodelay(true);
    let _ = stream.set_read_timeout(Some(CLIENT_HANDSHAKE_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));

    let mut verified_origin = None;
    let ws = match tungstenite::accept_hdr(
        stream,
        UpgradeCheck {
            verified_origin: &mut verified_origin,
            extra_origins,
        },
    ) {
        Ok(ws) => ws,
        Err(err) => {
            tracing::debug!("rejected live-import websocket handshake: {err}");
            return;
        }
    };

    let Some(origin) = verified_origin else {
        return;
    };
    let Ok(shutdown_stream) = ws.get_ref().try_clone() else {
        return;
    };
    let _ = ws.get_ref().set_read_timeout(Some(CLIENT_READ_POLL));
    let _ = ws.get_ref().set_write_timeout(Some(CLIENT_WRITE_TIMEOUT));

    let (out_tx, out_rx) = mpsc::sync_channel(CLIENT_QUEUE_CAPACITY);
    let (reply_tx, reply_rx) = mpsc::channel();
    let evicted = Arc::new(AtomicBool::new(false));
    if cmd_tx
        .send(CoordinatorCmd::ClientConnected {
            origin,
            tx: out_tx,
            stream: shutdown_stream,
            evicted: Arc::clone(&evicted),
            reply: reply_tx,
        })
        .is_err()
    {
        return;
    }
    let Ok(client_id) = reply_rx.recv() else {
        return;
    };

    run_client_session(ws, &client_id, &stop, &evicted, &cmd_tx, &out_rx);
    let _ = cmd_tx.send(CoordinatorCmd::ClientDisconnected { client_id });
}

fn run_client_session(
    mut ws: WebSocket<TcpStream>,
    client_id: &str,
    stop: &AtomicBool,
    evicted: &AtomicBool,
    cmd_tx: &mpsc::Sender<CoordinatorCmd>,
    out_rx: &mpsc::Receiver<ClientOutbound>,
) {
    loop {
        if evicted.load(Ordering::Acquire) {
            break;
        }
        match drain_outbound(&mut ws, stop, evicted, out_rx) {
            DrainOutcome::Continue => {}
            DrainOutcome::CloseGoingAway => {
                send_close_frame(&mut ws, CLOSE_GOING_AWAY, "Live Import stopped");
                break;
            }
            DrainOutcome::Disconnected | DrainOutcome::IoError => break,
        }

        if stop.load(Ordering::Acquire) {
            send_close_frame(&mut ws, CLOSE_GOING_AWAY, "Live Import stopped");
            break;
        }
        if evicted.load(Ordering::Acquire) {
            break;
        }

        match ws.read() {
            Ok(Message::Ping(_)) | Ok(Message::Pong(_)) => {}
            Ok(Message::Close(_)) => {
                let _ = ws.flush();
                break;
            }
            Ok(Message::Text(text)) => match parse_and_validate_client_message(text.as_str()) {
                Ok(message) => {
                    if cmd_tx
                        .send(CoordinatorCmd::ClientMessage {
                            client_id: client_id.to_owned(),
                            message,
                        })
                        .is_err()
                    {
                        break;
                    }
                }
                Err(err) => {
                    let close_code = err.close_code();
                    let code = match err {
                        ContractError::IncompatibleVersion(_) => ErrorCode::IncompatibleVersion,
                        ContractError::InvalidMessage(_) => ErrorCode::InvalidMessage,
                    };
                    let reason = if close_code == CLOSE_INCOMPATIBLE_VERSION {
                        "incompatible_version"
                    } else {
                        "invalid_message"
                    };
                    send_fatal_error_and_close(&mut ws, code, err.to_string(), close_code, reason);
                    break;
                }
            },
            Ok(Message::Binary(_)) => {
                send_fatal_error_and_close(
                    &mut ws,
                    ErrorCode::InvalidMessage,
                    "Binary WebSocket frames are not supported; send UTF-8 JSON text frames."
                        .to_owned(),
                    CLOSE_UNSUPPORTED_DATA,
                    "unsupported_data",
                );
                break;
            }
            Ok(Message::Frame(_)) => {}
            Err(tungstenite::Error::Io(err)) if is_retryable_io(&err) => {}
            Err(tungstenite::Error::ConnectionClosed | tungstenite::Error::AlreadyClosed) => {
                break;
            }
            Err(err) => {
                tracing::debug!(client_id, "live-import client read ended: {err}");
                break;
            }
        }
    }
}

fn send_fatal_error_and_close(
    ws: &mut WebSocket<TcpStream>,
    code: ErrorCode,
    message: String,
    close_code: u16,
    close_reason: &'static str,
) {
    let err_msg = ServerMessage::Error(ErrorMessage {
        protocol_version: PROTOCOL_VERSION,
        code,
        message,
        fatal: true,
        close_code: Some(close_code),
    });
    if let Ok(payload) = encode_server_message(&err_msg) {
        let _ = ws.send(Message::text(payload));
    }
    send_close_frame(ws, close_code, close_reason);
}

enum DrainOutcome {
    Continue,
    CloseGoingAway,
    Disconnected,
    IoError,
}

fn is_retryable_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

fn write_with_abort(
    ws: &mut WebSocket<TcpStream>,
    payload: String,
    stop: &AtomicBool,
    evicted: &AtomicBool,
) -> bool {
    // Allow write() to return Err(WriteBufferFull) or retry flush briefly if socket is temporarily full.
    const MAX_WRITE_ATTEMPTS: usize = 4;
    let mut message = Message::text(payload);
    for _ in 0..MAX_WRITE_ATTEMPTS {
        match ws.write(message) {
            Ok(()) => return true,
            Err(tungstenite::Error::WriteBufferFull(unsent)) => {
                if !flush_with_abort(ws, stop, evicted) {
                    return false;
                }
                message = *unsent;
            }
            Err(tungstenite::Error::Io(ref err)) if is_retryable_io(err) => {
                return flush_with_abort(ws, stop, evicted);
            }
            Err(_) => return false,
        }
    }
    false
}

fn flush_with_abort(
    ws: &mut WebSocket<TcpStream>,
    stop: &AtomicBool,
    evicted: &AtomicBool,
) -> bool {
    let deadline = Instant::now() + CLIENT_STALL_TIMEOUT;
    loop {
        match ws.flush() {
            Ok(()) => return true,
            Err(tungstenite::Error::Io(ref err)) if is_retryable_io(err) => {
                if stop.load(Ordering::Acquire)
                    || evicted.load(Ordering::Acquire)
                    || Instant::now() >= deadline
                {
                    return false;
                }
            }
            Err(_) => return false,
        }
    }
}

fn drain_outbound(
    ws: &mut WebSocket<TcpStream>,
    stop: &AtomicBool,
    evicted: &AtomicBool,
    out_rx: &mpsc::Receiver<ClientOutbound>,
) -> DrainOutcome {
    let mut wrote_any = false;
    loop {
        if evicted.load(Ordering::Acquire) {
            return DrainOutcome::Disconnected;
        }
        match out_rx.try_recv() {
            Ok(ClientOutbound::Text(payload)) => {
                if !write_with_abort(ws, payload, stop, evicted) {
                    return DrainOutcome::IoError;
                }
                wrote_any = true;
            }
            Ok(ClientOutbound::CloseGoingAway) => {
                if wrote_any && !flush_with_abort(ws, stop, evicted) {
                    return DrainOutcome::IoError;
                }
                return DrainOutcome::CloseGoingAway;
            }
            Err(mpsc::TryRecvError::Empty) => break,
            Err(mpsc::TryRecvError::Disconnected) => {
                if wrote_any {
                    let _ = flush_with_abort(ws, stop, evicted);
                }
                return DrainOutcome::Disconnected;
            }
        }
    }
    if wrote_any && !flush_with_abort(ws, stop, evicted) {
        return DrainOutcome::IoError;
    }
    DrainOutcome::Continue
}

fn send_close_frame(ws: &mut WebSocket<TcpStream>, code: u16, reason: &'static str) {
    let frame = CloseFrame {
        code: CloseCode::from(code),
        reason: Utf8Bytes::from_static(reason),
    };
    if ws.close(Some(frame)).is_ok() {
        let deadline = Instant::now() + Duration::from_millis(50);
        while Instant::now() < deadline {
            match ws.read() {
                Err(tungstenite::Error::Io(ref err)) if is_retryable_io(err) => {}
                _ => break,
            }
        }
        let _ = ws.get_mut().shutdown(Shutdown::Write);
    }
}

fn encode_server_message(msg: &ServerMessage) -> Result<String, ContractError> {
    validate_server_message(msg)?;
    serde_json::to_string(msg).map_err(|err| ContractError::InvalidMessage(err.to_string()))
}

struct CoordinatorState {
    run_id: String,
    endpoint: String,
    next_client_num: u64,
    clients: HashMap<String, RegisteredClient>,
    active_client_id: Option<String>,
    standby_queue: VecDeque<String>,
    capture_session: u64,
    seq: u64,
    had_snapshot_in_session: bool,
    verified_account: Option<InternalVerified>,
    validated_inventory: Option<ValidatedInventory>,
    current_status: StatusMessage,
    /// The latest out-of-date status came from items this version does not know.
    needs_update: bool,
    cached_status: Arc<Mutex<LiveConnectionStatus>>,
}

impl CoordinatorState {
    fn new(
        run_id: String,
        endpoint: String,
        cached_status: Arc<Mutex<LiveConnectionStatus>>,
    ) -> Self {
        let current_status = StatusMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: run_id.clone(),
            capture_session: 0,
            state: SessionState::WaitingForLogin,
            account: None,
            latest_seq: None,
            reason: None,
            message: None,
            requires_new_login: None,
        };
        Self {
            run_id,
            endpoint,
            next_client_num: 0,
            clients: HashMap::new(),
            active_client_id: None,
            standby_queue: VecDeque::new(),
            capture_session: 0,
            seq: 0,
            had_snapshot_in_session: false,
            verified_account: None,
            validated_inventory: None,
            current_status,
            needs_update: false,
            cached_status,
        }
    }

    fn sync_cached_status(&self) {
        let active = self
            .active_client_id
            .as_ref()
            .and_then(|id| self.clients.get(id));
        let next = LiveConnectionStatus {
            endpoint: self.endpoint.clone(),
            active_origin: active.map(|c| c.origin.clone()),
            #[cfg(test)]
            active_client_id: active.map(|c| c.id.clone()),
            standby_clients: self.standby_queue.len(),
            published_seq: self.seq,
            #[cfg(test)]
            capture_session: self.capture_session,
            #[cfg(test)]
            state: self.current_status.state,
        };
        *self
            .cached_status
            .lock()
            .expect("live status mutex poisoned") = next;
    }

    fn send_encoded_only(&mut self, client_id: &str, payload: String) -> bool {
        let Some(client) = self.clients.get(client_id) else {
            return false;
        };
        match client.tx.try_send(ClientOutbound::Text(payload)) {
            Ok(()) => true,
            Err(mpsc::TrySendError::Full(_) | mpsc::TrySendError::Disconnected(_)) => {
                self.remove_client_raw(client_id);
                false
            }
        }
    }

    fn send_to_client(&mut self, client_id: &str, msg: &ServerMessage) -> bool {
        let Ok(payload) = encode_server_message(msg) else {
            tracing::error!("refusing to send non-conformant Live Import message");
            return false;
        };
        let was_active = self.active_client_id.as_deref() == Some(client_id);
        let ok = self.send_encoded_only(client_id, payload);
        if !ok && was_active {
            self.promote_next_after_loss();
        }
        ok
    }

    fn broadcast(&mut self, msg: &ServerMessage) {
        let Ok(payload) = encode_server_message(msg) else {
            tracing::error!("refusing to broadcast non-conformant Live Import message");
            return;
        };
        let ids: Vec<String> = self.clients.keys().cloned().collect();
        let mut active_lost = false;
        for id in ids {
            let was_active = self.active_client_id.as_deref() == Some(id.as_str());
            if !self.send_encoded_only(&id, payload.clone()) && was_active {
                active_lost = true;
            }
        }
        if active_lost {
            self.promote_next_after_loss();
        }
    }

    fn active_lease_tuple(&self) -> (Option<String>, Option<String>) {
        match self
            .active_client_id
            .as_ref()
            .and_then(|id| self.clients.get(id))
        {
            Some(active) => (Some(active.origin.clone()), Some(active.id.clone())),
            None => (None, None),
        }
    }

    fn build_snapshot_message(&self) -> Option<ServerMessage> {
        if self.current_status.state != SessionState::Ready
            || self.capture_session == 0
            || self.seq == 0
        {
            return None;
        }
        let account = self.verified_account.as_ref()?;
        let inventory = self.validated_inventory.as_ref()?;
        let msg = ServerMessage::Snapshot(SnapshotMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session: self.capture_session,
            seq: self.seq,
            account: AccountIdentity::Verified(to_contract_verified(account)),
            discs: inventory.discs.values().map(to_live_disc).collect(),
            wengines: inventory.wengines.values().map(to_live_wengine).collect(),
            agents: inventory.agents.values().map(to_live_agent).collect(),
        });
        if let Err(err) = validate_server_message(&msg) {
            tracing::error!("snapshot failed contract validation: {err}");
            return None;
        }
        Some(msg)
    }

    fn on_client_connected(
        &mut self,
        origin: String,
        tx: mpsc::SyncSender<ClientOutbound>,
        stream: TcpStream,
        evicted: Arc<AtomicBool>,
        reply: mpsc::Sender<String>,
    ) {
        self.next_client_num += 1;
        let client_id = format!("client-{}", self.next_client_num);
        self.clients.insert(
            client_id.clone(),
            RegisteredClient {
                id: client_id.clone(),
                origin,
                tx,
                stream,
                evicted,
            },
        );

        let role = if self.active_client_id.is_none() {
            self.active_client_id = Some(client_id.clone());
            LeaseRole::Active
        } else {
            self.standby_queue.push_back(client_id.clone());
            LeaseRole::Standby
        };

        let hello = ServerMessage::Hello(HelloMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            client_id: client_id.clone(),
            server_name: SERVER_NAME.to_owned(),
            server_version: env!("CARGO_PKG_VERSION").to_owned(),
            game_version: assets::game_version().to_owned(),
            optimizer_version: assets::optimizer_version().to_owned(),
        });
        let (active_origin, active_client_id) = self.active_lease_tuple();
        let lease = ServerMessage::Lease(LeaseMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            role,
            active_origin,
            active_client_id,
        });
        let status = ServerMessage::Status(self.current_status.clone());
        let snapshot = (role == LeaseRole::Active)
            .then(|| self.build_snapshot_message())
            .flatten();

        let _ = reply.send(client_id.clone());
        let encoded = [Some(&hello), Some(&lease), Some(&status), snapshot.as_ref()]
            .into_iter()
            .flatten()
            .map(encode_server_message)
            .collect::<Result<Vec<_>, _>>();
        let ok = match encoded {
            Ok(payloads) => payloads
                .into_iter()
                .all(|payload| self.send_encoded_only(&client_id, payload)),
            Err(_) => {
                tracing::error!("refusing to send non-conformant Live Import message");
                self.remove_client_raw(&client_id);
                false
            }
        };
        if role == LeaseRole::Active {
            if ok {
                self.broadcast_standby_leases();
            } else {
                self.promote_next_after_loss();
            }
        }
        self.sync_cached_status();
    }

    fn on_client_disconnected(&mut self, client_id: &str) {
        let was_active = self.active_client_id.as_deref() == Some(client_id);
        if self.remove_client_raw(client_id) && was_active {
            self.promote_next_after_loss();
        }
        self.sync_cached_status();
    }

    fn remove_client_raw(&mut self, client_id: &str) -> bool {
        let Some(removed) = self.clients.remove(client_id) else {
            return false;
        };
        removed.evicted.store(true, Ordering::Release);
        let _ = removed.stream.shutdown(Shutdown::Both);
        self.standby_queue.retain(|id| id != client_id);
        if self.active_client_id.as_deref() == Some(client_id) {
            self.active_client_id = None;
        }
        true
    }

    fn promote_next_after_loss(&mut self) {
        while let Some(next_id) = self.standby_queue.pop_front() {
            if !self.clients.contains_key(&next_id) {
                continue;
            }
            self.active_client_id = Some(next_id.clone());
            let (active_origin, active_client_id) = self.active_lease_tuple();
            let lease = ServerMessage::Lease(LeaseMessage {
                protocol_version: PROTOCOL_VERSION,
                run_id: self.run_id.clone(),
                role: LeaseRole::Active,
                active_origin,
                active_client_id,
            });
            let status = ServerMessage::Status(self.current_status.clone());
            let snapshot = self.build_snapshot_message();

            let Ok(lease_raw) = encode_server_message(&lease) else {
                return;
            };
            let Ok(status_raw) = encode_server_message(&status) else {
                return;
            };
            let snap_raw = snapshot
                .as_ref()
                .and_then(|s| encode_server_message(s).ok());

            let ok = self.send_encoded_only(&next_id, lease_raw)
                && self.send_encoded_only(&next_id, status_raw)
                && snap_raw
                    .map(|raw| self.send_encoded_only(&next_id, raw))
                    .unwrap_or(true);
            if ok {
                self.broadcast_standby_leases();
                return;
            }
            self.active_client_id = None;
        }
    }

    fn broadcast_standby_leases(&mut self) {
        if self.standby_queue.is_empty() {
            return;
        }
        let (active_origin, active_client_id) = self.active_lease_tuple();
        let lease = ServerMessage::Lease(LeaseMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            role: LeaseRole::Standby,
            active_origin,
            active_client_id,
        });
        let Ok(payload) = encode_server_message(&lease) else {
            return;
        };
        let standby_ids: Vec<String> = self.standby_queue.iter().cloned().collect();
        for id in standby_ids {
            let _ = self.send_encoded_only(&id, payload.clone());
        }
    }

    fn send_non_fatal_error(
        &mut self,
        client_id: &str,
        code: ErrorCode,
        message: impl Into<String>,
    ) {
        let err = ServerMessage::Error(ErrorMessage {
            protocol_version: PROTOCOL_VERSION,
            code,
            message: message.into(),
            fatal: false,
            close_code: None,
        });
        let _ = self.send_to_client(client_id, &err);
    }

    fn on_client_message(&mut self, client_id: &str, message: ClientMessage) {
        match message {
            ClientMessage::Ping(ping) => {
                let pong = ServerMessage::Pong(PongMessage {
                    protocol_version: PROTOCOL_VERSION,
                    id: ping.id,
                });
                let _ = self.send_to_client(client_id, &pong);
            }
            ClientMessage::ResyncRequest(req) => {
                if self.active_client_id.as_deref() != Some(client_id) {
                    self.send_non_fatal_error(
                        client_id,
                        ErrorCode::NotActiveTab,
                        "Only the active tab may request a snapshot resync.",
                    );
                    return;
                }
                if let Some(req_run_id) = req.run_id.as_deref()
                    && req_run_id != self.run_id
                {
                    self.send_non_fatal_error(
                        client_id,
                        ErrorCode::ResyncUnavailable,
                        "Requested runId does not match active Live Import run.",
                    );
                    return;
                }
                if self.current_status.state == SessionState::Ready
                    && let Some(snapshot) = self.build_snapshot_message()
                {
                    let _ = self.send_to_client(client_id, &snapshot);
                } else {
                    let message = match self.current_status.state {
                        SessionState::OutOfDate if self.needs_update => format!(
                            "Capture session {} is out_of_date. {}",
                            self.capture_session,
                            crate::update_notice::UPDATE
                        ),
                        SessionState::OutOfDate => format!(
                            "Capture session {} is out_of_date; log in again for a fresh validated snapshot.",
                            self.capture_session
                        ),
                        SessionState::UnverifiableAccount => format!(
                            "Capture session {} has an unverifiable account; log in again for a fresh validated snapshot.",
                            self.capture_session
                        ),
                        SessionState::WaitingForLogin => {
                            "Waiting for game login before a snapshot is available.".to_owned()
                        }
                        SessionState::CapturingInitialInventory => {
                            "Initial inventory is still being collected.".to_owned()
                        }
                        SessionState::Ready => "Validated snapshot is not available.".to_owned(),
                    };
                    self.send_non_fatal_error(client_id, ErrorCode::ResyncUnavailable, message);
                }
            }
            ClientMessage::ReleaseLease(_) => {
                if self.active_client_id.as_deref() != Some(client_id) {
                    self.send_non_fatal_error(
                        client_id,
                        ErrorCode::NotActiveTab,
                        "Only the active tab may release the lease.",
                    );
                    return;
                }
                self.active_client_id = None;
                self.promote_next_after_loss();
                let (active_origin, active_client_id) = self.active_lease_tuple();
                let demote = ServerMessage::Lease(LeaseMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    role: LeaseRole::Standby,
                    active_origin,
                    active_client_id,
                });
                if self.send_to_client(client_id, &demote) {
                    self.standby_queue.push_back(client_id.to_owned());
                }
            }
        }
        self.sync_cached_status();
    }

    fn on_publish(&mut self, event: LiveEvent) {
        match event {
            LiveEvent::StatusChanged {
                capture_session,
                account,
                health,
            } => self.handle_status_changed(capture_session, account, health),
            LiveEvent::Snapshot {
                capture_session,
                account,
                inventory,
            } => self.handle_snapshot(capture_session, account, inventory),
            LiveEvent::Delta {
                capture_session,
                delta,
            } => self.handle_delta(capture_session, delta),
        }
        self.sync_cached_status();
    }

    fn handle_status_changed(
        &mut self,
        capture_session: u64,
        account: Option<InternalAccount>,
        health: LiveHealth,
    ) {
        match health {
            LiveHealth::WaitingForLogin => {
                self.capture_session = 0;
                self.seq = 0;
                self.had_snapshot_in_session = false;
                self.verified_account = None;
                self.validated_inventory = None;
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session: 0,
                    state: SessionState::WaitingForLogin,
                    account: None,
                    latest_seq: None,
                    reason: None,
                    message: None,
                    requires_new_login: None,
                };
                self.publish_status_if_changed(next_status);
            }
            LiveHealth::RecoveringKey | LiveHealth::CollectingInventory => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return;
                }
                if capture_session > self.capture_session {
                    self.capture_session = capture_session;
                    self.seq = 0;
                    self.had_snapshot_in_session = false;
                    self.validated_inventory = None;
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                } else if self.verified_account.is_none() {
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                }
                let contract_account = account
                    .as_ref()
                    .and_then(InternalAccount::verified)
                    .or(self.verified_account.as_ref())
                    .map(|acc| AccountIdentity::Verified(to_contract_verified(acc)));
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::CapturingInitialInventory,
                    account: contract_account,
                    latest_seq: None,
                    reason: None,
                    message: None,
                    requires_new_login: None,
                };
                self.publish_status_if_changed(next_status);
            }
            LiveHealth::Live => {
                // `Ready` is emitted only once `LiveEvent::Snapshot` assigns `seq >= 1`.
            }
            LiveHealth::UnverifiableAccount => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return;
                }
                self.capture_session = capture_session;
                self.seq = 0;
                self.had_snapshot_in_session = false;
                self.verified_account = None;
                self.validated_inventory = None;
                let contract_account = match account {
                    Some(InternalAccount::Unverifiable { reason, message }) => {
                        let non_empty = if message.trim().is_empty() {
                            "Login response could not be verified.".to_owned()
                        } else {
                            message
                        };
                        AccountIdentity::Unverifiable(UnverifiableAccount {
                            reason: map_unverifiable_reason(reason),
                            message: non_empty,
                        })
                    }
                    _ => AccountIdentity::Unverifiable(UnverifiableAccount {
                        reason: UnverifiableReason::MissingAccountUid,
                        message: "Login response did not contain a verified account UID."
                            .to_owned(),
                    }),
                };
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::UnverifiableAccount,
                    account: Some(contract_account),
                    latest_seq: None,
                    reason: None,
                    message: None,
                    requires_new_login: Some(true),
                };
                self.publish_status_if_changed(next_status);
            }
            LiveHealth::OutOfDate {
                reason,
                detail,
                requires_new_login: _,
            } => {
                if capture_session == 0 || capture_session < self.capture_session {
                    return;
                }
                if capture_session > self.capture_session {
                    self.capture_session = capture_session;
                    self.seq = 0;
                    self.had_snapshot_in_session = false;
                    self.verified_account = account
                        .as_ref()
                        .and_then(InternalAccount::verified)
                        .cloned();
                }
                self.validated_inventory = None;
                self.needs_update = matches!(reason, InternalOutOfDateReason::UnknownItems(_));
                let mapped_reason = match reason {
                    InternalOutOfDateReason::CaptureLoss => OutOfDateReason::PacketLoss,
                    InternalOutOfDateReason::DecodeError => OutOfDateReason::DecodeError,
                    // The contract has no reason for unknown items; the
                    // message names them.
                    InternalOutOfDateReason::ValidationError
                    | InternalOutOfDateReason::UnknownItems(_) => {
                        if self.had_snapshot_in_session {
                            OutOfDateReason::DecodeError
                        } else {
                            OutOfDateReason::IncompleteInitialInventory
                        }
                    }
                };
                let message = if detail.trim().is_empty() {
                    "Capture became out of date; log in again for a fresh validated snapshot."
                        .to_owned()
                } else {
                    detail
                };
                let contract_account = account
                    .as_ref()
                    .map(to_contract_account)
                    .or_else(|| self.current_status.account.clone());
                let next_status = StatusMessage {
                    protocol_version: PROTOCOL_VERSION,
                    run_id: self.run_id.clone(),
                    capture_session,
                    state: SessionState::OutOfDate,
                    account: contract_account,
                    latest_seq: (self.seq > 0).then_some(self.seq),
                    reason: Some(mapped_reason),
                    message: Some(message),
                    requires_new_login: Some(true),
                };
                self.publish_status_if_changed(next_status);
            }
        }
    }

    fn publish_status_if_changed(&mut self, next_status: StatusMessage) {
        if self.current_status == next_status {
            return;
        }
        let msg = ServerMessage::Status(next_status.clone());
        if let Err(err) = validate_server_message(&msg) {
            tracing::error!("invalid status transition suppressed: {err}");
            return;
        }
        self.current_status = next_status;
        self.broadcast(&msg);
    }

    fn handle_snapshot(
        &mut self,
        capture_session: u64,
        account: InternalVerified,
        inventory: ValidatedInventory,
    ) {
        if capture_session == 0 || capture_session < self.capture_session {
            return;
        }
        if capture_session > self.capture_session {
            self.capture_session = capture_session;
            self.seq = 0;
            self.had_snapshot_in_session = false;
        }
        let next_seq = self.seq + 1;
        let contract_account = AccountIdentity::Verified(to_contract_verified(&account));
        let next_status = StatusMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session,
            state: SessionState::Ready,
            account: Some(contract_account.clone()),
            latest_seq: Some(next_seq),
            reason: None,
            message: None,
            requires_new_login: None,
        };
        let snapshot_msg = ServerMessage::Snapshot(SnapshotMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session,
            seq: next_seq,
            account: contract_account,
            discs: inventory.discs.values().map(to_live_disc).collect(),
            wengines: inventory.wengines.values().map(to_live_wengine).collect(),
            agents: inventory.agents.values().map(to_live_agent).collect(),
        });
        let status_msg = ServerMessage::Status(next_status.clone());

        if let Err(err) = validate_server_message(&status_msg) {
            tracing::error!("invalid ready status suppressed: {err}");
            return;
        }
        if let Err(err) = validate_server_message(&snapshot_msg) {
            tracing::error!("invalid snapshot suppressed: {err}");
            return;
        }

        self.seq = next_seq;
        self.had_snapshot_in_session = true;
        self.verified_account = Some(account);
        self.validated_inventory = Some(inventory);
        self.current_status = next_status;

        self.broadcast(&status_msg);
        if let Some(active_id) = self.active_client_id.clone() {
            let _ = self.send_to_client(&active_id, &snapshot_msg);
        }
    }

    fn handle_delta(&mut self, capture_session: u64, delta: InventoryDelta) {
        if capture_session != self.capture_session
            || self.current_status.state != SessionState::Ready
            || delta.is_empty()
        {
            return;
        }
        let Some(account) = self.verified_account.as_ref() else {
            return;
        };
        let Some(current_inventory) = self.validated_inventory.as_ref() else {
            return;
        };

        let base_seq = self.seq;
        if base_seq == 0 {
            return;
        }
        let next_seq = base_seq + 1;

        let mut next_inventory = current_inventory.clone();
        apply_delta(&mut next_inventory, &delta);

        let contract_account = AccountIdentity::Verified(to_contract_verified(account));
        let delta_msg = ServerMessage::Delta(DeltaMessage {
            protocol_version: PROTOCOL_VERSION,
            run_id: self.run_id.clone(),
            capture_session,
            base_seq,
            seq: next_seq,
            account: contract_account,
            discs: SectionDelta {
                upsert: delta.upserted_discs.iter().map(to_live_disc).collect(),
                remove: delta
                    .removed_discs
                    .iter()
                    .map(|uid| format!("disc:{uid}"))
                    .collect(),
            },
            wengines: SectionDelta {
                upsert: delta
                    .upserted_wengines
                    .iter()
                    .map(to_live_wengine)
                    .collect(),
                remove: delta
                    .removed_wengines
                    .iter()
                    .map(|uid| format!("wengine:{uid}"))
                    .collect(),
            },
            agents: SectionDelta {
                upsert: delta.upserted_agents.iter().map(to_live_agent).collect(),
                remove: delta.removed_agents.clone(),
            },
        });
        if let Err(err) = validate_server_message(&delta_msg) {
            tracing::error!("invalid delta suppressed: {err}");
            return;
        }

        self.seq = next_seq;
        self.validated_inventory = Some(next_inventory);
        self.current_status.latest_seq = Some(next_seq);

        if let Some(active_id) = self.active_client_id.clone() {
            let _ = self.send_to_client(&active_id, &delta_msg);
        }
    }

    fn shutdown_all_clients(&mut self) {
        let clients = std::mem::take(&mut self.clients);
        self.active_client_id = None;
        self.standby_queue.clear();
        for (_, client) in clients {
            if client.tx.try_send(ClientOutbound::CloseGoingAway).is_err() {
                client.evicted.store(true, Ordering::Release);
                let _ = client.stream.shutdown(Shutdown::Both);
            }
        }
        self.sync_cached_status();
    }
}

fn apply_delta(inventory: &mut ValidatedInventory, delta: &InventoryDelta) {
    for disc in &delta.upserted_discs {
        inventory.discs.insert(disc.uid, disc.clone());
    }
    for uid in &delta.removed_discs {
        inventory.discs.remove(uid);
    }
    for wengine in &delta.upserted_wengines {
        inventory.wengines.insert(wengine.uid, wengine.clone());
    }
    for uid in &delta.removed_wengines {
        inventory.wengines.remove(uid);
    }
    for agent in &delta.upserted_agents {
        inventory.agents.insert(agent.game_id, agent.clone());
    }
    if !delta.removed_agents.is_empty() {
        let removed: HashSet<&str> = delta.removed_agents.iter().map(String::as_str).collect();
        inventory
            .agents
            .retain(|_, agent| !removed.contains(agent.id.as_str()));
    }
}

fn to_contract_verified(account: &InternalVerified) -> VerifiedAccount {
    VerifiedAccount {
        id: account.id(),
        region: account.region.clone(),
        uid: account.uid,
    }
}

fn map_unverifiable_reason(reason: InternalUnverifiableReason) -> UnverifiableReason {
    match reason {
        InternalUnverifiableReason::MissingAccountUid => UnverifiableReason::MissingAccountUid,
        InternalUnverifiableReason::FallbackLoginCommand => {
            UnverifiableReason::FallbackLoginCommand
        }
        InternalUnverifiableReason::ProtocolMismatch => UnverifiableReason::ProtocolMismatch,
    }
}

fn to_contract_account(account: &InternalAccount) -> AccountIdentity {
    match account {
        InternalAccount::Verified(verified) => {
            AccountIdentity::Verified(to_contract_verified(verified))
        }
        InternalAccount::Unverifiable { reason, message } => {
            AccountIdentity::Unverifiable(UnverifiableAccount {
                reason: map_unverifiable_reason(*reason),
                message: if message.trim().is_empty() {
                    "Account identity could not be verified.".to_owned()
                } else {
                    message.clone()
                },
            })
        }
    }
}

fn map_stat(stat: ExportStat) -> Stat {
    match stat {
        ExportStat::Hp => Stat::Hp,
        ExportStat::HpPercent => Stat::HpPercent,
        ExportStat::Atk => Stat::Atk,
        ExportStat::AtkPercent => Stat::AtkPercent,
        ExportStat::Def => Stat::Def,
        ExportStat::DefPercent => Stat::DefPercent,
        ExportStat::Crit => Stat::Crit,
        ExportStat::CritDamage => Stat::CritDamage,
        ExportStat::Pen => Stat::Pen,
        ExportStat::PenPercent => Stat::PenPercent,
        ExportStat::AnomalyProficiency => Stat::AnomalyProficiency,
        ExportStat::AnomalyMastery => Stat::AnomalyMastery,
        ExportStat::Impact => Stat::Impact,
        ExportStat::EnergyRegen => Stat::EnergyRegen,
        ExportStat::Physical => Stat::Physical,
        ExportStat::Fire => Stat::Fire,
        ExportStat::Ice => Stat::Ice,
        ExportStat::Electric => Stat::Electric,
        ExportStat::Ether => Stat::Ether,
        ExportStat::Wind => Stat::Wind,
    }
}

fn map_rarity(rarity: ExportRarity) -> Rarity {
    match rarity {
        ExportRarity::B => Rarity::B,
        ExportRarity::A => Rarity::A,
        ExportRarity::S => Rarity::S,
    }
}

fn map_slot(slot: ExportSlot) -> Slot {
    match slot {
        ExportSlot::One => Slot::One,
        ExportSlot::Two => Slot::Two,
        ExportSlot::Three => Slot::Three,
        ExportSlot::Four => Slot::Four,
        ExportSlot::Five => Slot::Five,
        ExportSlot::Six => Slot::Six,
    }
}

fn map_specialty(specialty: Specialty) -> ContractSpecialty {
    match specialty {
        Specialty::Attack => ContractSpecialty::Attack,
        Specialty::Stun => ContractSpecialty::Stun,
        Specialty::Anomaly => ContractSpecialty::Anomaly,
        Specialty::Support => ContractSpecialty::Support,
        Specialty::Defense => ContractSpecialty::Defense,
        Specialty::Rupture => ContractSpecialty::Rupture,
        Specialty::Armorer => ContractSpecialty::Armorer,
    }
}

fn to_live_disc(disc: &ValidatedDisc) -> LiveDisc {
    LiveDisc {
        id: disc.live_id(),
        set_key: disc.set_key.clone(),
        slot_key: map_slot(disc.slot_key),
        level: disc.level,
        rarity: map_rarity(disc.rarity),
        main_stat_key: map_stat(disc.main_stat_key),
        location: disc.location.clone(),
        substats: disc
            .substats
            .iter()
            .map(|sub| LiveSubstat {
                key: map_stat(sub.key),
                upgrades: sub.upgrades,
            })
            .collect(),
        lock: disc.lock,
        trash: disc.trash,
    }
}

fn to_live_wengine(wengine: &ValidatedWengine) -> LiveWengine {
    LiveWengine {
        id: wengine.live_id(),
        key: wengine.key.clone(),
        level: wengine.level,
        modification: wengine.modification,
        phase: wengine.phase,
        location: wengine.location.clone(),
        lock: wengine.lock,
    }
}

fn to_live_agent(agent: &ValidatedAgent) -> LiveAgent {
    LiveAgent {
        id: agent.id.clone(),
        key: agent.key.clone(),
        specialty: map_specialty(agent.specialty),
        level: agent.level,
        promotion: agent.promotion,
        mindscape: agent.mindscape,
        core: agent.core,
        basic: agent.basic,
        special: agent.special,
        dodge: agent.dodge,
        chain: agent.chain,
        assist: agent.assist,
        potential: agent.potential,
    }
}

fn run_coordinator(
    run_id: String,
    endpoint: String,
    cmd_rx: mpsc::Receiver<CoordinatorCmd>,
    cached_status: Arc<Mutex<LiveConnectionStatus>>,
) {
    let mut state = CoordinatorState::new(run_id, endpoint, cached_status);
    while let Ok(cmd) = cmd_rx.recv() {
        match cmd {
            CoordinatorCmd::ClientConnected {
                origin,
                tx,
                stream,
                evicted,
                reply,
            } => state.on_client_connected(origin, tx, stream, evicted, reply),
            CoordinatorCmd::ClientMessage { client_id, message } => {
                state.on_client_message(&client_id, message);
            }
            CoordinatorCmd::ClientDisconnected { client_id } => {
                state.on_client_disconnected(&client_id);
            }
            CoordinatorCmd::Publish(event) => state.on_publish(event),
            CoordinatorCmd::GetStatus(reply) => {
                state.sync_cached_status();
                let status = state
                    .cached_status
                    .lock()
                    .expect("live status mutex poisoned")
                    .clone();
                let _ = reply.send(status);
            }
            CoordinatorCmd::Shutdown => {
                state.shutdown_all_clients();
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::assets::IdMaps;
    use crate::crypto::session::{
        AccountIdentity as InternalAccount, VerifiedAccount as InternalVerified,
    };
    use crate::data::{
        AgentInfo, AgentSkill, DiscInfo, DiscStat, DressedEquip, SyncUpdate, WeaponInfo,
    };
    use crate::inventory::{InventoryEvent, LiveTracker};
    use live_import_contract::{
        AccountIdentity as ContractAccount, ErrorCode, LeaseRole, ResyncReason,
        ResyncRequestMessage, ServerMessage, parse_and_validate_server_message,
    };
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, TcpListener};
    use tungstenite::http::{HeaderValue, Request, StatusCode};
    use tungstenite::{Message, WebSocket};

    fn connect_client(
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

        let uri = format!("ws://{addr}{path}");
        let mut builder = Request::builder()
            .method("GET")
            .uri(uri)
            .header("Host", addr.to_string())
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header(
                "Sec-WebSocket-Key",
                tungstenite::handshake::client::generate_key(),
            );
        if let Some(origin) = origin {
            builder = builder.header("Origin", HeaderValue::from_str(origin).unwrap());
        }
        let req = builder.body(()).unwrap();

        match tungstenite::client(req, stream) {
            Ok((ws, _)) => Ok(ws),
            Err(tungstenite::HandshakeError::Failure(err)) => Err(err),
            Err(tungstenite::HandshakeError::Interrupted(_)) => {
                panic!("blocking client handshake unexpectedly interrupted")
            }
        }
    }

    fn send_raw_upgrade(addr: SocketAddr, path: &str, origin_headers: &[&str]) -> String {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut req = format!(
            "GET {path} HTTP/1.1\r\n\
             Host: {addr}\r\n\
             Connection: Upgrade\r\n\
             Upgrade: websocket\r\n\
             Sec-WebSocket-Version: 13\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
        );
        for origin in origin_headers {
            req.push_str(&format!("Origin: {origin}\r\n"));
        }
        req.push_str("\r\n");
        stream.write_all(req.as_bytes()).unwrap();
        stream.flush().unwrap();

        let mut response = String::new();
        let _ = stream.read_to_string(&mut response);
        response
    }

    fn recv_server_msg(ws: &mut WebSocket<TcpStream>) -> ServerMessage {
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

    fn send_json(ws: &mut WebSocket<TcpStream>, val: serde_json::Value) {
        ws.send(Message::text(val.to_string())).unwrap();
    }

    fn drain_tracker(tracker: &mut LiveTracker, server: &LiveServer) {
        for event in tracker.drain_events() {
            server.publish(event);
        }
    }

    fn verified_account(region: &str, uid: u32) -> InternalAccount {
        InternalAccount::Verified(InternalVerified {
            region: region.to_owned(),
            uid,
        })
    }

    fn test_disc_with_subs(uid: u32, level: u32, subs: &[(u32, u32)]) -> DiscInfo {
        DiscInfo {
            lock: None,
            trash: None,
            uid,
            id: 31041,
            level,
            main_stat: DiscStat {
                key: 11103,
                add_value: 0,
            },
            sub_stats: subs
                .iter()
                .map(|&(key, add_value)| DiscStat { key, add_value })
                .collect(),
        }
    }

    fn test_disc(uid: u32, level: u32) -> DiscInfo {
        if level == 0 {
            test_disc_with_subs(uid, level, &[(20103, 1), (21103, 1), (12102, 1)])
        } else {
            test_disc_with_subs(
                uid,
                level,
                &[(20103, 1 + level / 3), (21103, 1), (12102, 1), (13102, 1)],
            )
        }
    }

    fn test_wengine(uid: u32, level: u32, modification: u32) -> WeaponInfo {
        WeaponInfo {
            lock: None,
            id: 12001,
            uid,
            level,
            phase: 1,
            modification,
        }
    }

    fn test_agent(id: u32, weapon_uid: u32, disc_uids: &[u32]) -> AgentInfo {
        AgentInfo {
            id,
            level: 60,
            promotion: 6,
            weapon_uid,
            mindscape: 3,
            potential: None,
            skills: [0, 1, 2, 3, 5, 6]
                .into_iter()
                .map(|skill_type| AgentSkill {
                    skill_type,
                    level: 1,
                })
                .collect(),
            dressed_equips: disc_uids
                .iter()
                .map(|uid| DressedEquip { uid: *uid })
                .collect(),
        }
    }

    #[test]
    fn bind_reports_addr_in_use_and_shutdown_releases_listener() {
        let occupied = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = occupied.local_addr().unwrap().port();

        let err = LiveServer::bind(port, "run-1".into())
            .err()
            .expect("binding an occupied port must fail");
        assert_eq!(err.kind(), io::ErrorKind::AddrInUse);

        drop(occupied);

        let server = LiveServer::bind(port, "run-1".into()).unwrap();
        assert_eq!(server.local_addr().ip(), IpAddr::V4(Ipv4Addr::LOCALHOST));
        assert_eq!(server.local_addr().port(), port);
        assert_eq!(server.endpoint(), format!("ws://127.0.0.1:{port}/ws"));
        assert_eq!(
            server.status(),
            LiveConnectionStatus {
                endpoint: format!("ws://127.0.0.1:{port}/ws"),
                active_origin: None,
                active_client_id: None,
                standby_clients: 0,
                published_seq: 0,
                capture_session: 0,
                state: SessionState::WaitingForLogin,
            }
        );

        server.shutdown();

        // Port must be immediately rebindable after shutdown().
        let rebound = LiveServer::bind(port, "run-2".into()).unwrap();
        drop(rebound);
        let rebound_after_drop = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        drop(rebound_after_drop);
    }

    #[test]
    fn handshake_accepts_a_configured_extra_origin_only_exactly() {
        let server = LiveServer::bind_with_origins(
            0,
            "run-extra-origin".into(),
            vec!["https://optimizer.example".into()],
        )
        .unwrap();
        let addr = server.local_addr();
        for origin in [
            "http://optimizer.example",
            "https://optimizer.example/",
            "https://OPTIMIZER.example",
            "https://evil.optimizer.example",
            "https://optimizer.example.evil",
        ] {
            let raw = send_raw_upgrade(addr, "/ws", &[origin]);
            assert!(raw.starts_with("HTTP/1.1 403"), "{origin}: {raw:?}");
        }

        let mut ws = connect_client(addr, "/ws", Some("https://optimizer.example")).unwrap();
        let hello = recv_server_msg(&mut ws);
        assert!(matches!(hello, ServerMessage::Hello(_)), "{hello:?}");
        let ServerMessage::Lease(lease) = recv_server_msg(&mut ws) else {
            panic!("expected lease");
        };
        assert_eq!(lease.role, LeaseRole::Active);
        assert_eq!(
            lease.active_origin.as_deref(),
            Some("https://optimizer.example")
        );
        // The built-in origins stay allowed alongside the extra one.
        let mut local = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(
            recv_server_msg(&mut local),
            ServerMessage::Hello(_)
        ));
        drop(ws);
        drop(local);
        server.shutdown();
    }

    #[test]
    fn handshake_enforces_exact_origins_and_ws_path_without_disclosure() {
        let server = LiveServer::bind(0, "run-handshake".into()).unwrap();
        let addr = server.local_addr();

        // Check every handshake case from 09-invalid-messages.json plus extra edge cases.
        let invalid_json =
            include_str!("../contracts/live-import/v1/examples/09-invalid-messages.json");
        let invalid: serde_json::Value = serde_json::from_str(invalid_json).unwrap();
        for case in invalid["cases"].as_array().unwrap() {
            if case["direction"].as_str() != Some("handshake") {
                continue;
            }
            let name = case["name"].as_str().unwrap();
            let origin = case["origin"].as_str().unwrap();
            let path = case["path"].as_str().unwrap();
            let expected = case["expectedRejection"].as_str().unwrap();

            let err = connect_client(addr, path, (!origin.is_empty()).then_some(origin))
                .expect_err(&format!("case {name} should have been rejected"));
            let tungstenite::Error::Http(resp) = err else {
                panic!("case {name} expected HTTP rejection, got {err:?}");
            };
            let expected_status = match expected {
                "http_403" => StatusCode::FORBIDDEN,
                "http_404" => StatusCode::NOT_FOUND,
                other => panic!("unexpected rejection {other}"),
            };
            assert_eq!(resp.status(), expected_status, "case {name}");

            let origins: Vec<&str> = if origin.is_empty() {
                vec![]
            } else {
                vec![origin]
            };
            let raw = send_raw_upgrade(addr, path, &origins);
            assert!(
                raw.starts_with(&format!("HTTP/1.1 {}", expected_status.as_u16())),
                "case {name} raw response: {raw:?}"
            );
            assert!(!raw.contains("disc:"), "disclosed disc in {name}: {raw}");
            assert!(
                !raw.contains("wengine:"),
                "disclosed wengine in {name}: {raw}"
            );
            assert!(!raw.contains("uid"), "disclosed uid in {name}: {raw}");
        }

        // Additional origin/path negative cases.
        for (path, origins, expected_code) in [
            (
                "/ws",
                vec!["http://localhost:4200", "http://localhost:4300"],
                403,
            ),
            ("/ws", vec!["http://localhost:4201"], 403),
            ("/ws", vec!["http://LOCALHOST:4200"], 403),
            ("/ws/", vec!["http://localhost:4200"], 404),
            ("/ws?foo=1", vec!["http://localhost:4200"], 404),
        ] {
            let raw = send_raw_upgrade(addr, path, &origins);
            assert!(
                raw.starts_with(&format!("HTTP/1.1 {expected_code}")),
                "unexpected response for {path} / {origins:?}: {raw:?}"
            );
        }

        // Both local origins connect cleanly and receive hello -> lease -> status.
        let mut ws_4200 = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        let hello = recv_server_msg(&mut ws_4200);
        let ServerMessage::Hello(hello) = hello else {
            panic!("expected hello, got {hello:?}");
        };
        assert_eq!(hello.run_id, "run-handshake");
        assert_eq!(hello.server_name, "ZZZ-Fetcher");
        assert_eq!(hello.server_version, env!("CARGO_PKG_VERSION"));
        assert_eq!(hello.game_version, crate::assets::game_version());
        assert_eq!(hello.optimizer_version, crate::assets::optimizer_version());

        let ServerMessage::Lease(lease) = recv_server_msg(&mut ws_4200) else {
            panic!("expected lease");
        };
        assert_eq!(lease.role, LeaseRole::Active);
        assert_eq!(
            lease.active_origin.as_deref(),
            Some("http://localhost:4200")
        );
        assert_eq!(
            lease.active_client_id.as_deref(),
            Some(hello.client_id.as_str())
        );

        let ServerMessage::Status(status) = recv_server_msg(&mut ws_4200) else {
            panic!("expected status");
        };
        assert_eq!(status.state, SessionState::WaitingForLogin);
        assert_eq!(status.capture_session, 0);

        let mut ws_4300 = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        let ServerMessage::Hello(hello_2) = recv_server_msg(&mut ws_4300) else {
            panic!("expected hello for 4300");
        };
        assert_ne!(hello_2.client_id, hello.client_id);
        let ServerMessage::Lease(lease_2) = recv_server_msg(&mut ws_4300) else {
            panic!("expected standby lease for 4300");
        };
        assert_eq!(lease_2.role, LeaseRole::Standby);
        assert_eq!(
            lease_2.active_origin.as_deref(),
            Some("http://localhost:4200")
        );
        assert_eq!(
            lease_2.active_client_id.as_deref(),
            Some(hello.client_id.as_str())
        );
        let ServerMessage::Status(status_2) = recv_server_msg(&mut ws_4300) else {
            panic!("expected status for 4300");
        };
        assert_eq!(status_2.state, SessionState::WaitingForLogin);

        let live_status = server.status();
        assert_eq!(
            live_status.active_origin.as_deref(),
            Some("http://localhost:4200")
        );
        assert_eq!(
            live_status.active_client_id.as_deref(),
            Some(hello.client_id.as_str())
        );
        assert_eq!(live_status.standby_clients, 1);

        drop(ws_4200);
        drop(ws_4300);
        server.shutdown();
    }

    #[test]
    fn initial_connection_lifecycle_deduplicates_capturing_and_streams_snapshot_then_delta() {
        let server = LiveServer::bind(0, "run-initial".into()).unwrap();
        let addr = server.local_addr();
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        let ServerMessage::Status(st) = recv_server_msg(&mut ws) else {
            panic!("expected waiting_for_login status");
        };
        assert_eq!(st.state, SessionState::WaitingForLogin);
        assert_eq!(st.capture_session, 0);

        // Resync before ready must return non-fatal resync_unavailable.
        send_json(
            &mut ws,
            serde_json::to_value(ClientMessage::ResyncRequest(ResyncRequestMessage {
                protocol_version: PROTOCOL_VERSION,
                run_id: Some("run-initial".into()),
                capture_session: None,
                last_applied_seq: None,
                reason: ResyncReason::Manual,
            }))
            .unwrap(),
        );
        let ServerMessage::Error(err) = recv_server_msg(&mut ws) else {
            panic!("expected resync_unavailable error");
        };
        assert_eq!(err.code, ErrorCode::ResyncUnavailable);
        assert!(!err.fatal);
        assert_eq!(err.close_code, None);

        // Application-level ping -> pong.
        send_json(
            &mut ws,
            json!({
                "protocolVersion": 1,
                "type": "ping",
                "id": "hb-1"
            }),
        );
        let ServerMessage::Pong(pong) = recv_server_msg(&mut ws) else {
            panic!("expected pong");
        };
        assert_eq!(pong.id.as_deref(), Some("hb-1"));

        // Login + key recovery emits exactly one capturing_initial_inventory status.
        tracker.on_login(1, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(capturing) = recv_server_msg(&mut ws) else {
            panic!("expected capturing_initial_inventory status");
        };
        assert_eq!(capturing.capture_session, 1);
        assert_eq!(capturing.state, SessionState::CapturingInitialInventory);
        assert!(matches!(
            capturing.account,
            Some(ContractAccount::Verified(ref acc)) if acc.id == "America:10000001"
        ));

        // Partial sections do not emit Ready prematurely.
        let mut housekeeper = WeaponInfo {
            id: 13106,
            phase: 2,
            ..test_wengine(55, 1, 0)
        };
        tracker.on_inventory_event(
            InventoryEvent::Discs(vec![test_disc(100, 0), test_disc(101, 0)]),
            maps,
        );
        tracker.on_inventory_event(InventoryEvent::Wengines(vec![housekeeper.clone()]), maps);
        drain_tracker(&mut tracker, &server);
        assert_eq!(
            server.status().state,
            SessionState::CapturingInitialInventory
        );

        // Third section validates inventory -> Status(Ready, latestSeq: 1) then Snapshot(seq: 1).
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(ready) = recv_server_msg(&mut ws) else {
            panic!("expected ready status (and no duplicate capturing_initial_inventory)");
        };
        assert_eq!(ready.capture_session, 1);
        assert_eq!(ready.state, SessionState::Ready);
        assert_eq!(ready.latest_seq, Some(1));

        let ServerMessage::Snapshot(snap) = recv_server_msg(&mut ws) else {
            panic!("expected snapshot");
        };
        assert_eq!(snap.capture_session, 1);
        assert_eq!(snap.seq, 1);
        assert_eq!(snap.discs.len(), 2);
        assert_eq!(snap.wengines.len(), 1);
        assert_eq!(snap.agents.len(), 1);
        assert_eq!(snap.discs[0].lock, None);
        assert_eq!(snap.discs[0].trash, None);
        assert_eq!(snap.wengines[0].lock, None);
        assert_eq!(snap.wengines[0].key, "Housekeeper");
        assert_eq!(snap.wengines[0].phase, 2);
        assert_eq!(snap.agents[0].potential, None);

        // A play update must include explicit false values on the wire.
        let mut flagged_disc = test_disc(101, 3);
        flagged_disc.lock = Some(false);
        flagged_disc.trash = Some(true);
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                discs: vec![flagged_disc],
                removed_wengines: vec![],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Delta(delta) = recv_server_msg(&mut ws) else {
            panic!("expected delta");
        };
        assert_eq!(delta.capture_session, 1);
        assert_eq!(delta.base_seq, 1);
        assert_eq!(delta.seq, 2);
        assert_eq!(delta.discs.upsert.len(), 1);
        assert_eq!(delta.discs.upsert[0].id, "disc:101");
        assert_eq!(delta.discs.upsert[0].level, 3);
        assert_eq!(delta.discs.upsert[0].lock, Some(false));
        assert_eq!(delta.discs.upsert[0].trash, Some(true));

        // A phase upgrade changes neither the engine's level nor its identity.
        housekeeper.phase = 5;
        housekeeper.lock = Some(true);
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                wengines: vec![housekeeper],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(upgrade) = recv_server_msg(&mut ws) else {
            panic!("expected phase upgrade");
        };
        assert_eq!(upgrade.base_seq, delta.seq);
        assert_eq!(upgrade.wengines.upsert.len(), 1);
        assert_eq!(upgrade.wengines.upsert[0].id, snap.wengines[0].id);
        assert_eq!(upgrade.wengines.upsert[0].phase, 5);
        assert_eq!(upgrade.wengines.upsert[0].lock, Some(true));

        let st = server.status();
        assert_eq!(st.state, SessionState::Ready);
        assert_eq!(st.capture_session, 1);
        assert_eq!(st.published_seq, 3);

        drop(ws);
        server.shutdown();
    }

    #[test]
    fn late_connection_resync_and_reconnect_serve_fresh_snapshot_at_latest_seq() {
        let server = LiveServer::bind(0, "run-late".into()).unwrap();
        let addr = server.local_addr();
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        // Advance to Ready at seq 3 while zero browsers are connected.
        tracker.on_login(1, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                discs: vec![test_disc(100, 3)],
                ..Default::default()
            }),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                agents: vec![test_agent(1021, 0, &[100])],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        assert_eq!(server.status().published_seq, 3);
        assert_eq!(server.status().state, SessionState::Ready);

        // Late connection on port 4300 gets hello -> active lease -> status(ready, latestSeq: 3) -> snapshot(seq: 3).
        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        let ServerMessage::Status(status) = recv_server_msg(&mut ws) else {
            panic!("expected ready status");
        };
        assert_eq!(status.state, SessionState::Ready);
        assert_eq!(status.latest_seq, Some(3));

        let ServerMessage::Snapshot(snap) = recv_server_msg(&mut ws) else {
            panic!("expected snapshot at seq 3");
        };
        assert_eq!(snap.seq, 3);
        assert_eq!(snap.discs[0].level, 3);
        assert_eq!(snap.wengines[0].location, "");

        // Subsequent delta chains baseSeq 3 -> seq 4.
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                removed_wengines: vec![55],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(delta) = recv_server_msg(&mut ws) else {
            panic!("expected delta seq 4");
        };
        assert_eq!(delta.base_seq, 3);
        assert_eq!(delta.seq, 4);
        assert_eq!(delta.wengines.remove, vec!["wengine:55"]);

        // Explicit resync_request receives fresh snapshot at seq 4.
        send_json(
            &mut ws,
            json!({
                "protocolVersion": 1,
                "type": "resync_request",
                "runId": "run-late",
                "captureSession": 1,
                "lastAppliedSeq": 2,
                "reason": "sequence_gap"
            }),
        );
        let ServerMessage::Snapshot(resync_snap) = recv_server_msg(&mut ws) else {
            panic!("expected snapshot on resync");
        };
        assert_eq!(resync_snap.seq, 4);
        assert!(resync_snap.wengines.is_empty());

        // Disconnect and reconnect receives snapshot at seq 4.
        drop(ws);
        let mut reconnected = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(
            recv_server_msg(&mut reconnected),
            ServerMessage::Hello(_)
        ));
        assert!(matches!(
            recv_server_msg(&mut reconnected),
            ServerMessage::Lease(_)
        ));
        let ServerMessage::Status(st2) = recv_server_msg(&mut reconnected) else {
            panic!("expected ready status on reconnect");
        };
        assert_eq!(st2.latest_seq, Some(4));
        let ServerMessage::Snapshot(snap2) = recv_server_msg(&mut reconnected) else {
            panic!("expected snapshot on reconnect");
        };
        assert_eq!(snap2.seq, 4);
        assert!(snap2.wengines.is_empty());

        drop(reconnected);
        server.shutdown();
    }

    fn assert_no_message_soon(ws: &mut WebSocket<TcpStream>, timeout: Duration) {
        ws.get_ref().set_read_timeout(Some(timeout)).unwrap();
        let res = ws.read();
        ws.get_ref()
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        assert!(
            matches!(
                res,
                Err(tungstenite::Error::Io(ref e))
                    if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
            ),
            "expected no unexpected server message, got {res:?}"
        );
    }

    fn close_cleanly(mut ws: WebSocket<TcpStream>) {
        let _ = ws.close(None);
        let _ = ws.flush();
        while let Ok(msg) = ws.read() {
            if matches!(msg, Message::Close(_)) {
                break;
            }
        }
    }

    #[test]
    fn unverifiable_and_out_of_date_never_serve_stale_data_until_fresh_snapshot() {
        let server = LiveServer::bind(0, "run-stale".into()).unwrap();
        let addr = server.local_addr();
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Status(_)));

        // Session 1: unverifiable login -> status(unverifiable_account), no snapshot, resync rejected.
        tracker.on_login(
            1,
            InternalAccount::Unverifiable {
                reason: crate::crypto::session::UnverifiableReason::MissingAccountUid,
                message: "Login response omitted account UID".into(),
            },
        );
        // Even if inventory events arrive, LiveTracker ignores them and LiveServer publishes no snapshot.
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(unver) = recv_server_msg(&mut ws) else {
            panic!("expected unverifiable_account status");
        };
        assert_eq!(unver.capture_session, 1);
        assert_eq!(unver.state, SessionState::UnverifiableAccount);
        assert_eq!(unver.requires_new_login, Some(true));
        assert!(matches!(
            unver.account,
            Some(ContractAccount::Unverifiable(ref acc))
                if acc.reason == UnverifiableReason::MissingAccountUid
        ));

        send_json(
            &mut ws,
            json!({
                "protocolVersion": 1,
                "type": "resync_request",
                "reason": "manual"
            }),
        );
        let ServerMessage::Error(err) = recv_server_msg(&mut ws) else {
            panic!("expected resync_unavailable for unverifiable_account");
        };
        assert_eq!(err.code, ErrorCode::ResyncUnavailable);
        assert!(!err.fatal);

        // Reconnect while unverifiable does not produce a snapshot.
        close_cleanly(ws);
        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        let ServerMessage::Status(st) = recv_server_msg(&mut ws) else {
            panic!("expected status on reconnect");
        };
        assert_eq!(st.state, SessionState::UnverifiableAccount);
        assert_no_message_soon(&mut ws, Duration::from_millis(80));

        // Session 2: initial inventory fails validation -> IncompleteInitialInventory.
        tracker.on_login(2, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(9999, 55, &[100])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(cap2) = recv_server_msg(&mut ws) else {
            panic!("expected capturing_initial_inventory for session 2");
        };
        assert_eq!(cap2.capture_session, 2);
        assert_eq!(cap2.state, SessionState::CapturingInitialInventory);

        let ServerMessage::Status(ood_init) = recv_server_msg(&mut ws) else {
            panic!("expected out_of_date for incomplete initial inventory");
        };
        assert_eq!(ood_init.capture_session, 2);
        assert_eq!(ood_init.state, SessionState::OutOfDate);
        assert_eq!(
            ood_init.reason,
            Some(OutOfDateReason::IncompleteInitialInventory)
        );
        assert_eq!(ood_init.requires_new_login, Some(true));
        assert_eq!(ood_init.latest_seq, None);
        assert_eq!(
            ood_init.message.as_deref(),
            Some("This version of ZZZ-Fetcher doesn't know Agent 9999 yet")
        );
        let resync = json!({ "protocolVersion": 1, "type": "resync_request", "reason": "manual" });
        send_json(&mut ws, resync);
        let ServerMessage::Error(err) = recv_server_msg(&mut ws) else {
            panic!("expected resync_unavailable for unknown items");
        };
        assert_eq!(err.code, ErrorCode::ResyncUnavailable);
        assert!(
            err.message.contains("Update ZZZ-Fetcher"),
            "{}",
            err.message
        );

        // Session 3: reaches Ready at seq 1, then CaptureLoss -> PacketLoss with latestSeq 1.
        tracker.on_login(3, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        assert!(
            matches!(recv_server_msg(&mut ws), ServerMessage::Status(s) if s.state == SessionState::CapturingInitialInventory)
        );
        assert!(
            matches!(recv_server_msg(&mut ws), ServerMessage::Status(s) if s.state == SessionState::Ready && s.latest_seq == Some(1))
        );
        assert!(
            matches!(recv_server_msg(&mut ws), ServerMessage::Snapshot(s) if s.capture_session == 3 && s.seq == 1)
        );

        tracker.note_capture_loss("KCP gap during play");
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(ood_loss) = recv_server_msg(&mut ws) else {
            panic!("expected out_of_date packet_loss");
        };
        assert_eq!(ood_loss.capture_session, 3);
        assert_eq!(ood_loss.state, SessionState::OutOfDate);
        assert_eq!(ood_loss.reason, Some(OutOfDateReason::PacketLoss));
        assert_eq!(ood_loss.latest_seq, Some(1));
        assert_eq!(ood_loss.requires_new_login, Some(true));

        // Even a direct Delta published while OutOfDate must be suppressed!
        server.publish(LiveEvent::Delta {
            capture_session: 3,
            delta: InventoryDelta {
                removed_discs: vec![100],
                ..Default::default()
            },
        });

        // resync_request and reconnect cannot repair OutOfDate.
        send_json(
            &mut ws,
            json!({
                "protocolVersion": 1,
                "type": "resync_request",
                "captureSession": 3,
                "lastAppliedSeq": 1,
                "reason": "manual"
            }),
        );
        let ServerMessage::Error(err) = recv_server_msg(&mut ws) else {
            panic!("expected resync_unavailable while out_of_date");
        };
        assert_eq!(err.code, ErrorCode::ResyncUnavailable);
        assert!(
            err.message.contains("; log in again for"),
            "{}",
            err.message
        );

        close_cleanly(ws);
        let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
        assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
        let ServerMessage::Status(st) = recv_server_msg(&mut ws) else {
            panic!("expected out_of_date status on reconnect");
        };
        assert_eq!(st.state, SessionState::OutOfDate);
        assert_eq!(st.requires_new_login, Some(true));
        assert_no_message_soon(&mut ws, Duration::from_millis(80));

        // DecodeError & post-last_good ValidationError map to OutOfDateReason::DecodeError.
        server.publish(LiveEvent::StatusChanged {
            capture_session: 3,
            account: Some(verified_account("America", 10_000_001)),
            health: LiveHealth::OutOfDate {
                reason: crate::inventory::OutOfDateReason::ValidationError,
                detail: "post-snapshot validation error".into(),
                requires_new_login: true,
            },
        });
        let ServerMessage::Status(ood_post_val) = recv_server_msg(&mut ws) else {
            panic!("expected out_of_date decode_error");
        };
        assert_eq!(ood_post_val.reason, Some(OutOfDateReason::DecodeError));

        // Fresh validated snapshot in a new capture session recovers cleanly and resets seq to 1.
        tracker.on_login(4, verified_account("Europe", 20_000_002));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(200, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(61, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1091, 61, &[200])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        let ServerMessage::Status(cap4) = recv_server_msg(&mut ws) else {
            panic!("expected capturing for session 4");
        };
        assert_eq!(cap4.capture_session, 4);
        assert_eq!(cap4.state, SessionState::CapturingInitialInventory);
        let ServerMessage::Status(ready4) = recv_server_msg(&mut ws) else {
            panic!("expected ready for session 4");
        };
        assert_eq!(ready4.capture_session, 4);
        assert_eq!(ready4.latest_seq, Some(1));
        let ServerMessage::Snapshot(snap4) = recv_server_msg(&mut ws) else {
            panic!("expected fresh snapshot for session 4");
        };
        assert_eq!(snap4.capture_session, 4);
        assert_eq!(snap4.seq, 1);
        assert!(matches!(
            snap4.account,
            ContractAccount::Verified(ref acc) if acc.id == "Europe:20000002"
        ));

        // Stale event from retired session 3 is ignored.
        server.publish(LiveEvent::Delta {
            capture_session: 3,
            delta: InventoryDelta {
                removed_discs: vec![200],
                ..Default::default()
            },
        });
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                discs: vec![test_disc(200, 3)],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(delta4) = recv_server_msg(&mut ws) else {
            panic!("expected session 4 delta");
        };
        assert_eq!(delta4.capture_session, 4);
        assert_eq!(delta4.base_seq, 1);
        assert_eq!(delta4.seq, 2);

        // Same-session recovery after OutOfDate via fresh Snapshot advances seq monotonically.
        server.publish(LiveEvent::StatusChanged {
            capture_session: 4,
            account: Some(verified_account("Europe", 20_000_002)),
            health: LiveHealth::OutOfDate {
                reason: crate::inventory::OutOfDateReason::DecodeError,
                detail: "decode glitch".into(),
                requires_new_login: true,
            },
        });
        let ServerMessage::Status(ood4) = recv_server_msg(&mut ws) else {
            panic!("expected out_of_date decode_error in session 4");
        };
        assert_eq!(ood4.reason, Some(OutOfDateReason::DecodeError));
        assert_eq!(ood4.latest_seq, Some(2));

        let recovered_inv = tracker.last_good().unwrap().clone();
        server.publish(LiveEvent::Snapshot {
            capture_session: 4,
            account: InternalVerified {
                region: "Europe".into(),
                uid: 20_000_002,
            },
            inventory: recovered_inv,
        });
        let ServerMessage::Status(ready_again) = recv_server_msg(&mut ws) else {
            panic!("expected ready status after same-session recovery");
        };
        assert_eq!(ready_again.capture_session, 4);
        assert_eq!(ready_again.latest_seq, Some(3));
        let ServerMessage::Snapshot(snap_again) = recv_server_msg(&mut ws) else {
            panic!("expected recovery snapshot");
        };
        assert_eq!(snap_again.capture_session, 4);
        assert_eq!(snap_again.seq, 3);

        close_cleanly(ws);
        server.shutdown();
    }

    #[test]
    fn competing_tabs_enforce_single_lease_and_handover_snapshot_before_delta() {
        let server = LiveServer::bind(0, "run-lease".into()).unwrap();
        let addr = server.local_addr();
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        tracker.on_login(1, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        // Tab 1 (4200) connects -> active.
        let mut tab1 = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        let ServerMessage::Hello(h1) = recv_server_msg(&mut tab1) else {
            panic!("expected hello 1");
        };
        let ServerMessage::Lease(l1) = recv_server_msg(&mut tab1) else {
            panic!("expected lease 1");
        };
        assert_eq!(l1.role, LeaseRole::Active);
        assert!(matches!(
            recv_server_msg(&mut tab1),
            ServerMessage::Status(_)
        ));
        let ServerMessage::Snapshot(s1) = recv_server_msg(&mut tab1) else {
            panic!("expected snapshot on active tab 1");
        };
        assert_eq!(s1.seq, 1);

        // Tab 2 (4300) connects -> standby, no snapshot.
        let mut tab2 = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        let ServerMessage::Hello(h2) = recv_server_msg(&mut tab2) else {
            panic!("expected hello 2");
        };
        let ServerMessage::Lease(l2) = recv_server_msg(&mut tab2) else {
            panic!("expected lease 2");
        };
        assert_eq!(l2.role, LeaseRole::Standby);
        assert_eq!(l2.active_origin.as_deref(), Some("http://localhost:4200"));
        assert_eq!(l2.active_client_id.as_deref(), Some(h1.client_id.as_str()));
        assert!(matches!(
            recv_server_msg(&mut tab2),
            ServerMessage::Status(_)
        ));
        assert_no_message_soon(&mut tab2, Duration::from_millis(60));

        // Tab 3 (4200) connects -> second standby in FIFO queue.
        let mut tab3 = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        let ServerMessage::Hello(h3) = recv_server_msg(&mut tab3) else {
            panic!("expected hello 3");
        };
        assert!(matches!(
            recv_server_msg(&mut tab3),
            ServerMessage::Lease(ref l) if l.role == LeaseRole::Standby
        ));
        assert!(matches!(
            recv_server_msg(&mut tab3),
            ServerMessage::Status(_)
        ));
        assert_no_message_soon(&mut tab3, Duration::from_millis(60));

        assert_eq!(server.status().standby_clients, 2);

        // Delta seq 2 goes ONLY to active tab1.
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                agents: vec![test_agent(1021, 0, &[100])],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(d2) = recv_server_msg(&mut tab1) else {
            panic!("expected delta seq 2 on active tab 1");
        };
        assert_eq!(d2.base_seq, 1);
        assert_eq!(d2.seq, 2);
        assert_no_message_soon(&mut tab2, Duration::from_millis(60));
        assert_no_message_soon(&mut tab3, Duration::from_millis(60));

        // Standby tab2 requests resync / release_lease -> non-fatal not_active_tab.
        send_json(
            &mut tab2,
            json!({ "protocolVersion": 1, "type": "resync_request", "reason": "manual" }),
        );
        let ServerMessage::Error(e1) = recv_server_msg(&mut tab2) else {
            panic!("expected not_active_tab");
        };
        assert_eq!(e1.code, ErrorCode::NotActiveTab);
        assert!(!e1.fatal);

        send_json(
            &mut tab2,
            json!({ "protocolVersion": 1, "type": "release_lease" }),
        );
        let ServerMessage::Error(e2) = recv_server_msg(&mut tab2) else {
            panic!("expected not_active_tab on release_lease");
        };
        assert_eq!(e2.code, ErrorCode::NotActiveTab);
        assert!(!e2.fatal);

        // Active tab1 releases lease -> tab2 promoted with fresh snapshot(seq: 2) before delta 3!
        send_json(
            &mut tab1,
            json!({ "protocolVersion": 1, "type": "release_lease", "runId": "run-lease" }),
        );
        let ServerMessage::Lease(tab1_demoted) = recv_server_msg(&mut tab1) else {
            panic!("expected demotion lease on tab1");
        };
        assert_eq!(tab1_demoted.role, LeaseRole::Standby);
        assert_eq!(
            tab1_demoted.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            tab1_demoted.active_client_id.as_deref(),
            Some(h2.client_id.as_str())
        );

        let ServerMessage::Lease(tab2_promoted) = recv_server_msg(&mut tab2) else {
            panic!("expected promotion lease on tab2");
        };
        assert_eq!(tab2_promoted.role, LeaseRole::Active);
        assert_eq!(
            tab2_promoted.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            tab2_promoted.active_client_id.as_deref(),
            Some(h2.client_id.as_str())
        );
        let ServerMessage::Status(tab2_status) = recv_server_msg(&mut tab2) else {
            panic!("expected status on promoted tab2");
        };
        assert_eq!(tab2_status.latest_seq, Some(2));
        let ServerMessage::Snapshot(tab2_snap) = recv_server_msg(&mut tab2) else {
            panic!("expected fresh snapshot on promoted tab2");
        };
        assert_eq!(tab2_snap.seq, 2);
        assert_eq!(tab2_snap.wengines[0].location, "");

        let ServerMessage::Lease(tab3_updated) = recv_server_msg(&mut tab3) else {
            panic!("expected updated standby lease on tab3");
        };
        assert_eq!(tab3_updated.role, LeaseRole::Standby);
        assert_eq!(
            tab3_updated.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            tab3_updated.active_client_id.as_deref(),
            Some(h2.client_id.as_str())
        );

        // Next delta seq 3 streams only to newly active tab2.
        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                agents: vec![test_agent(1021, 55, &[100])],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(d3) = recv_server_msg(&mut tab2) else {
            panic!("expected delta seq 3 on tab2");
        };
        assert_eq!(d3.base_seq, 2);
        assert_eq!(d3.seq, 3);
        assert_no_message_soon(&mut tab1, Duration::from_millis(60));
        assert_no_message_soon(&mut tab3, Duration::from_millis(60));

        // Disconnect tab2 -> FIFO promotes tab3 (since tab1 moved behind tab3 on release).
        close_cleanly(tab2);
        let ServerMessage::Lease(tab3_promoted) = recv_server_msg(&mut tab3) else {
            panic!("expected promotion lease on tab3");
        };
        assert_eq!(tab3_promoted.role, LeaseRole::Active);
        assert_eq!(
            tab3_promoted.active_client_id.as_deref(),
            Some(h3.client_id.as_str())
        );
        assert!(matches!(
            recv_server_msg(&mut tab3),
            ServerMessage::Status(_)
        ));
        let ServerMessage::Snapshot(tab3_snap) = recv_server_msg(&mut tab3) else {
            panic!("expected snapshot seq 3 on tab3");
        };
        assert_eq!(tab3_snap.seq, 3);
        assert_eq!(tab3_snap.wengines[0].location, "Nekomata");

        let ServerMessage::Lease(tab1_updated) = recv_server_msg(&mut tab1) else {
            panic!("expected standby update on tab1");
        };
        assert_eq!(
            tab1_updated.active_client_id.as_deref(),
            Some(h3.client_id.as_str())
        );

        // Disconnect tab3 -> tab1 is promoted, then solo release_lease transitions to unowned standby.
        close_cleanly(tab3);
        assert!(matches!(
            recv_server_msg(&mut tab1),
            ServerMessage::Lease(ref l) if l.role == LeaseRole::Active
        ));
        assert!(matches!(
            recv_server_msg(&mut tab1),
            ServerMessage::Status(_)
        ));
        assert!(matches!(
            recv_server_msg(&mut tab1),
            ServerMessage::Snapshot(ref s) if s.seq == 3
        ));

        send_json(
            &mut tab1,
            json!({ "protocolVersion": 1, "type": "release_lease" }),
        );
        let ServerMessage::Lease(unowned) = recv_server_msg(&mut tab1) else {
            panic!("expected unowned standby lease");
        };
        assert_eq!(unowned.role, LeaseRole::Standby);
        assert_eq!(unowned.active_origin, None);
        assert_eq!(unowned.active_client_id, None);
        assert_eq!(server.status().active_client_id, None);
        assert_eq!(server.status().standby_clients, 1);

        close_cleanly(tab1);
        server.shutdown();
    }

    #[test]
    fn released_solo_tab_receives_standby_lease_update_when_new_tab_connects() {
        let server = LiveServer::bind(0, "run-release-reconnect".into()).unwrap();
        let addr = server.local_addr();

        // Client A connects -> Active.
        let mut client_a = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        assert!(matches!(
            recv_server_msg(&mut client_a),
            ServerMessage::Hello(_)
        ));
        assert!(matches!(
            recv_server_msg(&mut client_a),
            ServerMessage::Lease(ref l) if l.role == LeaseRole::Active
        ));
        assert!(matches!(
            recv_server_msg(&mut client_a),
            ServerMessage::Status(_)
        ));

        // Client A sends release_lease -> Standby with active_origin: None, active_client_id: None.
        send_json(
            &mut client_a,
            json!({ "protocolVersion": 1, "type": "release_lease" }),
        );
        let ServerMessage::Lease(released) = recv_server_msg(&mut client_a) else {
            panic!("expected standby lease after release_lease");
        };
        assert_eq!(released.role, LeaseRole::Standby);
        assert_eq!(released.active_origin, None);
        assert_eq!(released.active_client_id, None);

        // Client B connects -> Active; Client A receives standby lease identifying Client B.
        let mut client_b = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        let ServerMessage::Hello(hello_b) = recv_server_msg(&mut client_b) else {
            panic!("expected hello on client B");
        };
        let ServerMessage::Lease(lease_b) = recv_server_msg(&mut client_b) else {
            panic!("expected active lease on client B");
        };
        assert_eq!(lease_b.role, LeaseRole::Active);
        assert_eq!(
            lease_b.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            lease_b.active_client_id.as_deref(),
            Some(hello_b.client_id.as_str())
        );
        assert!(matches!(
            recv_server_msg(&mut client_b),
            ServerMessage::Status(_)
        ));

        let ServerMessage::Lease(updated_a) = recv_server_msg(&mut client_a) else {
            panic!("expected standby lease update on client A when client B connects");
        };
        assert_eq!(updated_a.role, LeaseRole::Standby);
        assert_eq!(
            updated_a.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            updated_a.active_client_id.as_deref(),
            Some(hello_b.client_id.as_str())
        );

        let status = server.status();
        assert_eq!(
            status.active_origin.as_deref(),
            Some("http://localhost:4300")
        );
        assert_eq!(
            status.active_client_id.as_deref(),
            Some(hello_b.client_id.as_str())
        );
        assert_eq!(status.standby_clients, 1);

        close_cleanly(client_a);
        close_cleanly(client_b);
        server.shutdown();
    }

    fn connected_ws_pair(
        server_config: Option<tungstenite::protocol::WebSocketConfig>,
    ) -> (WebSocket<TcpStream>, WebSocket<TcpStream>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let addr = listener.local_addr().unwrap();
        let client_stream = TcpStream::connect(addr).unwrap();
        let (server_stream, _) = listener.accept().unwrap();
        client_stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        server_stream
            .set_read_timeout(Some(CLIENT_READ_POLL))
            .unwrap();
        server_stream
            .set_write_timeout(Some(CLIENT_WRITE_TIMEOUT))
            .unwrap();
        let server_ws = WebSocket::from_raw_socket(
            server_stream,
            tungstenite::protocol::Role::Server,
            server_config,
        );
        let client_ws =
            WebSocket::from_raw_socket(client_stream, tungstenite::protocol::Role::Client, None);
        (server_ws, client_ws)
    }

    #[test]
    fn write_with_abort_flushes_and_retries_on_write_buffer_full() {
        let cfg = tungstenite::protocol::WebSocketConfig::default()
            .write_buffer_size(64)
            .max_write_buffer_size(100);
        let (mut server_ws, mut client_ws) = connected_ws_pair(Some(cfg));
        let stop = AtomicBool::new(false);
        let evicted = AtomicBool::new(false);

        let first = "a".repeat(60);
        let second = "b".repeat(60);
        // First write fits under write_buffer_size(64) and remains buffered; second hits WriteBufferFull.
        server_ws.write(Message::text(first.clone())).unwrap();
        assert!(write_with_abort(
            &mut server_ws,
            second.clone(),
            &stop,
            &evicted
        ));
        assert!(flush_with_abort(&mut server_ws, &stop, &evicted));

        assert_eq!(client_ws.read().unwrap(), Message::text(first));
        assert_eq!(client_ws.read().unwrap(), Message::text(second));
    }

    #[test]
    fn drain_outbound_flushes_queued_text_before_close_going_away_during_shutdown() {
        let (mut server_ws, mut client_ws) = connected_ws_pair(None);
        let stop = AtomicBool::new(true);
        let evicted = AtomicBool::new(false);
        let (tx, rx) = mpsc::sync_channel(8);

        tx.send(ClientOutbound::Text("{\"queued\":1}".to_owned()))
            .unwrap();
        tx.send(ClientOutbound::CloseGoingAway).unwrap();

        assert!(matches!(
            drain_outbound(&mut server_ws, &stop, &evicted, &rx),
            DrainOutcome::CloseGoingAway
        ));
        send_close_frame(&mut server_ws, CLOSE_GOING_AWAY, "Live Import stopped");

        assert_eq!(
            client_ws.read().unwrap(),
            Message::text("{\"queued\":1}".to_owned())
        );
        let Message::Close(Some(close)) = client_ws.read().unwrap() else {
            panic!("expected close frame after queued text");
        };
        assert_eq!(u16::from(close.code), CLOSE_GOING_AWAY);
    }

    #[test]
    fn slow_client_queue_overflow_evicts_client_without_stalling_publish_or_healthy_tab() {
        let server = LiveServer::bind(0, "run-slow".into()).unwrap();
        let addr = server.local_addr();
        let maps = IdMaps::get();
        let mut tracker = LiveTracker::default();

        // Connect slow client (4200) and never read from it.
        let _slow = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        // Connect healthy client (4300) as standby.
        let mut healthy = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        assert!(matches!(
            recv_server_msg(&mut healthy),
            ServerMessage::Hello(_)
        ));
        assert!(matches!(
            recv_server_msg(&mut healthy),
            ServerMessage::Lease(ref l) if l.role == LeaseRole::Standby
        ));
        assert!(matches!(
            recv_server_msg(&mut healthy),
            ServerMessage::Status(_)
        ));

        // Build a sizable inventory so kernel socket buffers fill quickly if slow client doesn't read.
        let discs: Vec<DiscInfo> = (1..=80).map(|uid| test_disc(uid, 0)).collect();
        tracker.on_login(1, verified_account("America", 10_000_001));
        tracker.on_key_ready();
        tracker.on_inventory_event(InventoryEvent::Discs(discs), maps);
        tracker.on_inventory_event(
            InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
            maps,
        );
        tracker.on_inventory_event(
            InventoryEvent::Agents(vec![test_agent(1021, 55, &[1])]),
            maps,
        );
        drain_tracker(&mut tracker, &server);

        // Flood many deltas without reading from `_slow`; publish() must remain non-blocking.
        let start = Instant::now();
        for step in 0..160u32 {
            let level = if step % 2 == 0 { 3 } else { 0 };
            tracker.on_inventory_event(
                InventoryEvent::Sync(SyncUpdate {
                    discs: (2..=50).map(|uid| test_disc(uid, level)).collect(),
                    ..Default::default()
                }),
                maps,
            );
            drain_tracker(&mut tracker, &server);
        }
        let publish_elapsed = start.elapsed();
        assert!(
            publish_elapsed < Duration::from_secs(2),
            "publish() stalled on slow client: {publish_elapsed:?}"
        );

        // Wait briefly for slow client eviction and automatic promotion of healthy standby tab.
        let promoted = loop {
            match recv_server_msg(&mut healthy) {
                ServerMessage::Lease(l) if l.role == LeaseRole::Active => break l,
                ServerMessage::Status(_) => continue,
                other => panic!("unexpected message on healthy tab before promotion: {other:?}"),
            }
        };
        assert_eq!(
            promoted.active_origin.as_deref(),
            Some("http://localhost:4300")
        );

        // Healthy tab must receive status(ready) + fresh snapshot at current seq and then live deltas.
        let current_seq = loop {
            match recv_server_msg(&mut healthy) {
                ServerMessage::Status(st) if st.state == SessionState::Ready => {
                    assert!(st.latest_seq.unwrap() >= 1);
                }
                ServerMessage::Snapshot(snap) => break snap.seq,
                other => panic!("expected status/snapshot on promoted healthy tab, got {other:?}"),
            }
        };
        assert_eq!(server.status().standby_clients, 0);

        tracker.on_inventory_event(
            InventoryEvent::Sync(SyncUpdate {
                discs: vec![test_disc(60, 3)],
                ..Default::default()
            }),
            maps,
        );
        drain_tracker(&mut tracker, &server);
        let ServerMessage::Delta(delta) = recv_server_msg(&mut healthy) else {
            panic!("expected live delta on newly promoted healthy tab");
        };
        assert_eq!(delta.base_seq, current_seq);
        assert_eq!(delta.seq, current_seq + 1);

        let shutdown_start = Instant::now();
        close_cleanly(healthy);
        server.shutdown();
        assert!(
            shutdown_start.elapsed() < Duration::from_secs(1),
            "shutdown stalled with evicted slow client"
        );
    }

    #[test]
    fn invalid_client_messages_binary_frames_and_shutdown_emit_exact_close_codes() {
        let server = LiveServer::bind(0, "run-errors".into()).unwrap();
        let addr = server.local_addr();

        // Check every client_to_server case from 09-invalid-messages.json plus malformed & binary.
        let invalid_json =
            include_str!("../contracts/live-import/v1/examples/09-invalid-messages.json");
        let invalid: serde_json::Value = serde_json::from_str(invalid_json).unwrap();
        let mut cases: Vec<(String, Message, ErrorCode, u16)> = invalid["cases"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|c| c["direction"].as_str() == Some("client_to_server"))
            .map(|c| {
                let name = c["name"].as_str().unwrap().to_owned();
                let expected = c["expectedRejection"].as_str().unwrap();
                let (code, close) = if expected == "close_4000" {
                    (ErrorCode::IncompatibleVersion, 4000)
                } else {
                    (ErrorCode::InvalidMessage, 4001)
                };
                (name, Message::text(c["message"].to_string()), code, close)
            })
            .collect();
        cases.push((
            "malformed_json".into(),
            Message::text("{not json"),
            ErrorCode::InvalidMessage,
            4001,
        ));
        cases.push((
            "non_object_json".into(),
            Message::text("42"),
            ErrorCode::InvalidMessage,
            4001,
        ));
        cases.push((
            "binary_frame".into(),
            Message::binary(vec![1u8, 2, 3]),
            ErrorCode::InvalidMessage,
            CLOSE_UNSUPPORTED_DATA,
        ));

        for (name, frame, expected_code, expected_close) in cases {
            let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Status(_)));

            ws.send(frame).unwrap();
            let ServerMessage::Error(err) = recv_server_msg(&mut ws) else {
                panic!("case {name}: expected fatal error message");
            };
            assert_eq!(err.code, expected_code, "case {name}");
            assert!(err.fatal, "case {name} error must be fatal");
            assert_eq!(err.close_code, Some(expected_close), "case {name}");

            let close = loop {
                match ws.read().unwrap() {
                    Message::Close(frame) => break frame.expect("close frame must carry code"),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    other => panic!("case {name}: expected Close frame, got {other:?}"),
                }
            };
            assert_eq!(u16::from(close.code), expected_close, "case {name}");
        }

        // Clean shutdown sends 1001 Going Away to all connected tabs.
        let mut active = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
        let mut standby = connect_client(addr, "/ws", Some("http://localhost:4300")).unwrap();
        for ws in [&mut active, &mut standby] {
            assert!(matches!(recv_server_msg(ws), ServerMessage::Hello(_)));
            assert!(matches!(recv_server_msg(ws), ServerMessage::Lease(_)));
            assert!(matches!(recv_server_msg(ws), ServerMessage::Status(_)));
        }

        server.shutdown();

        for (label, ws) in [("active", &mut active), ("standby", &mut standby)] {
            let close = loop {
                match ws.read().unwrap() {
                    Message::Close(frame) => break frame.expect("shutdown close frame missing"),
                    Message::Ping(_) | Message::Pong(_) => continue,
                    other => panic!("{label} expected close 1001 on shutdown, got {other:?}"),
                }
            };
            assert_eq!(u16::from(close.code), CLOSE_GOING_AWAY, "{label}");
        }
    }

    #[test]
    fn logs_never_contain_raw_account_uids() {
        #[derive(Clone, Default)]
        struct SharedBuf(Arc<Mutex<Vec<u8>>>);
        impl io::Write for SharedBuf {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.0.lock().unwrap().extend_from_slice(buf);
                Ok(buf.len())
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        let buf = SharedBuf::default();
        let make_writer = {
            let buf = buf.clone();
            move || buf.clone()
        };
        let subscriber = tracing_subscriber::fmt()
            .with_max_level(tracing::Level::TRACE)
            .with_writer(make_writer)
            .finish();

        let sentinel_uid = 987_654_321u32;
        tracing::subscriber::with_default(subscriber, || {
            let server = LiveServer::bind(0, "run-privacy".into()).unwrap();
            let addr = server.local_addr();
            let maps = IdMaps::get();
            let mut tracker = LiveTracker::default();

            let mut ws = connect_client(addr, "/ws", Some("http://localhost:4200")).unwrap();
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Hello(_)));
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Lease(_)));
            assert!(matches!(recv_server_msg(&mut ws), ServerMessage::Status(_)));

            tracker.on_login(1, verified_account("America", sentinel_uid));
            tracker.on_key_ready();
            tracker.on_inventory_event(InventoryEvent::Discs(vec![test_disc(100, 0)]), maps);
            tracker.on_inventory_event(
                InventoryEvent::Wengines(vec![test_wengine(55, 60, 5)]),
                maps,
            );
            tracker.on_inventory_event(
                InventoryEvent::Agents(vec![test_agent(1021, 55, &[100])]),
                maps,
            );
            tracker.on_inventory_event(
                InventoryEvent::Sync(SyncUpdate {
                    discs: vec![test_disc(100, 3)],
                    ..Default::default()
                }),
                maps,
            );
            tracker.note_capture_loss("packet gap");
            drain_tracker(&mut tracker, &server);

            for _ in 0..4 {
                let _ = recv_server_msg(&mut ws);
            }
            send_json(
                &mut ws,
                json!({ "protocolVersion": 1, "type": "resync_request", "reason": "manual" }),
            );
            let _ = recv_server_msg(&mut ws);

            close_cleanly(ws);
            server.shutdown();
        });

        let logs = String::from_utf8(buf.0.lock().unwrap().clone()).unwrap();
        assert!(
            !logs.contains(&sentinel_uid.to_string()),
            "raw account UID leaked to logs:\n{logs}"
        );
    }
}
