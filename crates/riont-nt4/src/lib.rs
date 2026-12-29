//! Async NT4 client task: the wire protocol engine.
//!
//! NT4 over WebSocket (port 5810, subprotocol "v4.1.networktables.first.wpi.edu"
//! with fallback to "networktables.first.wpi.edu"):
//! - Text frames: JSON control messages `{"method":..,"params":..}`
//! - Binary frames: MessagePack 4-tuples `[topicId|pubuid, timestamp_us, type, value]`
//!
//! A reconnect-forever session loop: subscribe-all with fast periodic,
//! clock sync via the `-1` timestamp echo (Cristian min-RTT estimate),
//! active dead-link detection (WS PING on 4.1, RTT timeout on 4.0),
//! publisher reuse per session, publishes with automatic retransmission
//! of the first value frame, and connect-phase command servicing.
//!
//! Consumers talk to this task exclusively through the `NtUpdate` /
//! `ClientCommand` channels, so their UI never blocks on the network.
//! Product-specific side jobs (SSH restarts, anything beyond the NT4
//! contract) live in the consuming application, NOT here.

use futures_util::{SinkExt, StreamExt};
use riont_store::store::{NtType, NtValue};
use rmp::decode;
use rmp::Marker;
use rmpv::encode::write_value;
use rmpv::Value as Mv;
use serde_json::json;
use std::collections::HashMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

pub const NT_PORT: u16 = 5810;
const NT_SUBPROTOCOL_V41: &str = "v4.1.networktables.first.wpi.edu";
const NT_SUBPROTOCOLS: &str = "v4.1.networktables.first.wpi.edu, networktables.first.wpi.edu";

/// Maximum unconsumed `NtUpdate::Values` batches allowed in flight before
/// coalescing latest values per topic into an overflow map (protects against
/// OOM while the UI thread is suspended in `$EDITOR` without dropping
/// static/schema/FMS values). Control updates are never dropped.
const MAX_IN_FLIGHT_VALUE_BATCHES: usize = 32;

/// NT4 data type codes (see networktables4.adoc "Supported Data Types").
const DT_BOOLEAN: u64 = 0;
const DT_DOUBLE: u64 = 1;
const DT_INT: u64 = 2;
const DT_FLOAT: u64 = 3;
const DT_STRING: u64 = 4; // also json
const DT_BINARY: u64 = 5; // raw / msgpack / rpc / protobuf
const DT_BOOLEAN_ARRAY: u64 = 16;
const DT_DOUBLE_ARRAY: u64 = 17;
const DT_INT_ARRAY: u64 = 18;
const DT_FLOAT_ARRAY: u64 = 19;
const DT_STRING_ARRAY: u64 = 20;

/// Things the client tells the UI.
#[derive(Debug, Clone)]
pub enum NtUpdate {
    /// Trying to reach the configured target (an attempt is in flight).
    Connecting,
    Connected {
        server_info: String,
    },
    /// The session died; the link is down. The cause is logged by the
    /// client (debug log) and surfaced separately via `LinkDiagnostic` for
    /// on-demand inspection rather than noisy HUD churn.
    Disconnected,
    /// Actionable diagnosis from the latest failed/dropped connection attempt.
    LinkDiagnostic {
        category: String,
        detail: String,
    },
    /// (topic, value, server_timestamp_us) batch.
    Values(Vec<(String, NtValue, u64)>),
    /// Topic metadata arrived/changed. `None` fields mean "unchanged".
    TopicMeta {
        name: String,
        id: u64,
        data_type: Option<NtType>,
        persistent: Option<bool>,
        retained: Option<bool>,
        /// Advertised mutable property update: `None` = unchanged/absent,
        /// `Some(Some(b))` = set mutable to `b`, `Some(None)` = delete property.
        mutable: Option<Option<bool>>,
        /// Advertised robust property update: `None` = unchanged/absent,
        /// `Some(Some(b))` = set robust to `b`, `Some(None)` = delete property.
        robust: Option<Option<bool>>,
        /// Wire type string from announce (e.g. "struct:Pose2d").
        type_str: Option<String>,
        /// Advertised structSchema property update: `None` = unchanged/absent,
        /// `Some(Some(s))` = set schema `s`, `Some(None)` = delete property.
        struct_schema: Option<Option<String>>,
    },
    /// Topic deleted on the server.
    TopicRemoved(String),
    /// Post-publish verification result: the engine read the topic back
    /// over a short-lived second client connection (the NT4 server never
    /// sends a client's own publish back to it, so this is the only way to
    /// confirm a write took effect). `actual` is None when no value could
    /// be read back within the window (timeout, topic gone, read connection
    /// failed). Reports nothing if the session retargeted/reconnected
    /// meanwhile — a disconnect during the window exits silently.
    PublishVerified {
        topic: String,
        written: NtValue,
        actual: Option<NtValue>,
    },
    // The client measures this for clock-synced publishes; the raw offset
    // stays engine-internal (no HUD surface).
    #[allow(dead_code)]
    /// Best estimate of (server_time - local_epoch_time) in us.
    ClockOffset(f64),
}

/// Things the UI asks the client to do.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientCommand {
    /// Publish a value to a topic (declares the topic if needed).
    Publish {
        topic: String,
        value: NtValue,
        retained: bool,
    },
    /// Drop the socket and reconnect (pure client action: no NT queries).
    Reconnect,
    /// Drop the socket and connect to a different target instead.
    Retarget(String),
}

pub fn channel() -> (UnboundedSender<NtUpdate>, UnboundedReceiver<NtUpdate>) {
    unbounded_channel()
}

pub fn command_channel() -> (
    UnboundedSender<ClientCommand>,
    UnboundedReceiver<ClientCommand>,
) {
    unbounded_channel()
}

/// Configuration for a single NT4 session attempt.
#[derive(Debug, Clone)]
pub struct SessionOptions {
    pub client_name: String,
    pub connect_timeout: Duration,
    pub subscribe_prefixes: Vec<String>,
    pub topics_only: bool,
    pub all_values: bool,
    pub periodic_s: f64,
    pub flush_interval: Duration,
    pub allow_debug_log: bool,
}

impl Default for SessionOptions {
    fn default() -> Self {
        Self {
            client_name: "riont".into(),
            connect_timeout: Duration::from_secs(5),
            subscribe_prefixes: vec!["".into()],
            topics_only: false,
            all_values: true,
            periodic_s: 0.02,
            flush_interval: Duration::from_millis(50),
            allow_debug_log: true,
        }
    }
}

/// Classified failure from a one-shot NT4 session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionError {
    pub category: &'static str,
    pub detail: String,
    pub raw: String,
}

impl std::fmt::Display for SessionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.detail)
    }
}

impl std::error::Error for SessionError {}

fn session_error(raw: String) -> SessionError {
    let (category, detail) = classify_disconnect_reason(&raw);
    SessionError {
        category,
        detail,
        raw,
    }
}

/// Normalize a host/IP target to `host:port` (or `[ipv6]:port`), defaulting to `NT_PORT`.
pub fn normalize_target_port(target: &str) -> String {
    let target = target.trim();
    if target.starts_with('[') {
        if target.contains("]:") {
            target.to_string()
        } else {
            format!("{}:{}", target, NT_PORT)
        }
    } else if target.matches(':').count() > 1 {
        format!("[{}]:{}", target, NT_PORT)
    } else if target.contains(':') {
        target.to_string()
    } else {
        format!("{}:{}", target, NT_PORT)
    }
}

fn parse_target_port(s: &str) -> Option<u16> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port = s.parse::<u16>().ok()?;
    (port != 0).then_some(port)
}

/// Split a host/IP target into `(host, optional_port)`, stripping brackets from IPv6 literals.
pub fn split_target_host_port(target: &str) -> (&str, Option<u16>) {
    let target = target.trim();
    if let Some(rest) = target.strip_prefix('[') {
        if let Some((host, after)) = rest.split_once(']') {
            if after.is_empty() {
                (host, None)
            } else if let Some(port_str) = after.strip_prefix(':') {
                (host, parse_target_port(port_str))
            } else {
                (target, None)
            }
        } else {
            (target, None)
        }
    } else if target.matches(':').count() > 1 {
        (target, None)
    } else if let Some((host, port_str)) = target.split_once(':') {
        (host, parse_target_port(port_str))
    } else {
        (target, None)
    }
}

/// Normalize NT4 prefix subscription filters, collapsing empty/root entries to `[""]`.
fn normalize_subscribe_prefixes(prefixes: &[String]) -> Vec<String> {
    if prefixes.is_empty()
        || prefixes.iter().any(|p| {
            let t = p.trim();
            t.trim_start_matches('/').is_empty()
        })
    {
        return vec!["".to_string()];
    }
    let mut out = Vec::with_capacity(prefixes.len());
    for p in prefixes {
        let norm = format!("/{}", p.trim().trim_start_matches('/'));
        if !out.contains(&norm) {
            out.push(norm);
        }
    }
    out
}

/// Keep only URL-safe ASCII characters (`[A-Za-z0-9-_.]`) for NT4 client names.
fn sanitize_client_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "riont".into()
    } else {
        cleaned
    }
}

/// Local epoch time in us (server uses epoch us off-robot, FPGA us on robot).
fn local_us() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_micros() as u64
}

/// Classify a low-level connect/session failure into a concise operator action.
pub fn classify_disconnect_reason(reason: &str) -> (&'static str, String) {
    let low = reason.to_ascii_lowercase();
    if low.contains("connection refused") || low.contains("econnrefused") || low.contains("10061") {
        (
            "refused",
            "connection refused — robot code or system server may be stopped, or wrong port".into(),
        )
    } else if low.contains("connect timeout") || low.contains("timed out") {
        (
            "timeout",
            "connect timed out — check IP, radio, Wi-Fi, or USB tether".into(),
        )
    } else if low.contains("aliveness timeout") {
        (
            "heartbeat",
            "link heartbeat lost — cable or Wi-Fi dropped".into(),
        )
    } else if low.contains("failed to lookup")
        || low.contains("no such host")
        || low.contains("network is unreachable")
        || low.contains("no route to host")
        || low.contains("enetunreach")
        || low.contains("ehostunreach")
    {
        (
            "unreachable",
            format!("host unreachable — check adapter/network ({})", reason),
        )
    } else {
        ("disconnected", reason.to_string())
    }
}

// ---------------------------------------------------------------------------
// debug logging (RIONT_DEBUG=1 / RIONT_DEBUG=verbose)
// ---------------------------------------------------------------------------

struct DebugLog {
    writer: Option<std::io::BufWriter<std::fs::File>>,
    verbose: bool,
}

impl DebugLog {
    fn disabled() -> Self {
        DebugLog {
            writer: None,
            verbose: false,
        }
    }

    fn open_from_env() -> Self {
        let mode = std::env::var("RIONT_DEBUG").unwrap_or_default();
        let enabled = mode == "1" || mode.eq_ignore_ascii_case("verbose");
        let verbose = mode.eq_ignore_ascii_case("verbose");
        if !enabled {
            return Self::disabled();
        }
        // Try cwd first (existing convention), then fall back to ~/.config/riont.
        let writer = open_append_log("riont-debug.log")
            .or_else(|| config_dir_log_path().and_then(open_append_log))
            .map(std::io::BufWriter::new);
        DebugLog { writer, verbose }
    }

    fn flush(&mut self) {
        if let Some(ref mut w) = self.writer {
            let _ = w.flush();
        }
    }
}

fn open_append_log(path: impl AsRef<std::path::Path>) -> Option<std::fs::File> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .ok()
}

fn config_dir_log_path() -> Option<PathBuf> {
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .ok()?;
    let dir = PathBuf::from(home).join(".config").join("riont");
    let _ = std::fs::create_dir_all(&dir);
    Some(dir.join("riont-debug.log"))
}

/// Zero-cost formatted debug log macro: does NOT allocate or evaluate format
/// arguments when logging is disabled.
macro_rules! debug_msg {
    ($log:expr, $($arg:tt)*) => {{
        if let Some(ref mut w) = $log.writer {
            let _ = writeln!(w, $($arg)*);
        }
    }};
}

macro_rules! debug_verbose {
    ($log:expr, $($arg:tt)*) => {{
        if $log.verbose {
            if let Some(ref mut w) = $log.writer {
                let _ = writeln!(w, $($arg)*);
            }
        }
    }};
}

fn hex(b: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(b.len() * 2);
    for x in b {
        let _ = write!(s, "{:02x}", x);
    }
    s
}

// ---------------------------------------------------------------------------
// client loop
// ---------------------------------------------------------------------------

/// A publish whose value frame may need retransmission (the server drops
/// the first value frame for a freshly-published topic).
struct Pending {
    /// Normalized wire topic name (leading `/`).
    topic: String,
    /// The `publish` control frame (declare), re-sent with every value
    /// retransmission: right after a retarget/reconnect, the declare can
    /// itself be lost — and a value from an undeclared publisher is
    /// dropped by the server, always.
    declare: String,
    value: NtValue,
    pubuid: u64,
    last_sent: Instant,
    tries: u32,
}

/// Reconnects forever until the process exits.
pub async fn run_client(
    target: String,
    updates: UnboundedSender<NtUpdate>,
    commands_tx: UnboundedSender<ClientCommand>,
    commands: UnboundedReceiver<ClientCommand>,
) {
    run_client_with_budget(target, updates, commands_tx, commands, None).await;
}

/// Same as [`run_client`], optionally sharing an in-flight `NtUpdate::Values`
/// batch counter with the UI consumer for backpressure when the UI is blocked.
pub async fn run_client_with_budget(
    mut target: String,
    updates: UnboundedSender<NtUpdate>,
    _commands_tx: UnboundedSender<ClientCommand>,
    mut commands: UnboundedReceiver<ClientCommand>,
    in_flight_values: Option<Arc<AtomicUsize>>,
) {
    target = normalize_target_port(&target);
    let options = SessionOptions::default();
    let retarget_to: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let mut last_reason: Option<String> = None;
    let mut next_pubuid: u64 = 1;
    let session_gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let mut queued_publishes: Vec<ClientCommand> = Vec::new();
    let mut debug_log = DebugLog::open_from_env();

    loop {
        updates.send(NtUpdate::Connecting).ok();
        let outcome = session_core(
            &target,
            &options,
            &updates,
            Some(SessionControl {
                commands: &mut commands,
                retarget_to: &retarget_to,
                next_pubuid: &mut next_pubuid,
                session_gen: &session_gen,
                queued_publishes: &mut queued_publishes,
            }),
            None,
            &mut debug_log,
            in_flight_values.as_ref(),
        )
        .await;
        debug_msg!(debug_log, "session ended: {:?}", outcome);
        debug_log.flush();

        let (reason, had_connected) = match outcome {
            Ok(reason) => (reason, true),
            Err(e) => (e, false),
        };
        if reason != "retarget" && reason != "reconnect requested" {
            let (cat, detail) = classify_disconnect_reason(&reason);
            updates
                .send(NtUpdate::LinkDiagnostic {
                    category: cat.to_string(),
                    detail,
                })
                .ok();
            if last_reason.as_deref() != Some(reason.as_str()) {
                updates.send(NtUpdate::Disconnected).ok();
            }
        }
        last_reason = Some(reason);
        if had_connected {
            last_reason = None;
        }

        // Wait out the full 1.5 s backoff even if offline publishes arrive,
        // buffering them into `queued_publishes` without cancelling the sleep
        // (avoids 100% CPU busy-spin and silent publish drops).
        let backoff = tokio::time::sleep(Duration::from_millis(1500));
        tokio::pin!(backoff);
        loop {
            tokio::select! {
                _ = &mut backoff => break,
                maybe_cmd = commands.recv() => match maybe_cmd {
                    Some(ClientCommand::Reconnect) => {
                        session_gen.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    Some(ClientCommand::Retarget(t)) => {
                        queued_publishes.clear();
                        *retarget_to.lock().unwrap() = Some(t);
                        session_gen.fetch_add(1, Ordering::SeqCst);
                        break;
                    }
                    Some(pub_cmd @ ClientCommand::Publish { .. }) => {
                        queue_publish(&mut queued_publishes, pub_cmd);
                    }
                    None => return,
                },
            }
        }
        if let Some(t) = retarget_to.lock().unwrap().take() {
            target = normalize_target_port(&t);
        }
        session_gen.fetch_add(1, Ordering::SeqCst);
    }
}

/// Buffer an offline publish, deduplicating by normalized topic (last write wins).
fn queue_publish(queued: &mut Vec<ClientCommand>, cmd: ClientCommand) {
    if let ClientCommand::Publish { ref topic, .. } = cmd {
        let norm = topic.strip_prefix('/').unwrap_or(topic);
        if let Some(existing) = queued.iter_mut().find(|c| {
            matches!(
                c,
                ClientCommand::Publish { topic: t, .. }
                    if t.strip_prefix('/').unwrap_or(t) == norm
            )
        }) {
            *existing = cmd;
            return;
        }
    }
    queued.push(cmd);
}

/// Emit a batched `NtUpdate::Values` update if the consumer is keeping up,
/// otherwise coalesce the latest value per topic into `overflow_latest` so
/// memory stays bounded to `O(topics)` and no topic's latest state is lost.
fn send_values_batch(
    updates: &UnboundedSender<NtUpdate>,
    batch: Vec<(String, NtValue, u64)>,
    in_flight_values: Option<&Arc<AtomicUsize>>,
    overflow_latest: &mut HashMap<String, (NtValue, u64)>,
) {
    let under_budget =
        in_flight_values.is_none_or(|c| c.load(Ordering::Relaxed) < MAX_IN_FLIGHT_VALUE_BATCHES);
    if !under_budget {
        for (name, val, ts) in batch {
            overflow_latest.insert(name, (val, ts));
        }
        return;
    }

    let out = if overflow_latest.is_empty() {
        batch
    } else {
        for (name, val, ts) in batch {
            overflow_latest.insert(name, (val, ts));
        }
        overflow_latest
            .drain()
            .map(|(name, (val, ts))| (name, val, ts))
            .collect()
    };

    if out.is_empty() {
        return;
    }
    if let Some(counter) = in_flight_values {
        counter.fetch_add(1, Ordering::Relaxed);
        if updates.send(NtUpdate::Values(out)).is_err() {
            counter.fetch_sub(1, Ordering::Relaxed);
        }
    } else {
        updates.send(NtUpdate::Values(out)).ok();
    }
}

fn negotiate_is_v41(resp_proto: Option<&HeaderValue>) -> bool {
    resp_proto
        .and_then(|h| h.to_str().ok())
        .is_some_and(|s| s.trim() == NT_SUBPROTOCOL_V41)
}

struct SessionControl<'a> {
    commands: &'a mut UnboundedReceiver<ClientCommand>,
    retarget_to: &'a Arc<Mutex<Option<String>>>,
    next_pubuid: &'a mut u64,
    session_gen: &'a Arc<std::sync::atomic::AtomicU64>,
    queued_publishes: &'a mut Vec<ClientCommand>,
}

async fn wait_shutdown(shutdown: Option<&mut tokio::sync::oneshot::Receiver<()>>) -> bool {
    match shutdown {
        Some(rx) => rx.await.is_ok(),
        None => std::future::pending().await,
    }
}

async fn recv_command(control: Option<&mut SessionControl<'_>>) -> ClientCommand {
    match control {
        Some(ctrl) => match ctrl.commands.recv().await {
            Some(cmd) => cmd,
            None => std::future::pending().await,
        },
        None => std::future::pending().await,
    }
}

/// Run a single NT4 session attempt with explicit options and cooperative shutdown.
///
/// Unlike [`run_client`], this function performs no reconnect backoff. It returns
/// `Ok("shutdown")` when `shutdown` fires (during connect or while active), and
/// returns a classified [`SessionError`] on connect failure or unexpected drop.
///
/// Headless/CLI callers should override `options.client_name` (to avoid colliding
/// with a running TUI's `"riont"` client identity) and set `options.allow_debug_log`
/// to `false` (to avoid writing `riont-debug.log` in the working directory when
/// `RIONT_DEBUG=1`).
pub async fn run_session_once(
    target: String,
    options: SessionOptions,
    updates: UnboundedSender<NtUpdate>,
    mut shutdown: tokio::sync::oneshot::Receiver<()>,
) -> Result<String, SessionError> {
    let shutdown_rx = match shutdown.try_recv() {
        Ok(()) => return Ok("shutdown".into()),
        Err(tokio::sync::oneshot::error::TryRecvError::Closed) => None,
        Err(tokio::sync::oneshot::error::TryRecvError::Empty) => Some(&mut shutdown),
    };
    let target = normalize_target_port(&target);
    let mut debug_log = if options.allow_debug_log {
        DebugLog::open_from_env()
    } else {
        DebugLog::disabled()
    };
    updates.send(NtUpdate::Connecting).ok();
    let outcome = session_core(
        &target,
        &options,
        &updates,
        None,
        shutdown_rx,
        &mut debug_log,
        None,
    )
    .await;
    debug_msg!(debug_log, "one-shot session ended: {:?}", outcome);
    debug_log.flush();
    match outcome {
        Ok(reason) if reason == "shutdown" => Ok(reason),
        Ok(raw) | Err(raw) => Err(session_error(raw)),
    }
}

async fn session_core(
    target: &str,
    options: &SessionOptions,
    updates: &UnboundedSender<NtUpdate>,
    mut control: Option<SessionControl<'_>>,
    mut shutdown: Option<&mut tokio::sync::oneshot::Receiver<()>>,
    debug_log: &mut DebugLog,
    in_flight_values: Option<&Arc<AtomicUsize>>,
) -> Result<String, String> {
    let my_gen = control
        .as_ref()
        .map_or(0, |c| c.session_gen.load(Ordering::SeqCst));
    let shutdown_closed = match shutdown.as_mut() {
        Some(rx) => match rx.try_recv() {
            Ok(()) => return Ok("shutdown".into()),
            Err(tokio::sync::oneshot::error::TryRecvError::Closed) => true,
            Err(tokio::sync::oneshot::error::TryRecvError::Empty) => false,
        },
        None => false,
    };
    if shutdown_closed {
        shutdown = None;
    }

    debug_msg!(debug_log, "session start: {}", target);
    debug_log.flush();

    let client_name = sanitize_client_name(&options.client_name);
    let url = format!("ws://{}/nt/{}", target, client_name);
    let mut request = url
        .into_client_request()
        .map_err(|e| format!("bad request: {}", e))?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(NT_SUBPROTOCOLS),
    );

    // Enable TCP_NODELAY so small control/RTT/publish frames don't stall on Nagle.
    let connect_fut = tokio_tungstenite::connect_async_with_config(request, None, true);
    tokio::pin!(connect_fut);
    let connect_timeout = tokio::time::sleep(options.connect_timeout);
    tokio::pin!(connect_timeout);

    let (ws, resp) = loop {
        tokio::select! {
            res = &mut connect_fut => {
                break res.map_err(|e| format!("connect: {}", e))?;
            }
            _ = &mut connect_timeout => {
                return Err("connect timeout".into());
            }
            signaled = wait_shutdown(shutdown.as_deref_mut()) => {
                if signaled {
                    return Ok("shutdown".into());
                }
                shutdown = None;
            }
            cmd = recv_command(control.as_mut()) => {
                let Some(ctrl) = control.as_mut() else {
                    continue;
                };
                match cmd {
                    ClientCommand::Reconnect => {
                        ctrl.session_gen.fetch_add(1, Ordering::SeqCst);
                        return Err("reconnect requested".into());
                    }
                    ClientCommand::Retarget(t) => {
                        ctrl.queued_publishes.clear();
                        *ctrl.retarget_to.lock().unwrap() = Some(t);
                        ctrl.session_gen.fetch_add(1, Ordering::SeqCst);
                        return Err("retarget".into());
                    }
                    pub_cmd @ ClientCommand::Publish { .. } => {
                        queue_publish(ctrl.queued_publishes, pub_cmd);
                    }
                }
            }
        }
    };
    let is_v41 = negotiate_is_v41(resp.headers().get("Sec-WebSocket-Protocol"));
    let (mut sink, mut stream) = ws.split();
    debug_msg!(
        debug_log,
        "ws connected (proto={})",
        if is_v41 { "4.1" } else { "4.0" }
    );
    debug_log.flush();

    // Send RTT clock-sync echo immediately before subscribe (NT 4.1 recommendation).
    {
        let now = local_us();
        let rtt_msg = vec![
            Mv::Integer((-1i64).into()),
            Mv::Integer(0.into()),
            Mv::Integer(2.into()),
            Mv::Integer((now as i64).into()),
        ];
        let mut buf = Vec::with_capacity(16);
        if write_value(&mut buf, &Mv::Array(rtt_msg)).is_ok() {
            sink.send(WsMessage::Binary(buf))
                .await
                .map_err(|e| format!("send rtt: {e}"))?;
        }
    }

    // Subscribe using the configured prefixes and delivery options.
    let subscribe = json!([{
        "method": "subscribe",
        "params": {
            "topics": normalize_subscribe_prefixes(&options.subscribe_prefixes),
            "subuid": 1,
            "options": {
                "prefix": true,
                "all": options.all_values,
                "topicsonly": options.topics_only,
                "periodic": options.periodic_s
            }
        }
    }]);
    sink.send(WsMessage::Text(subscribe.to_string()))
        .await
        .map_err(|e| format!("send subscribe: {}", e))?;
    debug_msg!(debug_log, "subscribe sent");
    debug_log.flush();

    let server_info = if is_v41 { "NT4.1 server" } else { "NT4 server" };
    updates
        .send(NtUpdate::Connected {
            server_info: server_info.into(),
        })
        .ok();

    let mut topic_by_id: HashMap<u64, String> = HashMap::new();
    let mut topic_sig: HashMap<String, TopicSig> = HashMap::new();
    let mut published_topics: HashMap<String, (u64, &'static str, bool)> = HashMap::new();
    let mut buf_values: Vec<(String, NtValue, u64)> = Vec::with_capacity(128);
    let mut overflow_latest: HashMap<String, (NtValue, u64)> = HashMap::new();
    // Clamp to [1ms, 3600s] so tokio::time::interval_at never panics on Duration::ZERO
    // or overflows Instant::now() + Duration::MAX, and delay the first tick by one period
    // so long flush intervals don't fire immediately.
    let flush_period = options
        .flush_interval
        .clamp(Duration::from_millis(1), Duration::from_secs(3600));
    let mut flush =
        tokio::time::interval_at(tokio::time::Instant::now() + flush_period, flush_period);
    flush.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let rtt_period = Duration::from_millis(1000);
    let mut rtt = tokio::time::interval_at(tokio::time::Instant::now() + rtt_period, rtt_period);
    rtt.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let ping_period = Duration::from_millis(500);
    let mut ws_ping =
        tokio::time::interval_at(tokio::time::Instant::now() + ping_period, ping_period);
    ws_ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);

    let mut clock_offset_us: f64 = 0.0;
    let mut clock_synced = false;
    let mut best_rtt_us: f64 = f64::INFINITY;
    let mut best_rtt_reset = Instant::now();
    let mut last_server_activity = Instant::now();
    let mut pending: Vec<Pending> = Vec::new();

    // Flush publishes buffered during connect/backoff, retaining unsent items on failure.
    if let Some(ctrl) = control.as_mut() {
        let mut to_flush = std::mem::take(ctrl.queued_publishes).into_iter();
        let mut failed_cmd: Option<(ClientCommand, String)> = None;
        for cmd in to_flush.by_ref() {
            if let ClientCommand::Publish {
                topic,
                value,
                retained,
            } = cmd
            {
                if let Err(e) = send_publish(
                    &mut sink,
                    &mut published_topics,
                    &mut pending,
                    ctrl.next_pubuid,
                    target,
                    ctrl.session_gen,
                    my_gen,
                    updates,
                    debug_log,
                    topic.clone(),
                    value.clone(),
                    retained,
                    clock_synced,
                    clock_offset_us,
                )
                .await
                {
                    debug_msg!(debug_log, "queued publish failed: {}", e);
                    failed_cmd = Some((
                        ClientCommand::Publish {
                            topic,
                            value,
                            retained,
                        },
                        e,
                    ));
                    break;
                }
            }
        }
        if let Some((cmd, err)) = failed_cmd {
            queue_publish(ctrl.queued_publishes, cmd);
            for rest in to_flush {
                queue_publish(ctrl.queued_publishes, rest);
            }
            debug_log.flush();
            return Ok(err);
        }
    }

    let reason = loop {
        tokio::select! {
            signaled = wait_shutdown(shutdown.as_deref_mut()) => {
                if signaled {
                    break "shutdown".into();
                }
                shutdown = None;
            }
            msg = stream.next() => {
                let wsmsg = match msg {
                    Some(Ok(m)) => m,
                    Some(Err(e)) => break format!("ws: {}", e),
                    None => break "ws closed".into(),
                };
                last_server_activity = Instant::now();
                // Any incoming server frame (including Pong) proves liveness.
                match wsmsg {
                    WsMessage::Text(t) => {
                        if let Err(e) = handle_text(
                            &t,
                            &mut topic_by_id,
                            &mut topic_sig,
                            &mut overflow_latest,
                            &mut buf_values,
                            updates,
                            debug_log,
                        ) {
                            debug_msg!(debug_log, "text handle error: {}", e);
                        }
                        debug_log.flush();
                    }
                    WsMessage::Binary(b) => {
                        let mut data: &[u8] = &b;
                        while !data.is_empty() {
                            if !handle_mp_frame(
                                &mut data,
                                &topic_by_id,
                                &mut buf_values,
                                updates,
                                debug_log,
                                &mut clock_offset_us,
                                &mut clock_synced,
                                &mut best_rtt_us,
                                &mut best_rtt_reset,
                            ) {
                                break;
                            }
                        }
                    }
                    WsMessage::Ping(p) => {
                        sink.send(WsMessage::Pong(p)).await.ok();
                    }
                    WsMessage::Pong(_) => {}
                    WsMessage::Close(_) => break "server closed".into(),
                    _ => {}
                }
            }
            _ = ws_ping.tick(), if is_v41 => {
                if last_server_activity.elapsed() >= Duration::from_secs(4) {
                    break "aliveness timeout (4.1 ping)".into();
                }
                if sink.send(WsMessage::Ping(Vec::new())).await.is_err() {
                    break "write ping".into();
                }
            }
            _ = rtt.tick() => {
                if !is_v41 && last_server_activity.elapsed() >= Duration::from_millis(4500) {
                    break "aliveness timeout (4.0 rtt)".into();
                }
                let now = local_us();
                let rtt_msg = vec![
                    Mv::Integer((-1i64).into()),
                    Mv::Integer(0.into()),
                    Mv::Integer(2.into()),
                    Mv::Integer((now as i64).into()),
                ];
                let mut buf = Vec::with_capacity(16);
                if write_value(&mut buf, &Mv::Array(rtt_msg)).is_ok()
                    && sink.send(WsMessage::Binary(buf)).await.is_err()
                {
                    break "write rtt".into();
                }
            }
            _ = flush.tick() => {
                if !pending.is_empty() {
                    let ts = if clock_synced {
                        (local_us() as f64 + clock_offset_us) as i64
                    } else {
                        0
                    };
                    let mut resend: Vec<(usize, String, Vec<u8>)> = Vec::new();
                    for (i, p) in pending.iter().enumerate() {
                        if p.tries < 3 && p.last_sent.elapsed() >= Duration::from_millis(300) {
                            let (_, dt, mv) = to_msgpack(&p.value);
                            let val_msg = vec![
                                Mv::Integer(p.pubuid.into()),
                                Mv::Integer(ts.into()),
                                Mv::Integer(dt.into()),
                                mv,
                            ];
                            let mut bin = Vec::with_capacity(32);
                            if write_value(&mut bin, &Mv::Array(val_msg)).is_ok() {
                                resend.push((i, p.declare.clone(), bin));
                            }
                        }
                    }
                    for (i, declare, frame) in resend {
                        debug_msg!(debug_log, "retransmit [{}] {}", i, declare);
                        debug_verbose!(debug_log, "retransmit [{}] bin_hex={}", i, hex(&frame));
                        let _ = sink.feed(WsMessage::Text(declare)).await;
                        if sink.send(WsMessage::Binary(frame)).await.is_ok() {
                            pending[i].tries += 1;
                            pending[i].last_sent = Instant::now();
                        }
                    }
                    pending.retain(|p| p.tries < 3);
                }
                if !buf_values.is_empty() || !overflow_latest.is_empty() {
                    let cap = buf_values.capacity().min(4096);
                    let batch = if buf_values.is_empty() {
                        Vec::new()
                    } else {
                        std::mem::replace(&mut buf_values, Vec::with_capacity(cap))
                    };
                    send_values_batch(updates, batch, in_flight_values, &mut overflow_latest);
                }
                debug_log.flush();
            }
            cmd = recv_command(control.as_mut()) => {
                let Some(ctrl) = control.as_mut() else {
                    continue;
                };
                match cmd {
                    ClientCommand::Reconnect => {
                        ctrl.session_gen.fetch_add(1, Ordering::SeqCst);
                        break "reconnect requested".into();
                    }
                    ClientCommand::Retarget(t) => {
                        ctrl.queued_publishes.clear();
                        *ctrl.retarget_to.lock().unwrap() = Some(t);
                        ctrl.session_gen.fetch_add(1, Ordering::SeqCst);
                        break "retarget".into();
                    }
                    ClientCommand::Publish {
                        topic,
                        value,
                        retained,
                    } => {
                        if let Err(e) = send_publish(
                            &mut sink,
                            &mut published_topics,
                            &mut pending,
                            ctrl.next_pubuid,
                            target,
                            ctrl.session_gen,
                            my_gen,
                            updates,
                            debug_log,
                            topic,
                            value,
                            retained,
                            clock_synced,
                            clock_offset_us,
                        )
                        .await
                        {
                            break e;
                        }
                        debug_log.flush();
                    }
                }
            }
        }
    };

    if !buf_values.is_empty() || !overflow_latest.is_empty() {
        send_values_batch(updates, buf_values, in_flight_values, &mut overflow_latest);
    }
    if reason == "shutdown" {
        let _ = tokio::time::timeout(
            Duration::from_millis(200),
            sink.send(WsMessage::Close(None)),
        )
        .await;
    }
    Ok(reason)
}

// Borrows session-local publisher/clock state directly to avoid a one-off wrapper struct.
#[allow(clippy::too_many_arguments)]
async fn send_publish<S>(
    sink: &mut S,
    published_topics: &mut HashMap<String, (u64, &'static str, bool)>,
    pending: &mut Vec<Pending>,
    next_pubuid: &mut u64,
    target: &str,
    session_gen: &Arc<std::sync::atomic::AtomicU64>,
    my_gen: u64,
    updates: &UnboundedSender<NtUpdate>,
    debug_log: &mut DebugLog,
    topic: String,
    value: NtValue,
    retained: bool,
    clock_synced: bool,
    clock_offset_us: f64,
) -> Result<(), String>
where
    S: futures_util::Sink<WsMessage> + Unpin,
{
    let wire_topic = if topic.starts_with('/') {
        topic.clone()
    } else {
        format!("/{}", topic)
    };
    let (type_str, dt, mv) = to_msgpack(&value);
    let (pubuid, need_declare, unpublish_uid) = match published_topics.get(&wire_topic) {
        Some(&(uid, prev_ty, prev_retained))
            if prev_ty == type_str && prev_retained == retained =>
        {
            (uid, false, None)
        }
        Some(&(old_uid, _, _)) => (*next_pubuid, true, Some(old_uid)),
        None => (*next_pubuid, true, None),
    };

    let ts = if clock_synced {
        (local_us() as f64 + clock_offset_us) as i64
    } else {
        0
    };
    let val_msg = vec![
        Mv::Integer(pubuid.into()),
        Mv::Integer(ts.into()),
        Mv::Integer(dt.into()),
        mv,
    ];
    let mut bin = Vec::with_capacity(32);
    write_value(&mut bin, &Mv::Array(val_msg)).map_err(|_| "encode publish".to_string())?;

    if need_declare {
        if let Some(old_uid) = unpublish_uid {
            let unpublish = json!([{
                "method": "unpublish",
                "params": {
                    "pubuid": old_uid
                }
            }])
            .to_string();
            debug_msg!(debug_log, "unpublish {} (pubuid={})", topic, old_uid);
            sink.send(WsMessage::Text(unpublish))
                .await
                .map_err(|_| "write unpublish".to_string())?;
        }
        let properties = if retained {
            json!({ "retained": true })
        } else {
            json!({})
        };
        let declare = json!([{
            "method": "publish",
            "params": {
                "name": wire_topic,
                "pubuid": pubuid,
                "type": type_str,
                "properties": properties
            }
        }])
        .to_string();
        debug_msg!(
            debug_log,
            "publish {} = {:?} ts={} json={}",
            topic,
            value,
            ts,
            declare
        );
        debug_verbose!(debug_log, "publish bin_hex={}", hex(&bin));
        sink.feed(WsMessage::Text(declare.clone()))
            .await
            .map_err(|_| "write publish".to_string())?;
        sink.send(WsMessage::Binary(bin))
            .await
            .map_err(|_| "write publish".to_string())?;
        *next_pubuid += 1;
        published_topics.insert(wire_topic.clone(), (pubuid, type_str, retained));
        pending.retain(|p| p.topic != wire_topic);
        pending.push(Pending {
            topic: wire_topic,
            declare,
            value: value.clone(),
            pubuid,
            last_sent: Instant::now(),
            tries: 1,
        });
    } else {
        debug_msg!(
            debug_log,
            "republish {} (pubuid={}) = {:?} ts={}",
            topic,
            pubuid,
            value,
            ts
        );
        debug_verbose!(debug_log, "republish bin_hex={}", hex(&bin));
        sink.send(WsMessage::Binary(bin))
            .await
            .map_err(|_| "write publish".to_string())?;
        // Keep any in-flight retransmission entry current so a rapid second edit
        // is never reverted by a stale retransmit.
        if let Some(p) = pending.iter_mut().find(|p| p.topic == wire_topic) {
            p.value = value.clone();
            p.last_sent = Instant::now();
        }
    }

    spawn_verify(
        target.to_string(),
        session_gen.clone(),
        my_gen,
        updates.clone(),
        topic,
        value,
    );
    Ok(())
}

// ---------------------------------------------------------------------------
// publish verification (read-back over a second client connection)
// ---------------------------------------------------------------------------

const VERIFY_WINDOW: Duration = Duration::from_secs(3);
static VERIFY_CLIENT_SEQ: AtomicUsize = AtomicUsize::new(0);

fn spawn_verify(
    target: String,
    session_gen: Arc<std::sync::atomic::AtomicU64>,
    my_gen: u64,
    updates: UnboundedSender<NtUpdate>,
    topic: String,
    written: NtValue,
) {
    tokio::spawn(async move {
        let actual = read_back(&target, &topic, &written, VERIFY_WINDOW).await;
        if session_gen.load(Ordering::SeqCst) != my_gen {
            return;
        }
        updates
            .send(NtUpdate::PublishVerified {
                topic,
                written,
                actual,
            })
            .ok();
    });
}

async fn read_back(
    target: &str,
    topic: &str,
    written: &NtValue,
    window: Duration,
) -> Option<NtValue> {
    let wire = format!("/{}", topic.trim_start_matches('/'));
    let seq = VERIFY_CLIENT_SEQ.fetch_add(1, Ordering::SeqCst);
    let url = format!(
        "ws://{}/nt/riont-verify-{}-{}",
        target,
        std::process::id(),
        seq
    );
    let mut request = url.into_client_request().ok()?;
    request.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_static(NT_SUBPROTOCOLS),
    );
    let deadline = tokio::time::Instant::now() + window;
    let (ws, _) = tokio::time::timeout_at(
        deadline,
        tokio_tungstenite::connect_async_with_config(request, None, true),
    )
    .await
    .ok()?
    .ok()?;
    let (mut sink, mut stream) = ws.split();
    let subscribe = json!([{
        "method": "subscribe",
        "params": {
            "topics": [wire],
            "subuid": 1,
            "options": {"prefix": false, "all": true, "periodic": 0.02}
        }
    }]);
    sink.send(WsMessage::Text(subscribe.to_string()))
        .await
        .ok()?;

    let mut topic_id: Option<u64> = None;
    let mut latest: Option<NtValue> = None;
    while tokio::time::Instant::now() < deadline {
        if latest.as_ref().is_some_and(|v| written.approx_eq(v)) {
            sink.send(WsMessage::Close(None)).await.ok();
            return latest;
        }
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match tokio::time::timeout(remaining, stream.next()).await {
            Err(_) | Ok(None | Some(Err(_))) => {
                sink.send(WsMessage::Close(None)).await.ok();
                return latest;
            }
            Ok(Some(Ok(WsMessage::Text(t)))) => {
                if let Some(id) = announce_id_for(&t, &wire) {
                    topic_id = Some(id);
                }
            }
            Ok(Some(Ok(WsMessage::Binary(b)))) => {
                let mut data: &[u8] = &b;
                while !data.is_empty() {
                    match rmpv::decode::read_value(&mut data) {
                        Ok(v) => {
                            if let Some(val) = value_frame_for(&v, topic_id) {
                                latest = Some(val);
                            }
                        }
                        Err(_) => break,
                    }
                }
            }
            Ok(Some(Ok(_))) => {}
        }
    }
    sink.send(WsMessage::Close(None)).await.ok();
    latest
}

/// Find the announced topic ID for `want_name` across all announce items in a frame.
fn announce_id_for(t: &str, want_name: &str) -> Option<u64> {
    let msgs: serde_json::Value = serde_json::from_str(t).ok()?;
    let items = msgs.as_array()?;
    for item in items {
        if item.get("method").and_then(|m| m.as_str()) == Some("announce") {
            let params = item.get("params")?;
            if params.get("name").and_then(|v| v.as_str()) == Some(want_name) {
                return params.get("id")?.as_u64();
            }
        }
    }
    None
}

#[cfg(test)]
fn announce_in(t: &str) -> Option<(String, u64)> {
    let msgs: serde_json::Value = serde_json::from_str(t).ok()?;
    let items = msgs.as_array()?;
    for item in items {
        if item.get("method").and_then(|m| m.as_str()) == Some("announce") {
            let params = item.get("params")?;
            return Some((
                params.get("name")?.as_str()?.to_string(),
                params.get("id")?.as_u64()?,
            ));
        }
    }
    None
}

fn value_frame_for(val: &Mv, topic_id: Option<u64>) -> Option<NtValue> {
    let id = topic_id?;
    let arr = val.as_array()?;
    if arr.len() != 4 || int_of(&arr[0]).max(0) as u64 != id {
        return None;
    }
    nt_value(int_of(&arr[2]).max(0) as u64, &arr[3])
}

// ---------------------------------------------------------------------------
// JSON control messages (zero-clone consume-by-value parsing)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct TopicSig {
    type_str: String,
    struct_schema: Option<String>,
    has_mutable: bool,
    has_robust: bool,
}

fn handle_text(
    t: &str,
    topic_by_id: &mut HashMap<u64, String>,
    topic_sig: &mut HashMap<String, TopicSig>,
    overflow_latest: &mut HashMap<String, (NtValue, u64)>,
    buf_values: &mut Vec<(String, NtValue, u64)>,
    updates: &UnboundedSender<NtUpdate>,
    debug_log: &mut DebugLog,
) -> Result<(), String> {
    let msgs: serde_json::Value = serde_json::from_str(t).map_err(|e| e.to_string())?;
    let items = match msgs {
        serde_json::Value::Array(arr) => arr,
        other => vec![other],
    };
    for item in items {
        let method = item.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let Some(params) = item.get("params") else {
            continue;
        };
        match method {
            "announce" => {
                let raw = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let name = raw.strip_prefix('/').unwrap_or(raw).to_string();
                let id = params.get("id").and_then(|v| v.as_u64()).unwrap_or(0);
                let type_str = params.get("type").and_then(|v| v.as_str()).unwrap_or("");
                let props = params.get("properties");
                let struct_schema = props
                    .and_then(|p| p.get("structSchema"))
                    .and_then(|v| v.as_str())
                    .map(String::from);
                let mutable = props
                    .and_then(|p| p.get("mutable"))
                    .and_then(serde_json::Value::as_bool);
                let robust = props
                    .and_then(|p| p.get("robust"))
                    .and_then(serde_json::Value::as_bool);
                debug_msg!(
                    debug_log,
                    "announce id={} name={} type={}",
                    id,
                    name,
                    type_str
                );
                let prev = topic_sig.insert(
                    name.clone(),
                    TopicSig {
                        type_str: type_str.to_string(),
                        struct_schema: struct_schema.clone(),
                        has_mutable: mutable.is_some(),
                        has_robust: robust.is_some(),
                    },
                );
                let (sig_changed, had_schema, had_mutable, had_robust) = match prev {
                    Some(prev) => (
                        prev.type_str != type_str || prev.struct_schema != struct_schema,
                        prev.struct_schema.is_some(),
                        prev.has_mutable,
                        prev.has_robust,
                    ),
                    None => (false, false, false, false),
                };
                if sig_changed {
                    overflow_latest.remove(&name);
                    buf_values.retain(|(n, _, _)| n != &name);
                }
                let schema_update = match struct_schema {
                    Some(s) => Some(Some(s)),
                    None if had_schema => Some(None),
                    None => None,
                };
                let mutable_update = match mutable {
                    Some(b) => Some(Some(b)),
                    None if had_mutable => Some(None),
                    None => None,
                };
                let robust_update = match robust {
                    Some(b) => Some(Some(b)),
                    None if had_robust => Some(None),
                    None => None,
                };
                topic_by_id.insert(id, name.clone());
                updates
                    .send(NtUpdate::TopicMeta {
                        name,
                        id,
                        data_type: Some(NtType::parse(type_str)),
                        persistent: props
                            .and_then(|p| p.get("persistent"))
                            .and_then(|v| v.as_bool()),
                        retained: props
                            .and_then(|p| p.get("retained"))
                            .and_then(|v| v.as_bool()),
                        mutable: mutable_update,
                        robust: robust_update,
                        type_str: if type_str.is_empty() {
                            None
                        } else {
                            Some(type_str.to_string())
                        },
                        struct_schema: schema_update,
                    })
                    .ok();
            }
            "unannounce" => {
                let raw = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let name = raw.strip_prefix('/').unwrap_or(raw).to_string();
                let id = params.get("id").and_then(|v| v.as_u64());
                debug_msg!(debug_log, "unannounce id={:?} name={}", id, name);
                let removed_name = id.and_then(|id| topic_by_id.remove(&id));
                let purge_name = if name.is_empty() {
                    removed_name.unwrap_or_default()
                } else {
                    name
                };
                if !purge_name.is_empty() {
                    overflow_latest.remove(&purge_name);
                    buf_values.retain(|(n, _, _)| n != &purge_name);
                    topic_sig.remove(&purge_name);
                }
                updates.send(NtUpdate::TopicRemoved(purge_name)).ok();
            }
            "properties" => {
                let raw = params.get("name").and_then(|v| v.as_str()).unwrap_or("");
                let name = raw.strip_prefix('/').unwrap_or(raw).to_string();
                let update = params.get("update");
                let struct_schema = match update.and_then(|u| u.get("structSchema")) {
                    Some(serde_json::Value::String(s)) => Some(Some(s.clone())),
                    Some(serde_json::Value::Null) => Some(None),
                    _ => None,
                };
                let mutable = match update.and_then(|u| u.get("mutable")) {
                    Some(serde_json::Value::Bool(b)) => Some(Some(*b)),
                    Some(serde_json::Value::Null) => Some(None),
                    _ => None,
                };
                let robust = match update.and_then(|u| u.get("robust")) {
                    Some(serde_json::Value::Bool(b)) => Some(Some(*b)),
                    Some(serde_json::Value::Null) => Some(None),
                    _ => None,
                };
                debug_msg!(debug_log, "properties name={}", name);
                if let Some(ref schema_update) = struct_schema {
                    let schema_changed = match topic_sig.get_mut(&name) {
                        Some(sig) => {
                            let changed = sig.struct_schema.as_deref() != schema_update.as_deref();
                            if changed {
                                sig.struct_schema = schema_update.clone();
                            }
                            changed
                        }
                        None => {
                            if let Some(s) = schema_update {
                                topic_sig.insert(
                                    name.clone(),
                                    TopicSig {
                                        struct_schema: Some(s.clone()),
                                        ..TopicSig::default()
                                    },
                                );
                                true
                            } else {
                                false
                            }
                        }
                    };
                    if schema_changed {
                        overflow_latest.remove(&name);
                        buf_values.retain(|(n, _, _)| n != &name);
                    }
                }
                if mutable.is_some() || robust.is_some() {
                    if let Some(sig) = topic_sig.get_mut(&name) {
                        if let Some(ref m) = mutable {
                            sig.has_mutable = m.is_some();
                        }
                        if let Some(ref r) = robust {
                            sig.has_robust = r.is_some();
                        }
                    } else {
                        let set_mutable = matches!(mutable, Some(Some(_)));
                        let set_robust = matches!(robust, Some(Some(_)));
                        if set_mutable || set_robust {
                            topic_sig.insert(
                                name.clone(),
                                TopicSig {
                                    has_mutable: set_mutable,
                                    has_robust: set_robust,
                                    ..TopicSig::default()
                                },
                            );
                        }
                    }
                }
                updates
                    .send(NtUpdate::TopicMeta {
                        name,
                        id: u64::MAX,
                        data_type: None,
                        persistent: match update.and_then(|u| u.get("persistent")) {
                            Some(serde_json::Value::Bool(b)) => Some(*b),
                            Some(serde_json::Value::Null) => Some(false),
                            _ => None,
                        },
                        retained: match update.and_then(|u| u.get("retained")) {
                            Some(serde_json::Value::Bool(b)) => Some(*b),
                            Some(serde_json::Value::Null) => Some(false),
                            _ => None,
                        },
                        mutable,
                        robust,
                        type_str: None,
                        struct_schema,
                    })
                    .ok();
            }
            other => {
                debug_msg!(debug_log, "ignore text method={}", other);
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Zero-DOM streaming MessagePack value frames: [id, timestamp_us, type, value]
// ---------------------------------------------------------------------------

// Streaming hot-path decoder borrows session clock/buffer state directly without allocation.
#[allow(clippy::too_many_arguments)]
fn handle_mp_frame(
    data: &mut &[u8],
    topic_by_id: &HashMap<u64, String>,
    buf_values: &mut Vec<(String, NtValue, u64)>,
    updates: &UnboundedSender<NtUpdate>,
    debug_log: &mut DebugLog,
    clock_offset_us: &mut f64,
    clock_synced: &mut bool,
    best_rtt_us: &mut f64,
    best_rtt_reset: &mut Instant,
) -> bool {
    let Ok(len) = decode::read_array_len(data) else {
        debug_msg!(debug_log, "msgpack decode error: expected array header");
        return false;
    };
    if len != 4 {
        // Skip remaining elements safely if possible, else abort frame.
        for _ in 0..len {
            if rmpv::decode::read_value(data).is_err() {
                return false;
            }
        }
        return true;
    }
    let Some(id) = read_i64_any(data) else {
        debug_msg!(debug_log, "msgpack decode error: bad topic id");
        return false;
    };
    let Some(ts_raw) = read_i64_any(data) else {
        debug_msg!(debug_log, "msgpack decode error: bad timestamp");
        return false;
    };
    let ts = ts_raw.max(0) as u64;
    let Some(dt_raw) = read_i64_any(data) else {
        debug_msg!(debug_log, "msgpack decode error: bad type code");
        return false;
    };
    let dt = dt_raw.max(0) as u64;

    if id == -1 {
        let client_sent = match read_f64_num(data) {
            NumVal::Val(f) => f,
            NumVal::Skipped => return true,
            NumVal::Eof => return false,
        };
        if client_sent > 0.0 {
            let now = local_us() as f64;
            let rtt_us = now - client_sent;
            if rtt_us >= 0.0 {
                // Relax best RTT periodically so slow clock drift is tracked,
                // unless the sample itself looks like a Wi-Fi stall (>= 250 ms).
                if best_rtt_reset.elapsed() >= Duration::from_secs(60) && rtt_us < 250_000.0 {
                    *best_rtt_us = f64::INFINITY;
                    *best_rtt_reset = Instant::now();
                }
                if !*clock_synced || rtt_us <= *best_rtt_us * 1.25 {
                    let offset = ts as f64 + rtt_us / 2.0 - now;
                    updates.send(NtUpdate::ClockOffset(offset)).ok();
                    *clock_offset_us = offset;
                    *clock_synced = true;
                    *best_rtt_us = (*best_rtt_us).min(rtt_us);
                }
                debug_verbose!(debug_log, "rtt echo: {:.1}ms", rtt_us / 1000.0);
            }
        }
        return true;
    }

    let Some(name) = topic_by_id.get(&(id as u64)) else {
        debug_msg!(debug_log, "value for unknown topic id {}", id);
        return rmpv::decode::read_value(data).is_ok();
    };
    let value = match read_nt_value(dt, data) {
        DecodeVal::Value(v) => v,
        DecodeVal::Skipped => {
            debug_msg!(debug_log, "skipped value type {} for {}", dt, name);
            return true;
        }
        DecodeVal::Eof => {
            debug_msg!(debug_log, "undecodable value type {} for {}", dt, name);
            return false;
        }
    };
    debug_verbose!(
        debug_log,
        "value name={} dt={} val={:?}",
        name,
        dt,
        value.type_name()
    );
    buf_values.push((name.clone(), value, ts));
    true
}

enum DecodeVal {
    Value(NtValue),
    Skipped,
    Eof,
}

fn skip_value(data: &mut &[u8]) -> DecodeVal {
    if rmpv::decode::read_value(data).is_ok() {
        DecodeVal::Skipped
    } else {
        DecodeVal::Eof
    }
}

fn peek_marker(data: &[u8]) -> Option<Marker> {
    data.first().copied().map(Marker::from_u8)
}

enum NumVal<T> {
    Val(T),
    Skipped,
    Eof,
}

fn read_i64_num(data: &mut &[u8]) -> NumVal<i64> {
    match peek_marker(data) {
        Some(Marker::U64) => match decode::read_u64(data) {
            Ok(u) => match i64::try_from(u) {
                Ok(i) => NumVal::Val(i),
                Err(_) => NumVal::Skipped,
            },
            Err(_) => NumVal::Eof,
        },
        Some(
            Marker::FixPos(_)
            | Marker::U8
            | Marker::U16
            | Marker::U32
            | Marker::FixNeg(_)
            | Marker::I8
            | Marker::I16
            | Marker::I32
            | Marker::I64,
        ) => match decode::read_int(data) {
            Ok(i) => NumVal::Val(i),
            Err(_) => NumVal::Eof,
        },
        Some(_) => match rmpv::decode::read_value(data) {
            Ok(_) => NumVal::Skipped,
            Err(_) => NumVal::Eof,
        },
        None => NumVal::Eof,
    }
}

fn read_i64_any(data: &mut &[u8]) -> Option<i64> {
    match read_i64_num(data) {
        NumVal::Val(i) => Some(i),
        NumVal::Skipped | NumVal::Eof => None,
    }
}

fn read_f64_num(data: &mut &[u8]) -> NumVal<f64> {
    match peek_marker(data) {
        Some(Marker::F64) => match decode::read_f64(data) {
            Ok(f) => NumVal::Val(f),
            Err(_) => NumVal::Eof,
        },
        Some(Marker::F32) => match decode::read_f32(data) {
            Ok(f) => NumVal::Val(f as f64),
            Err(_) => NumVal::Eof,
        },
        Some(Marker::U64) => match decode::read_u64(data) {
            Ok(u) => NumVal::Val(u as f64),
            Err(_) => NumVal::Eof,
        },
        Some(
            Marker::FixPos(_)
            | Marker::U8
            | Marker::U16
            | Marker::U32
            | Marker::FixNeg(_)
            | Marker::I8
            | Marker::I16
            | Marker::I32
            | Marker::I64,
        ) => match decode::read_int::<i64, _>(data) {
            Ok(i) => NumVal::Val(i as f64),
            Err(_) => NumVal::Eof,
        },
        Some(_) => match rmpv::decode::read_value(data) {
            Ok(_) => NumVal::Skipped,
            Err(_) => NumVal::Eof,
        },
        None => NumVal::Eof,
    }
}

fn read_str_bytes(data: &mut &[u8]) -> Option<Vec<u8>> {
    let len = decode::read_str_len(data).ok()? as usize;
    if data.len() < len {
        return None;
    }
    let out = data[..len].to_vec();
    *data = &data[len..];
    Some(out)
}

fn read_bin_bytes(data: &mut &[u8]) -> Option<Vec<u8>> {
    let len = decode::read_bin_len(data).ok()? as usize;
    if data.len() < len {
        return None;
    }
    let out = data[..len].to_vec();
    *data = &data[len..];
    Some(out)
}

fn read_nt_value(dt: u64, data: &mut &[u8]) -> DecodeVal {
    match dt {
        DT_BOOLEAN => match peek_marker(data) {
            Some(Marker::True | Marker::False) => match decode::read_bool(data) {
                Ok(b) => DecodeVal::Value(NtValue::Boolean(b)),
                Err(_) => DecodeVal::Eof,
            },
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_DOUBLE | DT_FLOAT => match read_f64_num(data) {
            NumVal::Val(f) => DecodeVal::Value(NtValue::Double(f)),
            NumVal::Skipped => DecodeVal::Skipped,
            NumVal::Eof => DecodeVal::Eof,
        },
        DT_INT => match read_i64_num(data) {
            NumVal::Val(i) => DecodeVal::Value(NtValue::Int(i)),
            NumVal::Skipped => DecodeVal::Skipped,
            NumVal::Eof => DecodeVal::Eof,
        },
        DT_STRING => match peek_marker(data) {
            Some(Marker::FixStr(_) | Marker::Str8 | Marker::Str16 | Marker::Str32) => {
                let Some(bytes) = read_str_bytes(data) else {
                    return DecodeVal::Eof;
                };
                let s = String::from_utf8(bytes)
                    .unwrap_or_else(|e| String::from_utf8_lossy(&e.into_bytes()).into_owned());
                DecodeVal::Value(NtValue::Str(s))
            }
            Some(Marker::Bin8 | Marker::Bin16 | Marker::Bin32) => match read_bin_bytes(data) {
                Some(bytes) => {
                    DecodeVal::Value(NtValue::Json(String::from_utf8_lossy(&bytes).into_owned()))
                }
                None => DecodeVal::Eof,
            },
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_BINARY => match peek_marker(data) {
            Some(Marker::Bin8 | Marker::Bin16 | Marker::Bin32) => match read_bin_bytes(data) {
                Some(bytes) => DecodeVal::Value(NtValue::Raw(bytes)),
                None => DecodeVal::Eof,
            },
            Some(Marker::FixStr(_) | Marker::Str8 | Marker::Str16 | Marker::Str32) => {
                match read_str_bytes(data) {
                    Some(bytes) => DecodeVal::Value(NtValue::Raw(bytes)),
                    None => DecodeVal::Eof,
                }
            }
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_BOOLEAN_ARRAY => match peek_marker(data) {
            Some(Marker::FixArray(_) | Marker::Array16 | Marker::Array32) => {
                let Ok(n) = decode::read_array_len(data) else {
                    return DecodeVal::Eof;
                };
                let n = n as usize;
                let mut out = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    match peek_marker(data) {
                        Some(Marker::True | Marker::False) => match decode::read_bool(data) {
                            Ok(b) => out.push(b),
                            Err(_) => return DecodeVal::Eof,
                        },
                        Some(_) => {
                            if rmpv::decode::read_value(data).is_err() {
                                return DecodeVal::Eof;
                            }
                        }
                        None => return DecodeVal::Eof,
                    }
                }
                DecodeVal::Value(NtValue::BooleanArray(out))
            }
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_DOUBLE_ARRAY | DT_FLOAT_ARRAY => match peek_marker(data) {
            Some(Marker::FixArray(_) | Marker::Array16 | Marker::Array32) => {
                let Ok(n) = decode::read_array_len(data) else {
                    return DecodeVal::Eof;
                };
                let n = n as usize;
                let mut out = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    match read_f64_num(data) {
                        NumVal::Val(f) => out.push(f),
                        NumVal::Skipped => {}
                        NumVal::Eof => return DecodeVal::Eof,
                    }
                }
                DecodeVal::Value(NtValue::DoubleArray(out))
            }
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_INT_ARRAY => match peek_marker(data) {
            Some(Marker::FixArray(_) | Marker::Array16 | Marker::Array32) => {
                let Ok(n) = decode::read_array_len(data) else {
                    return DecodeVal::Eof;
                };
                let n = n as usize;
                let mut out = Vec::with_capacity(n.min(4096));
                for _ in 0..n {
                    match read_i64_num(data) {
                        NumVal::Val(i) => out.push(i),
                        NumVal::Skipped => {}
                        NumVal::Eof => return DecodeVal::Eof,
                    }
                }
                DecodeVal::Value(NtValue::IntArray(out))
            }
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        DT_STRING_ARRAY => match peek_marker(data) {
            Some(Marker::FixArray(_) | Marker::Array16 | Marker::Array32) => {
                let Ok(n) = decode::read_array_len(data) else {
                    return DecodeVal::Eof;
                };
                let n = n as usize;
                let mut out = Vec::with_capacity(n.min(1024));
                for _ in 0..n {
                    match peek_marker(data) {
                        Some(Marker::FixStr(_) | Marker::Str8 | Marker::Str16 | Marker::Str32) => {
                            let Some(bytes) = read_str_bytes(data) else {
                                return DecodeVal::Eof;
                            };
                            let s = String::from_utf8(bytes).unwrap_or_else(|e| {
                                String::from_utf8_lossy(&e.into_bytes()).into_owned()
                            });
                            out.push(s);
                        }
                        Some(_) => {
                            if rmpv::decode::read_value(data).is_err() {
                                return DecodeVal::Eof;
                            }
                        }
                        None => return DecodeVal::Eof,
                    }
                }
                DecodeVal::Value(NtValue::StringArray(out))
            }
            Some(_) => skip_value(data),
            None => DecodeVal::Eof,
        },
        _ => match rmpv::decode::read_value(data) {
            Ok(Mv::Binary(b)) => DecodeVal::Value(NtValue::Raw(b)),
            Ok(_) => DecodeVal::Skipped,
            Err(_) => DecodeVal::Eof,
        },
    }
}

fn int_of(v: &Mv) -> i64 {
    match v {
        Mv::Integer(i) => i.as_i64().unwrap_or(0),
        _ => 0,
    }
}

fn nt_value(dt: u64, v: &Mv) -> Option<NtValue> {
    match dt {
        DT_BOOLEAN => v.as_bool().map(NtValue::Boolean),
        DT_DOUBLE | DT_FLOAT => match v {
            Mv::F64(f) => Some(NtValue::Double(*f)),
            Mv::F32(f) => Some(NtValue::Double(*f as f64)),
            Mv::Integer(i) => Some(NtValue::Double(i.as_i64()? as f64)),
            _ => None,
        },
        DT_INT => v.as_i64().map(NtValue::Int),
        DT_STRING => match v {
            Mv::String(s) => s.as_str().map(|s| NtValue::Str(s.to_string())),
            Mv::Binary(b) => Some(NtValue::Json(String::from_utf8_lossy(b).into_owned())),
            _ => None,
        },
        DT_BINARY => match v {
            Mv::Binary(b) => Some(NtValue::Raw(b.clone())),
            Mv::String(s) => s.as_str().map(|s| NtValue::Raw(s.as_bytes().to_vec())),
            _ => None,
        },
        DT_BOOLEAN_ARRAY => v.as_array().map(|a| {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                if let Some(b) = x.as_bool() {
                    out.push(b);
                }
            }
            NtValue::BooleanArray(out)
        }),
        DT_DOUBLE_ARRAY | DT_FLOAT_ARRAY => v.as_array().map(|a| {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                match x {
                    Mv::F64(f) => out.push(*f),
                    Mv::F32(f) => out.push(*f as f64),
                    Mv::Integer(i) => {
                        if let Some(v) = i.as_i64() {
                            out.push(v as f64);
                        }
                    }
                    _ => {}
                }
            }
            NtValue::DoubleArray(out)
        }),
        DT_INT_ARRAY => v.as_array().map(|a| {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                if let Some(i) = x.as_i64() {
                    out.push(i);
                }
            }
            NtValue::IntArray(out)
        }),
        DT_STRING_ARRAY => v.as_array().map(|a| {
            let mut out = Vec::with_capacity(a.len());
            for x in a {
                if let Some(s) = x.as_str() {
                    out.push(s.to_string());
                }
            }
            NtValue::StringArray(out)
        }),
        _ => match v {
            Mv::Binary(b) => Some(NtValue::Raw(b.clone())),
            _ => None,
        },
    }
}

/// Map an NtValue to (type string, msgpack type code, msgpack value).
fn to_msgpack(v: &NtValue) -> (&'static str, u64, Mv) {
    match v {
        NtValue::Boolean(b) => ("boolean", DT_BOOLEAN, Mv::Boolean(*b)),
        NtValue::Double(f) => ("double", DT_DOUBLE, Mv::F64(*f)),
        NtValue::Int(i) => ("int", DT_INT, Mv::Integer((*i).into())),
        NtValue::Str(s) => ("string", DT_STRING, Mv::String(s.clone().into())),
        NtValue::BooleanArray(a) => (
            "boolean[]",
            DT_BOOLEAN_ARRAY,
            Mv::Array(a.iter().map(|b| Mv::Boolean(*b)).collect()),
        ),
        NtValue::DoubleArray(a) => (
            "double[]",
            DT_DOUBLE_ARRAY,
            Mv::Array(a.iter().map(|f| Mv::F64(*f)).collect()),
        ),
        NtValue::IntArray(a) => (
            "int[]",
            DT_INT_ARRAY,
            Mv::Array(a.iter().map(|i| Mv::Integer((*i).into())).collect()),
        ),
        NtValue::StringArray(a) => (
            "string[]",
            DT_STRING_ARRAY,
            Mv::Array(a.iter().map(|s| Mv::String(s.clone().into())).collect()),
        ),
        NtValue::Json(s) => ("json", DT_STRING, Mv::String(s.clone().into())),
        NtValue::Raw(b) => ("msgpack", DT_BINARY, Mv::Binary(b.clone())),
        NtValue::Pose2d { x, y, radians } => {
            let mut b = Vec::with_capacity(24);
            b.extend_from_slice(&x.to_le_bytes());
            b.extend_from_slice(&y.to_le_bytes());
            b.extend_from_slice(&radians.to_le_bytes());
            ("struct:Pose2d", DT_BINARY, Mv::Binary(b))
        }
        NtValue::Pose3d {
            x,
            y,
            z,
            qw,
            qx,
            qy,
            qz,
        } => {
            let mut b = Vec::with_capacity(56);
            b.extend_from_slice(&x.to_le_bytes());
            b.extend_from_slice(&y.to_le_bytes());
            b.extend_from_slice(&z.to_le_bytes());
            b.extend_from_slice(&qw.to_le_bytes());
            b.extend_from_slice(&qx.to_le_bytes());
            b.extend_from_slice(&qy.to_le_bytes());
            b.extend_from_slice(&qz.to_le_bytes());
            ("struct:Pose3d", DT_BINARY, Mv::Binary(b))
        }
        NtValue::Pose2dArray(poses) => {
            let mut b = Vec::with_capacity(poses.len() * 24);
            for (x, y, radians) in poses {
                b.extend_from_slice(&x.to_le_bytes());
                b.extend_from_slice(&y.to_le_bytes());
                b.extend_from_slice(&radians.to_le_bytes());
            }
            ("struct:Pose2d[]", DT_BINARY, Mv::Binary(b))
        }
        NtValue::ChassisSpeeds { vx, vy, omega } => {
            let mut b = Vec::with_capacity(24);
            b.extend_from_slice(&vx.to_le_bytes());
            b.extend_from_slice(&vy.to_le_bytes());
            b.extend_from_slice(&omega.to_le_bytes());
            ("struct:ChassisSpeeds", DT_BINARY, Mv::Binary(b))
        }
        NtValue::Twist2d { dx, dy, dtheta } => {
            let mut b = Vec::with_capacity(24);
            b.extend_from_slice(&dx.to_le_bytes());
            b.extend_from_slice(&dy.to_le_bytes());
            b.extend_from_slice(&dtheta.to_le_bytes());
            ("struct:Twist2d", DT_BINARY, Mv::Binary(b))
        }
        NtValue::SwerveModuleStates(states) => {
            let mut b = Vec::with_capacity(states.len() * 16);
            for st in states {
                b.extend_from_slice(&st.speed_mps.to_le_bytes());
                b.extend_from_slice(&st.angle_rad.to_le_bytes());
            }
            ("struct:SwerveModuleState[]", DT_BINARY, Mv::Binary(b))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmpv::encode::write_value;

    #[test]
    fn announce_in_finds_name_and_id() {
        let t = r#"[{"method":"announce","params":{"name":"/Tuning/Elevator/KA","id":42,"type":"double","properties":{}}}]"#;
        let (name, id) = announce_in(t).expect("announce found");
        assert_eq!(name, "/Tuning/Elevator/KA");
        assert_eq!(id, 42);
    }

    #[test]
    fn announce_id_for_scans_past_other_announces() {
        let t = r#"[
            {"method":"announce","params":{"name":"/Other/A","id":1,"type":"double","properties":{}}},
            {"method":"announce","params":{"name":"/SmartDashboard/kP","id":42,"type":"double","properties":{}}}
        ]"#;
        assert_eq!(announce_id_for(t, "/SmartDashboard/kP"), Some(42));
        assert_eq!(announce_id_for(t, "/Missing"), None);
    }

    #[test]
    fn announce_in_ignores_other_methods_and_garbage() {
        assert_eq!(
            announce_in(r#"[{"method":"properties","params":{"name":"/a"}}]"#),
            None
        );
        assert_eq!(announce_in("not json"), None);
    }

    #[test]
    fn value_frame_for_decodes_matching_topic_only() {
        let frame = Mv::Array(vec![
            Mv::Integer(24.into()),
            Mv::Integer(1_000.into()),
            Mv::Integer(1.into()),
            Mv::F64(0.45),
        ]);
        assert_eq!(
            value_frame_for(&frame, Some(24)),
            Some(NtValue::Double(0.45))
        );
        assert_eq!(value_frame_for(&frame, Some(25)), None);
        assert_eq!(value_frame_for(&frame, None), None);
    }

    #[test]
    fn value_frame_for_ignores_non_value_messages() {
        let rtt = Mv::Array(vec![
            Mv::Integer((-1i64).into()),
            Mv::Integer(0.into()),
            Mv::Integer(2.into()),
            Mv::Integer(5.into()),
        ]);
        assert_eq!(value_frame_for(&rtt, Some(24)), None);
    }

    #[test]
    fn read_back_msgpack_roundtrip_shape() {
        let frame = Mv::Array(vec![
            Mv::Integer(7.into()),
            Mv::Integer(0.into()),
            Mv::Integer(0.into()),
            Mv::Boolean(true),
        ]);
        let mut buf = Vec::new();
        write_value(&mut buf, &frame).expect("encode");
        let decoded = rmpv::decode::read_value(&mut buf.as_slice()).expect("decode");
        assert_eq!(
            value_frame_for(&decoded, Some(7)),
            Some(NtValue::Boolean(true))
        );
    }

    #[test]
    fn streaming_rmp_decoder_handles_all_nt4_types_and_rtt() {
        let (tx, mut rx) = channel();
        let mut topics = HashMap::new();
        let cases: Vec<(u64, &str, u64, Mv, NtValue)> = vec![
            (
                1,
                "b",
                DT_BOOLEAN,
                Mv::Boolean(true),
                NtValue::Boolean(true),
            ),
            (2, "d", DT_DOUBLE, Mv::F64(3.25), NtValue::Double(3.25)),
            (3, "f", DT_FLOAT, Mv::F32(1.5), NtValue::Double(1.5)),
            (4, "i", DT_INT, Mv::Integer((-42).into()), NtValue::Int(-42)),
            (
                5,
                "s",
                DT_STRING,
                Mv::String("hello".into()),
                NtValue::Str("hello".into()),
            ),
            (
                6,
                "raw",
                DT_BINARY,
                Mv::Binary(vec![1, 2, 3]),
                NtValue::Raw(vec![1, 2, 3]),
            ),
            (
                7,
                "ba",
                DT_BOOLEAN_ARRAY,
                Mv::Array(vec![Mv::Boolean(true), Mv::Boolean(false)]),
                NtValue::BooleanArray(vec![true, false]),
            ),
            (
                8,
                "da",
                DT_DOUBLE_ARRAY,
                Mv::Array(vec![Mv::F64(1.0), Mv::F32(2.0), Mv::Integer(3.into())]),
                NtValue::DoubleArray(vec![1.0, 2.0, 3.0]),
            ),
            (
                9,
                "ia",
                DT_INT_ARRAY,
                Mv::Array(vec![Mv::Integer(10.into()), Mv::Integer((-5).into())]),
                NtValue::IntArray(vec![10, -5]),
            ),
            (
                10,
                "sa",
                DT_STRING_ARRAY,
                Mv::Array(vec![Mv::String("FL".into()), Mv::String("FR".into())]),
                NtValue::StringArray(vec!["FL".into(), "FR".into()]),
            ),
        ];
        let mut frame = Vec::new();
        for (id, name, dt, mv, _) in &cases {
            topics.insert(*id, (*name).to_string());
            let msg = Mv::Array(vec![
                Mv::Integer((*id).into()),
                Mv::Integer(12345.into()),
                Mv::Integer((*dt).into()),
                mv.clone(),
            ]);
            write_value(&mut frame, &msg).expect("encode");
        }
        // Append an RTT echo frame at the end.
        let rtt = Mv::Array(vec![
            Mv::Integer((-1i64).into()),
            Mv::Integer(5_000_000.into()),
            Mv::Integer(2.into()),
            Mv::Integer((local_us() as i64).into()),
        ]);
        write_value(&mut frame, &rtt).expect("encode rtt");

        let mut slice = frame.as_slice();
        let mut out = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        let mut offset = 0.0;
        let mut synced = false;
        let mut best_rtt = f64::INFINITY;
        let mut best_reset = Instant::now();
        while !slice.is_empty() {
            assert!(handle_mp_frame(
                &mut slice,
                &topics,
                &mut out,
                &tx,
                &mut log,
                &mut offset,
                &mut synced,
                &mut best_rtt,
                &mut best_reset,
            ));
        }
        assert!(synced);
        assert!(matches!(rx.try_recv(), Ok(NtUpdate::ClockOffset(_))));
        assert_eq!(out.len(), cases.len());
        for (idx, (_, name, _, _, expected)) in cases.iter().enumerate() {
            assert_eq!(out[idx].0, *name);
            assert_eq!(out[idx].1, *expected);
            assert_eq!(out[idx].2, 12345);
        }
    }

    #[test]
    fn disconnect_reason_classifier_gives_actionable_hints() {
        assert_eq!(
            classify_disconnect_reason("connect: Connection refused (os error 111)").0,
            "refused"
        );
        assert_eq!(classify_disconnect_reason("connect timeout").0, "timeout");
        assert_eq!(
            classify_disconnect_reason("aliveness timeout (4.1 ping)").0,
            "heartbeat"
        );
        assert_eq!(
            classify_disconnect_reason("connect: network is unreachable").0,
            "unreachable"
        );
    }

    #[tokio::test]
    async fn send_publish_reuses_pubuid_and_skips_redeclare() {
        let mut sink = futures_util::sink::drain::<WsMessage>();
        let mut published = HashMap::new();
        let mut pending = Vec::new();
        let mut next_uid = 1u64;
        let (tx, _rx) = channel();
        let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/kP".into(),
            NtValue::Double(0.1),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(next_uid, 2);
        assert_eq!(pending.len(), 1);
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/kP".into(),
            NtValue::Double(0.2),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(next_uid, 2, "must reuse pubuid for same topic+type");
        assert_eq!(pending.len(), 1, "must not add duplicate Pending entries");
        assert_eq!(
            pending[0].value,
            NtValue::Double(0.2),
            "pending must not retain stale 0.1 after republishing 0.2"
        );
    }

    #[tokio::test]
    async fn rapid_republish_updates_pending_value_and_resets_last_sent() {
        let mut sink = futures_util::sink::drain::<WsMessage>();
        let mut published = HashMap::new();
        let mut pending = Vec::new();
        let mut next_uid = 1u64;
        let (tx, _rx) = channel();
        let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/kD".into(),
            NtValue::Double(1.0),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        pending[0].last_sent = Instant::now() - Duration::from_millis(500);
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/kD".into(),
            NtValue::Double(2.5),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].value, NtValue::Double(2.5));
        assert!(
            pending[0].last_sent.elapsed() < Duration::from_millis(250),
            "republish must reset last_sent"
        );
    }

    #[test]
    fn queue_publish_deduplicates_by_normalized_topic() {
        let mut queued = Vec::new();
        queue_publish(
            &mut queued,
            ClientCommand::Publish {
                topic: "SmartDashboard/kP".into(),
                value: NtValue::Double(0.1),
                retained: false,
            },
        );
        queue_publish(
            &mut queued,
            ClientCommand::Publish {
                topic: "/SmartDashboard/kP".into(),
                value: NtValue::Double(0.4),
                retained: false,
            },
        );
        queue_publish(
            &mut queued,
            ClientCommand::Publish {
                topic: "SmartDashboard/kI".into(),
                value: NtValue::Double(0.01),
                retained: false,
            },
        );
        assert_eq!(queued.len(), 2);
        assert_eq!(
            queued[0],
            ClientCommand::Publish {
                topic: "/SmartDashboard/kP".into(),
                value: NtValue::Double(0.4),
                retained: false,
            }
        );
    }

    #[test]
    fn truncated_msgpack_array_returns_eof_without_spinning() {
        let (tx, _rx) = channel();
        let mut topics = HashMap::new();
        topics.insert(1, "da".to_string());
        topics.insert(2, "ia".to_string());
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        let mut offset = 0.0;
        let mut synced = false;
        let mut best_rtt = f64::INFINITY;
        let mut best_reset = Instant::now();

        for (id, dt) in [(1u8, DT_DOUBLE_ARRAY as u8), (2u8, DT_INT_ARRAY as u8)] {
            // 4-tuple header [id, 0, dt, array32(len = u32::MAX)] with zero elements.
            let mut buf = vec![0x94, id, 0x00, dt, 0xdd, 0xff, 0xff, 0xff, 0xff];
            if dt == DT_DOUBLE_ARRAY as u8 {
                buf.extend_from_slice(&[0xcb]); // truncated f64 marker
            }
            let mut slice = buf.as_slice();
            let mut out = Vec::new();
            assert!(!handle_mp_frame(
                &mut slice,
                &topics,
                &mut out,
                &tx,
                &mut log,
                &mut offset,
                &mut synced,
                &mut best_rtt,
                &mut best_reset,
            ));
            assert!(out.is_empty());
        }
    }

    #[test]
    fn skipped_type_tuple_does_not_drop_subsequent_tuples() {
        let (tx, _rx) = channel();
        let mut topics = HashMap::new();
        topics.insert(1, "unknown_dt".to_string());
        topics.insert(2, "mismatch_str".to_string());
        topics.insert(3, "huge_u64".to_string());
        topics.insert(4, "valid".to_string());

        let mut frame = Vec::new();
        for msg in [
            Mv::Array(vec![
                Mv::Integer(1.into()),
                Mv::Integer(10.into()),
                Mv::Integer(99.into()),
                Mv::String("ignored".into()),
            ]),
            Mv::Array(vec![
                Mv::Integer(2.into()),
                Mv::Integer(20.into()),
                Mv::Integer(DT_STRING.into()),
                Mv::Boolean(false),
            ]),
            Mv::Array(vec![
                Mv::Integer(3.into()),
                Mv::Integer(30.into()),
                Mv::Integer(DT_INT.into()),
                Mv::Integer(u64::MAX.into()),
            ]),
            Mv::Array(vec![
                Mv::Integer(4.into()),
                Mv::Integer(40.into()),
                Mv::Integer(DT_DOUBLE.into()),
                Mv::F64(12.5),
            ]),
        ] {
            write_value(&mut frame, &msg).expect("encode");
        }

        let mut slice = frame.as_slice();
        let mut out = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        let mut offset = 0.0;
        let mut synced = false;
        let mut best_rtt = f64::INFINITY;
        let mut best_reset = Instant::now();
        while !slice.is_empty() {
            assert!(handle_mp_frame(
                &mut slice,
                &topics,
                &mut out,
                &tx,
                &mut log,
                &mut offset,
                &mut synced,
                &mut best_rtt,
                &mut best_reset,
            ));
        }
        assert_eq!(out, vec![("valid".to_string(), NtValue::Double(12.5), 40)]);
    }

    #[tokio::test]
    async fn retarget_clears_queued_publishes() {
        let listener1 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr1 = listener1.local_addr().unwrap();
        let server1 = tokio::spawn(async move {
            // Hold the TCP socket open without completing the WS handshake.
            if let Ok((_stream, _)) = listener1.accept().await {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });

        let listener2 = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr2 = listener2.local_addr().unwrap();
        let (pub_tx, mut pub_rx) = unbounded_channel::<String>();
        let server2 = tokio::spawn(async move {
            let (stream, _) = listener2.accept().await.unwrap();
            // tungstenite's accept_hdr_async callback requires returning its Response error type.
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    resp.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        HeaderValue::from_static(NT_SUBPROTOCOL_V41),
                    );
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let (mut sink, mut rx) = ws.split();
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    WsMessage::Text(t) => {
                        if t.contains("\"publish\"") {
                            let _ = pub_tx.send(t);
                        }
                    }
                    WsMessage::Ping(p) => {
                        let _ = sink.send(WsMessage::Pong(p)).await;
                    }
                    _ => {}
                }
            }
        });

        let (utx, mut urx) = channel();
        let (ctx, crx) = command_channel();
        let client = tokio::spawn(run_client(addr1.to_string(), utx, ctx.clone(), crx));

        let mut saw_connecting = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !saw_connecting {
            if let Ok(Some(NtUpdate::Connecting)) =
                tokio::time::timeout(Duration::from_millis(200), urx.recv()).await
            {
                saw_connecting = true;
            }
        }
        assert!(saw_connecting, "expected initial Connecting");

        ctx.send(ClientCommand::Publish {
            topic: "SmartDashboard/BeforeRetarget".into(),
            value: NtValue::Double(1.0),
            retained: false,
        })
        .unwrap();
        ctx.send(ClientCommand::Retarget(addr2.to_string()))
            .unwrap();

        let mut saw_connected = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline && !saw_connected {
            if let Ok(Some(NtUpdate::Connected { .. })) =
                tokio::time::timeout(Duration::from_millis(500), urx.recv()).await
            {
                saw_connected = true;
            }
        }
        assert!(
            saw_connected,
            "expected Connected on server2 after retarget"
        );

        ctx.send(ClientCommand::Publish {
            topic: "SmartDashboard/AfterRetarget".into(),
            value: NtValue::Double(2.0),
            retained: false,
        })
        .unwrap();
        let mut seen = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Some(frame)) =
                tokio::time::timeout(Duration::from_millis(500), pub_rx.recv()).await
            {
                let done = frame.contains("AfterRetarget");
                seen.push(frame);
                if done {
                    break;
                }
            }
        }
        client.abort();
        server1.abort();
        server2.abort();
        assert!(
            seen.iter().any(|f| f.contains("AfterRetarget")),
            "expected sentinel publish on server2"
        );
        assert!(
            !seen.iter().any(|f| f.contains("BeforeRetarget")),
            "retarget must not leak pre-retarget queued publishes: {seen:?}"
        );
    }

    #[tokio::test]
    async fn nt41_negotiation_and_value_streaming_over_tcp() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            // tungstenite's accept_hdr_async callback requires returning its Response error type.
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    resp.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        HeaderValue::from_static(NT_SUBPROTOCOL_V41),
                    );
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let (mut sink, mut rx) = ws.split();
            let announce = json!([{
                "method": "announce",
                "params": {"name": "/SmartDashboard/Volt", "id": 7, "type": "double", "properties": {}}
            }]);
            sink.send(WsMessage::Text(announce.to_string()))
                .await
                .unwrap();
            let mut buf = Vec::new();
            let val = Mv::Array(vec![
                Mv::Integer(7.into()),
                Mv::Integer(1000.into()),
                Mv::Integer(1.into()),
                Mv::F64(12.4),
            ]);
            write_value(&mut buf, &val).unwrap();
            sink.send(WsMessage::Binary(buf)).await.unwrap();
            while let Some(Ok(msg)) = rx.next().await {
                if let WsMessage::Ping(p) = msg {
                    sink.send(WsMessage::Pong(p)).await.unwrap();
                }
            }
        });

        let (utx, mut urx) = channel();
        let (ctx, crx) = command_channel();
        let client = tokio::spawn(run_client(addr.to_string(), utx, ctx, crx));
        let mut saw_v41 = false;
        let mut saw_val = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !(saw_v41 && saw_val) {
            if let Ok(Some(upd)) =
                tokio::time::timeout(Duration::from_millis(500), urx.recv()).await
            {
                match upd {
                    NtUpdate::Connected { server_info } if server_info.contains("4.1") => {
                        saw_v41 = true;
                    }
                    NtUpdate::Values(batch)
                        if batch.iter().any(|(n, v, _)| {
                            n == "SmartDashboard/Volt" && *v == NtValue::Double(12.4)
                        }) =>
                    {
                        saw_val = true;
                    }
                    _ => {}
                }
            }
        }
        client.abort();
        server.abort();
        assert!(saw_v41, "expected NT 4.1 negotiation");
        assert!(saw_val, "expected streamed double value");
    }

    #[test]
    fn array_mismatches_and_bad_elements_preserve_subsequent_tuples() {
        let (tx, _rx) = channel();
        let mut topics = HashMap::new();
        topics.insert(1, "ba".to_string());
        topics.insert(2, "da_null".to_string());
        topics.insert(3, "ia_null".to_string());
        topics.insert(4, "sa".to_string());
        topics.insert(5, "da".to_string());
        topics.insert(6, "ia".to_string());
        topics.insert(99, "valid".to_string());

        let mut frame = Vec::new();
        for msg in [
            Mv::Array(vec![
                Mv::Integer(1.into()),
                Mv::Integer(10.into()),
                Mv::Integer(DT_BOOLEAN_ARRAY.into()),
                Mv::Nil,
            ]),
            Mv::Array(vec![
                Mv::Integer(2.into()),
                Mv::Integer(20.into()),
                Mv::Integer(DT_DOUBLE_ARRAY.into()),
                Mv::Nil,
            ]),
            Mv::Array(vec![
                Mv::Integer(3.into()),
                Mv::Integer(30.into()),
                Mv::Integer(DT_INT_ARRAY.into()),
                Mv::Nil,
            ]),
            Mv::Array(vec![
                Mv::Integer(4.into()),
                Mv::Integer(40.into()),
                Mv::Integer(DT_STRING_ARRAY.into()),
                Mv::Nil,
            ]),
            Mv::Array(vec![
                Mv::Integer(5.into()),
                Mv::Integer(50.into()),
                Mv::Integer(DT_DOUBLE_ARRAY.into()),
                Mv::Array(vec![
                    Mv::F64(1.5),
                    Mv::Nil,
                    Mv::Boolean(true),
                    Mv::String("bad".into()),
                    Mv::Integer(2.into()),
                ]),
            ]),
            Mv::Array(vec![
                Mv::Integer(6.into()),
                Mv::Integer(60.into()),
                Mv::Integer(DT_INT_ARRAY.into()),
                Mv::Array(vec![
                    Mv::Integer(7.into()),
                    Mv::Nil,
                    Mv::Boolean(true),
                    Mv::String("bad".into()),
                    Mv::Integer(u64::MAX.into()),
                    Mv::Integer((-3).into()),
                ]),
            ]),
            Mv::Array(vec![
                Mv::Integer(99.into()),
                Mv::Integer(777.into()),
                Mv::Integer(DT_DOUBLE.into()),
                Mv::F64(42.25),
            ]),
        ] {
            write_value(&mut frame, &msg).expect("encode");
        }

        let mut slice = frame.as_slice();
        let mut out = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };
        let mut offset = 0.0;
        let mut synced = false;
        let mut best_rtt = f64::INFINITY;
        let mut best_reset = Instant::now();
        while !slice.is_empty() {
            assert!(handle_mp_frame(
                &mut slice,
                &topics,
                &mut out,
                &tx,
                &mut log,
                &mut offset,
                &mut synced,
                &mut best_rtt,
                &mut best_reset,
            ));
        }
        assert_eq!(
            out,
            vec![
                ("da".to_string(), NtValue::DoubleArray(vec![1.5, 2.0]), 50),
                ("ia".to_string(), NtValue::IntArray(vec![7, -3]), 60),
                ("valid".to_string(), NtValue::Double(42.25), 777),
            ]
        );
    }

    #[test]
    fn unannounce_and_reannounce_purge_buffered_values() {
        let (tx, _rx) = channel();
        let mut topic_by_id = HashMap::new();
        let mut topic_sig = HashMap::new();
        let mut overflow_latest = HashMap::new();
        let mut buf_values = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        // Initial announce and buffered values for Foo + unrelated Keep.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Foo","id":1,"type":"double","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        overflow_latest.insert("SmartDashboard/Foo".into(), (NtValue::Double(1.0), 10));
        overflow_latest.insert("SmartDashboard/Keep".into(), (NtValue::Boolean(true), 10));
        buf_values.push(("SmartDashboard/Foo".into(), NtValue::Double(2.0), 20));
        buf_values.push(("SmartDashboard/Keep".into(), NtValue::Boolean(true), 20));

        // unannounce purges Foo from both buffers while leaving Keep intact.
        handle_text(
            r#"[{"method":"unannounce","params":{"name":"/SmartDashboard/Foo","id":1}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(!overflow_latest.contains_key("SmartDashboard/Foo"));
        assert!(overflow_latest.contains_key("SmartDashboard/Keep"));
        assert!(buf_values.iter().all(|(n, _, _)| n != "SmartDashboard/Foo"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Keep"));

        // Re-announce with identical type keeps buffered values; changing type purges them.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Foo","id":2,"type":"double","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        overflow_latest.insert("SmartDashboard/Foo".into(), (NtValue::Double(3.0), 30));
        buf_values.push(("SmartDashboard/Foo".into(), NtValue::Double(4.0), 40));

        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Foo","id":2,"type":"double","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(overflow_latest.contains_key("SmartDashboard/Foo"));
        assert!(buf_values.iter().any(|(n, _, _)| n == "SmartDashboard/Foo"));

        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Foo","id":3,"type":"string","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(!overflow_latest.contains_key("SmartDashboard/Foo"));
        assert!(buf_values.iter().all(|(n, _, _)| n != "SmartDashboard/Foo"));
        assert!(overflow_latest.contains_key("SmartDashboard/Keep"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Keep"));

        // Changing structSchema on re-announce also purges stale buffered values.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Pose","id":4,"type":"struct:Pose2d","properties":{"structSchema":"double x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        overflow_latest.insert("SmartDashboard/Pose".into(), (NtValue::Raw(vec![1]), 50));
        buf_values.push(("SmartDashboard/Pose".into(), NtValue::Raw(vec![2]), 60));

        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Pose","id":4,"type":"struct:Pose2d","properties":{"structSchema":"float x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(!overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .all(|(n, _, _)| n != "SmartDashboard/Pose"));
        assert!(overflow_latest.contains_key("SmartDashboard/Keep"));
    }

    #[tokio::test]
    async fn republish_with_different_type_removes_stale_pending() {
        let mut sink = futures_util::sink::drain::<WsMessage>();
        let mut published = HashMap::new();
        let mut pending = Vec::new();
        let mut next_uid = 1u64;
        let (tx, _rx) = channel();
        let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Other".into(),
            NtValue::Boolean(true),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Mode".into(),
            NtValue::Double(1.0),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "/SmartDashboard/Mode".into(),
            NtValue::Str("auto".into()),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();

        assert_eq!(next_uid, 4);
        assert_eq!(pending.len(), 2);
        assert!(pending
            .iter()
            .any(|p| p.topic == "/SmartDashboard/Other" && p.pubuid == 1));
        assert!(pending.iter().any(|p| {
            p.topic == "/SmartDashboard/Mode"
                && p.pubuid == 3
                && p.value == NtValue::Str("auto".into())
        }));
        assert!(!pending.iter().any(|p| p.pubuid == 2));
    }

    #[test]
    fn properties_struct_schema_change_purges_buffered_values() {
        let (tx, _rx) = channel();
        let mut topic_by_id = HashMap::new();
        let mut topic_sig = HashMap::new();
        let mut overflow_latest = HashMap::new();
        let mut buf_values = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Pose","id":1,"type":"struct:Pose2d","properties":{"structSchema":"double x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        overflow_latest.insert("SmartDashboard/Pose".into(), (NtValue::Raw(vec![1]), 10));
        overflow_latest.insert("SmartDashboard/Keep".into(), (NtValue::Boolean(true), 10));
        buf_values.push(("SmartDashboard/Pose".into(), NtValue::Raw(vec![2]), 20));

        // Identical schema via properties preserves buffered values.
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Pose","update":{"structSchema":"double x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Pose"));

        // Changed schema via properties updates topic_sig (preserving type) and purges buffers.
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Pose","update":{"structSchema":"float x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert_eq!(
            topic_sig.get("SmartDashboard/Pose"),
            Some(&TopicSig {
                type_str: "struct:Pose2d".to_string(),
                struct_schema: Some("float x;".to_string()),
                ..TopicSig::default()
            })
        );
        assert!(!overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .all(|(n, _, _)| n != "SmartDashboard/Pose"));
        assert!(overflow_latest.contains_key("SmartDashboard/Keep"));
    }

    #[test]
    fn properties_struct_schema_null_deletes_and_purges_buffered_values() {
        let (tx, mut rx) = channel();
        let mut topic_by_id = HashMap::new();
        let mut topic_sig = HashMap::new();
        let mut overflow_latest = HashMap::new();
        let mut buf_values = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Pose","id":1,"type":"struct:Pose2d","properties":{"structSchema":"double x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                struct_schema: Some(Some(ref s)),
                ..
            }) if name == "SmartDashboard/Pose" && s == "double x;"
        ));
        overflow_latest.insert("SmartDashboard/Pose".into(), (NtValue::Raw(vec![1]), 10));
        overflow_latest.insert("SmartDashboard/Keep".into(), (NtValue::Boolean(true), 10));
        buf_values.push(("SmartDashboard/Pose".into(), NtValue::Raw(vec![2]), 20));
        buf_values.push(("SmartDashboard/Keep".into(), NtValue::Boolean(true), 20));

        // Omitting structSchema leaves topic_sig and buffered values intact and emits None.
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Pose","update":{"persistent":true}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                struct_schema: None,
                persistent: Some(true),
                ..
            })
        ));
        assert!(overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Pose"));

        // Deleting structSchema via JSON null clears topic_sig, purges buffers, and emits Some(None).
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Pose","update":{"structSchema":null}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                struct_schema: Some(None),
                ..
            }) if name == "SmartDashboard/Pose"
        ));
        assert_eq!(
            topic_sig.get("SmartDashboard/Pose"),
            Some(&TopicSig {
                type_str: "struct:Pose2d".to_string(),
                struct_schema: None,
                ..TopicSig::default()
            })
        );
        assert!(!overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .all(|(n, _, _)| n != "SmartDashboard/Pose"));
        assert!(overflow_latest.contains_key("SmartDashboard/Keep"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Keep"));

        // Repeating null deletion when already None does not purge new buffered values.
        overflow_latest.insert("SmartDashboard/Pose".into(), (NtValue::Raw(vec![3]), 30));
        buf_values.push(("SmartDashboard/Pose".into(), NtValue::Raw(vec![4]), 40));
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Pose","update":{"structSchema":null}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                struct_schema: Some(None),
                ..
            })
        ));
        assert!(overflow_latest.contains_key("SmartDashboard/Pose"));
        assert!(buf_values
            .iter()
            .any(|(n, _, _)| n == "SmartDashboard/Pose"));

        // Null deletion for an unannounced topic emits Some(None) without creating topic_sig or purging.
        overflow_latest.insert("SmartDashboard/Unknown".into(), (NtValue::Raw(vec![5]), 50));
        handle_text(
            r#"[{"method":"properties","params":{"name":"/SmartDashboard/Unknown","update":{"structSchema":null}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                struct_schema: Some(None),
                ..
            }) if name == "SmartDashboard/Unknown"
        ));
        assert!(!topic_sig.contains_key("SmartDashboard/Unknown"));
        assert!(overflow_latest.contains_key("SmartDashboard/Unknown"));

        // Re-announce omitting structSchema emits Some(None) and purges buffers if previously Some(_).
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Reann","id":2,"type":"struct:Pose2d","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                struct_schema: None,
                ..
            })
        ));
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Reann","id":2,"type":"struct:Pose2d","properties":{"structSchema":"double x;"}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                struct_schema: Some(Some(ref s)),
                ..
            }) if s == "double x;"
        ));
        overflow_latest.insert("SmartDashboard/Reann".into(), (NtValue::Raw(vec![6]), 60));
        buf_values.push(("SmartDashboard/Reann".into(), NtValue::Raw(vec![7]), 70));
        handle_text(
            r#"[{"method":"announce","params":{"name":"/SmartDashboard/Reann","id":2,"type":"struct:Pose2d","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                struct_schema: Some(None),
                ..
            }) if name == "SmartDashboard/Reann"
        ));
        assert_eq!(
            topic_sig.get("SmartDashboard/Reann"),
            Some(&TopicSig {
                type_str: "struct:Pose2d".to_string(),
                struct_schema: None,
                ..TopicSig::default()
            })
        );
        assert!(!overflow_latest.contains_key("SmartDashboard/Reann"));
        assert!(buf_values
            .iter()
            .all(|(n, _, _)| n != "SmartDashboard/Reann"));
    }

    #[test]
    fn to_msgpack_packs_pose3d_pose2d_array_and_wpilib_swerve() {
        let (ty, dt, mv) = to_msgpack(&NtValue::Pose3d {
            x: 1.0,
            y: 2.0,
            z: 3.0,
            qw: 1.0,
            qx: 0.0,
            qy: 0.0,
            qz: 0.0,
        });
        assert_eq!(ty, "struct:Pose3d");
        assert_eq!(dt, DT_BINARY);
        assert_eq!(mv.as_slice().map(|b| b.len()), Some(56));

        let (ty, dt, mv) = to_msgpack(&NtValue::Pose2dArray(vec![(1.0, 2.0, 0.5)]));
        assert_eq!(ty, "struct:Pose2d[]");
        assert_eq!(dt, DT_BINARY);
        assert_eq!(mv.as_slice().map(|b| b.len()), Some(24));

        let (ty, dt, mv) = to_msgpack(&NtValue::SwerveModuleStates(vec![
            riont_store::pose::SwerveModuleState {
                speed_mps: 3.5,
                angle_rad: 0.75,
            },
        ]));
        assert_eq!(ty, "struct:SwerveModuleState[]");
        assert_eq!(dt, DT_BINARY);
        let bytes = mv.as_slice().expect("binary payload");
        assert_eq!(bytes.len(), 16);
        assert_eq!(f64::from_le_bytes(bytes[0..8].try_into().unwrap()), 3.5);
        assert_eq!(f64::from_le_bytes(bytes[8..16].try_into().unwrap()), 0.75);
    }

    #[test]
    fn normalize_target_port_handles_ipv4_hosts_and_ipv6() {
        assert_eq!(normalize_target_port("10.12.34.2"), "10.12.34.2:5810");
        assert_eq!(normalize_target_port("127.0.0.1:1234"), "127.0.0.1:1234");
        assert_eq!(
            normalize_target_port("  roborio-1234-frc.local  "),
            "roborio-1234-frc.local:5810"
        );
        assert_eq!(normalize_target_port("::1"), "[::1]:5810");
        assert_eq!(normalize_target_port("  ::1  "), "[::1]:5810");
        assert_eq!(normalize_target_port("[::1]:5810"), "[::1]:5810");
        assert_eq!(normalize_target_port("[::1]:9999"), "[::1]:9999");
        assert_eq!(normalize_target_port("[::1]"), "[::1]:5810");
        assert_eq!(normalize_target_port("  [::1]  "), "[::1]:5810");
    }

    #[test]
    fn normalize_subscribe_prefixes_deduplicates_and_collapses_root() {
        assert_eq!(normalize_subscribe_prefixes(&[]), vec![""]);
        assert_eq!(normalize_subscribe_prefixes(&["".into()]), vec![""]);
        assert_eq!(normalize_subscribe_prefixes(&["/".into()]), vec![""]);
        assert_eq!(normalize_subscribe_prefixes(&["//".into()]), vec![""]);
        assert_eq!(normalize_subscribe_prefixes(&["  /  ".into()]), vec![""]);
        assert_eq!(
            normalize_subscribe_prefixes(&[
                "SmartDashboard/kP".into(),
                "/SmartDashboard/kP".into(),
                "Drive/".into(),
            ]),
            vec!["/SmartDashboard/kP", "/Drive/"]
        );
        assert_eq!(
            normalize_subscribe_prefixes(&["SmartDashboard/kP".into(), "/".into()]),
            vec![""]
        );
    }

    #[test]
    fn sanitize_client_name_filters_and_falls_back() {
        assert_eq!(sanitize_client_name("riont-cli_1.2"), "riont-cli_1.2");
        assert_eq!(sanitize_client_name("ri ont/cli?x=1"), "riontclix1");
        assert_eq!(sanitize_client_name("   ///   "), "riont");
        assert_eq!(sanitize_client_name("."), "riont");
        assert_eq!(sanitize_client_name(".."), "riont");
        assert_eq!(sanitize_client_name("../"), "riont");
        assert_eq!(sanitize_client_name(""), "riont");
    }

    #[tokio::test]
    async fn run_session_once_uses_custom_url_subscribe_options_and_sends_close() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let captured_path = Arc::new(Mutex::new(None::<String>));
        let path_slot = captured_path.clone();
        let (sub_tx, sub_rx) = tokio::sync::oneshot::channel::<serde_json::Value>();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            // tungstenite's accept_hdr_async callback requires returning its Response error type.
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                move |req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                      mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    *path_slot.lock().unwrap() = Some(req.uri().path().to_string());
                    resp.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        HeaderValue::from_static(NT_SUBPROTOCOL_V41),
                    );
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let (mut sink, mut rx) = ws.split();
            let mut sub_tx = Some(sub_tx);
            let mut saw_close = false;
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    WsMessage::Text(t) => {
                        if let Some(tx) = sub_tx.take() {
                            let val: serde_json::Value = serde_json::from_str(&t).unwrap();
                            let _ = tx.send(val);
                        }
                    }
                    WsMessage::Ping(p) => {
                        let _ = sink.send(WsMessage::Pong(p)).await;
                    }
                    WsMessage::Close(_) => {
                        saw_close = true;
                        break;
                    }
                    _ => {}
                }
            }
            saw_close
        });

        let (utx, mut urx) = channel();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let opts = SessionOptions {
            client_name: "riont-cli-test".into(),
            connect_timeout: Duration::from_secs(2),
            subscribe_prefixes: vec!["SmartDashboard/kP".into(), "/SmartDashboard/kP".into()],
            topics_only: true,
            all_values: false,
            periodic_s: 0.1,
            flush_interval: Duration::ZERO,
            allow_debug_log: false,
        };
        let client = tokio::spawn(run_session_once(addr.to_string(), opts, utx, shutdown_rx));

        let sub = tokio::time::timeout(Duration::from_secs(3), sub_rx)
            .await
            .unwrap()
            .unwrap();
        let mut saw_connected = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !saw_connected {
            if let Ok(Some(NtUpdate::Connected { .. })) =
                tokio::time::timeout(Duration::from_millis(200), urx.recv()).await
            {
                saw_connected = true;
            }
        }
        assert!(saw_connected, "expected Connected update");

        shutdown_tx.send(()).unwrap();
        let res = tokio::time::timeout(Duration::from_secs(3), client)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(res, Ok("shutdown".into()));

        let saw_close = tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(saw_close, "expected WebSocket Close frame on shutdown");
        assert_eq!(
            captured_path.lock().unwrap().as_deref(),
            Some("/nt/riont-cli-test")
        );
        let params = &sub[0]["params"];
        assert_eq!(sub[0]["method"], "subscribe");
        assert_eq!(params["topics"], json!(["/SmartDashboard/kP"]));
        assert_eq!(params["subuid"], 1);
        assert_eq!(params["options"]["prefix"], true);
        assert_eq!(params["options"]["topicsonly"], true);
        assert_eq!(params["options"]["all"], false);
        assert_eq!(params["options"]["periodic"], 0.1);
    }

    #[tokio::test]
    async fn run_session_once_flushes_buffered_values_on_shutdown() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (stream, _) = listener.accept().await.unwrap();
            // tungstenite's accept_hdr_async callback requires returning its Response error type.
            #[allow(clippy::result_large_err)]
            let ws = tokio_tungstenite::accept_hdr_async(
                stream,
                |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                 mut resp: tokio_tungstenite::tungstenite::handshake::server::Response| {
                    resp.headers_mut().insert(
                        "Sec-WebSocket-Protocol",
                        HeaderValue::from_static(NT_SUBPROTOCOL_V41),
                    );
                    Ok(resp)
                },
            )
            .await
            .unwrap();
            let (mut sink, mut rx) = ws.split();
            let mut sent_data = false;
            let mut saw_close = false;
            while let Some(Ok(msg)) = rx.next().await {
                match msg {
                    WsMessage::Text(_) if !sent_data => {
                        sent_data = true;
                        let announce = json!([{
                            "method": "announce",
                            "params": {
                                "name": "/SmartDashboard/kP",
                                "id": 7,
                                "type": "double",
                                "properties": {}
                            }
                        }]);
                        sink.send(WsMessage::Text(announce.to_string()))
                            .await
                            .unwrap();
                        let mut buf = Vec::new();
                        let val = Mv::Array(vec![
                            Mv::Integer(7.into()),
                            Mv::Integer(1000.into()),
                            Mv::Integer(DT_DOUBLE.into()),
                            Mv::F64(0.42),
                        ]);
                        write_value(&mut buf, &val).unwrap();
                        sink.send(WsMessage::Binary(buf)).await.unwrap();
                        let sentinel = json!([{
                            "method": "announce",
                            "params": {
                                "name": "/SmartDashboard/Sentinel",
                                "id": 8,
                                "type": "double",
                                "properties": {}
                            }
                        }]);
                        sink.send(WsMessage::Text(sentinel.to_string()))
                            .await
                            .unwrap();
                    }
                    WsMessage::Ping(p) => {
                        let _ = sink.send(WsMessage::Pong(p)).await;
                    }
                    WsMessage::Close(_) => {
                        saw_close = true;
                        break;
                    }
                    _ => {}
                }
            }
            saw_close
        });

        let (utx, mut urx) = channel();
        let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let opts = SessionOptions {
            client_name: "riont-cli-test".into(),
            connect_timeout: Duration::from_secs(2),
            subscribe_prefixes: vec!["SmartDashboard/kP".into()],
            topics_only: false,
            all_values: true,
            periodic_s: 0.02,
            flush_interval: Duration::from_secs(10),
            allow_debug_log: false,
        };
        let client = tokio::spawn(run_session_once(addr.to_string(), opts, utx, shutdown_rx));

        let mut saw_sentinel = false;
        let mut saw_val_before_shutdown = false;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
        while tokio::time::Instant::now() < deadline && !saw_sentinel {
            if let Ok(Some(upd)) =
                tokio::time::timeout(Duration::from_millis(200), urx.recv()).await
            {
                match upd {
                    NtUpdate::Values(_) => saw_val_before_shutdown = true,
                    NtUpdate::TopicMeta { ref name, .. } if name == "SmartDashboard/Sentinel" => {
                        saw_sentinel = true;
                    }
                    _ => {}
                }
            }
        }
        assert!(saw_sentinel, "expected sentinel TopicMeta");
        assert!(
            !saw_val_before_shutdown,
            "10s flush interval should not have flushed value before shutdown"
        );

        shutdown_tx.send(()).unwrap();
        let res = tokio::time::timeout(Duration::from_secs(3), client)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(res, Ok("shutdown".into()));

        let mut saw_flushed_val = false;
        while let Ok(upd) = urx.try_recv() {
            if let NtUpdate::Values(batch) = upd {
                if batch.iter().any(|(n, v, ts)| {
                    n == "SmartDashboard/kP" && *v == NtValue::Double(0.42) && *ts == 1000
                }) {
                    saw_flushed_val = true;
                }
            }
        }
        assert!(
            saw_flushed_val,
            "expected buffered value to flush on shutdown"
        );

        let saw_close = tokio::time::timeout(Duration::from_secs(3), server)
            .await
            .unwrap()
            .unwrap();
        assert!(saw_close, "expected WebSocket Close frame on shutdown");
    }

    #[tokio::test]
    async fn run_session_once_returns_refused_without_backoff() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);

        let (utx, _urx) = channel();
        let (_shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let opts = SessionOptions {
            connect_timeout: Duration::from_secs(5),
            allow_debug_log: false,
            ..SessionOptions::default()
        };
        let started = Instant::now();
        let err = run_session_once(addr.to_string(), opts, utx, shutdown_rx)
            .await
            .expect_err("closed port must fail");
        let elapsed = started.elapsed();
        assert_eq!(err.category, "refused", "got {err:?}");
        assert!(!err.detail.is_empty());
        assert!(!err.raw.is_empty());
        #[cfg(not(windows))]
        assert!(
            elapsed < Duration::from_secs(1),
            "refused connection waited too long: {elapsed:?}"
        );
        #[cfg(windows)]
        assert!(
            elapsed < Duration::from_secs(4),
            "refused connection waited too long: {elapsed:?}"
        );
    }

    #[tokio::test]
    async fn run_session_once_returns_timeout_near_connect_timeout() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            if let Ok((_stream, _)) = listener.accept().await {
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });

        let (utx, _urx) = channel();
        let (_shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel();
        let timeout = Duration::from_millis(200);
        let opts = SessionOptions {
            connect_timeout: timeout,
            allow_debug_log: false,
            ..SessionOptions::default()
        };
        let started = Instant::now();
        let err = run_session_once(addr.to_string(), opts, utx, shutdown_rx)
            .await
            .expect_err("stalled handshake must time out");
        let elapsed = started.elapsed();
        server.abort();
        assert_eq!(err.category, "timeout", "got {err:?}");
        assert_eq!(err.raw, "connect timeout");
        assert!(
            elapsed >= Duration::from_millis(150) && elapsed < Duration::from_secs(2),
            "unexpected timeout duration: {elapsed:?}"
        );
    }

    #[test]
    fn split_target_host_port_handles_ipv4_hosts_ipv6_and_invalid_ports() {
        assert_eq!(split_target_host_port("127.0.0.1"), ("127.0.0.1", None));
        assert_eq!(
            split_target_host_port("172.27.0.1:6810"),
            ("172.27.0.1", Some(6810))
        );
        assert_eq!(
            split_target_host_port("  robot.local  "),
            ("robot.local", None)
        );
        assert_eq!(split_target_host_port("[::1]:5810"), ("::1", Some(5810)));
        assert_eq!(split_target_host_port("[::1]"), ("::1", None));
        assert_eq!(split_target_host_port("::1"), ("::1", None));
        assert_eq!(split_target_host_port("fe80::1"), ("fe80::1", None));
        assert_eq!(split_target_host_port("172.27.0.1:"), ("172.27.0.1", None));
        assert_eq!(
            split_target_host_port("172.27.0.1:abc"),
            ("172.27.0.1", None)
        );
        assert_eq!(
            split_target_host_port("172.27.0.1:99999"),
            ("172.27.0.1", None)
        );
        assert_eq!(split_target_host_port("[::1]:"), ("::1", None));
        assert_eq!(split_target_host_port("[::1]:bad"), ("::1", None));
        assert_eq!(split_target_host_port("[::1"), ("[::1", None));
        assert_eq!(split_target_host_port("172.27.0.1:0"), ("172.27.0.1", None));
        assert_eq!(
            split_target_host_port("172.27.0.1:+5810"),
            ("172.27.0.1", None)
        );
        assert_eq!(split_target_host_port("[::1]:0"), ("::1", None));
        assert_eq!(split_target_host_port("[::1]:+5810"), ("::1", None));
        assert_eq!(split_target_host_port("[::1]foo"), ("[::1]foo", None));
    }

    #[test]
    fn announce_and_properties_parse_mutable_robust_and_null_deletions() {
        let (tx, mut rx) = channel();
        let mut topic_by_id = HashMap::new();
        let mut topic_sig = HashMap::new();
        let mut overflow_latest = HashMap::new();
        let mut buf_values = Vec::new();
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Flag","id":1,"type":"boolean","properties":{"persistent":true,"retained":true,"mutable":false,"robust":true}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                persistent: Some(true),
                retained: Some(true),
                mutable: Some(Some(false)),
                robust: Some(Some(true)),
                ..
            }) if name == "System/Flag"
        ));

        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Plain","id":2,"type":"double","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                ..
            }) if name == "System/Plain"
        ));

        handle_text(
            r#"[{"method":"properties","params":{"name":"/System/Flag","update":{"mutable":true,"robust":false}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                persistent: None,
                retained: None,
                mutable: Some(Some(true)),
                robust: Some(Some(false)),
                ..
            })
        ));

        handle_text(
            r#"[{"method":"properties","params":{"name":"/System/Flag","update":{"persistent":null,"retained":null,"mutable":null,"robust":null}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                persistent: Some(false),
                retained: Some(false),
                mutable: Some(None),
                robust: Some(None),
                ..
            })
        ));

        handle_text(
            r#"[{"method":"properties","params":{"name":"/System/Flag","update":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                ..
            })
        ));

        // Re-announce omitting mutable/robust after an initial announce that set them clears stale flags.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":3,"type":"boolean","properties":{"mutable":false,"robust":true}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                mutable: Some(Some(false)),
                robust: Some(Some(true)),
                ..
            }) if name == "System/Swap"
        ));

        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":3,"type":"boolean","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                mutable: Some(None),
                robust: Some(None),
                ..
            }) if name == "System/Swap"
        ));

        // Repeating an announce that omits them once cleared emits None.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":3,"type":"boolean","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                mutable: None,
                robust: None,
                ..
            }) if name == "System/Swap"
        ));

        // Properties delta setting flags followed by announce with explicit null clears them too.
        handle_text(
            r#"[{"method":"properties","params":{"name":"/System/Swap","update":{"mutable":true,"robust":false}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                mutable: Some(Some(true)),
                robust: Some(Some(false)),
                ..
            })
        ));
        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":3,"type":"boolean","properties":{"mutable":null,"robust":null}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                mutable: Some(None),
                robust: Some(None),
                ..
            })
        ));

        // Unannounce clears tracked flags so a later announce omitting them emits None.
        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":3,"type":"boolean","properties":{"mutable":true,"robust":true}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        let _ = rx.try_recv();
        handle_text(
            r#"[{"method":"unannounce","params":{"name":"/System/Swap","id":3}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        let _ = rx.try_recv();
        handle_text(
            r#"[{"method":"announce","params":{"name":"/System/Swap","id":4,"type":"boolean","properties":{}}}]"#,
            &mut topic_by_id,
            &mut topic_sig,
            &mut overflow_latest,
            &mut buf_values,
            &tx,
            &mut log,
        )
        .unwrap();
        assert!(matches!(
            rx.try_recv(),
            Ok(NtUpdate::TopicMeta {
                ref name,
                mutable: None,
                robust: None,
                ..
            }) if name == "System/Swap"
        ));
    }

    #[derive(Default)]
    struct CaptureSink(Vec<WsMessage>);

    impl futures_util::Sink<WsMessage> for CaptureSink {
        type Error = std::convert::Infallible;

        fn poll_ready(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn start_send(self: std::pin::Pin<&mut Self>, item: WsMessage) -> Result<(), Self::Error> {
            self.get_mut().0.push(item);
            Ok(())
        }

        fn poll_flush(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }

        fn poll_close(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
    }

    #[tokio::test]
    async fn send_publish_emits_retained_property_and_reallocates_pubuid_on_change() {
        let mut sink = CaptureSink::default();
        let mut published = HashMap::new();
        let mut pending = Vec::new();
        let mut next_uid = 1u64;
        let (tx, _rx) = channel();
        let gen = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let mut log = DebugLog {
            writer: None,
            verbose: false,
        };

        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Flag".into(),
            NtValue::Boolean(true),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(next_uid, 2);
        let first_text = sink
            .0
            .iter()
            .find_map(|m| match m {
                WsMessage::Text(t) => Some(t.as_str()),
                _ => None,
            })
            .expect("first publish declare");
        let first_json: serde_json::Value = serde_json::from_str(first_text).unwrap();
        assert_eq!(first_json[0]["params"]["pubuid"], 1);
        assert_eq!(first_json[0]["params"]["properties"], json!({}));

        sink.0.clear();
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Flag".into(),
            NtValue::Boolean(false),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(next_uid, 2, "same retained flag must reuse pubuid");
        assert!(
            sink.0.iter().all(|m| !matches!(m, WsMessage::Text(_))),
            "same retained flag must skip redeclare"
        );

        sink.0.clear();
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Flag".into(),
            NtValue::Boolean(true),
            true,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(next_uid, 3, "switching retained must allocate new pubuid");
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].pubuid, 2);
        let texts: Vec<serde_json::Value> = sink
            .0
            .iter()
            .filter_map(|m| match m {
                WsMessage::Text(t) => Some(serde_json::from_str(t).unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(texts.len(), 2, "expected unpublish then publish: {texts:?}");
        assert_eq!(texts[0][0]["method"], "unpublish");
        assert_eq!(texts[0][0]["params"]["pubuid"], 1);
        assert_eq!(texts[1][0]["method"], "publish");
        assert_eq!(texts[1][0]["params"]["pubuid"], 2);
        assert_eq!(
            texts[1][0]["params"]["properties"],
            json!({"retained": true})
        );

        sink.0.clear();
        send_publish(
            &mut sink,
            &mut published,
            &mut pending,
            &mut next_uid,
            "127.0.0.1:1",
            &gen,
            0,
            &tx,
            &mut log,
            "SmartDashboard/Flag".into(),
            NtValue::Boolean(false),
            false,
            true,
            0.0,
        )
        .await
        .unwrap();
        assert_eq!(
            next_uid, 4,
            "switching retained true->false must allocate new pubuid"
        );
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].pubuid, 3);
        let flip_back: Vec<serde_json::Value> = sink
            .0
            .iter()
            .filter_map(|m| match m {
                WsMessage::Text(t) => Some(serde_json::from_str(t).unwrap()),
                _ => None,
            })
            .collect();
        assert_eq!(
            flip_back.len(),
            2,
            "expected unpublish then publish: {flip_back:?}"
        );
        assert_eq!(flip_back[0][0]["method"], "unpublish");
        assert_eq!(flip_back[0][0]["params"]["pubuid"], 2);
        assert_eq!(flip_back[1][0]["method"], "publish");
        assert_eq!(flip_back[1][0]["params"]["pubuid"], 3);
        assert_eq!(flip_back[1][0]["params"]["properties"], json!({}));
    }
}
