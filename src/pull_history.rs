//! The pull history, fetched only when the player turned it on.
//!
//! The game shows its Search History on a web page, so the pulls never cross
//! the captured connection. What does is the temporary access key the game
//! receives for that page. With the option on, that key is used for the same
//! requests the page makes, on a thread of its own so that capturing goes on.
//!
//! The key stands for the player's account. It is held in memory only and must
//! never reach a log, an error message or a file.

use crate::account_data::accepted;
use crate::data::{ExtractionError, Fields};
use crate::export::RarityCounts;
use crate::pipeline::Pipeline;
use crate::saved_pulls::SavedPulls;
use crate::wire::Message;
pub use live_import_contract::account_data::Pull;
use protocol_pair::ProtocolPair;
use serde::Deserialize;
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use std::time::{Duration, Instant};

/// Serves every region this app can capture; mainland China has another host.
const ENDPOINT: &str =
    "https://public-operation-nap-sg.hoyoverse.com/common/gacha_record/api/getGachaLog";
/// The game's name for the Search History page.
const HISTORY_APP: &str = "webview_gacha";
/// Each channel type with the channel the page names when asking for it:
/// Exclusive, W-Engine, Standard and Bangboo, then the reruns of Exclusive and
/// W-Engine channels. The longest usually come first, so none is left for last.
const CHANNELS: [(u32, u32); 6] = [
    (2, 2001),
    (3, 3001),
    (1, 1001),
    (5, 5001),
    (102, 12002),
    (103, 13002),
];
/// The most the server sends at once.
const PAGE_SIZE: usize = 20;
/// How many channels to read side by side. Pages of one channel have to follow
/// each other, and the server holds back about one answer in ten for seconds;
/// with several channels under way that does not hold up the others.
const LANES: usize = 3;
const ATTEMPTS: usize = 8;
/// Some requests never get an answer, so ask again early. Later attempts allow
/// for a slow connection.
const FIRST_TIMEOUTS: Duration = Duration::from_millis(2500);
const LATER_TIMEOUTS: Duration = Duration::from_secs(8);
const TOO_FREQUENT: i64 = -110;

/// A temporary key to the player's own history.
pub struct AccessKey(String);

impl fmt::Debug for AccessKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessKey(hidden)")
    }
}

/// The key in `msg`, if it is the one for the history page.
pub fn read_key(msg: &Message, pair: &ProtocolPair) -> Result<Option<AccessKey>, ExtractionError> {
    let Some(layout) = pair.account_data().web_key.filter(|l| l.cmd == msg.cmd) else {
        return Ok(None);
    };
    let root = Fields::new(&msg.fields, "web page key");
    let app = root.text(layout.app)?;
    if app != HISTORY_APP {
        tracing::info!("access key for another web page ignored: {app:?}");
        return Ok(None);
    }
    accepted(&root, layout.status_field)?;
    match root.text(layout.key)? {
        "" => Err(root.error("the key is missing")),
        key => Ok(Some(AccessKey(key.to_owned()))),
    }
}

/// Where the pull history of the current login stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// This game version's key message could not be identified.
    Unsupported,
    /// The player has not opened Search History yet.
    Waiting,
    Fetching {
        pulls: usize,
    },
    /// How many pulls the export will have, and how many of them the previous
    /// one didn't.
    Done {
        pulls: usize,
        new: usize,
    },
    /// Opening Search History again retries.
    Failed,
}

impl Status {
    /// Nothing more is expected without the player doing something new.
    pub fn settled(self) -> bool {
        matches!(self, Self::Unsupported | Self::Done { .. })
    }
}

struct Server {
    endpoint: String,
    /// The least time between the starts of two requests, across all channels.
    pace: Duration,
    retry_after: Duration,
}

/// Why the history, or one channel of it, could not be read. None of these may
/// contain a URL or the key.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
enum Problem {
    #[error("the access key has expired")]
    KeyRejected,
    #[error("HoYoverse could not be reached ({0})")]
    Unreachable(String),
    #[error("HoYoverse took too long to answer")]
    TimedOut,
    #[error("HoYoverse asked for fewer requests")]
    TooFrequent,
    #[error("HoYoverse refused the request (code {code})")]
    Refused { channel_type: u32, code: i64 },
    #[error("HoYoverse sent an answer this version cannot read")]
    Unreadable,
    /// The run ended or a new login arrived; nobody is waiting for the rest.
    #[error("cancelled")]
    Cancelled,
}

enum Event {
    Page(usize),
    Channel(u32, Vec<Pull>),
    Skipped(u32, Problem),
    End(Result<(), Problem>),
}

struct Job {
    events: Receiver<Event>,
    /// Dropping them wakes the fetch, one lane each, and ends it.
    _alive: Vec<Sender<()>>,
}

/// Fetches the history for the run it belongs to, one login at a time.
pub struct Collector {
    server: Server,
    capture_session: u64,
    status: Status,
    /// The ranks of the pulls counted in `Status::Done`.
    ranks: Option<RarityCounts>,
    job: Option<Job>,
}

impl Collector {
    pub fn new(pair: &ProtocolPair) -> Self {
        Self::with_server(
            pair,
            Server {
                endpoint: ENDPOINT.into(),
                pace: Duration::from_millis(250),
                retry_after: Duration::from_secs(2),
            },
        )
    }

    fn with_server(pair: &ProtocolPair, server: Server) -> Self {
        let status = if pair.account_data().web_key.is_some() {
            Status::Waiting
        } else {
            tracing::warn!(
                "Pull history can’t be read for this game version yet. Capturing without it."
            );
            Status::Unsupported
        };
        Self {
            server,
            capture_session: 0,
            status,
            ranks: None,
            job: None,
        }
    }

    pub fn status(&self) -> Status {
        self.status
    }

    pub fn ranks(&self) -> Option<RarityCounts> {
        self.ranks
    }

    /// Start on a key the pipeline has received and hand it the pulls that
    /// arrived. Never blocks.
    pub fn step(&mut self, pipeline: &mut Pipeline) {
        if self.status == Status::Unsupported {
            return;
        }
        if self.capture_session != pipeline.capture_session_number() {
            // The pipeline dropped the previous login's pulls along with the rest.
            self.capture_session = pipeline.capture_session_number();
            self.job = None;
            self.ranks = None;
            self.status = Status::Waiting;
        }
        if let Some(key) = pipeline.take_history_key()
            && self.job.is_none()
        {
            self.start(
                key,
                pipeline.region().unwrap_or_default(),
                pipeline.saved_pulls().cloned(),
            );
        }
        while let Some(job) = &self.job {
            let event = match job.events.try_recv() {
                Ok(event) => event,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => Event::End(Err(Problem::Unreadable)),
            };
            self.receive(event, pipeline);
        }
    }

    fn start(&mut self, key: AccessKey, region: &str, saved: Option<Arc<SavedPulls>>) {
        let Some(region) = Region::of(region) else {
            tracing::warn!("Pull history isn’t available for this region.");
            self.status = Status::Unsupported;
            return;
        };
        let (send, events) = mpsc::channel();
        let (alive, cancelled): (Vec<_>, Vec<_>) = (0..LANES).map(|_| mpsc::channel()).unzip();
        let request = Request {
            agent: agent(self.server.endpoint.starts_with("https:")),
            endpoint: self.server.endpoint.clone(),
            turn: Mutex::new(Turn {
                next: Instant::now(),
                pace: self.server.pace,
            }),
            stopped: AtomicBool::new(false),
            retry_after: self.server.retry_after,
            key,
            region,
            saved,
        };
        // Everything is logged from the capture thread: only that one has the
        // run's log.
        let spawned = thread::Builder::new()
            .name("zzz-fetcher-history".into())
            .spawn(move || {
                let end = request.fetch(&send, cancelled);
                let _ = send.send(Event::End(end));
            });
        match spawned {
            Ok(_) => {
                tracing::info!("Search History opened; asking HoYoverse for the pull history");
                self.ranks = None;
                self.status = Status::Fetching { pulls: 0 };
                self.job = Some(Job {
                    events,
                    _alive: alive,
                });
            }
            Err(error) => {
                tracing::warn!("Couldn’t get your pull history: {error}.");
                self.status = Status::Failed;
            }
        }
    }

    fn receive(&mut self, event: Event, pipeline: &mut Pipeline) {
        match event {
            Event::Page(count) => {
                if let Status::Fetching { pulls } = &mut self.status {
                    *pulls += count;
                }
            }
            Event::Channel(channel_type, pulls) => {
                tracing::info!(
                    "pull history: channel type {channel_type}: {} pulls read",
                    pulls.len()
                );
                let now = chrono::Utc::now().timestamp();
                pipeline.set_pulls(channel_type, pulls, now);
            }
            Event::Skipped(channel_type, problem) => {
                tracing::warn!("Pull history skipped channel type {channel_type}: {problem}.");
            }
            Event::End(result) => {
                self.job = None;
                self.status = match result {
                    Ok(()) => {
                        let saved = pipeline.saved_pulls().map(Arc::as_ref);
                        let channels = pipeline.account_data().pulls(saved);
                        let pulls = channels.values().map(|channel| channel.pulls.len()).sum();
                        self.ranks = RarityCounts::of_pulls(
                            channels.values().flat_map(|channel| &channel.pulls),
                        );
                        Status::Done {
                            pulls,
                            new: saved.map_or(pulls, |saved| saved.count_new(&channels)),
                        }
                    }
                    Err(problem) => {
                        tracing::warn!(
                            "Couldn’t get your whole pull history: {problem}. Open Search History again to retry, or stop the capture to save without it."
                        );
                        Status::Failed
                    }
                };
            }
        }
    }

    /// Say what the saved file will lack. Dropping the collector ends its thread.
    pub fn finish(self) {
        match self.status {
            Status::Waiting if self.capture_session > 0 => tracing::warn!(
                "No new pulls: the capture didn’t see Search History being opened in the game."
            ),
            Status::Fetching { .. } => tracing::warn!(
                "The capture ended before the whole pull history arrived. Only complete channels are saved."
            ),
            _ => {}
        }
    }
}

/// One game region as the history server knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Region {
    id: &'static str,
    /// Hours ahead of UTC of the times in its records. The replies have a time
    /// zone field too, but it is wrong: Europe's gave times an hour late.
    utc_offset: i64,
}

impl Region {
    /// `name` as in the protocol pair's seeds.
    fn of(name: &str) -> Option<Self> {
        let (id, utc_offset) = match name {
            "Europe" => ("prod_gf_eu", 1),
            "America" => ("prod_gf_us", -5),
            "Asia" => ("prod_gf_jp", 8),
            "TW,HK,MO" => ("prod_gf_sg", 8),
            _ => return None,
        };
        Some(Self { id, utc_offset })
    }
}

#[derive(Deserialize)]
struct Reply {
    retcode: i64,
    #[serde(default)]
    message: String,
    data: Option<Page>,
}

#[derive(Deserialize)]
struct Page {
    #[serde(default)]
    list: Option<Vec<Record>>,
}

/// One pull as the server sends it. The player's UID is there too, unread.
#[derive(Deserialize)]
struct Record {
    id: String,
    item_id: String,
    rank_type: String,
    /// The region's local time.
    time: String,
}

impl Record {
    fn pull(&self, channel_type: u32, utc_offset: i64) -> Option<Pull> {
        let time = chrono::NaiveDateTime::parse_from_str(&self.time, "%Y-%m-%d %H:%M:%S").ok()?;
        self.id.parse::<u64>().ok()?;
        Some(Pull {
            id: self.id.clone(),
            channel_type,
            item_id: self.item_id.parse().ok()?,
            rank: self.rank_type.parse().ok()?,
            time: time.and_utc().timestamp() - utc_offset * 3600,
        })
    }
}

fn agent(https: bool) -> ureq::Agent {
    use ureq::tls::{RootCerts, TlsConfig, TlsProvider};
    let tls = TlsConfig::builder()
        .provider(TlsProvider::NativeTls)
        .root_certs(RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .https_only(https)
        // A redirect would carry the key to another address.
        .max_redirects(0)
        .build()
        .into()
}

struct Request {
    agent: ureq::Agent,
    endpoint: String,
    turn: Mutex<Turn>,
    /// One lane met a problem that concerns them all.
    stopped: AtomicBool,
    retry_after: Duration,
    key: AccessKey,
    region: Region,
    /// Where reading a channel can stop early.
    saved: Option<Arc<SavedPulls>>,
}

/// Whose turn it is to ask, shared by every lane.
struct Turn {
    /// When the next request may start.
    next: Instant,
    /// Grows whenever the server asks for fewer requests.
    pace: Duration,
}

impl Request {
    /// Read every channel type to its end, or to where the previous export takes
    /// over. A channel the server refuses is
    /// skipped; a problem that concerns them all ends the fetch.
    fn fetch(&self, send: &Sender<Event>, cancelled: Vec<Receiver<()>>) -> Result<(), Problem> {
        let channels = Mutex::new(CHANNELS.into_iter());
        let results: Vec<_> = thread::scope(|scope| {
            let lanes: Vec<_> = cancelled
                .into_iter()
                .map(|cancelled| {
                    let (send, channels) = (send.clone(), &channels);
                    scope.spawn(move || self.lane(channels, &send, &cancelled))
                })
                .collect();
            lanes
                .into_iter()
                .flat_map(|lane| {
                    lane.join()
                        .unwrap_or_else(|_| vec![Err(Problem::Unreadable)])
                })
                .collect()
        });
        let mut read_any = false;
        let mut refused = Vec::new();
        let mut cancelled = false;
        for result in results {
            match result {
                Ok(()) => read_any = true,
                Err(Problem::Refused { channel_type, code }) => refused.push((channel_type, code)),
                // Lanes stopped by another one's problem; that one says why.
                Err(Problem::Cancelled) => cancelled = true,
                Err(problem) => return Err(problem),
            }
        }
        if cancelled {
            return Err(Problem::Cancelled);
        }
        for (channel_type, code) in refused {
            let problem = Problem::Refused { channel_type, code };
            if !read_any {
                return Err(problem);
            }
            let _ = send.send(Event::Skipped(channel_type, problem));
        }
        Ok(())
    }

    /// Read one channel after another until none is left.
    fn lane(
        &self,
        channels: &Mutex<impl Iterator<Item = (u32, u32)>>,
        send: &Sender<Event>,
        cancelled: &Receiver<()>,
    ) -> Vec<Result<(), Problem>> {
        let mut results = Vec::new();
        loop {
            let channel = lock(channels).next();
            let Some(channel) = channel else {
                return results;
            };
            let result = self.channel(channel, send, cancelled).map(|pulls| {
                let _ = send.send(Event::Channel(channel.0, pulls));
            });
            let ends_all = !matches!(result, Ok(()) | Err(Problem::Refused { .. }));
            results.push(result);
            if ends_all {
                self.stopped.store(true, Ordering::Relaxed);
                return results;
            }
        }
    }

    fn channel(
        &self,
        channel: (u32, u32),
        send: &Sender<Event>,
        cancelled: &Receiver<()>,
    ) -> Result<Vec<Pull>, Problem> {
        let known = self
            .saved
            .as_ref()
            .map(|saved| saved.known(channel.0))
            .unwrap_or_default();
        let mut pulls: Vec<Pull> = Vec::new();
        for page in 1_u32.. {
            let after = pulls.last().map_or("0", |pull| &pull.id).to_owned();
            let batch = self.page(channel, page, &after, cancelled)?;
            // Pages run from new to old. One that doesn't would never end.
            let newest = batch.first().and_then(Pull::id_number);
            let previous = after.parse::<u64>().unwrap_or(0);
            if previous != 0 && newest.is_some_and(|newest| newest >= previous) {
                return Err(Problem::Unreadable);
            }
            let last_page =
                batch.len() < PAGE_SIZE || batch.iter().any(|pull| known.contains(pull));
            let _ = send.send(Event::Page(batch.len()));
            pulls.extend(batch);
            if last_page {
                break;
            }
        }
        Ok(pulls)
    }

    fn page(
        &self,
        channel: (u32, u32),
        page: u32,
        after: &str,
        cancelled: &Receiver<()>,
    ) -> Result<Vec<Pull>, Problem> {
        let mut attempt = 1;
        loop {
            let start = {
                let mut turn = lock(&self.turn);
                let start = turn.next.max(Instant::now());
                turn.next = start + turn.pace;
                start
            };
            self.wait(start.saturating_duration_since(Instant::now()), cancelled)?;
            let timeout = if attempt <= 2 {
                FIRST_TIMEOUTS
            } else {
                LATER_TIMEOUTS
            };
            match self.ask(channel, page, after, timeout) {
                // Waiting for the answer was wait enough.
                Err(Problem::TimedOut) if attempt < ATTEMPTS => {}
                Err(Problem::Unreachable(_)) if attempt < ATTEMPTS => {
                    self.wait(self.retry_after, cancelled)?;
                }
                Err(Problem::TooFrequent) if attempt < ATTEMPTS => {
                    {
                        let mut turn = lock(&self.turn);
                        turn.pace = (turn.pace * 2).min(self.retry_after);
                        turn.next = Instant::now() + self.retry_after;
                    }
                    self.wait(self.retry_after, cancelled)?;
                }
                answer => return answer,
            }
            attempt += 1;
        }
    }

    fn wait(&self, time: Duration, cancelled: &Receiver<()>) -> Result<(), Problem> {
        match cancelled.recv_timeout(time) {
            Err(RecvTimeoutError::Timeout) if !self.stopped.load(Ordering::Relaxed) => Ok(()),
            _ => Err(Problem::Cancelled),
        }
    }

    fn ask(
        &self,
        (channel_type, channel): (u32, u32),
        page: u32,
        after: &str,
        timeout: Duration,
    ) -> Result<Vec<Pull>, Problem> {
        let request = self.agent.get(&self.endpoint).query_pairs([
            ("authkey_ver", "1"),
            ("sign_type", "2"),
            ("auth_appid", HISTORY_APP),
            ("lang", "en"),
            ("region", self.region.id),
            ("game_biz", "nap_global"),
            ("gacha_type", &channel.to_string()),
            ("real_gacha_type", &channel_type.to_string()),
            ("page", &page.to_string()),
            ("size", &PAGE_SIZE.to_string()),
            ("end_id", after),
        ]);
        // Base64 has no percent sign, so one means the key is already encoded.
        let request = if self.key.0.contains('%') {
            request.query_raw("authkey", &self.key.0)
        } else {
            request.query("authkey", &self.key.0)
        };
        let body = request
            .config()
            .timeout_global(Some(timeout))
            .build()
            .call()
            .and_then(|mut response| response.body_mut().read_to_string())
            .map_err(|error| match error {
                ureq::Error::Timeout(_) => Problem::TimedOut,
                error => Problem::Unreachable(transport(&error)),
            })?;
        let reply: Reply = serde_json::from_str(&body).map_err(|_| Problem::Unreadable)?;
        match reply.retcode {
            0 => {}
            TOO_FREQUENT => return Err(Problem::TooFrequent),
            _ if reply.message.contains("authkey") => return Err(Problem::KeyRejected),
            code => return Err(Problem::Refused { channel_type, code }),
        }
        let data = reply.data.ok_or(Problem::Unreadable)?;
        data.list
            .unwrap_or_default()
            .iter()
            .map(|record| record.pull(channel_type, self.region.utc_offset))
            .collect::<Option<_>>()
            .ok_or(Problem::Unreadable)
    }
}

/// The value as it is, even if another lane panicked while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// What went wrong, without the address some of the library's errors quote.
fn transport(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(code) => format!("HTTP {code}"),
        ureq::Error::HostNotFound => "no internet connection".into(),
        ureq::Error::Io(error) => error.kind().to_string(),
        _ => "the connection failed".into(),
    }
}

#[cfg(test)]
pub mod testutil {
    use super::*;
    use crate::assets::embedded_pair;
    use crate::proto::{FieldValue, UfsField};
    use crate::testutil::LiveSessionBuilder;
    use serde_json::json;
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;

    pub type Query = HashMap<String, String>;

    /// Answers history requests on this computer the way HoYoverse does.
    pub struct HistoryServer {
        endpoint: String,
        requests: Arc<Mutex<Vec<String>>>,
    }

    impl HistoryServer {
        /// `answer` returns the HTTP status and body for one request's query.
        pub fn start(answer: impl Fn(&Query) -> (u16, String) + Send + Sync + 'static) -> Self {
            let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
            let endpoint = format!("http://{}/getGachaLog", listener.local_addr().unwrap());
            let requests = Arc::new(Mutex::new(Vec::new()));
            let seen = Arc::clone(&requests);
            let answer = Arc::new(answer);
            thread::spawn(move || {
                for stream in listener.incoming() {
                    let (answer, seen) = (Arc::clone(&answer), Arc::clone(&seen));
                    thread::spawn(move || {
                        let mut stream = stream.unwrap();
                        let mut lines = BufReader::new(stream.try_clone().unwrap()).lines();
                        let Some(Ok(request)) = lines.next() else {
                            return;
                        };
                        while lines.next().is_some_and(|line| !line.unwrap().is_empty()) {}
                        let target = request.split(' ').nth(1).unwrap().to_owned();
                        seen.lock().unwrap().push(target.clone());
                        let (status, body) = answer(&parse(&target));
                        let _ = write!(
                            stream,
                            "HTTP/1.1 {status} Any\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                    });
                }
            });
            Self { endpoint, requests }
        }

        pub fn collector(&self) -> Collector {
            let server = Server {
                endpoint: self.endpoint.clone(),
                pace: Duration::ZERO,
                retry_after: Duration::from_millis(1),
            };
            Collector::with_server(embedded_pair(), server)
        }

        pub fn requests(&self) -> Vec<String> {
            self.requests.lock().unwrap().clone()
        }

        /// The page `query` asks for from a channel with `total` pulls, whose
        /// IDs run down from `total`.
        pub fn page(query: &Query, total: u64) -> (u16, String) {
            let after: u64 = query["end_id"].parse().unwrap();
            let newest = if after == 0 { total } else { after - 1 };
            let list: Vec<_> = (1..=newest)
                .rev()
                .take(query["size"].parse().unwrap())
                .map(|id| {
                    json!({
                        "uid": "1500000042", "gacha_id": "0", "gacha_type": "2",
                        "item_id": "1011", "count": "1", "time": "2026-12-20 18:30:05",
                        "name": "Anby", "lang": "en-us", "item_type": "Agents",
                        "rank_type": "3", "id": id.to_string(),
                    })
                })
                .collect();
            let data = json!({
                "page": query["page"], "size": query["size"], "list": list,
                // As the real server does for Europe, which is at UTC+1.
                "region": query["region"], "region_time_zone": 0,
            });
            Self::reply(0, "OK", &data)
        }

        pub fn reply(retcode: i64, message: &str, data: &serde_json::Value) -> (u16, String) {
            let body = json!({ "retcode": retcode, "message": message, "data": data });
            (200, body.to_string())
        }
    }

    fn parse(target: &str) -> Query {
        let (_, query) = target.split_once('?').unwrap();
        query
            .split('&')
            .map(|pair| pair.split_once('=').unwrap())
            .map(|(name, value)| (name.to_owned(), value.to_owned()))
            .collect()
    }

    /// The game receiving the key for one of its web pages.
    pub fn key_message(game: &mut LiveSessionBuilder, app: &str, key: &str) -> Vec<u8> {
        let layout = game.pair.account_data().web_key.unwrap();
        let text = |number, text: &str| UfsField {
            number,
            value: FieldValue::Bytes(text.as_bytes().to_vec()),
        };
        game.encode_session_msg(layout.cmd, &[text(layout.app, app), text(layout.key, key)])
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::{HistoryServer, Query, key_message};
    use super::*;
    use crate::frame::Direction;
    use crate::kcp::ConnectionId;
    use crate::pipeline::CaptureSessionConfig;
    use crate::testutil::{LiveSessionBuilder, LogSink};
    use serde_json::{Value, json};
    use std::sync::atomic::AtomicUsize;

    const ANCHOR: i64 = 1_766_000_000;
    const KEY: &str = "Secret+Key/With==";

    struct Game {
        pipeline: Pipeline,
        session: LiveSessionBuilder,
        collector: Collector,
    }

    impl Game {
        fn new(collector: Collector) -> Self {
            let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
            pipeline.want_pull_history();
            let mut game = Self {
                pipeline,
                session: session(1),
                collector,
            };
            game.log_in(1);
            game
        }

        fn log_in(&mut self, conversation: u32) {
            self.session = session(conversation);
            for packet in self.session.complete_packets(Some(100), 10, 20) {
                self.feed(&packet);
            }
            self.collector.step(&mut self.pipeline);
        }

        fn feed(&mut self, packet: &[u8]) {
            self.pipeline
                .feed_datagram(Direction::Incoming, packet, ANCHOR);
        }

        fn open_page(&mut self, app: &str, key: &str) {
            let packet = key_message(&mut self.session, app, key);
            self.feed(&packet);
            self.collector.step(&mut self.pipeline);
        }

        /// Open Search History and wait for the fetch to end.
        fn open_history(&mut self, key: &str) -> Status {
            self.open_page(HISTORY_APP, key);
            let deadline = Instant::now() + Duration::from_secs(20);
            while self.collector.job.is_some() {
                assert!(Instant::now() < deadline, "the fetch never ended");
                thread::sleep(Duration::from_millis(1));
                self.collector.step(&mut self.pipeline);
            }
            self.collector.status()
        }

        fn exported(&self) -> Value {
            let export = serde_json::to_value(self.pipeline.export_account_data()).unwrap();
            export.get("pullHistory").cloned().unwrap_or(Value::Null)
        }
    }

    fn session(conversation: u32) -> LiveSessionBuilder {
        let connection = ConnectionId {
            conversation,
            token: 9,
        };
        LiveSessionBuilder::new(
            connection,
            "Europe",
            0x1234 + u64::from(conversation),
            ANCHOR,
        )
    }

    fn only_exclusive(query: &Query, total: u64) -> (u16, String) {
        let exclusive = query["real_gacha_type"] == "2";
        HistoryServer::page(query, if exclusive { total } else { 0 })
    }

    fn channel_types(history: &Value) -> Vec<u64> {
        let channels = history["channels"].as_array().unwrap();
        channels
            .iter()
            .map(|c| c["type"].as_u64().unwrap())
            .collect()
    }

    fn logged(run: impl FnOnce()) -> String {
        let sink = LogSink::default();
        let (first, second) = (sink.clone(), sink.clone());
        let subscriber = crate::logging::subscriber(move || first.clone(), move || second.clone());
        tracing::subscriber::with_default(subscriber, run);
        sink.text()
    }

    #[test]
    fn every_page_of_every_channel_is_read_and_nothing_else_is_kept() {
        let server = HistoryServer::start(|query| only_exclusive(query, 40));
        let mut game = Game::new(server.collector());
        assert_eq!(game.collector.status(), Status::Waiting);
        assert_eq!(game.open_history(KEY), Status::Done { pulls: 40, new: 40 });

        let history = game.exported();
        assert_eq!(channel_types(&history), [1, 2, 3, 5, 102, 103]);
        assert!(history["channels"][0]["readAt"].as_i64().unwrap() > ANCHOR);
        let pulls = history["pulls"].as_array().unwrap();
        // 18:30:05 in Europe's UTC+1.
        let time = chrono::DateTime::parse_from_rfc3339("2026-12-20T17:30:05Z").unwrap();
        assert_eq!(
            pulls[0],
            json!({
                "id": "40", "channelType": 2, "itemId": 1011, "rank": 3,
                "time": time.timestamp(),
            })
        );
        let ids: Vec<_> = pulls.iter().map(|p| p["id"].as_str().unwrap()).collect();
        let expected: Vec<_> = (1..=40).rev().map(|id| id.to_string()).collect();
        assert_eq!(ids, expected);

        // A full last page needs one more request to see that nothing follows.
        let requests = server.requests();
        assert_eq!(requests.len(), 5 + 3);
        for wanted in [
            "authkey=Secret%2BKey%2FWith%3D%3D",
            "auth_appid=webview_gacha",
            "region=prod_gf_eu",
            "game_biz=nap_global",
        ] {
            assert!(requests.iter().all(|r| r.contains(wanted)), "{requests:?}");
        }
        let exclusive: Vec<_> = requests
            .iter()
            .filter(|r| r.contains("real_gacha_type=2&"))
            .collect();
        assert!(exclusive[1].contains("page=2&") && exclusive[1].contains("end_id=21&"));
        assert!(exclusive[2].contains("page=3&") && exclusive[2].contains("end_id=1&"));
    }

    #[test]
    fn only_pulls_missing_from_the_previous_export_are_requested() {
        let total = Arc::new(AtomicUsize::new(100));
        let listed = Arc::clone(&total);
        let server = HistoryServer::start(move |query| {
            only_exclusive(query, listed.load(Ordering::Relaxed) as u64)
        });
        let mut game = Game::new(server.collector());
        assert_eq!(
            game.open_history(KEY),
            Status::Done {
                pulls: 100,
                new: 100
            }
        );
        // The fake server's pulls are from 2026-12-20; make the read a day later.
        let mut history = game.exported();
        let read_at = history["pulls"][0]["time"].as_i64().unwrap() + 24 * 3600;
        for channel in history["channels"].as_array_mut().unwrap() {
            channel["readAt"] = json!(read_at);
        }
        // One that HoYoverse no longer lists.
        let mut forgotten = history["pulls"][0].clone();
        forgotten["id"] = json!("0");
        history["pulls"].as_array_mut().unwrap().push(forgotten);
        let export = json!({ "accountData": { "version": 1, "pullHistory": history } });
        let path = std::env::temp_dir().join(format!("zzz-more-pulls-{}.json", std::process::id()));
        std::fs::write(&path, export.to_string()).unwrap();
        let saved = SavedPulls::load(&path, read_at);
        std::fs::remove_file(&path).unwrap();

        total.store(125, Ordering::Relaxed);
        let before = server.requests().len();
        let mut game = Game::new(server.collector());
        game.pipeline.continue_from(saved);
        assert_eq!(
            game.open_history(KEY),
            Status::Done {
                pulls: 126,
                new: 25
            }
        );
        // Two pages reach the saved pulls; the empty channels take one each.
        assert_eq!(server.requests().len() - before, 2 + 5);
        let history = game.exported();
        let pulls = history["pulls"].as_array().unwrap().iter();
        let ids: Vec<_> = pulls.map(|p| p["id"].as_str().unwrap()).collect();
        let expected: Vec<_> = (0..=125).rev().map(|id| id.to_string()).collect();
        assert_eq!(ids, expected);
    }

    #[test]
    fn a_key_that_is_already_encoded_is_sent_as_it_is() {
        let server = HistoryServer::start(|query| only_exclusive(query, 0));
        let mut game = Game::new(server.collector());
        assert_eq!(
            game.open_history("a%2Fb%3D"),
            Status::Done { pulls: 0, new: 0 }
        );
        assert!(server.requests()[0].contains("authkey=a%2Fb%3D"));
        // An account without pulls is not the same as an unread history.
        assert_eq!(game.exported()["pulls"], json!([]));
    }

    #[test]
    fn passing_trouble_is_retried() {
        let calls = AtomicUsize::new(0);
        let server =
            HistoryServer::start(move |query| match calls.fetch_add(1, Ordering::Relaxed) {
                0 => (502, String::new()),
                1 => HistoryServer::reply(TOO_FREQUENT, "visit too frequently", &Value::Null),
                _ => only_exclusive(query, 5),
            });
        let mut game = Game::new(server.collector());
        assert_eq!(game.open_history(KEY), Status::Done { pulls: 5, new: 5 });
    }

    #[test]
    fn an_expired_key_fails_without_being_logged_and_opening_the_page_again_retries() {
        let server = HistoryServer::start(|query| {
            if query["authkey"] == "New" {
                only_exclusive(query, 2)
            } else {
                HistoryServer::reply(-101, "authkey timeout", &Value::Null)
            }
        });
        let log = logged(|| {
            let mut game = Game::new(server.collector());
            assert_eq!(game.open_history(KEY), Status::Failed);
            assert!(!game.collector.status().settled());
            assert_eq!(game.exported(), Value::Null);
            assert!(server.requests().len() <= LANES);
            assert_eq!(game.open_history("New"), Status::Done { pulls: 2, new: 2 });
        });
        assert!(log.contains("the access key has expired"), "{log}");
        assert!(
            !log.contains("Secret") && !log.contains("authkey="),
            "{log}"
        );
        assert!(!format!("{:?}", AccessKey(KEY.into())).contains("Secret"));
    }

    #[test]
    fn an_unreachable_server_is_reported_without_its_address() {
        let server = HistoryServer::start(|_| (503, String::new()));
        let log = logged(|| {
            let mut game = Game::new(server.collector());
            assert_eq!(game.open_history(KEY), Status::Failed);
        });
        assert!((ATTEMPTS..=ATTEMPTS * LANES).contains(&server.requests().len()));
        assert!(log.contains("could not be reached (HTTP 503)"), "{log}");
        assert!(
            !log.contains("Secret") && !log.contains("127.0.0.1"),
            "{log}"
        );
    }

    #[test]
    fn a_refused_channel_is_left_out_and_the_others_are_kept() {
        let server = HistoryServer::start(|query| {
            if query["real_gacha_type"] == "103" {
                HistoryServer::reply(-1, "invalid gacha type", &Value::Null)
            } else {
                only_exclusive(query, 3)
            }
        });
        let mut game = Game::new(server.collector());
        assert_eq!(game.open_history(KEY), Status::Done { pulls: 3, new: 3 });
        assert_eq!(channel_types(&game.exported()), [1, 2, 3, 5, 102]);
    }

    #[test]
    fn a_list_that_never_moves_on_is_not_followed_forever() {
        let server = HistoryServer::start(|query| {
            let mut again = query.clone();
            again.insert("end_id".into(), "0".into());
            HistoryServer::page(&again, 60)
        });
        let mut game = Game::new(server.collector());
        assert_eq!(game.open_history(KEY), Status::Failed);
        assert!(server.requests().len() <= 2 * LANES);
    }

    #[test]
    fn keys_for_other_pages_are_left_alone() {
        let server = HistoryServer::start(|query| only_exclusive(query, 1));
        let mut game = Game::new(server.collector());
        let log = logged(|| game.open_page("goods_plat", KEY));
        assert_eq!(game.collector.status(), Status::Waiting);
        assert!(server.requests().is_empty());
        assert!(
            log.contains("goods_plat") && !log.contains("Secret"),
            "{log}"
        );
    }

    #[test]
    fn a_new_login_drops_the_previous_players_pulls() {
        let server = HistoryServer::start(|query| only_exclusive(query, 4));
        let mut game = Game::new(server.collector());
        assert_eq!(game.open_history(KEY), Status::Done { pulls: 4, new: 4 });
        game.log_in(2);
        assert_eq!(game.collector.status(), Status::Waiting);
        assert_eq!(game.exported(), Value::Null);

        // Also while a fetch is still running.
        game.open_page(HISTORY_APP, KEY);
        game.log_in(3);
        assert!(game.collector.job.is_none());
        thread::sleep(Duration::from_millis(50));
        game.collector.step(&mut game.pipeline);
        assert_eq!(game.exported(), Value::Null);
        assert_eq!(game.collector.status(), Status::Waiting);
    }

    #[test]
    fn a_pipeline_that_was_not_asked_never_looks_at_the_key() {
        let mut session = session(1);
        let mut pipeline = Pipeline::new(CaptureSessionConfig::default(), false);
        let mut packets = session.complete_packets(Some(100), 10, 20).to_vec();
        packets.push(key_message(&mut session, HISTORY_APP, KEY));
        for packet in packets {
            pipeline.feed_datagram(Direction::Incoming, &packet, ANCHOR);
        }
        assert!(pipeline.complete());
        assert!(pipeline.take_history_key().is_none());
    }

    #[test]
    fn every_bundled_region_has_a_history_server() {
        for region in crate::run::regions() {
            assert!(Region::of(region).is_some(), "{region}");
        }
    }

    #[test]
    fn a_request_left_hanging_is_asked_again_early() {
        let calls = AtomicUsize::new(0);
        let server = HistoryServer::start(move |query| {
            if calls.fetch_add(1, Ordering::Relaxed) == 0 {
                thread::sleep(FIRST_TIMEOUTS + Duration::from_millis(200));
            }
            only_exclusive(query, 5)
        });
        let mut game = Game::new(server.collector());
        let started = Instant::now();
        assert_eq!(game.open_history(KEY), Status::Done { pulls: 5, new: 5 });
        assert!(started.elapsed() < LATER_TIMEOUTS);
        assert_eq!(server.requests().len(), 1 + CHANNELS.len());
    }
}
