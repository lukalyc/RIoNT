//! Headless CLI session plumbing: target resolution, duration parsing,
//! structured errors, FRC disconnect hints, Store updates, and quiescence-based
//! snapshot collection over `riont_nt4::run_session_once`.

use riont_nt4::{NtUpdate, SessionError, SessionOptions};
use riont_store::store::{NtValue, Store};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const EXIT_OK: i32 = 0;
pub const EXIT_USAGE: i32 = 2;
pub const EXIT_CONNECT: i32 = 3;
pub const EXIT_NOT_FOUND: i32 = 4;

const DEFAULT_TARGET: &str = "172.22.11.2";
const SCHEMA_GRACE_CAP: Duration = Duration::from_millis(120);
const SHUTDOWN_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
const BARE_DURATION_ERR: &str = "duration must include a unit (e.g. 250ms, 3s, 1m)";

/// Structured error returned by headless CLI commands.
#[derive(Debug, Clone)]
pub struct CliError {
    pub exit_code: i32,
    pub code: &'static str,
    pub target: Option<String>,
    pub target_source: Option<&'static str>,
    pub message: String,
    pub hint: Option<String>,
}

impl CliError {
    pub fn usage(msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_USAGE,
            code: "usage",
            target: None,
            target_source: None,
            message: msg.into(),
            hint: None,
        }
    }

    pub fn connect(
        target: &ResolvedTarget,
        err: SessionError,
        hint: impl Into<Option<String>>,
    ) -> Self {
        Self {
            exit_code: EXIT_CONNECT,
            code: err.category,
            target: Some(target.address.clone()),
            target_source: Some(target.source),
            message: err.detail,
            hint: hint.into(),
        }
    }

    pub fn not_found(target: &ResolvedTarget, msg: impl Into<String>) -> Self {
        Self {
            exit_code: EXIT_NOT_FOUND,
            code: "not_found",
            target: Some(target.address.clone()),
            target_source: Some(target.source),
            message: msg.into(),
            hint: None,
        }
    }
}

impl std::fmt::Display for CliError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

impl std::error::Error for CliError {}

/// Parse a duration string requiring an explicit `ms`, `s`, or `m` suffix.
pub fn parse_duration_arg(s: &str) -> Result<Duration, String> {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return Err(BARE_DURATION_ERR.to_string());
    }

    // Check "ms" before "s" and "m" so millisecond values are not split as "s".
    if let Some(num) = trimmed.strip_suffix("ms") {
        if num.is_empty() || num.starts_with('-') || num.starts_with('+') {
            return Err(format!("invalid millisecond duration: {trimmed}"));
        }
        let ms = num
            .parse::<u64>()
            .map_err(|_| format!("invalid millisecond duration: {trimmed}"))?;
        return Ok(Duration::from_millis(ms));
    }

    let (num, multiplier) = if let Some(num) = trimmed.strip_suffix('s') {
        (num, 1.0_f64)
    } else if let Some(num) = trimmed.strip_suffix('m') {
        (num, 60.0_f64)
    } else if trimmed.parse::<f64>().is_ok() {
        return Err(BARE_DURATION_ERR.to_string());
    } else {
        return Err(format!(
            "invalid duration unit in {trimmed:?}; expected ms, s, or m (e.g. 250ms, 3s, 1m)"
        ));
    };

    if num.is_empty() || num.starts_with('-') || num.starts_with('+') {
        return Err(format!("invalid duration: {trimmed}"));
    }
    let val = num
        .parse::<f64>()
        .map_err(|_| format!("invalid duration: {trimmed}"))?;
    if !val.is_finite() || val < 0.0 {
        return Err(format!(
            "duration must be finite and non-negative: {trimmed}"
        ));
    }
    let secs = val * multiplier;
    if !secs.is_finite() {
        return Err(format!("duration overflow: {trimmed}"));
    }
    let dur =
        Duration::try_from_secs_f64(secs).map_err(|_| format!("duration overflow: {trimmed}"))?;
    if val > 0.0 && dur.is_zero() {
        return Err(format!(
            "duration rounds to zero (sub-nanosecond): {trimmed}"
        ));
    }
    Ok(dur)
}

/// Normalized NT4 `host:port` target together with where it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedTarget {
    pub address: String,
    pub source: &'static str,
}

/// Resolve a CLI target with precedence `flag` > `env` > `config` > default USB roboRIO.
pub fn resolve_cli_target(
    flag: Option<&str>,
    env_val: Option<&str>,
    config_last: Option<&str>,
) -> ResolvedTarget {
    for (candidate, source) in [(flag, "flag"), (env_val, "env"), (config_last, "config")] {
        if let Some(raw) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            return ResolvedTarget {
                address: crate::app::resolve_target(raw),
                source,
            };
        }
    }
    ResolvedTarget {
        address: crate::app::resolve_target(DEFAULT_TARGET),
        source: "default",
    }
}

/// Load the CLI target strictly read-only (never persists config or spawns `ConfigSaver`).
pub fn load_target_readonly(flag: Option<&str>) -> ResolvedTarget {
    let env_val = std::env::var("RIONT_TARGET").ok();
    let config_last = crate::config::Config::load().0.last_target;
    resolve_cli_target(flag, env_val.as_deref(), config_last.as_deref())
}

/// Actionable FRC hint for a failed or dropped NT4 connection.
pub fn disconnect_hint(category: &str, target: &str, target_source: &str) -> String {
    let (raw_host, port) = riont_nt4::split_target_host_port(target);
    let host_lower = raw_host.to_ascii_lowercase();
    let host = host_lower.strip_suffix('.').unwrap_or(&host_lower);

    let os_usb_ip = if cfg!(target_os = "windows") {
        "172.26.0.1"
    } else {
        "172.27.0.1"
    };

    if port == Some(6810) && category == "refused" {
        return "port 6810 is Systemcore's System Server (unavailable on roboRIO or standard sim) — try port 5810 for robot code".to_string();
    }
    if port == Some(6810) && category == "timeout" {
        return "timed out on port 6810 (Systemcore System Server, unavailable on roboRIO or standard sim) — verify Systemcore connectivity or try port 5810 for robot code".to_string();
    }

    let is_loopback = crate::app::is_loopback_host(host);
    if is_loopback && category == "refused" {
        return "start WPILib simulation (./gradlew simulateJava) or verify roboRIO/Systemcore NT4 server on port 5810".to_string();
    }
    let is_connect_err = matches!(category, "timeout" | "unreachable" | "refused");
    if target_source == "config" && is_connect_err {
        return format!(
            "target came from saved config.json last_target — pass --target 127.0.0.1 for sim, --target 172.22.11.2 (roboRIO USB) or --target {os_usb_ip} (Systemcore USB), --target robot.local, or --target <team> for radio"
        );
    }
    if host == "172.26.0.1" && !cfg!(target_os = "windows") && is_connect_err {
        return "172.26.0.1 is Systemcore's Windows USB IP — on Linux/macOS try --target 172.27.0.1 or --target robot.local".to_string();
    }
    if host == "172.27.0.1" && cfg!(target_os = "windows") && is_connect_err {
        return "172.27.0.1 is Systemcore's Linux/macOS USB IP — on Windows try --target 172.26.0.1 or --target robot.local".to_string();
    }
    if host == os_usb_ip && is_connect_err {
        return "check USB-C LINK cable and Systemcore power, or try --target robot.local or --target 127.0.0.1 for sim".to_string();
    }
    if host == "172.30.0.1" && is_connect_err {
        return format!(
            "check connection to Systemcore Wi-Fi AP (SYSTEMCORE-*, auto-disabled on FMS), or try --target {os_usb_ip} (USB) or --target robot.local"
        );
    }
    if host == "robot.local" && is_connect_err {
        return format!(
            "check mDNS resolution for robot.local, or pass direct IP (--target {os_usb_ip} USB, --target 172.30.0.1 Wi-Fi, or --target <team>)"
        );
    }
    if host.starts_with("10.") && matches!(category, "timeout" | "unreachable") {
        return format!(
            "check robot radio / DS network connection, or pass --target 172.22.11.2 (roboRIO USB), --target {os_usb_ip} (Systemcore USB), --target robot.local, or --target 127.0.0.1 (sim)"
        );
    }
    if host == DEFAULT_TARGET && is_connect_err {
        return "check USB tether cable and roboRIO power, or pass --target robot.local (Systemcore) or --target 127.0.0.1 for sim".to_string();
    }
    "verify robot/simulation NT4 server is running, or adjust --target and --timeout".to_string()
}

/// Generate a unique NT4 client identity for headless CLI connections.
pub fn next_cli_client_name() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(1);
    format!(
        "riont-cli-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed)
    )
}

/// Apply an `NtUpdate` to a `Store` using canonical slashless keys.
///
/// Returns `true` only on topology, metadata, schema, or first-value changes;
/// steady-state repeat value ticks return `false` so quiescence timers settle.
pub fn apply_store_update(store: &mut Store, update: NtUpdate, now: Instant) -> bool {
    match update {
        NtUpdate::TopicMeta {
            name,
            id,
            data_type,
            persistent,
            retained,
            mutable,
            robust,
            type_str,
            struct_schema,
        } => {
            let key = name.strip_prefix('/').unwrap_or(&name);
            let mut changed = !store.topics.contains_key(key);
            let t = store.ensure(key);
            if id != u64::MAX {
                t.id = id;
            }
            if let Some(dt) = data_type {
                if t.data_type != dt {
                    changed = true;
                }
                t.data_type = dt;
            }
            if let Some(p) = persistent {
                if t.persistent != p {
                    changed = true;
                }
                t.persistent = p;
            }
            if let Some(r) = retained {
                if t.retained != r {
                    changed = true;
                }
                t.retained = r;
            }
            if let Some(ts) = type_str {
                if t.type_str.as_deref() != Some(ts.as_str()) {
                    changed = true;
                }
                t.set_type_str(Some(ts));
            }
            match struct_schema {
                Some(Some(schema)) => {
                    if t.struct_schema.as_deref() != Some(schema.as_str()) {
                        changed = true;
                    }
                    t.set_struct_schema(schema);
                }
                Some(None) => {
                    if t.struct_schema.is_some() {
                        changed = true;
                    }
                    t.clear_struct_schema();
                }
                None => {}
            }
            changed |= store.set_topic_tunable_flags(key, mutable, robust);
            changed
        }
        NtUpdate::Values(batch) => {
            let before_gen = store.topology_gen;
            let mut first_value = false;
            for (name, v, ts) in batch {
                let key = name.strip_prefix('/').unwrap_or(&name);
                let had_none = store.topics.get(key).is_none_or(|t| t.current.is_none());
                let (is_new, _became_pose) = store.apply_value(key, v, ts, now);
                if is_new || had_none {
                    first_value = true;
                }
            }
            first_value || store.topology_gen != before_gen
        }
        NtUpdate::TopicRemoved(name) => {
            let key = name.strip_prefix('/').unwrap_or(&name);
            let existed = store.topics.contains_key(key);
            store.remove_topic(key);
            existed
        }
        NtUpdate::Connecting
        | NtUpdate::Connected { .. }
        | NtUpdate::Disconnected
        | NtUpdate::LinkDiagnostic { .. }
        | NtUpdate::PublishVerified { .. }
        | NtUpdate::ClockOffset(_) => false,
    }
}

/// Captured state from a single read-only headless NT4 session.
#[derive(Debug)]
pub struct Snapshot {
    pub store: Store,
    pub server_info: String,
    pub protocol: String,
    pub elapsed: Duration,
}

/// Map NT4 server info string to protocol label.
pub fn protocol_from_server_info(server_info: &str) -> String {
    if server_info.contains("4.1") {
        "NT4.1".to_string()
    } else {
        "NT4.0".to_string()
    }
}

/// Options controlling one-shot snapshot collection.
#[derive(Debug, Clone)]
pub struct SnapshotOptions<'a> {
    pub timeout: Duration,
    pub settle: Duration,
    pub subscribe_prefixes: Vec<String>,
    pub topics_only: bool,
    pub early_exit_exact: Option<&'a [String]>,
    pub sample_window: Option<Duration>,
}

fn exact_ready_status(store: &Store, exact: &[String]) -> (bool, bool) {
    let mut any_missing_schema = false;
    for raw in exact {
        let key = raw.strip_prefix('/').unwrap_or(raw);
        let Some(td) = store.topics.get(key) else {
            return (false, false);
        };
        let Some(val) = td.current.as_ref() else {
            return (false, false);
        };
        if matches!(val, NtValue::Raw(_)) && td.allows_dynamic_registry_decode() {
            if let Some(struct_name) = td
                .type_str
                .as_deref()
                .and_then(|t| t.strip_prefix("struct:"))
                .map(|s| s.strip_suffix("[]").unwrap_or(s))
            {
                if !struct_name.is_empty() && !store.schemas.contains_key(struct_name) {
                    any_missing_schema = true;
                }
            }
        }
    }
    (true, any_missing_schema)
}

fn next_wake(
    now: tokio::time::Instant,
    deadline: tokio::time::Instant,
    connected: bool,
    sample_deadline: Option<tokio::time::Instant>,
    last_topology_change: Option<tokio::time::Instant>,
    settle: Duration,
    schema_deadline: Option<tokio::time::Instant>,
) -> tokio::time::Instant {
    if !connected {
        return deadline;
    }
    if let Some(sd) = sample_deadline {
        return sd.min(deadline);
    }
    let mut wake = deadline;
    if let Some(last) = last_topology_change {
        let settle_at = last.checked_add(settle).unwrap_or(deadline).min(deadline);
        wake = wake.min(settle_at);
    }
    if let Some(sc) = schema_deadline {
        wake = wake.min(sc.min(deadline));
    }
    // Avoid busy-spinning when a computed deadline is already in the past.
    wake.max(now)
}

/// Connect once to `target`, collect topics/values until settled (or sample window /
/// exact-match exit / timeout), shut down cleanly, and return the captured `Snapshot`.
pub async fn collect_snapshot(
    target: &ResolvedTarget,
    opts: SnapshotOptions<'_>,
) -> Result<Snapshot, CliError> {
    let start = Instant::now();
    let tokio_start = tokio::time::Instant::now();
    let deadline = tokio_start
        .checked_add(opts.timeout)
        .ok_or_else(|| CliError::usage("timeout duration is too large"))?;

    let sample_window = opts.sample_window.filter(|sw| *sw > Duration::ZERO);
    let exact_list = opts.early_exit_exact.filter(|list| !list.is_empty());

    let (tx, mut rx) = riont_nt4::channel();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let mut shutdown_tx = Some(shutdown_tx);

    let session_opts = SessionOptions {
        client_name: next_cli_client_name(),
        connect_timeout: opts.timeout,
        subscribe_prefixes: opts.subscribe_prefixes,
        topics_only: opts.topics_only,
        all_values: false,
        periodic_s: 0.02,
        flush_interval: Duration::from_millis(15),
        allow_debug_log: false,
    };

    let mut session_handle = tokio::spawn(riont_nt4::run_session_once(
        target.address.clone(),
        session_opts,
        tx,
        shutdown_rx,
    ));

    let mut store = Store::new();
    let mut connected = false;
    let mut server_info = String::new();
    let mut last_topology_change: Option<tokio::time::Instant> = None;
    let mut schema_wait_started: Option<tokio::time::Instant> = None;
    let mut sample_deadline: Option<tokio::time::Instant> = None;
    let mut rx_closed = false;
    let mut early_session_err: Option<SessionError> = None;
    let mut session_done = false;
    let schema_grace = opts.settle.min(SCHEMA_GRACE_CAP);

    loop {
        let now = tokio::time::Instant::now();
        if now >= deadline {
            break;
        }

        let schema_deadline = if connected && sample_window.is_none() {
            if let Some(exact) = exact_list {
                let (all_ready, missing_schema) = exact_ready_status(&store, exact);
                if all_ready {
                    if !missing_schema {
                        break;
                    }
                    let started = *schema_wait_started.get_or_insert(now);
                    let sd = started
                        .checked_add(schema_grace)
                        .unwrap_or(deadline)
                        .min(deadline);
                    if now >= sd {
                        break;
                    }
                    Some(sd)
                } else {
                    schema_wait_started = None;
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        if connected {
            if let Some(sd) = sample_deadline {
                if now >= sd {
                    break;
                }
            } else if let Some(last) = last_topology_change {
                let settle_at = last
                    .checked_add(opts.settle)
                    .unwrap_or(deadline)
                    .min(deadline);
                if now >= settle_at {
                    break;
                }
            }
        }

        let wake_at = next_wake(
            now,
            deadline,
            connected,
            sample_deadline,
            last_topology_change,
            opts.settle,
            schema_deadline,
        );

        tokio::select! {
            join_res = &mut session_handle, if !session_done => {
                session_done = true;
                match join_res {
                    Ok(Err(se)) => {
                        early_session_err = Some(se);
                        break;
                    }
                    Ok(Ok(reason)) => {
                        // We did not send shutdown yet, so an early Ok exit is unexpected.
                        let (category, detail) = riont_nt4::classify_disconnect_reason(&reason);
                        early_session_err = Some(SessionError {
                            category,
                            detail,
                            raw: reason,
                        });
                        break;
                    }
                    Err(join_err) => {
                        early_session_err = Some(SessionError {
                            category: "disconnected",
                            detail: format!("session task failed: {join_err}"),
                            raw: join_err.to_string(),
                        });
                        break;
                    }
                }
            }
            maybe_upd = rx.recv(), if !rx_closed => {
                match maybe_upd {
                    Some(NtUpdate::Connected { server_info: info }) => {
                        let arrival = tokio::time::Instant::now();
                        connected = true;
                        server_info = info;
                        last_topology_change = Some(arrival);
                        if let Some(sw) = sample_window {
                            sample_deadline = Some(
                                arrival.checked_add(sw).unwrap_or(deadline).min(deadline),
                            );
                        }
                    }
                    Some(upd) => {
                        let changed = apply_store_update(&mut store, upd, Instant::now());
                        if changed && connected {
                            last_topology_change = Some(tokio::time::Instant::now());
                        }
                    }
                    None => {
                        rx_closed = true;
                    }
                }
            }
            _ = tokio::time::sleep_until(wake_at) => {}
        }
    }

    if let Some(se) = early_session_err {
        let hint = disconnect_hint(se.category, &target.address, target.source);
        return Err(CliError::connect(target, se, hint));
    }

    if let Some(tx) = shutdown_tx.take() {
        let _ = tx.send(());
    }

    let mut shutdown_session_err: Option<SessionError> = None;
    if !session_done {
        match tokio::time::timeout(SHUTDOWN_DRAIN_TIMEOUT, &mut session_handle).await {
            Ok(Ok(Err(se))) => {
                shutdown_session_err = Some(se);
            }
            Ok(Ok(Ok(_))) | Ok(Err(_)) => {}
            Err(_) => {
                session_handle.abort();
            }
        }
    }

    // Drain any final value batch flushed by run_session_once during shutdown.
    while let Ok(upd) = rx.try_recv() {
        match upd {
            NtUpdate::Connected { server_info: info } => {
                connected = true;
                server_info = info;
            }
            other => {
                apply_store_update(&mut store, other, Instant::now());
            }
        }
    }

    if !connected {
        let se = shutdown_session_err.unwrap_or_else(|| {
            let (category, detail) = riont_nt4::classify_disconnect_reason("connect timeout");
            SessionError {
                category,
                detail,
                raw: "connect timeout".to_string(),
            }
        });
        let hint = disconnect_hint(se.category, &target.address, target.source);
        return Err(CliError::connect(target, se, hint));
    }

    let protocol = protocol_from_server_info(&server_info);
    Ok(Snapshot {
        store,
        server_info,
        protocol,
        elapsed: start.elapsed(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use riont_store::store::NtType;

    #[test]
    fn parse_duration_valid_units_and_decimals() {
        assert_eq!(
            parse_duration_arg("250ms").unwrap(),
            Duration::from_millis(250)
        );
        assert_eq!(
            parse_duration_arg(" 250ms ").unwrap(),
            Duration::from_millis(250)
        );
        assert_eq!(parse_duration_arg("0ms").unwrap(), Duration::ZERO);
        assert_eq!(parse_duration_arg("3s").unwrap(), Duration::from_secs(3));
        assert_eq!(
            parse_duration_arg("1.5s").unwrap(),
            Duration::from_millis(1500)
        );
        assert_eq!(parse_duration_arg("0s").unwrap(), Duration::ZERO);
        assert_eq!(parse_duration_arg("0.0s").unwrap(), Duration::ZERO);
        assert_eq!(parse_duration_arg("1m").unwrap(), Duration::from_secs(60));
        assert_eq!(parse_duration_arg("0.5m").unwrap(), Duration::from_secs(30));
        assert_eq!(parse_duration_arg("0m").unwrap(), Duration::ZERO);
    }

    #[test]
    fn parse_duration_rejects_invalid_inputs() {
        assert_eq!(
            parse_duration_arg("5000").unwrap_err(),
            "duration must include a unit (e.g. 250ms, 3s, 1m)"
        );
        for bad in [
            "",
            "   ",
            "-1s",
            "-5ms",
            "-0.5m",
            "+5ms",
            "+1s",
            "1e-10s",
            "NaNs",
            "infs",
            "10x",
            "ms",
            "s",
            "m",
            "250.5ms",
            "1e309s",
            "999999999999999999999999ms",
        ] {
            assert!(
                parse_duration_arg(bad).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn resolve_cli_target_precedence_and_team_numbers() {
        assert_eq!(
            resolve_cli_target(Some("254"), Some("127.0.0.1"), Some("10.1.2.2")),
            ResolvedTarget {
                address: "10.2.54.2:5810".to_string(),
                source: "flag",
            }
        );
        assert_eq!(
            resolve_cli_target(Some("  "), Some("127.0.0.1:5815"), Some("10.1.2.2")),
            ResolvedTarget {
                address: "127.0.0.1:5815".to_string(),
                source: "env",
            }
        );
        assert_eq!(
            resolve_cli_target(None, Some(""), Some("1234")),
            ResolvedTarget {
                address: "10.12.34.2:5810".to_string(),
                source: "config",
            }
        );
        assert_eq!(
            resolve_cli_target(Some(""), Some("   "), Some("")),
            ResolvedTarget {
                address: "172.22.11.2:5810".to_string(),
                source: "default",
            }
        );
    }

    #[test]
    fn disconnect_hints_cover_frc_scenarios() {
        for addr in [
            "127.0.0.1:5810",
            "127.0.0.2:5810",
            "localhost:5810",
            "localhost.:5810",
            "[::1]:5810",
            "[::ffff:127.0.0.1]:5810",
            "LOCALHOST:5810",
        ] {
            let h = disconnect_hint("refused", addr, "flag");
            assert!(h.contains("./gradlew simulateJava"), "{addr}: {h}");
            assert!(h.contains("5810"), "{addr}: {h}");
        }
        for cat in ["timeout", "unreachable", "refused"] {
            let h = disconnect_hint(cat, "10.12.34.2:5810", "config");
            assert!(h.contains("config.json"), "{cat}: {h}");
            assert!(h.contains("last_target"), "{cat}: {h}");
            assert!(h.contains("--target 127.0.0.1"), "{cat}: {h}");
            assert!(h.contains("--target 172.22.11.2"), "{cat}: {h}");
            assert!(h.contains("--target <team>"), "{cat}: {h}");
        }
        for cat in ["timeout", "unreachable"] {
            let radio = disconnect_hint(cat, "10.12.34.2:5810", "flag");
            assert!(radio.contains("radio"), "{cat}: {radio}");
            assert!(radio.contains("172.22.11.2"), "{cat}: {radio}");
            assert!(radio.contains("127.0.0.1"), "{cat}: {radio}");
        }

        let usb = disconnect_hint("timeout", "172.22.11.2:5810", "default");
        assert!(usb.contains("USB tether"), "{usb}");
        assert!(usb.contains("roboRIO"), "{usb}");
        assert!(usb.contains("robot.local"), "{usb}");
        assert!(usb.contains("127.0.0.1"), "{usb}");

        let sys_srv = disconnect_hint("refused", "127.0.0.1:6810", "flag");
        assert!(sys_srv.contains("6810"), "{sys_srv}");
        assert!(sys_srv.contains("System Server"), "{sys_srv}");
        assert!(sys_srv.contains("5810"), "{sys_srv}");

        let sys_srv_cfg = disconnect_hint("refused", "10.12.34.2:6810", "config");
        assert!(sys_srv_cfg.contains("6810"), "{sys_srv_cfg}");
        assert!(sys_srv_cfg.contains("System Server"), "{sys_srv_cfg}");

        for addr in ["10.12.34.2:6810", "robot.local:6810"] {
            let sys_srv_timeout = disconnect_hint("timeout", addr, "flag");
            assert!(
                sys_srv_timeout.contains("6810"),
                "{addr}: {sys_srv_timeout}"
            );
            assert!(
                sys_srv_timeout.contains("System Server"),
                "{addr}: {sys_srv_timeout}"
            );
            assert!(
                sys_srv_timeout.contains("5810"),
                "{addr}: {sys_srv_timeout}"
            );
        }

        let (wrong_usb, right_usb, expected_os_hint) = if cfg!(target_os = "windows") {
            ("172.27.0.1:5810", "172.26.0.1:5810", "172.26.0.1")
        } else {
            ("172.26.0.1:5810", "172.27.0.1:5810", "172.27.0.1")
        };
        let wrong_usb_hint = disconnect_hint("timeout", wrong_usb, "flag");
        assert!(
            wrong_usb_hint.contains(expected_os_hint),
            "{wrong_usb_hint}"
        );
        assert!(wrong_usb_hint.contains("robot.local"), "{wrong_usb_hint}");

        let right_usb_hint = disconnect_hint("timeout", right_usb, "flag");
        assert!(right_usb_hint.contains("USB-C LINK"), "{right_usb_hint}");
        assert!(right_usb_hint.contains("Systemcore"), "{right_usb_hint}");
        assert!(right_usb_hint.contains("robot.local"), "{right_usb_hint}");
        assert!(right_usb_hint.contains("127.0.0.1"), "{right_usb_hint}");

        let wifi_hint = disconnect_hint("timeout", "172.30.0.1:5810", "flag");
        assert!(wifi_hint.contains("SYSTEMCORE-*"), "{wifi_hint}");
        assert!(wifi_hint.contains("FMS"), "{wifi_hint}");
        assert!(wifi_hint.contains("robot.local"), "{wifi_hint}");

        for cat in ["timeout", "unreachable", "refused"] {
            for host in ["robot.local:5810", "ROBOT.LOCAL.:5810"] {
                let mdns_hint = disconnect_hint(cat, host, "flag");
                assert!(mdns_hint.contains("mDNS"), "{cat} {host}: {mdns_hint}");
                assert!(
                    mdns_hint.contains("172.30.0.1"),
                    "{cat} {host}: {mdns_hint}"
                );
                assert!(mdns_hint.contains("<team>"), "{cat} {host}: {mdns_hint}");
            }
        }

        for addr in [
            "robot.local:5810",
            "172.27.0.1:5810",
            "172.30.0.1:5810",
            "172.22.11.2:5810",
        ] {
            let fallback = disconnect_hint("heartbeat", addr, "flag");
            assert!(fallback.contains("--target"), "{addr}: {fallback}");
            assert!(fallback.contains("--timeout"), "{addr}: {fallback}");
        }
    }

    #[test]
    fn apply_store_update_tracks_topology_and_first_values_only() {
        let mut store = Store::new();
        let now = Instant::now();

        // New TopicMeta with leading slash normalizes key and returns true.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "/SmartDashboard/Speed".into(),
                id: 1,
                data_type: Some(NtType::Double),
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                type_str: Some("double".into()),
                struct_schema: None,
            },
            now,
        ));
        assert!(store.topics.contains_key("SmartDashboard/Speed"));

        // Identical TopicMeta repeat returns false.
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "SmartDashboard/Speed".into(),
                id: 1,
                data_type: Some(NtType::Double),
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                type_str: Some("double".into()),
                struct_schema: None,
            },
            now,
        ));

        // First value for previously announced topic returns true.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::Values(vec![(
                "/SmartDashboard/Speed".into(),
                NtValue::Double(1.0),
                100
            )]),
            now,
        ));

        // Repeat steady-state value returns false.
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::Values(vec![(
                "SmartDashboard/Speed".into(),
                NtValue::Double(2.0),
                200
            )]),
            now,
        ));

        // Brand-new topic arriving directly via Values returns true.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::Values(vec![("Drive/Heading".into(), NtValue::Double(90.0), 210)]),
            now,
        ));

        // type_str and struct_schema changes return true; identical repeats return false.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "Drive/Heading".into(),
                id: 2,
                data_type: Some(NtType::Raw),
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                type_str: Some("struct:Custom".into()),
                struct_schema: Some(Some("double x;".into())),
            },
            now,
        ));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "Drive/Heading".into(),
                id: 2,
                data_type: Some(NtType::Raw),
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                type_str: Some("struct:Custom".into()),
                struct_schema: Some(Some("double x;".into())),
            },
            now,
        ));
        assert!(apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "Drive/Heading".into(),
                id: 2,
                data_type: None,
                persistent: None,
                retained: None,
                mutable: None,
                robust: None,
                type_str: None,
                struct_schema: Some(None),
            },
            now,
        ));

        // Dynamic schema topic change returns true; identical resend returns false.
        let schema_bytes = b"double a;".to_vec();
        assert!(apply_store_update(
            &mut store,
            NtUpdate::Values(vec![(
                "/.schema/struct:Custom".into(),
                NtValue::Raw(schema_bytes.clone()),
                300,
            )]),
            now,
        ));
        assert!(store.schemas.contains_key("Custom"));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::Values(vec![(
                "/.schema/struct:Custom".into(),
                NtValue::Raw(schema_bytes),
                310,
            )]),
            now,
        ));
        assert!(apply_store_update(
            &mut store,
            NtUpdate::Values(vec![(
                "/.schema/struct:Custom".into(),
                NtValue::Raw(b"double a; double b;".to_vec()),
                320,
            )]),
            now,
        ));

        // persistent / retained / data_type changes return true; identical repeats return false.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "SmartDashboard/Speed".into(),
                id: 1,
                data_type: Some(NtType::Double),
                persistent: Some(true),
                retained: Some(true),
                mutable: None,
                robust: None,
                type_str: None,
                struct_schema: None,
            },
            now,
        ));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::TopicMeta {
                name: "SmartDashboard/Speed".into(),
                id: 1,
                data_type: Some(NtType::Double),
                persistent: Some(true),
                retained: Some(true),
                mutable: None,
                robust: None,
                type_str: None,
                struct_schema: None,
            },
            now,
        ));

        // TopicRemoved returns true when removing an existing normalized key, false if unknown.
        assert!(apply_store_update(
            &mut store,
            NtUpdate::TopicRemoved("/SmartDashboard/Speed".into()),
            now,
        ));
        assert!(!store.topics.contains_key("SmartDashboard/Speed"));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::TopicRemoved("/No/Such/Topic".into()),
            now,
        ));

        // Non-store updates return false.
        assert!(!apply_store_update(&mut store, NtUpdate::Connecting, now));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::Connected {
                server_info: "NT4.1 server".into(),
            },
            now,
        ));
        assert!(!apply_store_update(&mut store, NtUpdate::Disconnected, now));
        assert!(!apply_store_update(
            &mut store,
            NtUpdate::ClockOffset(12.5),
            now,
        ));
    }

    #[test]
    fn protocol_and_client_name_helpers() {
        assert_eq!(protocol_from_server_info("NT4.1 server"), "NT4.1");
        assert_eq!(protocol_from_server_info("NT4 server"), "NT4.0");
        let a = next_cli_client_name();
        let b = next_cli_client_name();
        assert!(a.starts_with("riont-cli-"), "{a}");
        assert!(b.starts_with("riont-cli-"), "{b}");
        assert_ne!(a, b);
    }
}
