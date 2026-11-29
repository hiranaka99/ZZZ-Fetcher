//! Import a synthetic export in an isolated headless Chromium/Edge browser and
//! verify that Zenless Optimizer preserves all compared records in `localStorage`.

use crate::Result;
use clap::Args as ClapArgs;
use serde_json::{Map, Value, json};
use std::fs;
use std::io::{BufRead, BufReader};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tungstenite::stream::MaybeTlsStream;
use tungstenite::{Message, WebSocket};
use url::Url;

const OPTIMIZER_URL: &str = "https://frzyc.github.io/zenless-optimizer/#/settings";
const ALLOWED_HOST: &str = "frzyc.github.io";

#[derive(ClapArgs)]
pub struct Args {
    /// Path to the ZOD export JSON file (defaults to target/optimizer-check.json)
    file: Option<PathBuf>,
    /// Explicit path to a Chromium-based browser executable (Chrome, Edge, Chromium)
    #[arg(long)]
    browser: Option<PathBuf>,
    /// Continue importing even if the live optimizer version differs from assets/lock.json
    #[arg(long)]
    allow_version_mismatch: bool,
}

struct TempProfile(PathBuf);

impl TempProfile {
    fn create() -> Result<Self> {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "zzz-fetcher-optimizer-check-{}-{stamp:x}",
            std::process::id()
        ));
        fs::create_dir_all(&dir)
            .map_err(|err| format!("failed to create temp profile {}: {err}", dir.display()))?;
        Ok(Self(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProfile {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

struct BrowserGuard {
    child: Child,
    _profile: TempProfile,
}

impl Drop for BrowserGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

struct CdpClient {
    ws: WebSocket<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    offline: bool,
}

impl CdpClient {
    fn connect(ws_url: &str) -> Result<Self> {
        let (ws, _) = tungstenite::connect(ws_url)
            .map_err(|err| format!("failed to connect to CDP WebSocket {ws_url}: {err}"))?;
        if let MaybeTlsStream::Plain(stream) = ws.get_ref() {
            stream
                .set_read_timeout(Some(Duration::from_millis(250)))
                .map_err(|err| format!("failed setting CDP socket timeout: {err}"))?;
        }
        Ok(Self {
            ws,
            next_id: 1,
            offline: false,
        })
    }

    fn send_no_wait(&mut self, method: &str, params: Value) -> Result<u64> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({ "id": id, "method": method, "params": params });
        self.ws
            .send(Message::Text(payload.to_string().into()))
            .map_err(|err| format!("CDP send {method} failed: {err}"))?;
        Ok(id)
    }

    fn call(&mut self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let id = self.send_no_wait(method, params)?;
        let deadline = Instant::now() + timeout;
        loop {
            if Instant::now() >= deadline {
                return Err(format!("timed out waiting for CDP response to {method}"));
            }
            if let Some(msg) = self.read_event_or_reply()?
                && msg.get("id").and_then(Value::as_u64) == Some(id)
            {
                if let Some(err) = msg.get("error") {
                    return Err(format!("CDP {method} failed: {err}"));
                }
                return Ok(msg.get("result").cloned().unwrap_or(Value::Null));
            }
        }
    }

    fn pump_once(&mut self) -> Result {
        let _ = self.read_event_or_reply()?;
        Ok(())
    }

    fn read_event_or_reply(&mut self) -> Result<Option<Value>> {
        match self.ws.read() {
            Ok(Message::Text(text)) => {
                let value: Value = serde_json::from_str(&text)
                    .map_err(|err| format!("invalid CDP JSON: {err}"))?;
                if value.get("method").and_then(Value::as_str) == Some("Fetch.requestPaused") {
                    self.handle_request_paused(&value)?;
                    return Ok(None);
                }
                Ok(Some(value))
            }
            Ok(Message::Ping(data)) => {
                self.ws
                    .send(Message::Pong(data))
                    .map_err(|err| format!("CDP pong failed: {err}"))?;
                Ok(None)
            }
            Ok(Message::Close(_)) => Err("CDP WebSocket closed unexpectedly".to_owned()),
            Ok(_) => Ok(None),
            Err(tungstenite::Error::Io(err))
                if matches!(
                    err.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ) =>
            {
                Ok(None)
            }
            Err(err) => Err(format!("CDP read error: {err}")),
        }
    }

    fn handle_request_paused(&mut self, event: &Value) -> Result {
        let Some(params) = event.get("params") else {
            return Ok(());
        };
        let Some(request_id) = params.get("requestId").and_then(Value::as_str) else {
            return Ok(());
        };
        let method = params
            .pointer("/request/method")
            .and_then(Value::as_str)
            .unwrap_or("");
        let url_str = params
            .pointer("/request/url")
            .and_then(Value::as_str)
            .unwrap_or("");
        let resource_type = params
            .get("resourceType")
            .and_then(Value::as_str)
            .unwrap_or("");

        let allow = !self.offline
            && method == "GET"
            && !resource_type.eq_ignore_ascii_case("image")
            && Url::parse(url_str)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.eq_ignore_ascii_case(ALLOWED_HOST)))
                .unwrap_or(false);

        if allow {
            self.send_no_wait("Fetch.continueRequest", json!({ "requestId": request_id }))?;
        } else {
            let reason = if self.offline {
                "InternetDisconnected"
            } else {
                "BlockedByClient"
            };
            self.send_no_wait(
                "Fetch.failRequest",
                json!({ "requestId": request_id, "errorReason": reason }),
            )?;
        }
        Ok(())
    }

    fn eval(&mut self, expression: &str) -> Result<Value> {
        let res = self.call(
            "Runtime.evaluate",
            json!({
                "expression": expression,
                "returnByValue": true,
                "awaitPromise": true
            }),
            Duration::from_secs(15),
        )?;
        if let Some(exc) = res.get("exceptionDetails") {
            return Err(format!("JS evaluation exception: {exc}"));
        }
        Ok(res.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    fn wait_until<F>(&mut self, timeout: Duration, description: &str, mut predicate: F) -> Result
    where
        F: FnMut(&mut Self) -> Result<bool>,
    {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            self.pump_once()?;
            if predicate(self)? {
                return Ok(());
            }
            thread::sleep(Duration::from_millis(100));
        }
        Err(format!("timed out waiting for: {description}"))
    }
}

pub fn run(root: &Path, args: Args) -> Result {
    let lock_text = fs::read_to_string(root.join("assets/lock.json"))
        .map_err(|err| format!("failed to read assets/lock.json: {err}"))?;
    let lock: Value = serde_json::from_str(&lock_text)
        .map_err(|err| format!("invalid assets/lock.json: {err}"))?;
    let optimizer_version = lock
        .get("optimizerVersion")
        .and_then(Value::as_str)
        .ok_or_else(|| "missing optimizerVersion in assets/lock.json".to_owned())?;

    let export_path = match args.file {
        Some(path) if path.is_absolute() => path,
        Some(path) => std::env::current_dir()
            .map_err(|err| format!("failed to determine current directory: {err}"))?
            .join(path),
        None => root.join("target/optimizer-check.json"),
    };
    let canonical_export = fs::canonicalize(&export_path).map_err(|err| {
        format!(
            "failed to locate export file {}: {err}",
            export_path.display()
        )
    })?;
    let expected: Value = serde_json::from_str(
        &fs::read_to_string(&canonical_export)
            .map_err(|err| format!("failed to read {}: {err}", canonical_export.display()))?,
    )
    .map_err(|err| format!("invalid export JSON {}: {err}", canonical_export.display()))?;

    let browser_path = find_browser(args.browser)?;
    let (_guard, port) = launch_browser(&browser_path)?;
    let page_ws = discover_page_websocket(port)?;

    let mut cdp = CdpClient::connect(&page_ws)?;
    let step_timeout = Duration::from_secs(15);
    cdp.call("Page.enable", json!({}), step_timeout)?;
    cdp.call("Network.enable", json!({}), step_timeout)?;
    cdp.call("DOM.enable", json!({}), step_timeout)?;
    cdp.call("Runtime.enable", json!({}), step_timeout)?;
    cdp.call(
        "Fetch.enable",
        json!({ "patterns": [{ "urlPattern": "*" }] }),
        step_timeout,
    )?;

    cdp.call(
        "Page.navigate",
        json!({ "url": OPTIMIZER_URL }),
        Duration::from_secs(45),
    )?;

    // Wait for the settings page to finish hydrating and show the Upload button.
    cdp.wait_until(
        Duration::from_secs(45),
        "Zenless Optimizer settings page and Upload button",
        |client| {
            let ready = client.eval(
                r#"(() => {
                    const buttons = Array.from(document.querySelectorAll('button, [role="button"]'));
                    return buttons.some(b => (b.innerText || b.textContent || '').trim() === 'Upload');
                })()"#,
            )?;
            Ok(ready.as_bool() == Some(true))
        },
    )?;

    let body_text = cdp
        .eval("document.body ? document.body.innerText : ''")?
        .as_str()
        .unwrap_or("")
        .to_owned();
    let version_matched = body_text.contains(optimizer_version);
    if !args.allow_version_mismatch && !version_matched {
        return Err(format!(
            "live optimizer version differs from the pinned contract ({optimizer_version})"
        ));
    }

    // Click the first exact-match Upload button.
    let clicked = cdp.eval(
        r#"(() => {
            const btn = Array.from(document.querySelectorAll('button, [role="button"]'))
                .find(b => (b.innerText || b.textContent || '').trim() === 'Upload');
            if (!btn) return false;
            btn.click();
            return true;
        })()"#,
    )?;
    if clicked.as_bool() != Some(true) {
        return Err("Upload button not found".to_owned());
    }

    // Wait for input[type=file] to be attached.
    cdp.wait_until(Duration::from_secs(15), "file input attachment", |client| {
        let attached = client.eval("Boolean(document.querySelector('input[type=file]'))")?;
        Ok(attached.as_bool() == Some(true))
    })?;

    // Switch offline before reading the inventory file.
    cdp.offline = true;
    cdp.call(
        "Network.emulateNetworkConditions",
        json!({
            "offline": true,
            "latency": 0,
            "downloadThroughput": -1,
            "uploadThroughput": -1
        }),
        step_timeout,
    )?;

    // Attach the export file via CDP DOM.setFileInputFiles.
    let doc = cdp.call("DOM.getDocument", json!({ "depth": 1 }), step_timeout)?;
    let root_node_id = doc
        .pointer("/root/nodeId")
        .and_then(Value::as_u64)
        .ok_or_else(|| "missing root nodeId from DOM.getDocument".to_owned())?;
    let input_node = cdp.call(
        "DOM.querySelector",
        json!({ "nodeId": root_node_id, "selector": "input[type=file]" }),
        step_timeout,
    )?;
    let input_node_id = input_node
        .get("nodeId")
        .and_then(Value::as_u64)
        .filter(|&id| id != 0)
        .ok_or_else(|| "could not resolve input[type=file] nodeId".to_owned())?;

    // Strip extended-length Windows verbatim prefix (`\\?\`) before passing to Chromium.
    let file_for_browser = strip_verbatim_prefix(&canonical_export);
    cdp.call(
        "DOM.setFileInputFiles",
        json!({
            "nodeId": input_node_id,
            "files": [file_for_browser]
        }),
        step_timeout,
    )?;

    // Wait for the "Update Database" button to become clickable, then click it.
    cdp.wait_until(
        Duration::from_secs(15),
        "Update Database button",
        |client| {
            let clicked_update = client.eval(
                r#"(() => {
                    const btn = Array.from(document.querySelectorAll('button, [role="button"]'))
                        .find(b => (b.innerText || b.textContent || '').trim() === 'Update Database' && !b.disabled);
                    if (!btn) return false;
                    btn.click();
                    return true;
                })()"#,
            )?;
            Ok(clicked_update.as_bool() == Some(true))
        },
    )?;

    // Wait for the upload dialog to close.
    cdp.wait_until(
        Duration::from_secs(15),
        "upload dialog to close",
        |client| {
            let hidden = client.eval(
                r#"(() => {
                    const dialogs = Array.from(document.querySelectorAll('[role="dialog"]'));
                    return dialogs.every(d => {
                        const style = window.getComputedStyle(d);
                        return style.display === 'none' || style.visibility === 'hidden' || d.getClientRects().length === 0;
                    });
                })()"#,
            )?;
            Ok(hidden.as_bool() == Some(true))
        },
    )?;

    let storage_str = cdp
        .eval("JSON.stringify(Object.fromEntries(Object.entries(localStorage)))")?
        .as_str()
        .ok_or_else(|| "failed to read localStorage".to_owned())?
        .to_owned();
    let storage: Map<String, Value> = serde_json::from_str(&storage_str)
        .map_err(|err| format!("invalid localStorage JSON: {err}"))?;

    compare_storage(&storage, &expected)?;

    if version_matched {
        println!("Optimizer {optimizer_version}: all records and compared stats preserved.");
    } else {
        println!(
            "Optimizer (live version differs from pinned {optimizer_version}): all records and compared stats preserved."
        );
    }
    Ok(())
}

fn strip_verbatim_prefix(path: &Path) -> String {
    let raw = path.to_string_lossy();
    raw.strip_prefix(r"\\?\").unwrap_or(&raw).to_owned()
}

fn find_browser(explicit: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(path) = explicit {
        if path.is_file() {
            return Ok(path);
        }
        return Err(format!("browser executable not found: {}", path.display()));
    }
    for env_var in ["CHROME", "BROWSER_PATH"] {
        if let Ok(val) = std::env::var(env_var) {
            let path = PathBuf::from(val);
            if path.is_file() {
                return Ok(path);
            }
        }
    }

    let mut candidates: Vec<PathBuf> = Vec::new();
    #[cfg(windows)]
    {
        for base in [
            std::env::var_os("PROGRAMFILES"),
            std::env::var_os("PROGRAMFILES(X86)"),
            std::env::var_os("LOCALAPPDATA"),
        ]
        .into_iter()
        .flatten()
        {
            let base = PathBuf::from(base);
            candidates.push(base.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(base.join(r"Microsoft\Edge\Application\msedge.exe"));
            candidates.push(base.join(r"Chromium\Application\chrome.exe"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidates.push(PathBuf::from(
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
        ));
        candidates.push(PathBuf::from(
            "/Applications/Chromium.app/Contents/MacOS/Chromium",
        ));
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for name in [
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/google-chrome",
            "/usr/bin/microsoft-edge",
        ] {
            candidates.push(PathBuf::from(name));
        }
    }

    for candidate in candidates {
        if candidate.is_file() {
            return Ok(candidate);
        }
    }

    Err(
        "could not locate Chrome, Edge, or Chromium; pass --browser <PATH> or set CHROME"
            .to_owned(),
    )
}

fn launch_browser(browser_path: &Path) -> Result<(BrowserGuard, u16)> {
    let profile = TempProfile::create()?;
    let mut cmd = Command::new(browser_path);
    cmd.args([
        "--headless=new",
        "--remote-debugging-port=0",
        "--lang=en-US",
        "--no-first-run",
        "--no-default-browser-check",
        "--disable-gpu",
        "--disable-extensions",
        "--disable-background-networking",
    ])
    .arg(format!("--user-data-dir={}", profile.path().display()))
    .arg("about:blank")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped());

    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    let mut child = cmd
        .spawn()
        .map_err(|err| format!("failed to launch {}: {err}", browser_path.display()))?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "browser stderr pipe unavailable".to_owned())?;

    let (tx, rx) = mpsc::channel();
    thread::spawn(move || {
        let reader = BufReader::new(stderr);
        for line in reader.lines().map_while(std::result::Result::ok) {
            if let Some(ws) = line.split("DevTools listening on ").nth(1) {
                let _ = tx.send(ws.trim().to_owned());
                break;
            }
        }
    });

    let guard = BrowserGuard {
        child,
        _profile: profile,
    };

    let ws_url = rx
        .recv_timeout(Duration::from_secs(15))
        .map_err(|_| "browser did not report a DevTools listening port within 15s".to_owned())?;
    let parsed =
        Url::parse(&ws_url).map_err(|err| format!("invalid DevTools URL {ws_url}: {err}"))?;
    let port = parsed
        .port()
        .ok_or_else(|| format!("missing port in DevTools URL {ws_url}"))?;

    Ok((guard, port))
}

fn discover_page_websocket(port: u16) -> Result<String> {
    let list_url = format!("http://127.0.0.1:{port}/json/list");
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(5)))
            .build(),
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(mut response) = agent.get(&list_url).call()
            && let Ok(body) = response.body_mut().read_to_string()
            && let Ok(targets) = serde_json::from_str::<Vec<Value>>(&body)
            && let Some(ws_url) = targets.iter().find_map(|target| {
                (target.get("type").and_then(Value::as_str) == Some("page"))
                    .then(|| target.get("webSocketDebuggerUrl").and_then(Value::as_str))
                    .flatten()
            })
        {
            return Ok(ws_url.to_owned());
        }
        thread::sleep(Duration::from_millis(100));
    }
    Err(format!("no DevTools page target appeared on port {port}"))
}

fn compare_storage(storage: &Map<String, Value>, expected: &Value) -> Result {
    // The current optimizer derives specialty from the character key.
    let comparisons: &[(&str, &str, &[&str])] = &[
        (
            "characters",
            "zzz_character_",
            &[
                "key",
                "level",
                "promotion",
                "mindscape",
                "core",
                "basic",
                "special",
                "dodge",
                "chain",
                "assist",
                "potential",
            ],
        ),
        (
            "discs",
            "zzz_disc_",
            &[
                "setKey",
                "slotKey",
                "rarity",
                "level",
                "mainStatKey",
                "location",
                "lock",
                "trash",
                "substats",
            ],
        ),
        (
            "wengines",
            "zzz_wengine_",
            &["key", "level", "modification", "phase", "location", "lock"],
        ),
    ];

    for &(kind, prefix, keys) in comparisons {
        let mut actual_rows = Vec::new();
        for (key, value) in storage {
            if key.starts_with(prefix) {
                let raw = value
                    .as_str()
                    .ok_or_else(|| format!("non-string localStorage entry for {key}"))?;
                let parsed: Value = serde_json::from_str(raw)
                    .map_err(|err| format!("invalid JSON in localStorage[{key}]: {err}"))?;
                actual_rows.push(parsed);
            }
        }
        let expected_rows = expected
            .get(kind)
            .and_then(Value::as_array)
            .ok_or_else(|| format!("missing expected array `{kind}`"))?;

        let actual_canonical = canonical(&actual_rows, keys);
        let expected_canonical = canonical(expected_rows, keys);
        if actual_canonical != expected_canonical {
            return Err(format!(
                "{kind}: importer rejected or changed records\n  expected: {expected_canonical:?}\n  actual:   {actual_canonical:?}"
            ));
        }
    }
    Ok(())
}

fn canonical(values: &[Value], keys: &[&str]) -> Vec<String> {
    let mut rows: Vec<String> = values
        .iter()
        .map(|value| {
            let mut picked = Map::new();
            for &key in keys {
                picked.insert(
                    key.to_owned(),
                    value.get(key).cloned().unwrap_or(Value::Null),
                );
            }
            serde_json::to_string(&Value::Object(picked)).unwrap_or_default()
        })
        .collect();
    rows.sort();
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compare_storage_accepts_matching_records_and_rejects_drift() {
        let expected = json!({
            "characters": [{
                "key": "Nekomata", "level": 60, "promotion": 5, "mindscape": 3,
                "core": 0, "basic": 3, "special": 4, "dodge": 2, "chain": 5,
                "assist": 6, "potential": 0, "specialty": "attack"
            }],
            "discs": [{
                "setKey": "WoodpeckerElectro", "slotKey": "1", "rarity": "S",
                "level": 15, "mainStatKey": "hp", "location": "Nekomata",
                "lock": false, "trash": false,
                "substats": [{"key": "crit_", "upgrades": 2}]
            }],
            "wengines": [{
                "key": "LunarPleniluna", "level": 60, "modification": 5,
                "phase": 5, "location": "Nekomata", "lock": false
            }]
        });

        let mut storage = Map::new();
        storage.insert(
            "zzz_character_Nekomata".to_owned(),
            Value::String(expected["characters"][0].to_string()),
        );
        storage.insert(
            "zzz_disc_1".to_owned(),
            Value::String(expected["discs"][0].to_string()),
        );
        storage.insert(
            "zzz_wengine_55".to_owned(),
            Value::String(expected["wengines"][0].to_string()),
        );

        compare_storage(&storage, &expected).expect("matching records should pass");

        storage.insert(
            "zzz_wengine_55".to_owned(),
            Value::String(
                json!({
                    "key": "LunarPleniluna", "level": 50, "modification": 5,
                    "phase": 5, "location": "Nekomata", "lock": false
                })
                .to_string(),
            ),
        );
        assert!(compare_storage(&storage, &expected).is_err());
    }
}
