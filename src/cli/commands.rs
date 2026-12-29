//! Read-only headless CLI subcommand handlers (`status`, `tree`, `ls`, `get`,
//! `watch`, `choosers`, `schema`).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::{Duration, Instant};

use fuzzy_matcher::skim::SkimMatcherV2;
use fuzzy_matcher::FuzzyMatcher;
use riont_nt4::{NtUpdate, SessionError, SessionOptions};
use riont_store::schema::{builtin_wpilib_schema_names, schema_byte_size, WpilibField, WpilibType};
use riont_store::store::{discover_choosers, NtValue, Store, TopicData, WpilibGeneration};
use serde_json::{json, Map, Value};

use crate::app::is_internal_topic;
use crate::cli::glob::{normalize_topic_path, CompiledGlob};
use crate::cli::json::{encode_chooser_json, encode_fms_json, encode_topic_json, write_json_line};
use crate::cli::session::{
    apply_store_update, collect_snapshot, disconnect_hint, load_target_readonly,
    next_cli_client_name, parse_duration_arg, CliError, SnapshotOptions, EXIT_CONNECT,
    EXIT_NOT_FOUND, EXIT_OK,
};

const WATCH_SHUTDOWN_TIMEOUT: Duration = Duration::from_millis(500);
/// Cross-platform upper bound for finite CLI durations (`0s` still means unbounded in `watch`).
const MAX_CLI_DURATION: Duration = Duration::from_secs(365 * 24 * 3600);

/// Shared connection and timing flags for NT4-backed CLI subcommands.
///
/// `RIONT_TARGET` is intentionally read in [`load_target_readonly`] rather than
/// via clap's `env` feature so `target_source` distinguishes `"env"` from `"flag"`.
#[derive(clap::Args, Debug, Clone)]
pub struct NtArgs {
    /// Robot/sim target: roboRIO (`172.22.11.2`, `<team>`) or Systemcore (`robot.local`,
    /// `172.26.0.1`/`172.27.0.1` USB, `172.30.0.1` Wi-Fi, `:6810`, `<team>:6810`), IP, or host:port.
    /// Fallback order: --target -> RIONT_TARGET -> config.json last_target -> 172.22.11.2.
    #[arg(short = 't', long = "target")]
    pub target: Option<String>,
    /// Total wall-clock timeout requiring an explicit unit (ms, s, or m; e.g. 3s, 500ms).
    #[arg(long = "timeout", default_value = "3s")]
    pub timeout: String,
    /// Quiet window after topology/first-value arrival requiring an explicit unit (ms, s, or m; e.g. 200ms).
    #[arg(long = "settle", default_value = "200ms")]
    pub settle: String,
}

/// Validate `--timeout` and `--settle`, requiring `0 < timeout <= MAX_CLI_DURATION` and `settle <= timeout`.
pub fn validate_nt_timing(args: &NtArgs) -> Result<(Duration, Duration), CliError> {
    let timeout = parse_duration_arg(&args.timeout).map_err(CliError::usage)?;
    if timeout.is_zero() {
        return Err(CliError::usage("--timeout must be greater than zero"));
    }
    if timeout > MAX_CLI_DURATION {
        return Err(CliError::usage("--timeout duration is too large"));
    }
    let settle = parse_duration_arg(&args.settle).map_err(CliError::usage)?;
    if settle > MAX_CLI_DURATION {
        return Err(CliError::usage("--settle duration is too large"));
    }
    if settle > timeout {
        return Err(CliError::usage("--settle cannot exceed --timeout"));
    }
    Ok((timeout, settle))
}

#[derive(Debug, Clone)]
struct PatternEntry {
    raw: String,
    norm: String,
    glob: CompiledGlob,
}

fn compile_patterns(patterns: Vec<String>) -> Result<Vec<PatternEntry>, CliError> {
    if patterns.is_empty() {
        return Err(CliError::usage("at least one topic pattern is required"));
    }
    let mut entries = Vec::with_capacity(patterns.len());
    for raw in patterns {
        let glob = CompiledGlob::validate_glob(&raw).map_err(CliError::usage)?;
        let norm = glob.normalized().to_string();
        entries.push(PatternEntry { raw, norm, glob });
    }
    Ok(entries)
}

fn matches_prefix_boundary(name: &str, prefix: &str) -> bool {
    if prefix.is_empty() {
        return true;
    }
    name == prefix
        || name
            .strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with('/'))
}

fn parent_dir_type_topic(path: &str) -> Option<String> {
    let norm = path.strip_prefix('/').unwrap_or(path);
    let (dir, _) = norm.rsplit_once('/')?;
    if dir.is_empty() {
        None
    } else {
        Some(format!("/{dir}/.type"))
    }
}

fn push_unique(out: &mut Vec<String>, item: String) {
    if !out.contains(&item) {
        out.push(item);
    }
}

/// Build targeted NT4 subscribe prefixes when every pattern has a literal prefix.
///
/// Includes `/.schema/struct:` and parent `<dir>/.type` so custom structs and
/// `Field2d` poses decode cleanly without subscribing to the entire tree.
fn build_targeted_prefixes(entries: &[PatternEntry]) -> Vec<String> {
    let mut prefixes = Vec::new();
    for entry in entries {
        let Some(prefix) = entry.glob.literal_prefix().filter(|p| !p.is_empty()) else {
            return vec!["".into()];
        };
        push_unique(&mut prefixes, format!("/{prefix}"));
        if let Some(type_topic) = parent_dir_type_topic(&prefix) {
            push_unique(&mut prefixes, type_topic);
        }
    }
    if prefixes.is_empty() {
        return vec!["".into()];
    }
    push_unique(&mut prefixes, "/.schema/struct:".into());
    prefixes
}

fn emit_json(val: &Value, pretty: bool) -> Result<bool, CliError> {
    #[cfg(test)]
    if let Ok(Some(buf)) = tests::TEST_STDOUT.try_with(Clone::clone) {
        let line = if pretty {
            serde_json::to_string_pretty(val)
        } else {
            serde_json::to_string(val)
        }
        .map_err(|e| CliError::usage(format!("failed to serialize JSON: {e}")))?;
        buf.lock().expect("test stdout lock").push(line);
        return Ok(true);
    }

    let mut stdout = std::io::stdout().lock();
    write_json_line(&mut stdout, val, pretty)
        .map_err(|e| CliError::usage(format!("stdout write failed: {e}")))
}

/// Connect once, report NT4 link status, topic/schema counts, and decoded FMS state.
pub async fn cmd_status(nt: NtArgs, pretty: bool) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let target = load_target_readonly(nt.target.as_deref());
    let opts = SnapshotOptions {
        timeout,
        settle,
        subscribe_prefixes: vec!["".into()],
        topics_only: false,
        early_exit_exact: None,
        sample_window: None,
    };

    match collect_snapshot(&target, opts).await {
        Err(e) => {
            let payload = json!({
                "connected": false,
                "target": target.address,
                "target_source": target.source,
                "error": {
                    "code": e.code,
                    "message": e.message,
                    "hint": e.hint,
                },
            });
            if !emit_json(&payload, pretty)? {
                return Ok(EXIT_OK);
            }
            Ok(EXIT_CONNECT)
        }
        Ok(snap) => {
            let mut topic_count = 0usize;
            let mut internal_topic_count = 0usize;
            for name in snap.store.topics.keys() {
                if is_internal_topic(name) {
                    internal_topic_count += 1;
                } else {
                    topic_count += 1;
                }
            }
            let generation = match snap.store.wpilib_generation() {
                WpilibGeneration::Unknown => {
                    crate::app::helpers::infer_generation_from_target(&target.address)
                }
                detected => detected,
            };
            let control_system = match generation {
                WpilibGeneration::Wpilib2027 => "systemcore",
                WpilibGeneration::Wpilib2026 => "roborio",
                WpilibGeneration::Unknown => "unknown",
            };
            let payload = json!({
                "connected": true,
                "target": target.address,
                "target_source": target.source,
                "protocol": snap.protocol,
                "server_info": snap.server_info,
                "control_system": control_system,
                "wpilib_version": snap.store.wpilib_version(),
                "elapsed_ms": snap.elapsed.as_millis() as u64,
                "topic_count": topic_count,
                "internal_topic_count": internal_topic_count,
                "schema_count": snap.store.schemas.len(),
                "fms": encode_fms_json(&snap.store),
            });
            let _ = emit_json(&payload, pretty)?;
            Ok(EXIT_OK)
        }
    }
}

#[derive(Default)]
struct TreeDir {
    path: String,
    name: String,
    topic_count: usize,
    subdirs: BTreeMap<String, TreeDir>,
    leaves: BTreeMap<String, (String, String)>,
}

fn insert_tree_topic(root: &mut TreeDir, prefix: &str, full_path: &str, type_label: String) {
    let rel = if prefix.is_empty() {
        full_path
    } else if full_path == prefix {
        let leaf_name = full_path
            .rsplit_once('/')
            .map_or(full_path, |(_, tail)| tail);
        root.leaves
            .insert(leaf_name.to_string(), (full_path.to_string(), type_label));
        return;
    } else if let Some(rest) = full_path
        .strip_prefix(prefix)
        .and_then(|r| r.strip_prefix('/'))
    {
        rest
    } else {
        return;
    };

    let segments: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    if segments.is_empty() {
        return;
    }

    let mut cur = root;
    let mut cur_path = prefix.to_string();
    for (idx, seg) in segments.iter().enumerate() {
        if !cur_path.is_empty() {
            cur_path.push('/');
        }
        cur_path.push_str(seg);

        if idx + 1 == segments.len() {
            cur.leaves
                .insert((*seg).to_string(), (cur_path.clone(), type_label));
            return;
        }

        let dir = cur
            .subdirs
            .entry((*seg).to_string())
            .or_insert_with(|| TreeDir {
                path: cur_path.clone(),
                name: (*seg).to_string(),
                topic_count: 0,
                subdirs: BTreeMap::new(),
                leaves: BTreeMap::new(),
            });
        dir.topic_count += 1;
        cur = dir;
    }
}

/// Select up to `limit` tree nodes breadth-first (level-by-level) so large
/// subtrees cannot starve sibling top-level tables.
fn select_tree_nodes_bfs(
    root: &TreeDir,
    max_depth: usize,
    limit: usize,
) -> (BTreeSet<String>, BTreeSet<String>, bool) {
    let mut included_dirs = BTreeSet::new();
    let mut included_leaves = BTreeSet::new();
    let mut queue = std::collections::VecDeque::new();
    queue.push_back((root, 1usize));
    let mut emitted = 0usize;
    let mut truncated = false;

    'bfs: while let Some((dir, current_depth)) = queue.pop_front() {
        for subdir in dir.subdirs.values() {
            if limit > 0 && emitted >= limit {
                truncated = true;
                break 'bfs;
            }
            emitted += 1;
            included_dirs.insert(subdir.path.clone());
            if max_depth == 0 || current_depth < max_depth {
                queue.push_back((subdir, current_depth + 1));
            }
        }
        for (path, _) in dir.leaves.values() {
            if limit > 0 && emitted >= limit {
                truncated = true;
                break 'bfs;
            }
            emitted += 1;
            included_leaves.insert(path.clone());
        }
    }

    (included_dirs, included_leaves, truncated)
}

fn build_tree_children(
    dir: &TreeDir,
    current_depth: usize,
    max_depth: usize,
    included_dirs: &BTreeSet<String>,
    included_leaves: &BTreeSet<String>,
) -> Vec<Value> {
    let mut out = Vec::new();
    for subdir in dir.subdirs.values() {
        if !included_dirs.contains(&subdir.path) {
            continue;
        }
        let children = if max_depth > 0 && current_depth >= max_depth {
            Vec::new()
        } else {
            build_tree_children(
                subdir,
                current_depth + 1,
                max_depth,
                included_dirs,
                included_leaves,
            )
        };
        out.push(json!({
            "path": subdir.path,
            "name": subdir.name,
            "kind": "dir",
            "topic_count": subdir.topic_count,
            "children": children,
        }));
    }

    for (name, (path, type_label)) in &dir.leaves {
        if !included_leaves.contains(path) {
            continue;
        }
        out.push(json!({
            "path": path,
            "name": name,
            "kind": "topic",
            "type": type_label,
        }));
    }

    out
}

/// Emit the NT4 topic hierarchy as a depth- and node-limited JSON tree.
pub async fn cmd_tree(
    nt: NtArgs,
    prefix: Option<String>,
    depth: usize,
    include_internal: bool,
    limit: usize,
    pretty: bool,
) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let target = load_target_readonly(nt.target.as_deref());
    let norm_prefix = prefix
        .as_deref()
        .map(normalize_topic_path)
        .filter(|s| !s.is_empty());
    let subscribe_prefixes = match &norm_prefix {
        Some(p) => vec![format!("/{p}")],
        None => vec!["".into()],
    };

    let opts = SnapshotOptions {
        timeout,
        settle,
        subscribe_prefixes,
        topics_only: true,
        early_exit_exact: None,
        sample_window: None,
    };
    let snap = collect_snapshot(&target, opts).await?;

    let prefix_str = norm_prefix.as_deref().unwrap_or("");
    let mut hidden_internal = 0usize;
    let mut total_topics = 0usize;
    let mut root = TreeDir::default();

    for (name, td) in &snap.store.topics {
        if !matches_prefix_boundary(name, prefix_str) {
            continue;
        }
        if !include_internal && is_internal_topic(name) {
            hidden_internal += 1;
            continue;
        }
        total_topics += 1;
        let type_label = td
            .type_str
            .clone()
            .unwrap_or_else(|| td.data_type.as_str().to_string());
        insert_tree_topic(&mut root, prefix_str, name, type_label);
    }

    let (included_dirs, included_leaves, truncated) = select_tree_nodes_bfs(&root, depth, limit);
    let nodes = build_tree_children(&root, 1, depth, &included_dirs, &included_leaves);

    let payload = json!({
        "target": target.address,
        "target_source": target.source,
        "prefix": norm_prefix,
        "depth": depth,
        "total_topics": total_topics,
        "hidden_internal": hidden_internal,
        "truncated": truncated,
        "nodes": nodes,
    });
    let _ = emit_json(&payload, pretty)?;
    Ok(EXIT_OK)
}

/// List topics matching an optional glob/prefix pattern, type filter, and search query.
pub async fn cmd_ls(
    nt: NtArgs,
    pattern: Option<String>,
    search: Option<String>,
    type_filter: Option<String>,
    include_internal: bool,
    limit: usize,
    pretty: bool,
) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let compiled = match pattern.as_deref() {
        Some(raw) if normalize_topic_path(raw).is_empty() => None,
        Some(raw) => {
            let glob = CompiledGlob::validate_glob(raw).map_err(CliError::usage)?;
            let norm = glob.normalized().to_string();
            Some((norm, glob))
        }
        None => None,
    };
    let subscribe_prefixes = match &compiled {
        Some((_, glob)) => match glob.literal_prefix().filter(|p| !p.is_empty()) {
            Some(p) => vec![format!("/{p}")],
            None => vec!["".into()],
        },
        None => vec!["".into()],
    };

    let target = load_target_readonly(nt.target.as_deref());
    let opts = SnapshotOptions {
        timeout,
        settle,
        subscribe_prefixes,
        topics_only: true,
        early_exit_exact: None,
        sample_window: None,
    };
    let snap = collect_snapshot(&target, opts).await?;

    let type_query = type_filter.as_deref().map(str::to_ascii_lowercase);
    let search_raw = search.as_deref().filter(|s| !s.is_empty());
    let search_low = search_raw.map(str::to_ascii_lowercase);
    let matcher = SkimMatcherV2::default();

    let mut hidden_internal = 0usize;
    let mut matched: Vec<(i64, &str, &TopicData)> = Vec::new();
    for (name, td) in &snap.store.topics {
        if let Some((norm, glob)) = &compiled {
            let ok = if glob.is_exact() {
                matches_prefix_boundary(name, norm)
            } else {
                glob.matches(name)
            };
            if !ok {
                continue;
            }
        }
        if !include_internal && is_internal_topic(name) {
            hidden_internal += 1;
            continue;
        }
        let nt_type = td.data_type.as_str();
        let wire_type = td.type_str.as_deref().unwrap_or(nt_type);
        if let Some(tf) = type_query.as_deref() {
            let wire_hit = wire_type.to_ascii_lowercase().contains(tf);
            let nt_hit = nt_type.to_ascii_lowercase().contains(tf);
            if !wire_hit && !nt_hit {
                continue;
            }
        }

        let score = if let (Some(q_raw), Some(q_low)) = (search_raw, search_low.as_deref()) {
            let sub_hit = name.to_ascii_lowercase().contains(q_low);
            let fuzzy = matcher.fuzzy_match(name, q_raw);
            match (sub_hit, fuzzy) {
                (_, Some(s)) => s,
                (true, None) => 0,
                (false, None) => continue,
            }
        } else {
            0
        };
        matched.push((score, name.as_str(), td));
    }

    if search_raw.is_some() {
        matched.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
    }

    let total_matched = matched.len();
    let truncated = limit > 0 && total_matched > limit;
    if truncated {
        matched.truncate(limit);
    }

    let topics: Vec<Value> = matched
        .into_iter()
        .map(|(_, name, td)| {
            let nt_type = td.data_type.as_str();
            let wire_type = td.type_str.as_deref().unwrap_or(nt_type);
            let mut obj = Map::new();
            obj.insert("name".into(), Value::String(name.to_string()));
            obj.insert("type".into(), Value::String(wire_type.to_string()));
            obj.insert("nt_type".into(), Value::String(nt_type.to_string()));
            obj.insert("persistent".into(), Value::Bool(td.persistent));
            obj.insert("retained".into(), Value::Bool(td.retained));
            if let Some(m) = td.mutable {
                obj.insert("mutable".into(), Value::Bool(m));
            }
            if td.robust {
                obj.insert("robust".into(), Value::Bool(true));
            }
            Value::Object(obj)
        })
        .collect();
    let returned = topics.len();

    let payload = json!({
        "target": target.address,
        "target_source": target.source,
        "total_matched": total_matched,
        "returned": returned,
        "hidden_internal": hidden_internal,
        "truncated": truncated,
        "topics": topics,
    });
    let _ = emit_json(&payload, pretty)?;
    Ok(EXIT_OK)
}

/// Read current values for exact topics or glob patterns.
#[allow(clippy::too_many_arguments)]
pub async fn cmd_get(
    nt: NtArgs,
    patterns: Vec<String>,
    include_internal: bool,
    max_array: usize,
    full: bool,
    raw: bool,
    sample: Option<String>,
    pretty: bool,
) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let entries = compile_patterns(patterns)?;

    let sample_window = match sample.as_deref() {
        Some(s) => {
            let d = parse_duration_arg(s).map_err(CliError::usage)?;
            if d.is_zero() {
                return Err(CliError::usage("--sample must be greater than zero"));
            }
            if d > timeout {
                return Err(CliError::usage("--sample cannot exceed --timeout"));
            }
            Some(d)
        }
        None => None,
    };

    let effective_max_array = if full { 0 } else { max_array };
    let subscribe_prefixes = build_targeted_prefixes(&entries);
    let exact_topics: Vec<String> =
        if sample_window.is_none() && entries.iter().all(|e| e.glob.is_exact()) {
            entries.iter().map(|e| e.norm.clone()).collect()
        } else {
            Vec::new()
        };

    let target = load_target_readonly(nt.target.as_deref());
    let opts = SnapshotOptions {
        timeout,
        settle,
        subscribe_prefixes,
        topics_only: false,
        early_exit_exact: if exact_topics.is_empty() {
            None
        } else {
            Some(exact_topics.as_slice())
        },
        sample_window,
    };
    let snap = collect_snapshot(&target, opts).await?;

    let mut matched_names: BTreeSet<&str> = BTreeSet::new();
    let mut missing: Vec<String> = Vec::new();
    for entry in &entries {
        if entry.glob.is_exact() {
            if let Some((key, _)) = snap.store.topics.get_key_value(&entry.norm) {
                matched_names.insert(key.as_str());
            } else {
                push_unique(&mut missing, entry.raw.clone());
            }
        } else {
            let mut found = false;
            for name in snap.store.topics.keys() {
                if !include_internal && is_internal_topic(name) {
                    continue;
                }
                if entry.glob.matches(name) {
                    matched_names.insert(name.as_str());
                    found = true;
                }
            }
            if !found {
                push_unique(&mut missing, entry.raw.clone());
            }
        }
    }

    let now = Instant::now();
    let include_hz = sample_window.is_some();
    let topics: Vec<Value> = matched_names
        .into_iter()
        .filter_map(|name| snap.store.topics.get(name))
        .map(|td| encode_topic_json(td, &snap.store, effective_max_array, raw, include_hz, now))
        .collect();

    let payload = json!({
        "target": target.address,
        "target_source": target.source,
        "topics": topics,
        "missing": missing,
    });
    if !emit_json(&payload, pretty)? {
        return Ok(EXIT_OK);
    }
    if payload["missing"]
        .as_array()
        .is_some_and(|arr| !arr.is_empty())
    {
        Ok(EXIT_NOT_FOUND)
    } else {
        Ok(EXIT_OK)
    }
}

struct TermSignal {
    #[cfg(unix)]
    sigterm: tokio::signal::unix::Signal,
}

impl TermSignal {
    fn new() -> Result<Self, CliError> {
        #[cfg(unix)]
        {
            let sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
                .map_err(|e| CliError::usage(format!("failed to register SIGTERM: {e}")))?;
            Ok(Self { sigterm })
        }
        #[cfg(not(unix))]
        {
            Ok(Self {})
        }
    }

    async fn recv(&mut self) {
        #[cfg(unix)]
        {
            let _ = self.sigterm.recv().await;
        }
        #[cfg(not(unix))]
        {
            std::future::pending::<()>().await;
        }
    }
}

fn matches_watch_pattern(name: &str, entries: &[PatternEntry], include_internal: bool) -> bool {
    // Explicitly requested exact internal topics are always delivered.
    if entries.iter().any(|e| e.glob.is_exact() && e.norm == name) {
        return true;
    }
    if !include_internal && is_internal_topic(name) {
        return false;
    }
    entries
        .iter()
        .any(|e| !e.glob.is_exact() && e.glob.matches(name))
}

fn exact_watch_ready(store: &Store, exact_names: &BTreeSet<String>) -> bool {
    for name in exact_names {
        let Some(td) = store.topics.get(name) else {
            return false;
        };
        let Some(val) = td.current.as_ref() else {
            return false;
        };
        if matches!(val, NtValue::Raw(_)) && td.allows_dynamic_registry_decode() {
            if let Some(struct_name) = td
                .type_str
                .as_deref()
                .and_then(|t| t.strip_prefix("struct:"))
                .map(|s| s.strip_suffix("[]").unwrap_or(s))
            {
                if !struct_name.is_empty() && !store.schemas.contains_key(struct_name) {
                    return false;
                }
            }
        }
    }
    true
}

fn change_fingerprint(encoded: &Value) -> Value {
    let mut fp = Map::new();
    for key in [
        "value",
        "decoded",
        "raw_hex",
        "value_len",
        "value_truncated",
    ] {
        if let Some(v) = encoded.get(key) {
            fp.insert(key.to_string(), v.clone());
        }
    }
    Value::Object(fp)
}

#[allow(clippy::too_many_arguments)]
fn build_watch_topic_event(
    event: &str,
    seq: u64,
    recv_ms: u64,
    name: &str,
    td: &TopicData,
    store: &Store,
    max_array: usize,
    raw: bool,
    now: Instant,
) -> Value {
    let mut obj = match encode_topic_json(td, store, max_array, raw, false, now) {
        Value::Object(m) => m,
        other => {
            let mut m = Map::new();
            m.insert("value".into(), other);
            m
        }
    };
    obj.remove("name");
    obj.insert("event".into(), Value::String(event.to_string()));
    obj.insert("seq".into(), json!(seq));
    obj.insert("recv_ms".into(), json!(recv_ms));
    obj.insert("topic".into(), Value::String(name.to_string()));
    Value::Object(obj)
}

fn session_error_from_join(
    join_res: Result<Result<String, SessionError>, tokio::task::JoinError>,
    fallback_detail: Option<String>,
) -> SessionError {
    match join_res {
        Ok(Err(se)) => se,
        Ok(Ok(reason)) => {
            let (category, detail) = riont_nt4::classify_disconnect_reason(&reason);
            SessionError {
                category,
                detail,
                raw: reason,
            }
        }
        Err(join_err) => SessionError {
            category: "disconnected",
            detail: fallback_detail.unwrap_or_else(|| format!("session task failed: {join_err}")),
            raw: join_err.to_string(),
        },
    }
}

async fn shutdown_watch_session(
    shutdown_tx: tokio::sync::oneshot::Sender<()>,
    session_handle: &mut tokio::task::JoinHandle<Result<String, SessionError>>,
    session_done: bool,
) -> Option<Result<Result<String, SessionError>, tokio::task::JoinError>> {
    let _ = shutdown_tx.send(());
    if session_done {
        return None;
    }
    match tokio::time::timeout(WATCH_SHUTDOWN_TIMEOUT, &mut *session_handle).await {
        Ok(res) => Some(res),
        Err(_) => {
            session_handle.abort();
            None
        }
    }
}

/// Stream matching NT4 topic snapshots, updates, and removals as NDJSON.
#[allow(clippy::too_many_arguments)]
pub async fn cmd_watch(
    nt: NtArgs,
    patterns: Vec<String>,
    duration: String,
    count: Option<usize>,
    no_initial: bool,
    changes_only: bool,
    interval: String,
    include_internal: bool,
    max_array: usize,
    full: bool,
    raw: bool,
) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let entries = compile_patterns(patterns)?;

    let parsed_duration = parse_duration_arg(&duration).map_err(CliError::usage)?;
    let max_duration = (!parsed_duration.is_zero()).then_some(parsed_duration);

    let interval_arg = parse_duration_arg(&interval).map_err(CliError::usage)?;
    if interval_arg.is_zero() {
        return Err(CliError::usage("--interval must be greater than zero"));
    }

    let start = Instant::now();
    let now_before_spawn = tokio::time::Instant::now();
    if timeout > MAX_CLI_DURATION {
        return Err(CliError::usage("--timeout duration is too large"));
    }
    let connect_deadline = now_before_spawn
        .checked_add(timeout)
        .ok_or_else(|| CliError::usage("--timeout duration is too large"))?;
    if settle > MAX_CLI_DURATION || now_before_spawn.checked_add(settle).is_none() {
        return Err(CliError::usage("--settle duration is too large"));
    }
    if let Some(d) = max_duration {
        if d > MAX_CLI_DURATION || now_before_spawn.checked_add(d).is_none() {
            return Err(CliError::usage("--duration is too large"));
        }
    }

    let mut term_sig = TermSignal::new()?;
    let ctrl_c = tokio::signal::ctrl_c();
    tokio::pin!(ctrl_c);
    let mut ctrl_c_enabled = true;

    let target = load_target_readonly(nt.target.as_deref());
    let effective_max_array = if full { 0 } else { max_array };
    let subscribe_prefixes = build_targeted_prefixes(&entries);

    let exact_names: BTreeSet<String> = entries
        .iter()
        .filter(|e| e.glob.is_exact())
        .map(|e| e.norm.clone())
        .collect();
    let all_exact = exact_names.len() == entries.len();

    let (tx, mut rx) = riont_nt4::channel();
    let (shutdown_tx, shutdown_rx) = tokio::sync::oneshot::channel::<()>();
    let session_opts = SessionOptions {
        client_name: next_cli_client_name(),
        connect_timeout: timeout,
        subscribe_prefixes,
        topics_only: false,
        all_values: false,
        periodic_s: interval_arg.as_secs_f64(),
        flush_interval: interval_arg
            .min(Duration::from_millis(50))
            .max(Duration::from_millis(1)),
        allow_debug_log: false,
    };

    let mut session_handle = tokio::spawn(riont_nt4::run_session_once(
        target.address.clone(),
        session_opts,
        tx,
        shutdown_rx,
    ));

    let mut duration_deadline: Option<tokio::time::Instant> = None;
    let mut settle_deadline: Option<tokio::time::Instant> = None;

    let mut connected = false;
    let mut initial_settled = false;
    let mut session_done = false;
    let mut early_session_err: Option<SessionError> = None;
    let mut last_diag: Option<String> = None;

    let mut store = Store::new();
    let mut seq = 0u64;
    let mut emitted = 0usize;
    let mut last_emitted_json: HashMap<String, Value> = HashMap::new();
    let mut exit_reason = "disconnected";

    #[allow(clippy::too_many_arguments)]
    fn emit_initial_snapshot(
        store: &Store,
        entries: &[PatternEntry],
        include_internal: bool,
        no_initial: bool,
        changes_only: bool,
        effective_max_array: usize,
        raw: bool,
        start: Instant,
        count: Option<usize>,
        seq: &mut u64,
        emitted: &mut usize,
        last_emitted_json: &mut HashMap<String, Value>,
    ) -> Result<(bool, bool), CliError> {
        let now = Instant::now();
        let matching: Vec<String> = store
            .topics
            .iter()
            .filter(|(name, td)| {
                td.current.is_some() && matches_watch_pattern(name, entries, include_internal)
            })
            .map(|(name, _)| name.clone())
            .collect();

        if no_initial {
            if changes_only {
                for name in matching {
                    if let Some(td) = store.topics.get(&name) {
                        let ev = build_watch_topic_event(
                            "snapshot",
                            0,
                            0,
                            &name,
                            td,
                            store,
                            effective_max_array,
                            raw,
                            now,
                        );
                        last_emitted_json.insert(name, change_fingerprint(&ev));
                    }
                }
            }
            return Ok((false, false));
        }

        for name in matching {
            let Some(td) = store.topics.get(&name) else {
                continue;
            };
            *seq += 1;
            let recv_ms = start.elapsed().as_millis() as u64;
            let ev = build_watch_topic_event(
                "snapshot",
                *seq,
                recv_ms,
                &name,
                td,
                store,
                effective_max_array,
                raw,
                now,
            );
            if changes_only {
                last_emitted_json.insert(name, change_fingerprint(&ev));
            }
            if !emit_json(&ev, false)? {
                return Ok((true, false));
            }
            *emitted += 1;
            if count == Some(*emitted) {
                return Ok((false, true));
            }
        }
        Ok((false, false))
    }

    enum WatchUpdateOutcome {
        Continue,
        Disconnected,
        CountReached,
        BrokenPipe,
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_watch_update(
        upd: NtUpdate,
        store: &mut Store,
        entries: &[PatternEntry],
        include_internal: bool,
        changes_only: bool,
        effective_max_array: usize,
        raw: bool,
        start: Instant,
        settle: Duration,
        max_duration: Option<Duration>,
        count: Option<usize>,
        connected: &mut bool,
        initial_settled: bool,
        settle_deadline: &mut Option<tokio::time::Instant>,
        duration_deadline: &mut Option<tokio::time::Instant>,
        last_diag: &mut Option<String>,
        seq: &mut u64,
        emitted: &mut usize,
        last_emitted_json: &mut HashMap<String, Value>,
    ) -> Result<WatchUpdateOutcome, CliError> {
        match upd {
            NtUpdate::Connected { .. } => {
                let now_tokio = tokio::time::Instant::now();
                *connected = true;
                *settle_deadline = now_tokio.checked_add(settle);
                *duration_deadline = max_duration.and_then(|d| now_tokio.checked_add(d));
            }
            NtUpdate::Disconnected => {
                if *connected {
                    return Ok(WatchUpdateOutcome::Disconnected);
                }
            }
            NtUpdate::LinkDiagnostic { detail, .. } => {
                *last_diag = Some(detail);
            }
            NtUpdate::Values(batch) => {
                let now = Instant::now();
                let updated_names: Vec<String> = if initial_settled {
                    let mut seen = BTreeSet::new();
                    let mut ordered = Vec::new();
                    for (name, _, _) in &batch {
                        let key = name.strip_prefix('/').unwrap_or(name);
                        if seen.insert(key.to_string()) {
                            ordered.push(key.to_string());
                        }
                    }
                    ordered
                } else {
                    Vec::new()
                };

                let changed = apply_store_update(store, NtUpdate::Values(batch), now);
                if !initial_settled {
                    if changed && *connected {
                        *settle_deadline = tokio::time::Instant::now().checked_add(settle);
                    }
                    return Ok(WatchUpdateOutcome::Continue);
                }

                for name in updated_names {
                    if !matches_watch_pattern(&name, entries, include_internal) {
                        continue;
                    }
                    let Some(td) = store.topics.get(&name) else {
                        continue;
                    };
                    let preview_ev = build_watch_topic_event(
                        "update",
                        *seq + 1,
                        start.elapsed().as_millis() as u64,
                        &name,
                        td,
                        store,
                        effective_max_array,
                        raw,
                        now,
                    );
                    let fp = if changes_only {
                        let fp = change_fingerprint(&preview_ev);
                        if last_emitted_json.get(&name) == Some(&fp) {
                            continue;
                        }
                        Some(fp)
                    } else {
                        None
                    };
                    *seq += 1;
                    if let Some(fp) = fp {
                        last_emitted_json.insert(name, fp);
                    }
                    if !emit_json(&preview_ev, false)? {
                        return Ok(WatchUpdateOutcome::BrokenPipe);
                    }
                    *emitted += 1;
                    if count == Some(*emitted) {
                        return Ok(WatchUpdateOutcome::CountReached);
                    }
                }
            }
            NtUpdate::TopicRemoved(raw_name) => {
                let key = raw_name.strip_prefix('/').unwrap_or(&raw_name).to_string();
                let changed =
                    apply_store_update(store, NtUpdate::TopicRemoved(raw_name), Instant::now());
                if !initial_settled {
                    if changed && *connected {
                        *settle_deadline = tokio::time::Instant::now().checked_add(settle);
                    }
                    return Ok(WatchUpdateOutcome::Continue);
                }
                if !matches_watch_pattern(&key, entries, include_internal) {
                    return Ok(WatchUpdateOutcome::Continue);
                }
                if changes_only {
                    last_emitted_json.remove(&key);
                }
                *seq += 1;
                let ev = json!({
                    "event": "removed",
                    "seq": *seq,
                    "recv_ms": start.elapsed().as_millis() as u64,
                    "topic": key,
                });
                if !emit_json(&ev, false)? {
                    return Ok(WatchUpdateOutcome::BrokenPipe);
                }
                *emitted += 1;
                if count == Some(*emitted) {
                    return Ok(WatchUpdateOutcome::CountReached);
                }
            }
            other => {
                let changed = apply_store_update(store, other, Instant::now());
                if !initial_settled && changed && *connected {
                    *settle_deadline = tokio::time::Instant::now().checked_add(settle);
                }
            }
        }
        Ok(WatchUpdateOutcome::Continue)
    }

    loop {
        if connected && count == Some(0) {
            exit_reason = "count";
            break;
        }

        if connected && !initial_settled {
            let now_tokio = tokio::time::Instant::now();
            let settle_due = settle_deadline.is_some_and(|sd| now_tokio >= sd);
            let exact_ready = all_exact && exact_watch_ready(&store, &exact_names);
            if settle_due || exact_ready {
                initial_settled = true;
                settle_deadline = None;
                match emit_initial_snapshot(
                    &store,
                    &entries,
                    include_internal,
                    no_initial,
                    changes_only,
                    effective_max_array,
                    raw,
                    start,
                    count,
                    &mut seq,
                    &mut emitted,
                    &mut last_emitted_json,
                ) {
                    Ok((true, _)) => {
                        let _ =
                            shutdown_watch_session(shutdown_tx, &mut session_handle, session_done)
                                .await;
                        return Ok(EXIT_OK);
                    }
                    Ok((false, true)) => {
                        exit_reason = "count";
                        break;
                    }
                    Ok((false, false)) => {}
                    Err(e) => {
                        let _ =
                            shutdown_watch_session(shutdown_tx, &mut session_handle, session_done)
                                .await;
                        return Err(e);
                    }
                }
            }
        }

        let wake_at = if !connected {
            Some(connect_deadline)
        } else {
            match (settle_deadline, duration_deadline) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (Some(a), None) => Some(a),
                (None, Some(b)) => Some(b),
                (None, None) => None,
            }
        };

        tokio::select! {
            res = &mut ctrl_c, if ctrl_c_enabled => {
                if res.is_ok() {
                    exit_reason = "signal";
                    break;
                }
                ctrl_c_enabled = false;
            }
            _ = term_sig.recv() => {
                exit_reason = "signal";
                break;
            }
            join_res = &mut session_handle, if !session_done => {
                session_done = true;
                // Drain updates that were queued before the session task exited.
                let mut count_hit = false;
                while let Ok(upd) = rx.try_recv() {
                    match handle_watch_update(
                        upd,
                        &mut store,
                        &entries,
                        include_internal,
                        changes_only,
                        effective_max_array,
                        raw,
                        start,
                        settle,
                        max_duration,
                        count,
                        &mut connected,
                        initial_settled,
                        &mut settle_deadline,
                        &mut duration_deadline,
                        &mut last_diag,
                        &mut seq,
                        &mut emitted,
                        &mut last_emitted_json,
                    ) {
                        Ok(WatchUpdateOutcome::Continue)
                        | Ok(WatchUpdateOutcome::Disconnected) => {}
                        Ok(WatchUpdateOutcome::CountReached) => {
                            count_hit = true;
                            break;
                        }
                        Ok(WatchUpdateOutcome::BrokenPipe) => {
                            let _ = shutdown_watch_session(
                                shutdown_tx,
                                &mut session_handle,
                                session_done,
                            )
                            .await;
                            return Ok(EXIT_OK);
                        }
                        Err(e) => {
                            let _ = shutdown_watch_session(
                                shutdown_tx,
                                &mut session_handle,
                                session_done,
                            )
                            .await;
                            return Err(e);
                        }
                    }
                }
                if count_hit {
                    exit_reason = "count";
                } else if connected {
                    if !initial_settled && count != Some(0) {
                        match emit_initial_snapshot(
                            &store,
                            &entries,
                            include_internal,
                            no_initial,
                            changes_only,
                            effective_max_array,
                            raw,
                            start,
                            count,
                            &mut seq,
                            &mut emitted,
                            &mut last_emitted_json,
                        ) {
                            Ok((true, _)) => {
                                let _ = shutdown_watch_session(
                                    shutdown_tx,
                                    &mut session_handle,
                                    session_done,
                                )
                                .await;
                                return Ok(EXIT_OK);
                            }
                            Ok((false, true)) => exit_reason = "count",
                            Ok((false, false)) => exit_reason = "disconnected",
                            Err(e) => {
                                let _ = shutdown_watch_session(
                                    shutdown_tx,
                                    &mut session_handle,
                                    session_done,
                                )
                                .await;
                                return Err(e);
                            }
                        }
                    } else if count == Some(0) {
                        exit_reason = "count";
                    } else {
                        exit_reason = "disconnected";
                    }
                } else {
                    early_session_err = Some(session_error_from_join(join_res, last_diag.take()));
                }
                break;
            }
            maybe_upd = rx.recv() => {
                match maybe_upd {
                    None => {
                        if connected {
                            exit_reason = "disconnected";
                        }
                        break;
                    }
                    Some(upd) => {
                        match handle_watch_update(
                            upd,
                            &mut store,
                            &entries,
                            include_internal,
                            changes_only,
                            effective_max_array,
                            raw,
                            start,
                            settle,
                            max_duration,
                            count,
                            &mut connected,
                            initial_settled,
                            &mut settle_deadline,
                            &mut duration_deadline,
                            &mut last_diag,
                            &mut seq,
                            &mut emitted,
                            &mut last_emitted_json,
                        ) {
                            Ok(WatchUpdateOutcome::Continue) => {}
                            Ok(WatchUpdateOutcome::Disconnected) => {
                                exit_reason = "disconnected";
                                break;
                            }
                            Ok(WatchUpdateOutcome::CountReached) => {
                                exit_reason = "count";
                                break;
                            }
                            Ok(WatchUpdateOutcome::BrokenPipe) => {
                                let _ = shutdown_watch_session(
                                    shutdown_tx,
                                    &mut session_handle,
                                    session_done,
                                )
                                .await;
                                return Ok(EXIT_OK);
                            }
                            Err(e) => {
                                let _ = shutdown_watch_session(
                                    shutdown_tx,
                                    &mut session_handle,
                                    session_done,
                                )
                                .await;
                                return Err(e);
                            }
                        }
                    }
                }
            }
            _ = async {
                match wake_at {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                let now_tokio = tokio::time::Instant::now();
                if !connected && now_tokio >= connect_deadline {
                    break;
                }
                if duration_deadline.is_some_and(|dd| now_tokio >= dd) {
                    exit_reason = "duration";
                    break;
                }
            }
        }
    }

    let join_after_shutdown =
        shutdown_watch_session(shutdown_tx, &mut session_handle, session_done).await;

    if !connected {
        if exit_reason == "signal" {
            let done = json!({
                "event": "done",
                "reason": "signal",
                "events": emitted,
            });
            let _ = emit_json(&done, false)?;
            return Ok(EXIT_OK);
        }
        let se = if let Some(se) = early_session_err {
            se
        } else if let Some(jr) = join_after_shutdown {
            let candidate = session_error_from_join(jr, last_diag.clone());
            if candidate.raw == "shutdown" {
                SessionError {
                    category: "timeout",
                    detail: last_diag.unwrap_or_else(|| {
                        format!(
                            "timed out connecting to {} after {}ms",
                            target.address,
                            timeout.as_millis()
                        )
                    }),
                    raw: "timeout".into(),
                }
            } else {
                candidate
            }
        } else {
            SessionError {
                category: "timeout",
                detail: last_diag.unwrap_or_else(|| {
                    format!(
                        "timed out connecting to {} after {}ms",
                        target.address,
                        timeout.as_millis()
                    )
                }),
                raw: "timeout".into(),
            }
        };
        let hint = disconnect_hint(se.category, &target.address, target.source);
        return Err(CliError::connect(&target, se, hint));
    }

    let done = json!({
        "event": "done",
        "reason": exit_reason,
        "events": emitted,
    });
    if !emit_json(&done, false)? {
        return Ok(EXIT_OK);
    }
    if exit_reason == "disconnected" {
        Ok(EXIT_CONNECT)
    } else {
        Ok(EXIT_OK)
    }
}

/// Discover WPILib `String Chooser` and 2027 `Selectable` groups and report active/selected mismatches.
pub async fn cmd_choosers(nt: NtArgs, pretty: bool) -> Result<i32, CliError> {
    let (timeout, settle) = validate_nt_timing(&nt)?;
    let target = load_target_readonly(nt.target.as_deref());
    let opts = SnapshotOptions {
        timeout,
        settle,
        subscribe_prefixes: vec!["".into()],
        topics_only: false,
        early_exit_exact: None,
        sample_window: None,
    };
    let snap = collect_snapshot(&target, opts).await?;

    let choosers: Vec<Value> = discover_choosers(&snap.store)
        .iter()
        .map(encode_chooser_json)
        .collect();
    let payload = json!({
        "target": target.address,
        "target_source": target.source,
        "choosers": choosers,
    });
    let _ = emit_json(&payload, pretty)?;
    Ok(EXIT_OK)
}

fn wpilib_type_name(ty: &WpilibType) -> &str {
    match ty {
        WpilibType::Bool => "bool",
        WpilibType::Char => "char",
        WpilibType::Int8 => "int8",
        WpilibType::Int16 => "int16",
        WpilibType::Int32 => "int32",
        WpilibType::Int64 => "int64",
        WpilibType::Uint8 => "uint8",
        WpilibType::Uint16 => "uint16",
        WpilibType::Uint32 => "uint32",
        WpilibType::Uint64 => "uint64",
        WpilibType::Float32 => "float",
        WpilibType::Float64 => "double",
        WpilibType::Struct(name) => name.as_str(),
    }
}

fn format_fields_json(fields: &[WpilibField]) -> Value {
    Value::Array(
        fields
            .iter()
            .map(|f| {
                let mut obj = Map::new();
                obj.insert("name".into(), Value::String(f.name.clone()));
                obj.insert(
                    "type".into(),
                    Value::String(wpilib_type_name(&f.ty).to_string()),
                );
                if let Some(len) = f.array_len {
                    obj.insert("array_len".into(), json!(len));
                }
                if let Some(bits) = f.bit_width {
                    obj.insert("bit_width".into(), json!(bits));
                }
                if !f.enum_values.is_empty() {
                    let variants: Vec<Value> = f
                        .enum_values
                        .iter()
                        .map(|(val, label)| json!({ "value": val, "name": label }))
                        .collect();
                    obj.insert("enum_values".into(), Value::Array(variants));
                }
                Value::Object(obj)
            })
            .collect(),
    )
}

fn lookup_schema_topic<'a>(store: &'a Store, name: &str) -> Option<&'a TopicData> {
    let bare = format!(".schema/struct:{name}");
    if let Some(td) = store.topics.get(&bare) {
        return Some(td);
    }
    let slashed = format!("/.schema/struct:{name}");
    store.topics.get(&slashed)
}

fn schema_entry_json(
    name: &str,
    fields: &[WpilibField],
    store: &Store,
    builtin_names: &BTreeSet<&'static str>,
) -> Value {
    let topic = lookup_schema_topic(store, name);
    let source = if topic.is_some() {
        "server"
    } else if builtin_names.contains(name) {
        "builtin"
    } else {
        "unknown"
    };
    let raw_idl = topic.and_then(|td| match td.current.as_ref() {
        Some(NtValue::Raw(b)) => std::str::from_utf8(b).ok().map(String::from),
        Some(NtValue::Str(s)) => Some(s.clone()),
        _ => None,
    });
    json!({
        "name": name,
        "source": source,
        "byte_size": schema_byte_size(name, &store.schemas),
        "raw_idl": raw_idl,
        "fields": format_fields_json(fields),
    })
}

/// Inspect built-in WPILib struct schemas offline or merge live server schemas.
pub async fn cmd_schema(
    nt: NtArgs,
    name: Option<String>,
    builtin_only: bool,
    pretty: bool,
) -> Result<i32, CliError> {
    let builtin_names = builtin_wpilib_schema_names();
    let (target, store) = if builtin_only {
        (None, Store::new())
    } else {
        let (timeout, settle) = validate_nt_timing(&nt)?;
        let target = load_target_readonly(nt.target.as_deref());
        let opts = SnapshotOptions {
            timeout,
            settle,
            subscribe_prefixes: vec!["/.schema/struct:".into()],
            topics_only: false,
            early_exit_exact: None,
            sample_window: None,
        };
        let snap = collect_snapshot(&target, opts).await?;
        (Some(target), snap.store)
    };

    if let Some(raw_name) = name {
        let trimmed = raw_name.trim();
        let without_prefix = trimmed.strip_prefix("struct:").unwrap_or(trimmed);
        let query = without_prefix.strip_suffix("[]").unwrap_or(without_prefix);
        let Some(fields) = store.schemas.get(query) else {
            return Err(match target {
                Some(ref t) => CliError::not_found(t, format!("schema not found: {query}")),
                None => CliError {
                    exit_code: EXIT_NOT_FOUND,
                    code: "not_found",
                    target: None,
                    target_source: None,
                    message: format!("schema not found: {query}"),
                    hint: Some("run `riont schema --builtin-only` to list built-in schemas".into()),
                },
            });
        };
        let payload = schema_entry_json(query, fields, &store, &builtin_names);
        let _ = emit_json(&payload, pretty)?;
        return Ok(EXIT_OK);
    }

    let schemas: Vec<Value> = store
        .schemas
        .iter()
        .map(|(n, fields)| schema_entry_json(n, fields, &store, &builtin_names))
        .collect();
    let payload = json!({
        "target": target.as_ref().map(|t| t.address.as_str()),
        "target_source": target.as_ref().map(|t| t.source),
        "schemas": schemas,
    });
    let _ = emit_json(&payload, pretty)?;
    Ok(EXIT_OK)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
    use tokio::net::{TcpListener, TcpStream};
    use tokio::sync::mpsc;

    tokio::task_local! {
        pub(super) static TEST_STDOUT: Option<Arc<Mutex<Vec<String>>>>;
    }

    async fn capture_stdout<F, Fut>(f: F) -> (Result<i32, CliError>, Vec<String>)
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<i32, CliError>>,
    {
        let buf = Arc::new(Mutex::new(Vec::new()));
        let res = TEST_STDOUT.scope(Some(Arc::clone(&buf)), f()).await;
        let lines = buf.lock().expect("stdout buf").clone();
        (res, lines)
    }

    fn nt_args(target: Option<&str>) -> NtArgs {
        NtArgs {
            target: target.map(str::to_string),
            timeout: "2s".into(),
            settle: "120ms".into(),
        }
    }

    // Minimal self-contained RFC 6455 SHA-1 + Base64 + frame codec so tests
    // need no extra dev-dependencies in root Cargo.toml.
    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        let mut msg = data.to_vec();
        let bit_len = (msg.len() as u64) * 8;
        msg.push(0x80);
        while (msg.len() % 64) != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());

        for offset in (0..msg.len()).step_by(64) {
            let chunk = &msg[offset..offset + 64];
            let mut w = [0u32; 80];
            for (i, slot) in w.iter_mut().enumerate().take(16) {
                let j = i * 4;
                *slot = u32::from_be_bytes([chunk[j], chunk[j + 1], chunk[j + 2], chunk[j + 3]]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let [mut a, mut b, mut c, mut d, mut e] = h;
            for (i, &wi) in w.iter().enumerate() {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                    _ => (b ^ c ^ d, 0xCA62C1D6u32),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(wi);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }

        let mut out = [0u8; 20];
        for (i, word) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }

    fn base64_encode(input: &[u8]) -> String {
        const TABLE: &[u8; 64] =
            b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
        for chunk in input.chunks(3) {
            let b0 = chunk[0] as usize;
            let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
            let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
            let n = (b0 << 16) | (b1 << 8) | b2;
            out.push(TABLE[(n >> 18) & 0x3f] as char);
            out.push(TABLE[(n >> 12) & 0x3f] as char);
            out.push(if chunk.len() > 1 {
                TABLE[(n >> 6) & 0x3f] as char
            } else {
                '='
            });
            out.push(if chunk.len() > 2 {
                TABLE[n & 0x3f] as char
            } else {
                '='
            });
        }
        out
    }

    fn ws_accept_key(client_key: &str) -> String {
        const GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
        let mut buf = Vec::with_capacity(client_key.len() + GUID.len());
        buf.extend_from_slice(client_key.trim().as_bytes());
        buf.extend_from_slice(GUID.as_bytes());
        base64_encode(&sha1(&buf))
    }

    async fn ws_send_frame(stream: &mut TcpStream, opcode: u8, payload: &[u8]) -> bool {
        let mut frame = Vec::with_capacity(payload.len() + 10);
        frame.push(0x80 | opcode);
        if payload.len() < 126 {
            frame.push(payload.len() as u8);
        } else if payload.len() <= u16::MAX as usize {
            frame.push(126);
            frame.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        } else {
            frame.push(127);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
        frame.extend_from_slice(payload);
        stream.write_all(&frame).await.is_ok()
    }

    async fn ws_read_frame<R: AsyncReadExt + Unpin>(reader: &mut R) -> Option<(u8, Vec<u8>)> {
        let mut hdr = [0u8; 2];
        reader.read_exact(&mut hdr).await.ok()?;
        let opcode = hdr[0] & 0x0f;
        let masked = (hdr[1] & 0x80) != 0;
        let mut len = (hdr[1] & 0x7f) as u64;
        if len == 126 {
            let mut ext = [0u8; 2];
            reader.read_exact(&mut ext).await.ok()?;
            len = u16::from_be_bytes(ext) as u64;
        } else if len == 127 {
            let mut ext = [0u8; 8];
            reader.read_exact(&mut ext).await.ok()?;
            len = u64::from_be_bytes(ext);
        }
        let mut mask = [0u8; 4];
        if masked {
            reader.read_exact(&mut mask).await.ok()?;
        }
        let mut payload = vec![0u8; len as usize];
        reader.read_exact(&mut payload).await.ok()?;
        if masked {
            for (i, b) in payload.iter_mut().enumerate() {
                *b ^= mask[i % 4];
            }
        }
        Some((opcode, payload))
    }

    fn mp_encode_uint(out: &mut Vec<u8>, v: u64) {
        if v <= 0x7f {
            out.push(v as u8);
        } else if v <= u8::MAX as u64 {
            out.push(0xcc);
            out.push(v as u8);
        } else if v <= u16::MAX as u64 {
            out.push(0xcd);
            out.extend_from_slice(&(v as u16).to_be_bytes());
        } else if v <= u32::MAX as u64 {
            out.push(0xce);
            out.extend_from_slice(&(v as u32).to_be_bytes());
        } else {
            out.push(0xcf);
            out.extend_from_slice(&v.to_be_bytes());
        }
    }

    fn mp_encode_str(out: &mut Vec<u8>, s: &str) {
        let bytes = s.as_bytes();
        if bytes.len() <= 31 {
            out.push(0xa0 | (bytes.len() as u8));
        } else if bytes.len() <= u8::MAX as usize {
            out.push(0xd9);
            out.push(bytes.len() as u8);
        } else {
            out.push(0xda);
            out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(bytes);
    }

    fn mp_encode_bin(out: &mut Vec<u8>, bytes: &[u8]) {
        if bytes.len() <= u8::MAX as usize {
            out.push(0xc4);
            out.push(bytes.len() as u8);
        } else {
            out.push(0xc5);
            out.extend_from_slice(&(bytes.len() as u16).to_be_bytes());
        }
        out.extend_from_slice(bytes);
    }

    #[derive(Clone)]
    enum MockVal {
        Bool(bool),
        Double(f64),
        Int(i64),
        Str(String),
        StrArr(Vec<String>),
        Raw(Vec<u8>),
    }

    impl MockVal {
        fn type_code(&self) -> u64 {
            match self {
                MockVal::Bool(_) => 0,
                MockVal::Double(_) => 1,
                MockVal::Int(_) => 2,
                MockVal::Str(_) => 4,
                MockVal::Raw(_) => 5,
                MockVal::StrArr(_) => 20,
            }
        }

        fn encode_value(&self, out: &mut Vec<u8>) {
            match self {
                MockVal::Bool(b) => out.push(if *b { 0xc3 } else { 0xc2 }),
                MockVal::Double(f) => {
                    out.push(0xcb);
                    out.extend_from_slice(&f.to_be_bytes());
                }
                MockVal::Int(i) => {
                    if *i >= 0 {
                        mp_encode_uint(out, *i as u64);
                    } else {
                        out.push(0xd3);
                        out.extend_from_slice(&i.to_be_bytes());
                    }
                }
                MockVal::Str(s) => mp_encode_str(out, s),
                MockVal::StrArr(items) => {
                    out.push(0x90 | (items.len() as u8));
                    for item in items {
                        mp_encode_str(out, item);
                    }
                }
                MockVal::Raw(bytes) => mp_encode_bin(out, bytes),
            }
        }
    }

    fn encode_nt4_frame(topic_id: u64, ts_us: u64, val: &MockVal) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(0x94); // fixarray(4)
        mp_encode_uint(&mut out, topic_id);
        mp_encode_uint(&mut out, ts_us);
        mp_encode_uint(&mut out, val.type_code());
        val.encode_value(&mut out);
        out
    }

    #[derive(Clone)]
    struct MockTopic {
        id: u64,
        name: String,
        type_str: String,
        persistent: bool,
        retained: bool,
        val: MockVal,
    }

    fn fixture_topics() -> Vec<MockTopic> {
        let mut pose_bytes = Vec::with_capacity(24);
        pose_bytes.extend_from_slice(&1.5_f64.to_le_bytes());
        pose_bytes.extend_from_slice(&2.25_f64.to_le_bytes());
        pose_bytes.extend_from_slice(&0.5_f64.to_le_bytes());

        let mut motor_bytes = Vec::with_capacity(12);
        motor_bytes.extend_from_slice(&12.25_f64.to_le_bytes());
        motor_bytes.extend_from_slice(&3_i32.to_le_bytes());

        vec![
            MockTopic {
                id: 1,
                name: "/SmartDashboard/kP".into(),
                type_str: "double".into(),
                persistent: true,
                retained: true,
                val: MockVal::Double(1.5),
            },
            MockTopic {
                id: 2,
                name: "/SmartDashboard/kP2".into(),
                type_str: "double".into(),
                persistent: false,
                retained: true,
                val: MockVal::Double(2.5),
            },
            MockTopic {
                id: 3,
                name: "/SmartDashboard/Enabled".into(),
                type_str: "boolean".into(),
                persistent: false,
                retained: true,
                val: MockVal::Bool(true),
            },
            MockTopic {
                id: 4,
                name: "/SmartDashboard/BadFloat".into(),
                type_str: "double".into(),
                persistent: false,
                retained: true,
                val: MockVal::Double(f64::NAN),
            },
            MockTopic {
                id: 5,
                name: "/SmartDashboard/Pose".into(),
                type_str: "struct:Pose2d".into(),
                persistent: false,
                retained: true,
                val: MockVal::Raw(pose_bytes),
            },
            MockTopic {
                id: 6,
                name: "/.schema/struct:TestMotor".into(),
                type_str: "structschema".into(),
                persistent: false,
                retained: true,
                val: MockVal::Raw(b"double volts;int32 faults".to_vec()),
            },
            MockTopic {
                id: 7,
                name: "/SmartDashboard/Motor".into(),
                type_str: "struct:TestMotor".into(),
                persistent: false,
                retained: true,
                val: MockVal::Raw(motor_bytes),
            },
            MockTopic {
                id: 8,
                name: "/FMSInfo/FMSControlData".into(),
                type_str: "int".into(),
                persistent: false,
                retained: true,
                // enabled (0x01) | autonomous (0x02) | fms_attached (0x10) | ds_attached (0x20)
                val: MockVal::Int(0x33),
            },
            MockTopic {
                id: 9,
                name: "/FMSInfo/IsRedAlliance".into(),
                type_str: "boolean".into(),
                persistent: false,
                retained: true,
                val: MockVal::Bool(true),
            },
            MockTopic {
                id: 10,
                name: "/SmartDashboard/Auto/.type".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("String Chooser".into()),
            },
            MockTopic {
                id: 11,
                name: "/SmartDashboard/Auto/options".into(),
                type_str: "string[]".into(),
                persistent: false,
                retained: true,
                val: MockVal::StrArr(vec!["Left".into(), "Center".into(), "Right".into()]),
            },
            MockTopic {
                id: 12,
                name: "/SmartDashboard/Auto/selected".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("Left".into()),
            },
            MockTopic {
                id: 13,
                name: "/SmartDashboard/Auto/active".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("Center".into()),
            },
            MockTopic {
                id: 14,
                name: "/$internal/meta".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("secret".into()),
            },
        ]
    }

    struct MockServer {
        addr: String,
        subs: Arc<Mutex<Vec<Vec<String>>>>,
        handle: tokio::task::JoinHandle<()>,
    }

    impl Drop for MockServer {
        fn drop(&mut self) {
            self.handle.abort();
        }
    }

    async fn spawn_mock_server(
        topics: Vec<MockTopic>,
        watch_updates: Vec<(u64, MockVal, Duration)>,
    ) -> MockServer {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("local_addr").to_string();
        let subs: Arc<Mutex<Vec<Vec<String>>>> = Arc::new(Mutex::new(Vec::new()));
        let subs_clone = Arc::clone(&subs);

        let handle = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let topics = topics.clone();
                let watch_updates = watch_updates.clone();
                let subs_conn = Arc::clone(&subs_clone);
                tokio::spawn(async move {
                    let mut buf_reader = BufReader::new(stream);
                    let mut key = String::new();
                    let mut proto = "v4.1.networktables.first.wpi.edu".to_string();
                    loop {
                        let mut line = String::new();
                        if buf_reader.read_line(&mut line).await.unwrap_or(0) == 0 {
                            return;
                        }
                        if line == "\r\n" || line == "\n" {
                            break;
                        }
                        if let Some((k, v)) = line.split_once(':') {
                            if k.eq_ignore_ascii_case("sec-websocket-key") {
                                key = v.trim().to_string();
                            } else if k.eq_ignore_ascii_case("sec-websocket-protocol") {
                                if v.contains("v4.1.networktables.first.wpi.edu") {
                                    proto = "v4.1.networktables.first.wpi.edu".into();
                                } else {
                                    proto = "networktables.first.wpi.edu".into();
                                }
                            }
                        }
                    }

                    let accept = ws_accept_key(&key);
                    let resp = format!(
                        "HTTP/1.1 101 Switching Protocols\r\n\
                         Upgrade: websocket\r\n\
                         Connection: Upgrade\r\n\
                         Sec-WebSocket-Accept: {accept}\r\n\
                         Sec-WebSocket-Protocol: {proto}\r\n\r\n"
                    );
                    let mut stream = buf_reader.into_inner();
                    if stream.write_all(resp.as_bytes()).await.is_err() {
                        return;
                    }

                    let (push_tx, mut push_rx) = mpsc::unbounded_channel::<(u64, MockVal)>();
                    let mut updates_spawned = false;

                    loop {
                        tokio::select! {
                            frame = ws_read_frame(&mut stream) => {
                                let Some((opcode, payload)) = frame else {
                                    break;
                                };
                                match opcode {
                                    0x09 => {
                                        if !ws_send_frame(&mut stream, 0x0a, &payload).await {
                                            break;
                                        }
                                    }
                                    0x08 => break,
                                    0x01 => {
                                        let Ok(msgs) = serde_json::from_slice::<Vec<Value>>(&payload) else {
                                            continue;
                                        };
                                        for msg in msgs {
                                            if msg.get("method").and_then(Value::as_str) != Some("subscribe") {
                                                continue;
                                            }
                                            let params = &msg["params"];
                                            let prefixes: Vec<String> = params["topics"]
                                                .as_array()
                                                .map(|arr| {
                                                    arr.iter()
                                                        .filter_map(Value::as_str)
                                                        .map(String::from)
                                                        .collect()
                                                })
                                                .unwrap_or_default();
                                            let topics_only = params["options"]["topicsonly"]
                                                .as_bool()
                                                .unwrap_or(false);
                                            subs_conn.lock().expect("subs").push(prefixes.clone());

                                            let matching: Vec<&MockTopic> = topics
                                                .iter()
                                                .filter(|t| {
                                                    prefixes.iter().any(|p| p.is_empty() || t.name.starts_with(p))
                                                })
                                                .collect();
                                            let announces: Vec<Value> = matching
                                                .iter()
                                                .map(|t| {
                                                    json!({
                                                        "method": "announce",
                                                        "params": {
                                                            "name": t.name,
                                                            "id": t.id,
                                                            "type": t.type_str,
                                                            "properties": {
                                                                "persistent": t.persistent,
                                                                "retained": t.retained,
                                                            },
                                                        },
                                                    })
                                                })
                                                .collect();
                                            if !announces.is_empty() {
                                                let txt = serde_json::to_vec(&announces).expect("json");
                                                if !ws_send_frame(&mut stream, 0x01, &txt).await {
                                                    return;
                                                }
                                            }
                                            if !topics_only {
                                                for (idx, t) in matching.iter().enumerate() {
                                                    let bin = encode_nt4_frame(
                                                        t.id,
                                                        1_000_000 + (idx as u64) * 1000,
                                                        &t.val,
                                                    );
                                                    if !ws_send_frame(&mut stream, 0x02, &bin).await {
                                                        return;
                                                    }
                                                }
                                                if !updates_spawned && !watch_updates.is_empty() {
                                                    updates_spawned = true;
                                                    let tx = push_tx.clone();
                                                    let scheduled = watch_updates.clone();
                                                    tokio::spawn(async move {
                                                        for (id, val, delay) in scheduled {
                                                            tokio::time::sleep(delay).await;
                                                            if tx.send((id, val)).is_err() {
                                                                break;
                                                            }
                                                        }
                                                    });
                                                }
                                            }
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            Some((id, val)) = push_rx.recv() => {
                                let ts = 2_000_000 + (id * 1000);
                                let bin = encode_nt4_frame(id, ts, &val);
                                if !ws_send_frame(&mut stream, 0x02, &bin).await {
                                    break;
                                }
                            }
                        }
                    }
                });
            }
        });

        MockServer { addr, subs, handle }
    }

    fn temp_config_path(label: &str) -> PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("time")
            .as_nanos();
        std::env::temp_dir().join(format!(
            "riont-cli-cmd-{label}-{}-{nanos}.json",
            std::process::id()
        ))
    }

    #[tokio::test(flavor = "current_thread")]
    async fn status_connected_and_fms_decoded() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (res, lines) = capture_stdout(|| cmd_status(nt_args(Some(&srv.addr)), false)).await;
        assert_eq!(res.expect("status ok"), EXIT_OK);
        assert_eq!(lines.len(), 1);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["connected"], true);
        assert_eq!(v["target"], srv.addr);
        assert_eq!(v["target_source"], "flag");
        assert_eq!(v["control_system"], "roborio");
        assert!(v["wpilib_version"].is_null());
        assert_eq!(v["fms"]["is_red_alliance"], true);
        assert_eq!(v["fms"]["mode"], "auto");
        assert_eq!(v["fms"]["control"]["fms_attached"], true);
        assert!(v["topic_count"].as_u64().expect("topic_count") >= 10);
        assert_eq!(v["internal_topic_count"], 3); // .schema, Auto/.type, $internal
    }

    #[tokio::test(flavor = "current_thread")]
    async fn status_systemcore_2027_decodes_control_word_and_version() {
        let op_mode_hash = 0x1122_3344u64;
        // Utility (robot_mode=3) | enabled (bit 58) | ds_attached (bit 61).
        let cw: u64 = op_mode_hash | (3u64 << 56) | (1u64 << 58) | (1u64 << 61);
        let topics = vec![
            MockTopic {
                id: 1,
                name: "/Robot/WPILibVersion".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("2027.1.0".into()),
            },
            MockTopic {
                id: 2,
                name: "/DriverStation/ControlWord".into(),
                type_str: "struct:ControlWord".into(),
                persistent: false,
                retained: true,
                val: MockVal::Raw(cw.to_le_bytes().to_vec()),
            },
            MockTopic {
                id: 3,
                name: "/DriverStation/AllianceStationID".into(),
                type_str: "int".into(),
                persistent: false,
                retained: true,
                val: MockVal::Int(5),
            },
            MockTopic {
                id: 4,
                name: "/DriverStation/OpMode".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("TestUtility".into()),
            },
            MockTopic {
                id: 5,
                name: "/DriverStation/GameData".into(),
                type_str: "string".into(),
                persistent: false,
                retained: true,
                val: MockVal::Str("RBR".into()),
            },
        ];

        let srv = spawn_mock_server(topics, vec![]).await;
        let (res, lines) = capture_stdout(|| cmd_status(nt_args(Some(&srv.addr)), false)).await;
        assert_eq!(res.expect("status ok"), EXIT_OK);
        assert_eq!(lines.len(), 1);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["connected"], true);
        assert_eq!(v["control_system"], "systemcore");
        assert_eq!(v["wpilib_version"], "2027.1.0");
        assert_eq!(v["fms"]["mode"], "utility");
        assert_eq!(v["fms"]["control"]["mode"], "utility");
        assert_eq!(v["fms"]["control"]["test"], true);
        assert_eq!(v["fms"]["control"]["op_mode_hash"], op_mode_hash);
        assert_eq!(v["fms"]["is_red_alliance"], false);
        assert_eq!(v["fms"]["station_number"], 2);
        assert_eq!(v["fms"]["alliance_station_id"], 5);
        assert_eq!(v["fms"]["op_mode"], "TestUtility");
        assert_eq!(v["fms"]["game_data"], "RBR");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn status_refused_prints_json_to_stdout_and_exits_3() {
        let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
        let addr = listener.local_addr().expect("addr").to_string();
        drop(listener);

        let (res, lines) = capture_stdout(|| cmd_status(nt_args(Some(&addr)), false)).await;
        assert_eq!(res.expect("status handled"), EXIT_CONNECT);
        assert_eq!(lines.len(), 1);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["connected"], false);
        assert_eq!(v["target"], addr);
        assert!(v["error"]["code"].is_string());
        assert!(v["error"]["message"].is_string());
        assert!(v["error"]["hint"].is_string());
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tree_depth_2_hides_internal_by_default() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (res, lines) =
            capture_stdout(|| cmd_tree(nt_args(Some(&srv.addr)), None, 2, false, 200, false)).await;
        assert_eq!(res.expect("tree ok"), EXIT_OK);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["depth"], 2);
        assert_eq!(v["hidden_internal"], 3);
        let nodes = v["nodes"].as_array().expect("nodes");
        assert!(!nodes.iter().any(|n| {
            let name = n["name"].as_str().unwrap_or("");
            name.starts_with('.') || name.starts_with('$')
        }));
        let sd = nodes
            .iter()
            .find(|n| n["name"] == "SmartDashboard")
            .expect("SmartDashboard");
        let auto = sd["children"]
            .as_array()
            .expect("sd children")
            .iter()
            .find(|n| n["name"] == "Auto")
            .expect("Auto dir");
        assert_eq!(auto["kind"], "dir");
        assert_eq!(auto["children"], json!([]));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn ls_search_type_and_include_internal() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;

        let (res, lines) = capture_stdout(|| {
            cmd_ls(
                nt_args(Some(&srv.addr)),
                None,
                Some("kp".into()),
                Some("double".into()),
                false,
                200,
                false,
            )
        })
        .await;
        assert_eq!(res.expect("ls ok"), EXIT_OK);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        let names: Vec<&str> = v["topics"]
            .as_array()
            .expect("topics")
            .iter()
            .map(|t| t["name"].as_str().expect("name"))
            .collect();
        assert!(names.contains(&"SmartDashboard/kP"));
        assert!(names.contains(&"SmartDashboard/kP2"));

        let (res2, lines2) =
            capture_stdout(|| cmd_ls(nt_args(Some(&srv.addr)), None, None, None, true, 200, false))
                .await;
        assert_eq!(res2.expect("ls internal ok"), EXIT_OK);
        let v2: Value = serde_json::from_str(&lines2[0]).expect("json");
        let names2: Vec<&str> = v2["topics"]
            .as_array()
            .expect("topics")
            .iter()
            .map(|t| t["name"].as_str().expect("name"))
            .collect();
        assert!(names2.contains(&"$internal/meta"));
        assert!(names2.contains(&".schema/struct:TestMotor"));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn get_exact_does_not_leak_sibling_and_decodes_nan_and_custom_struct() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (res, lines) = capture_stdout(|| {
            cmd_get(
                nt_args(Some(&srv.addr)),
                vec![
                    "SmartDashboard/kP".into(),
                    "SmartDashboard/BadFloat".into(),
                    "SmartDashboard/Motor".into(),
                    "SmartDashboard/Pose".into(),
                ],
                false,
                32,
                false,
                false,
                None,
                false,
            )
        })
        .await;
        assert_eq!(res.expect("get ok"), EXIT_OK);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        let topics = v["topics"].as_array().expect("topics");
        let names: Vec<&str> = topics
            .iter()
            .map(|t| t["name"].as_str().expect("name"))
            .collect();
        assert!(names.contains(&"SmartDashboard/kP"));
        assert!(!names.contains(&"SmartDashboard/kP2"));

        let bad = topics
            .iter()
            .find(|t| t["name"] == "SmartDashboard/BadFloat")
            .expect("BadFloat");
        assert_eq!(bad["value"], "NaN");

        let motor = topics
            .iter()
            .find(|t| t["name"] == "SmartDashboard/Motor")
            .expect("Motor");
        assert_eq!(motor["decoded"]["struct_name"], "TestMotor");
        assert_eq!(motor["decoded"]["value"]["volts"], 12.25);
        assert_eq!(motor["decoded"]["value"]["faults"], 3);

        let pose = topics
            .iter()
            .find(|t| t["name"] == "SmartDashboard/Pose")
            .expect("Pose");
        assert_eq!(pose["value"]["x_m"], 1.5);
        assert_eq!(pose["value"]["y_m"], 2.25);

        {
            let subs = srv.subs.lock().expect("subs");
            assert!(subs
                .iter()
                .any(|p| p.iter().any(|s| s == "/.schema/struct:")));
        }

        let (miss_res, miss_lines) = capture_stdout(|| {
            cmd_get(
                nt_args(Some(&srv.addr)),
                vec!["SmartDashboard/DoesNotExist".into()],
                false,
                32,
                false,
                false,
                None,
                false,
            )
        })
        .await;
        assert_eq!(miss_res.expect("missing exits 4"), EXIT_NOT_FOUND);
        let mv: Value = serde_json::from_str(&miss_lines[0]).expect("json");
        assert_eq!(mv["missing"], json!(["SmartDashboard/DoesNotExist"]));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn watch_count_and_changes_only_emit_ndjson_and_done() {
        let updates = vec![
            (1, MockVal::Double(1.5), Duration::from_millis(250)), // duplicate -> skipped
            (1, MockVal::Double(3.25), Duration::from_millis(100)), // changed -> emitted
        ];
        let srv = spawn_mock_server(fixture_topics(), updates).await;
        let args = NtArgs {
            target: Some(srv.addr.clone()),
            timeout: "3s".into(),
            settle: "80ms".into(),
        };
        let (res, lines) = capture_stdout(|| {
            cmd_watch(
                args,
                vec!["SmartDashboard/kP".into()],
                "3s".into(),
                Some(2),
                false,
                true,
                "20ms".into(),
                false,
                32,
                false,
                false,
            )
        })
        .await;
        assert_eq!(res.expect("watch ok"), EXIT_OK);
        assert_eq!(
            lines.len(),
            3,
            "expected snapshot, update, done; got {lines:?}"
        );

        let ev1: Value = serde_json::from_str(&lines[0]).expect("ev1");
        let ev2: Value = serde_json::from_str(&lines[1]).expect("ev2");
        let done: Value = serde_json::from_str(&lines[2]).expect("done");
        assert_eq!(ev1["event"], "snapshot");
        assert_eq!(ev1["topic"], "SmartDashboard/kP");
        assert_eq!(ev1["value"], 1.5);
        assert_eq!(ev1["seq"], 1);
        assert_eq!(ev2["event"], "update");
        assert_eq!(ev2["value"], 3.25);
        assert_eq!(ev2["seq"], 2);
        assert_eq!(done["event"], "done");
        assert_eq!(done["reason"], "count");
        assert_eq!(done["events"], 2);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn choosers_detects_mismatch() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (res, lines) = capture_stdout(|| cmd_choosers(nt_args(Some(&srv.addr)), false)).await;
        assert_eq!(res.expect("choosers ok"), EXIT_OK);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        let arr = v["choosers"].as_array().expect("choosers");
        assert_eq!(arr.len(), 1);
        assert_eq!(arr[0]["path"], "SmartDashboard/Auto");
        assert_eq!(arr[0]["selected"], "Left");
        assert_eq!(arr[0]["active"], "Center");
        assert_eq!(arr[0]["effective"], "Center");
        assert_eq!(arr[0]["mismatch"], true);
    }

    #[tokio::test(flavor = "current_thread")]
    async fn schema_builtin_offline_and_server_provenance() {
        let (off_res, off_lines) =
            capture_stdout(|| cmd_schema(nt_args(None), Some("struct:Pose2d".into()), true, false))
                .await;
        assert_eq!(off_res.expect("offline builtin ok"), EXIT_OK);
        let ov: Value = serde_json::from_str(&off_lines[0]).expect("json");
        assert_eq!(ov["name"], "Pose2d");
        assert_eq!(ov["source"], "builtin");
        assert_eq!(ov["byte_size"], 24);
        assert!(ov["raw_idl"].is_null());

        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (srv_res, srv_lines) = capture_stdout(|| {
            cmd_schema(
                nt_args(Some(&srv.addr)),
                Some("TestMotor".into()),
                false,
                false,
            )
        })
        .await;
        assert_eq!(srv_res.expect("server schema ok"), EXIT_OK);
        let sv: Value = serde_json::from_str(&srv_lines[0]).expect("json");
        assert_eq!(sv["name"], "TestMotor");
        assert_eq!(sv["source"], "server");
        assert_eq!(sv["byte_size"], 12);
        assert_eq!(sv["raw_idl"], "double volts;int32 faults");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn cli_commands_never_modify_or_create_config() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;

        let existing = temp_config_path("existing");
        let original = format!(r#"{{"last_target":"{}"}}"#, srv.addr);
        std::fs::write(&existing, &original).expect("write temp config");
        crate::config::set_test_path(existing.clone());

        let (r1, _) = capture_stdout(|| cmd_status(nt_args(None), false)).await;
        assert_eq!(r1.expect("status"), EXIT_OK);
        let (r2, _) = capture_stdout(|| cmd_tree(nt_args(None), None, 2, false, 200, false)).await;
        assert_eq!(r2.expect("tree"), EXIT_OK);
        let (r3, _) =
            capture_stdout(|| cmd_ls(nt_args(None), None, None, None, false, 200, false)).await;
        assert_eq!(r3.expect("ls"), EXIT_OK);
        let (r4, _) = capture_stdout(|| {
            cmd_get(
                nt_args(None),
                vec!["SmartDashboard/kP".into()],
                false,
                32,
                false,
                false,
                None,
                false,
            )
        })
        .await;
        assert_eq!(r4.expect("get"), EXIT_OK);
        let (r5, _) = capture_stdout(|| {
            cmd_watch(
                nt_args(None),
                vec!["SmartDashboard/kP".into()],
                "1s".into(),
                Some(1),
                false,
                false,
                "20ms".into(),
                false,
                32,
                false,
                false,
            )
        })
        .await;
        assert_eq!(r5.expect("watch"), EXIT_OK);
        let (r6, _) = capture_stdout(|| cmd_choosers(nt_args(None), false)).await;
        assert_eq!(r6.expect("choosers"), EXIT_OK);
        let (r7, _) = capture_stdout(|| cmd_schema(nt_args(None), None, false, false)).await;
        assert_eq!(r7.expect("schema"), EXIT_OK);

        let after = std::fs::read_to_string(&existing).expect("read back");
        assert_eq!(after, original);
        let _ = std::fs::remove_file(&existing);

        let absent = temp_config_path("absent");
        let _ = std::fs::remove_file(&absent);
        crate::config::set_test_path(absent.clone());
        let (r8, _) = capture_stdout(|| cmd_status(nt_args(Some(&srv.addr)), false)).await;
        assert_eq!(r8.expect("status with explicit target"), EXIT_OK);
        assert!(!absent.exists(), "CLI must not create config file");
    }

    #[tokio::test(flavor = "current_thread")]
    async fn tree_limit_is_breadth_first() {
        let mut topics = Vec::new();
        let mut id = 1u64;
        for i in 0..210 {
            topics.push(MockTopic {
                id,
                name: format!("/AdvantageKit/Signal_{i:03}"),
                type_str: "double".into(),
                persistent: false,
                retained: true,
                val: MockVal::Double(i as f64),
            });
            id += 1;
        }
        for name in [
            "/Drive/Pose",
            "/FMSInfo/IsRedAlliance",
            "/SmartDashboard/kP",
            "/Vision/tx",
        ] {
            topics.push(MockTopic {
                id,
                name: name.into(),
                type_str: "double".into(),
                persistent: false,
                retained: true,
                val: MockVal::Double(0.0),
            });
            id += 1;
        }

        let srv = spawn_mock_server(topics, vec![]).await;
        let (res, lines) =
            capture_stdout(|| cmd_tree(nt_args(Some(&srv.addr)), None, 2, false, 200, false)).await;
        assert_eq!(res.expect("tree ok"), EXIT_OK);
        let v: Value = serde_json::from_str(&lines[0]).expect("json");
        assert_eq!(v["truncated"], true);
        let top_names: Vec<&str> = v["nodes"]
            .as_array()
            .expect("nodes")
            .iter()
            .map(|n| n["name"].as_str().expect("name"))
            .collect();
        for expected in [
            "AdvantageKit",
            "Drive",
            "FMSInfo",
            "SmartDashboard",
            "Vision",
        ] {
            assert!(
                top_names.contains(&expected),
                "expected top-level {expected} in {top_names:?}"
            );
        }
    }

    #[test]
    fn build_targeted_prefixes_avoids_wildcards_in_type_topic() {
        let entries =
            compile_patterns(vec!["SmartDashboard/Field/*/Robot".into()]).expect("compile pattern");
        let prefixes = build_targeted_prefixes(&entries);
        assert_eq!(
            prefixes,
            vec![
                "/SmartDashboard/Field",
                "/SmartDashboard/.type",
                "/.schema/struct:",
            ]
        );
        assert!(prefixes.iter().all(|p| !p.contains('*')));
    }

    #[tokio::test(flavor = "current_thread")]
    async fn watch_duration_overflow_returns_usage_error() {
        for raw_duration in ["10000000000000000000s", "18446744073709551615ms"] {
            let err = cmd_watch(
                nt_args(Some("127.0.0.1:5810")),
                vec!["SmartDashboard/kP".into()],
                raw_duration.into(),
                None,
                false,
                false,
                "20ms".into(),
                false,
                32,
                false,
                false,
            )
            .await
            .expect_err("overflow duration must fail");
            assert_eq!(
                err.exit_code,
                crate::cli::session::EXIT_USAGE,
                "duration {raw_duration} must return EXIT_USAGE"
            );
        }
    }

    #[tokio::test(flavor = "current_thread")]
    async fn watch_count_zero_emits_done_immediately() {
        let srv = spawn_mock_server(fixture_topics(), vec![]).await;
        let (res, lines) = capture_stdout(|| {
            cmd_watch(
                nt_args(Some(&srv.addr)),
                vec!["SmartDashboard/kP".into()],
                "3s".into(),
                Some(0),
                false,
                false,
                "20ms".into(),
                false,
                32,
                false,
                false,
            )
        })
        .await;
        assert_eq!(res.expect("watch count 0 ok"), EXIT_OK);
        assert_eq!(lines.len(), 1);
        let done: Value = serde_json::from_str(&lines[0]).expect("done json");
        assert_eq!(done["event"], "done");
        assert_eq!(done["reason"], "count");
        assert_eq!(done["events"], 0);
    }
}
