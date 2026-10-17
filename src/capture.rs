//! Capture sources feeding the pipeline: live PktMon stream or an ETL file.
//!
//! Both paths yield `(direction, payload)` UDP datagrams; direction is derived
//! from the game port (dst == 20501 means client->server).

use crate::frame;
use crate::pipeline::Pipeline;
use std::io::{BufRead, Write};
use std::path::Path;
use std::time::Duration;

#[derive(serde::Serialize, serde::Deserialize)]
struct RecordedDatagram {
    direction: frame::Direction,
    timestamp: i64,
    payload: Vec<u8>,
}

/// Run a live PktMon capture until completion or cancellation.
///
/// `stop` is polled between packets (e.g. a Ctrl+C flag); the capture also
/// stops automatically once all three data types have been seen and the grace
/// period elapses.
pub fn run_live(
    pipeline: &mut Pipeline,
    anchor: Option<i64>,
    timeout_secs: u64,
    grace_secs: u64,
    record_path: Option<&Path>,
    stop: &impl Fn() -> bool,
) -> Result<(), String> {
    use pktmon::Capture;
    use pktmon::filter::{PktMonFilter, TransportProtocol};

    let mut recording = record_path
        .map(|path| {
            std::fs::File::create_new(path)
                .map(std::io::LineWriter::new)
                .map_err(|e| format!("cannot create capture recording {}: {e}", path.display()))
        })
        .transpose()?;

    let mut capture = Capture::new().map_err(|e| {
        format!("pktmon init failed (run from an administrator PowerShell window): {e}")
    })?;
    capture
        .add_filter(PktMonFilter {
            name: "ZZZ game UDP".to_string(),
            transport_protocol: Some(TransportProtocol::UDP),
            port: pktmon::filter::OptionPair::Some(frame::GAME_PORT),
            ..Default::default()
        })
        .map_err(|e| format!("pktmon filter failed: {e}"))?;
    capture
        .start()
        .map_err(|e| format!("pktmon start failed (run as admin?): {e}"))?;

    tracing::info!(
        "capturing UDP port {} — log into the game and open your inventory",
        frame::GAME_PORT
    );

    let started = std::time::Instant::now();
    let mut complete_since: Option<std::time::Instant> = None;
    let mut last_progress = started;
    let mut received_packets = 0u64;
    if let Some(path) = record_path {
        tracing::info!("recording game datagrams locally to {}", path.display());
    }

    loop {
        if last_progress.elapsed() >= Duration::from_secs(5) {
            tracing::info!(
                "capture: {received_packets} packets delivered; {}",
                pipeline.progress()
            );
            tracing::info!(
                "received command IDs (id:count): {}",
                pipeline.command_summary()
            );
            last_progress = std::time::Instant::now();
        }
        if stop() {
            break;
        }
        if timeout_secs > 0 && started.elapsed() >= Duration::from_secs(timeout_secs) {
            tracing::info!("timeout reached");
            break;
        }
        if pipeline.complete() {
            match complete_since {
                Some(since) if since.elapsed() >= Duration::from_secs(grace_secs) => {
                    tracing::info!("all data received, stopping after grace period");
                    break;
                }
                None => complete_since = Some(std::time::Instant::now()),
                _ => {}
            }
        }

        match capture.next_packet_timeout(Duration::from_millis(250)) {
            Ok(packet) => {
                received_packets += 1;
                if let Some(datagram) = frame::from_pktmon(&packet.payload) {
                    let timestamp = chrono::Utc::now().timestamp();
                    if let Some(writer) = &mut recording {
                        let record = RecordedDatagram {
                            direction: datagram.direction,
                            timestamp,
                            payload: datagram.payload.clone(),
                        };
                        serde_json::to_writer(&mut *writer, &record)
                            .map_err(|e| format!("capture recording failed: {e}"))?;
                        writeln!(writer).map_err(|e| format!("capture recording failed: {e}"))?;
                    }
                    pipeline.feed_datagram(
                        datagram.direction,
                        &datagram.payload,
                        anchor.unwrap_or(timestamp),
                    );
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(e) => {
                tracing::warn!("capture stream ended: {e}");
                break;
            }
        }
    }

    capture
        .stop()
        .map_err(|e| format!("pktmon stop failed: {e}"))
}

/// Replay a local recording with the original packet timestamps.
pub fn run_replay(pipeline: &mut Pipeline, path: &Path, anchor: Option<i64>) -> Result<(), String> {
    let file = std::fs::File::open(path)
        .map_err(|e| format!("cannot open capture recording {}: {e}", path.display()))?;
    replay_reader(pipeline, std::io::BufReader::new(file), anchor)
}

fn replay_reader(
    pipeline: &mut Pipeline,
    reader: impl BufRead,
    anchor: Option<i64>,
) -> Result<(), String> {
    for (index, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| format!("capture recording line {}: {e}", index + 1))?;
        if line.trim().is_empty() {
            continue;
        }
        let record: RecordedDatagram = serde_json::from_str(&line)
            .map_err(|e| format!("capture recording line {}: {e}", index + 1))?;
        pipeline.feed_datagram(
            record.direction,
            &record.payload,
            anchor.unwrap_or(record.timestamp),
        );
    }
    Ok(())
}

/// Process every packet in an ETL file.
pub fn run_etl(
    pipeline: &mut Pipeline,
    path: &std::path::Path,
    anchor: Option<i64>,
) -> Result<(), String> {
    let mut etl = pktmon::EtlCapture::new(path).map_err(|e| format!("failed to open ETL: {e}"))?;
    let packets = etl
        .packets()
        .map_err(|e| format!("failed to read ETL: {e}"))?;

    tracing::info!(
        "processing {} packets from {}",
        packets.len(),
        path.display()
    );

    // Anchor for session-key brute force: explicit flag > plausible file mtime.
    let anchor = match anchor {
        Some(a) => a,
        None => {
            let mtime = std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);
            match mtime {
                Some(m) => {
                    tracing::info!("using file mtime as brute-force anchor ({m})");
                    m
                }
                None => chrono::Utc::now().timestamp(),
            }
        }
    };

    for packet in &packets {
        if let Some(datagram) = frame::from_pktmon(&packet.payload) {
            pipeline.feed_datagram(datagram.direction, &datagram.payload, anchor);
        }
    }

    Ok(())
}

/// Parse a user-supplied anchor: unix seconds or RFC3339 / `YYYY-MM-DD HH:MM:SS` (local).
pub fn parse_anchor(s: &str) -> Result<i64, String> {
    if let Ok(unix) = s.parse::<i64>() {
        return Ok(unix);
    }
    if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(s) {
        return Ok(dt.timestamp());
    }
    for fmt in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S"] {
        if let Ok(naive) = chrono::NaiveDateTime::parse_from_str(s, fmt) {
            return match naive.and_local_timezone(chrono::Local) {
                chrono::LocalResult::Single(dt) => Ok(dt.timestamp()),
                _ => Err(format!("ambiguous local time: {s}")),
            };
        }
    }
    Err(format!(
        "cannot parse anchor time: {s} (use unix seconds, RFC3339, or YYYY-MM-DD HH:MM:SS)"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unix_anchor() {
        assert_eq!(parse_anchor("1700000000").unwrap(), 1_700_000_000);
    }

    #[test]
    fn parses_rfc3339_anchor() {
        let a = parse_anchor("2023-11-14T22:13:20Z").unwrap();
        assert_eq!(a, 1_700_000_000);
    }

    #[test]
    fn rejects_garbage_anchor() {
        assert!(parse_anchor("not-a-time").is_err());
    }

    #[test]
    fn replays_recording_with_original_login_time() {
        let fixture: serde_json::Value =
            serde_json::from_str(include_str!("../tests/fixtures/inventory.json")).unwrap();
        let mut recording = Vec::new();
        for hex in fixture["packets"].as_array().unwrap() {
            let hex = hex.as_str().unwrap();
            let bytes: Vec<u8> = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect();
            let datagram = frame::to_datagram(&bytes).unwrap();
            serde_json::to_writer(
                &mut recording,
                &RecordedDatagram {
                    direction: datagram.direction,
                    timestamp: fixture["anchor"].as_i64().unwrap(),
                    payload: datagram.payload,
                },
            )
            .unwrap();
            writeln!(recording).unwrap();
        }
        let mut pipeline = Pipeline::new(None, 10);
        replay_reader(&mut pipeline, recording.as_slice(), None).unwrap();
        assert!(pipeline.complete());
        let (export, report) = pipeline.build_export(&crate::assets::IdMaps::load(), "fixture");
        assert!(report.messages.is_empty());
        assert_eq!(serde_json::to_value(export).unwrap(), fixture["expected"]);
    }
}
