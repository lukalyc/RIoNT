//! Embedded Agent Skill management (`riont skill`).
//!
//! Runs completely synchronously without initializing Tokio or calling
//! `Config::load()` so it remains usable even if `config.json` is corrupt.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Write as _;
use std::fs;
use std::io::{self, BufRead, IsTerminal, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{json, Value};

use crate::cli::json::{write_error_json, write_json_line};
use crate::cli::session::{EXIT_OK, EXIT_USAGE};

/// Embedded `SKILL.md` shipped inside the `riont` binary.
pub const EMBEDDED_SKILL: &str = include_str!("../../skills/riont/SKILL.md");

const SKILL_NAME: &str = "riont";
const SKILL_FILE_NAME: &str = "SKILL.md";
const MARKER_PREFIX: &str = "\n<!-- riont-skill-sha256: ";
const MARKER_SUFFIX: &str = " -->";
const AGENT_ROOT_NAMES: &[&str] = &[".agents", ".claude", ".codex", ".cursor", ".gemini"];
const MAX_SKILL_FILE_BYTES: u64 = 1024 * 1024;

/// Global agent skill install targets accepted by `--agent`.
#[derive(clap::ValueEnum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SkillAgentArg {
    Agents,
    Claude,
    Codex,
    Cursor,
    Gemini,
    Antigravity,
    All,
}

/// Subcommands under `riont skill`.
#[derive(clap::Subcommand, Debug)]
pub enum SkillCommand {
    /// Output the embedded RIONT `SKILL.md` verbatim to stdout.
    Print,
    /// Install the embedded RIONT agent skill.
    Install {
        /// Install into `<cwd>/.agents/skills/riont/SKILL.md`.
        #[arg(long)]
        project: bool,
        /// Install into global agent skill directory(ies).
        #[arg(long)]
        global: bool,
        /// Global agent target(s) to install for (repeatable; implies --global).
        #[arg(long = "agent")]
        agents: Vec<SkillAgentArg>,
        /// Custom skills parent directory (writes `<dir>/riont/SKILL.md`).
        #[arg(long)]
        dir: Option<String>,
        /// Automatically confirm creating `.agents` and upgrading outdated installs.
        #[arg(short = 'y', long)]
        yes: bool,
        /// Overwrite locally modified files or symlinks.
        #[arg(long)]
        force: bool,
        /// Show planned actions without writing files.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
    /// Report install status JSON for project and all global targets.
    Status {
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Uninstall the RIONT agent skill.
    Uninstall {
        /// Uninstall from `<cwd>/.agents/skills/riont/SKILL.md`.
        #[arg(long)]
        project: bool,
        /// Uninstall from global agent skill directory(ies).
        #[arg(long)]
        global: bool,
        /// Global agent target(s) to uninstall for (repeatable; implies --global).
        #[arg(long = "agent")]
        agents: Vec<SkillAgentArg>,
        /// Custom skills parent directory (targets `<dir>/riont/SKILL.md`).
        #[arg(long)]
        dir: Option<String>,
        /// Accepted for CLI symmetry (does not bypass --force for modified files or symlinks).
        #[arg(short = 'y', long)]
        yes: bool,
        /// Remove locally modified files or symlinks.
        #[arg(long)]
        force: bool,
        /// Show planned actions without modifying files.
        #[arg(long = "dry-run")]
        dry_run: bool,
    },
}

struct GlobalAgentDef {
    id: &'static str,
    label: &'static str,
    arg: SkillAgentArg,
    skills_rel: &'static [&'static str],
}

const GLOBAL_AGENTS: &[GlobalAgentDef] = &[
    GlobalAgentDef {
        id: "agents",
        label: "Generic (.agents)",
        arg: SkillAgentArg::Agents,
        skills_rel: &[".agents", "skills"],
    },
    GlobalAgentDef {
        id: "claude",
        label: "Claude Code",
        arg: SkillAgentArg::Claude,
        skills_rel: &[".claude", "skills"],
    },
    GlobalAgentDef {
        id: "codex",
        label: "Codex",
        arg: SkillAgentArg::Codex,
        skills_rel: &[".codex", "skills"],
    },
    GlobalAgentDef {
        id: "cursor",
        label: "Cursor",
        arg: SkillAgentArg::Cursor,
        skills_rel: &[".cursor", "skills"],
    },
    GlobalAgentDef {
        id: "gemini",
        label: "Gemini CLI",
        arg: SkillAgentArg::Gemini,
        skills_rel: &[".gemini", "skills"],
    },
    GlobalAgentDef {
        id: "antigravity",
        label: "Antigravity",
        arg: SkillAgentArg::Antigravity,
        skills_rel: &[".gemini", "config", "skills"],
    },
];

#[derive(Debug, Clone)]
struct ActionOptions {
    project: bool,
    global: bool,
    agents: Vec<SkillAgentArg>,
    dir: Option<String>,
    yes: bool,
    force: bool,
    dry_run: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct SkillTarget {
    scope: &'static str,
    id: String,
    label: String,
    path: PathBuf,
    warn_agent_root: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InstallStatus {
    NotInstalled,
    Installed,
    Outdated,
    Modified,
    Symlink,
    Error,
}

impl InstallStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::NotInstalled => "not_installed",
            Self::Installed => "installed",
            Self::Outdated => "outdated",
            Self::Modified => "modified",
            Self::Symlink => "symlink",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone)]
struct Inspection {
    status: InstallStatus,
    installed_sha256: Option<String>,
    is_dir: bool,
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProjectAgentsInfo {
    local_agents_exists: bool,
    ancestor_agents: Option<PathBuf>,
    git_root: Option<PathBuf>,
}

struct EnvContext {
    cwd: Option<PathBuf>,
    home: Result<PathBuf, String>,
    is_tty: bool,
    stderr_is_tty: bool,
}

impl EnvContext {
    fn from_process() -> Self {
        Self {
            cwd: std::env::current_dir().ok(),
            home: resolve_home_dir(),
            is_tty: io::stdin().is_terminal(),
            stderr_is_tty: io::stderr().is_terminal(),
        }
    }
}

struct ActionOutcome {
    exit_code: i32,
    payload: Option<Value>,
}

enum ReadOutcome {
    Line(String),
    Cancelled,
}

enum CustomDirResult {
    Selected(SkillTarget),
    Cancelled,
}

/// Entry point for `riont skill ...` (synchronous, no Tokio, no config loading).
pub fn run(cmd: SkillCommand) -> i32 {
    match cmd {
        SkillCommand::Print => run_print(&mut io::stdout().lock()),
        SkillCommand::Status { pretty } => {
            let env = EnvContext::from_process();
            let payload = build_status_json(&env);
            let mut stdout = io::stdout().lock();
            match write_json_line(&mut stdout, &payload, pretty) {
                Ok(_) => EXIT_OK,
                Err(err) => {
                    write_error_json(
                        "io_error",
                        None,
                        None,
                        &format!("failed to write skill status: {err}"),
                        None,
                    );
                    1
                }
            }
        }
        SkillCommand::Install {
            project,
            global,
            agents,
            dir,
            yes,
            force,
            dry_run,
        } => {
            let opts = ActionOptions {
                project,
                global,
                agents,
                dir,
                yes,
                force,
                dry_run,
            };
            let env = EnvContext::from_process();
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            let mut stderr = io::stderr().lock();
            let outcome = execute_install(&opts, &env, &mut reader, &mut stderr);
            finish_action(outcome, env.stderr_is_tty, &mut stderr)
        }
        SkillCommand::Uninstall {
            project,
            global,
            agents,
            dir,
            yes,
            force,
            dry_run,
        } => {
            let opts = ActionOptions {
                project,
                global,
                agents,
                dir,
                yes,
                force,
                dry_run,
            };
            let env = EnvContext::from_process();
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            let mut stderr = io::stderr().lock();
            let outcome = execute_uninstall(&opts, &env, &mut reader, &mut stderr);
            finish_action(outcome, env.stderr_is_tty, &mut stderr)
        }
    }
}

fn finish_action(outcome: ActionOutcome, show_summary: bool, stderr: &mut impl Write) -> i32 {
    let mut stdout = io::stdout().lock();
    finish_action_with(outcome, show_summary, &mut stdout, stderr)
}

fn finish_action_with(
    outcome: ActionOutcome,
    show_summary: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> i32 {
    if let Some(payload) = outcome.payload {
        match write_json_line(stdout, &payload, false) {
            Ok(true) => {
                if show_summary {
                    let _ = write_action_summary(&payload, stderr);
                }
            }
            Ok(false) => {}
            Err(err) => {
                write_error_json(
                    "io_error",
                    None,
                    None,
                    &format!("failed to write command output: {err}"),
                    None,
                );
                return 1;
            }
        }
    }
    outcome.exit_code
}

fn write_action_summary(payload: &Value, writer: &mut impl Write) -> io::Result<()> {
    let Some(results) = payload.get("results").and_then(Value::as_array) else {
        return Ok(());
    };
    if results.is_empty() {
        return Ok(());
    }
    for entry in results {
        let action = entry.get("action").and_then(Value::as_str).unwrap_or("");
        let label = entry.get("label").and_then(Value::as_str).unwrap_or("");
        let path = entry.get("path").and_then(Value::as_str).unwrap_or("");
        let msg = entry
            .get("message")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty());

        let (prefix, show_msg) = match action {
            "installed" => ("Success: Installed RIONT agent skill", false),
            "upgraded" => ("Success: Upgraded RIONT agent skill", false),
            "overwritten" => ("Success: Overwrote RIONT agent skill", false),
            "replaced_symlink" => (
                "Success: Replaced symlink and installed RIONT agent skill",
                false,
            ),
            "up_to_date" => ("Success: RIONT agent skill already up to date", false),
            "removed" | "removed_forced" => ("Success: Removed RIONT agent skill", false),
            "removed_symlink" => ("Success: Removed RIONT agent skill symlink", false),
            "would_install" => ("Dry run: Would install RIONT agent skill", true),
            "would_upgrade" => ("Dry run: Would upgrade RIONT agent skill", true),
            "would_overwrite" => ("Dry run: Would overwrite RIONT agent skill", true),
            "would_replace_symlink" => {
                ("Dry run: Would replace symlink for RIONT agent skill", true)
            }
            "would_remove" => ("Dry run: Would remove RIONT agent skill", true),
            "not_installed" => ("Not installed", false),
            "skipped" => ("Skipped", true),
            "refused" => ("Refused", true),
            "error" => ("Error", true),
            other => (other, true),
        };

        if show_msg {
            if let Some(m) = msg {
                writeln!(writer, "{prefix} ({label}): {path} — {m}")?;
                continue;
            }
        }
        writeln!(writer, "{prefix} ({label}): {path}")?;
    }
    writer.flush()
}

fn run_print(out: &mut impl Write) -> i32 {
    let lf = normalize_lf(EMBEDDED_SKILL);
    match out.write_all(lf.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => EXIT_OK,
        Err(err) if err.kind() == io::ErrorKind::BrokenPipe => EXIT_OK,
        Err(err) => {
            write_error_json(
                "io_error",
                None,
                None,
                &format!("failed to write SKILL.md to stdout: {err}"),
                None,
            );
            1
        }
    }
}

// ---------------------------------------------------------------------------
// Content normalization, integrity marker, and zero-dep SHA-256 (FIPS 180-4)
// ---------------------------------------------------------------------------

fn normalize_lf(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn canonical_body(raw: &str) -> String {
    let lf = normalize_lf(raw);
    lf.strip_suffix('\n').unwrap_or(&lf).to_string()
}

fn embedded_hash() -> String {
    let body = canonical_body(EMBEDDED_SKILL);
    sha256_hex(body.as_bytes())
}

fn format_installed_content(raw_skill: &str) -> (String, String) {
    let body = canonical_body(raw_skill);
    let hash = sha256_hex(body.as_bytes());
    let content = format!("{body}\n\n<!-- riont-skill-sha256: {hash} -->\n");
    (content, hash)
}

fn parse_marker_and_body(content: &str) -> Option<(&str, &str)> {
    let trimmed = content.trim_end();
    let (before_marker, after_prefix) = trimmed.rsplit_once(MARKER_PREFIX)?;
    let hash = after_prefix.strip_suffix(MARKER_SUFFIX)?;
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    // Strip the single blank-line separator added between body and marker on install.
    let body = before_marker.strip_suffix('\n')?;
    Some((body, hash))
}

fn inspect_skill_file(path: &Path, current_hash: &str) -> Inspection {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            return Inspection {
                status: InstallStatus::NotInstalled,
                installed_sha256: None,
                is_dir: false,
                error: None,
            };
        }
        Err(err) => {
            return Inspection {
                status: InstallStatus::Error,
                installed_sha256: None,
                is_dir: false,
                error: Some(err.to_string()),
            };
        }
    };

    if meta.file_type().is_symlink() {
        return Inspection {
            status: InstallStatus::Symlink,
            installed_sha256: None,
            is_dir: false,
            error: None,
        };
    }

    if meta.is_dir() {
        return Inspection {
            status: InstallStatus::Modified,
            installed_sha256: None,
            is_dir: true,
            error: Some("destination is a directory, not a file".to_string()),
        };
    }

    if !meta.is_file() {
        return Inspection {
            status: InstallStatus::Error,
            installed_sha256: None,
            is_dir: false,
            error: Some("destination is not a regular file".to_string()),
        };
    }

    if meta.len() > MAX_SKILL_FILE_BYTES {
        return Inspection {
            status: InstallStatus::Modified,
            installed_sha256: None,
            is_dir: false,
            error: None,
        };
    }

    let bytes = match fs::read(path) {
        Ok(b) => b,
        Err(err) => {
            return Inspection {
                status: InstallStatus::Error,
                installed_sha256: None,
                is_dir: false,
                error: Some(err.to_string()),
            };
        }
    };

    let Ok(text) = std::str::from_utf8(&bytes) else {
        return Inspection {
            status: InstallStatus::Modified,
            installed_sha256: None,
            is_dir: false,
            error: None,
        };
    };

    let lf = normalize_lf(text);
    let Some((body, marker_hash)) = parse_marker_and_body(&lf) else {
        return Inspection {
            status: InstallStatus::Modified,
            installed_sha256: None,
            is_dir: false,
            error: None,
        };
    };

    if sha256_hex(body.as_bytes()) != marker_hash {
        return Inspection {
            status: InstallStatus::Modified,
            installed_sha256: Some(marker_hash.to_string()),
            is_dir: false,
            error: None,
        };
    }

    let status = if marker_hash == current_hash {
        InstallStatus::Installed
    } else {
        InstallStatus::Outdated
    };
    Inspection {
        status,
        installed_sha256: Some(marker_hash.to_string()),
        is_dir: false,
        error: None,
    }
}

const SHA256_INIT: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut state = SHA256_INIT;
    let bit_len = (data.len() as u64) * 8;
    let mut padded = Vec::with_capacity(data.len() + 72);
    padded.extend_from_slice(data);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 64];
    for chunk in padded.as_chunks::<64>().0 {
        for (slot, word) in w[..16].iter_mut().zip(chunk.as_chunks::<4>().0) {
            *slot = u32::from_be_bytes(*word);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }

        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = state;
        for i in 0..64 {
            let big_s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = h
                .wrapping_add(big_s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let big_s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = big_s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
        state[4] = state[4].wrapping_add(e);
        state[5] = state[5].wrapping_add(f);
        state[6] = state[6].wrapping_add(g);
        state[7] = state[7].wrapping_add(h);
    }

    let mut hex = String::with_capacity(64);
    for word in state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

// ---------------------------------------------------------------------------
// Home directory, tilde expansion, path normalization, and target resolution
// ---------------------------------------------------------------------------

fn non_empty_env(key: &str) -> Option<OsString> {
    std::env::var_os(key).filter(|v| !v.is_empty())
}

fn resolve_home_dir() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        if let Some(p) = non_empty_env("USERPROFILE") {
            return Ok(PathBuf::from(p));
        }
        if let (Some(drive), Some(path)) = (non_empty_env("HOMEDRIVE"), non_empty_env("HOMEPATH")) {
            let mut combined = drive;
            combined.push(path);
            return Ok(PathBuf::from(combined));
        }
        if let Some(p) = non_empty_env("HOME") {
            return Ok(PathBuf::from(p));
        }
        Err(
            "could not resolve home directory (USERPROFILE, HOMEDRIVE/HOMEPATH, and HOME are unset or empty)"
                .to_string(),
        )
    }
    #[cfg(not(windows))]
    {
        if let Some(p) = non_empty_env("HOME") {
            return Ok(PathBuf::from(p));
        }
        Err("could not resolve home directory (HOME is unset or empty)".to_string())
    }
}

fn expand_tilde(raw: &str, home: Option<&Path>) -> Result<PathBuf, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("directory path must not be empty".to_string());
    }
    if trimmed == "~" {
        return home
            .map(Path::to_path_buf)
            .ok_or_else(|| "cannot expand '~': home directory is unavailable".to_string());
    }
    if let Some(rest) = trimmed
        .strip_prefix("~/")
        .or_else(|| trimmed.strip_prefix("~\\"))
    {
        let base =
            home.ok_or_else(|| "cannot expand '~/': home directory is unavailable".to_string())?;
        let rest = rest.trim_start_matches(['/', '\\']);
        if rest.is_empty() {
            return Ok(base.to_path_buf());
        }
        if matches!(
            Path::new(rest).components().next(),
            Some(Component::Prefix(_) | Component::RootDir)
        ) {
            return Err("invalid path after '~/'".to_string());
        }
        return Ok(base.join(rest));
    }
    if trimmed.starts_with('~') {
        return Err("expanding '~user' is not supported; pass an explicit path".to_string());
    }
    Ok(PathBuf::from(trimmed))
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(out.components().next_back(), Some(Component::RootDir)) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    if out.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        out
    }
}

fn names_equal_for_platform(a: &str, b: &str) -> bool {
    if cfg!(any(windows, target_os = "macos")) {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn path_dedup_key(path: &Path) -> String {
    let norm = normalize_path(path);
    let s = norm.to_string_lossy();
    #[cfg(windows)]
    {
        s.replace('\\', "/").to_ascii_lowercase()
    }
    #[cfg(target_os = "macos")]
    {
        s.to_ascii_lowercase()
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        s.into_owned()
    }
}

fn join_components(base: &Path, parts: &[&str]) -> PathBuf {
    let mut p = base.to_path_buf();
    for part in parts {
        p.push(part);
    }
    p
}

fn project_skill_path(cwd: &Path) -> PathBuf {
    normalize_path(&join_components(
        cwd,
        &[".agents", "skills", SKILL_NAME, SKILL_FILE_NAME],
    ))
}

fn global_skill_path(home: &Path, def: &GlobalAgentDef) -> PathBuf {
    normalize_path(
        &join_components(home, def.skills_rel)
            .join(SKILL_NAME)
            .join(SKILL_FILE_NAME),
    )
}

fn ends_with_skills_riont(path: &Path) -> bool {
    let mut comps = path.components().rev();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(last)), Some(Component::Normal(prev))) => {
            names_equal_for_platform(&prev.to_string_lossy(), "skills")
                && names_equal_for_platform(&last.to_string_lossy(), SKILL_NAME)
        }
        _ => false,
    }
}

fn is_agent_root_dir(path: &Path) -> bool {
    let Some(Component::Normal(last)) = path.components().next_back() else {
        return false;
    };
    let name = last.to_string_lossy();
    AGENT_ROOT_NAMES
        .iter()
        .any(|root| names_equal_for_platform(&name, root))
}

fn resolve_custom_dir(
    raw: &str,
    cwd: Option<&Path>,
    home: Option<&Path>,
) -> Result<SkillTarget, String> {
    let expanded = expand_tilde(raw, home)?;
    let abs = if expanded.is_relative() {
        let c = cwd.ok_or_else(|| {
            "could not determine current working directory to resolve relative --dir".to_string()
        })?;
        normalize_path(&c.join(expanded))
    } else {
        normalize_path(&expanded)
    };

    // Reject existing regular files and dangling symlinks; allow symlinks pointing to directories.
    match fs::symlink_metadata(&abs) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                match fs::metadata(&abs) {
                    Ok(target_meta) if target_meta.is_dir() => {}
                    Ok(_) => {
                        return Err(format!(
                            "custom --dir '{}' is a symlink to a non-directory",
                            abs.display()
                        ));
                    }
                    Err(err) => {
                        return Err(format!(
                            "custom --dir '{}' is an unreadable or dangling symlink: {err}",
                            abs.display()
                        ));
                    }
                }
            } else if !meta.is_dir() {
                return Err(format!(
                    "custom --dir '{}' exists and is not a directory",
                    abs.display()
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(err) => {
            return Err(format!(
                "cannot inspect custom --dir '{}': {err}",
                abs.display()
            ));
        }
    }

    let warn_agent_root = is_agent_root_dir(&abs).then(|| abs.clone());
    let skill_path = if ends_with_skills_riont(&abs) {
        abs.join(SKILL_FILE_NAME)
    } else {
        abs.join(SKILL_NAME).join(SKILL_FILE_NAME)
    };

    Ok(SkillTarget {
        scope: "custom",
        id: "custom".to_string(),
        label: "Custom directory".to_string(),
        path: normalize_path(&skill_path),
        warn_agent_root,
    })
}

fn dedup_targets(targets: Vec<SkillTarget>) -> Vec<SkillTarget> {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(targets.len());
    for target in targets {
        let key = path_dedup_key(&target.path);
        if seen.insert(key) {
            out.push(target);
        }
    }
    out
}

fn inspect_project_agents(cwd: &Path) -> ProjectAgentsInfo {
    let local_agents_exists = cwd.join(".agents").is_dir();
    let mut ancestor_agents = None;
    let mut git_root = None;

    if !local_agents_exists {
        if cwd.join(".git").exists() {
            return ProjectAgentsInfo {
                local_agents_exists,
                ancestor_agents,
                git_root,
            };
        }
        let mut current = cwd.to_path_buf();
        while let Some(parent) = current.parent() {
            if ancestor_agents.is_none() && parent.join(".agents").is_dir() {
                ancestor_agents = Some(parent.join(".agents"));
            }
            if parent.join(".git").exists() {
                git_root = Some(parent.to_path_buf());
                break;
            }
            current = parent.to_path_buf();
        }
    }

    ProjectAgentsInfo {
        local_agents_exists,
        ancestor_agents,
        git_root,
    }
}

fn format_missing_agents_warning(cwd: &Path, info: &ProjectAgentsInfo) -> String {
    let mut msg = format!(
        "Warning: no .agents directory detected in {}.",
        cwd.display()
    );
    if let Some(ref anc) = info.ancestor_agents {
        let _ = write!(
            msg,
            " Found existing {} in an ancestor directory.",
            anc.display()
        );
    }
    if let Some(ref root) = info.git_root {
        let _ = write!(msg, " Git repository root detected at {}.", root.display());
    }
    msg
}

fn format_agent_root_warning(dir: &Path) -> String {
    format!(
        "Warning: '{}' looks like an agent root directory; --dir expects the skills subdirectory (e.g. '{}').",
        dir.display(),
        dir.join("skills").display()
    )
}

// ---------------------------------------------------------------------------
// Atomic LF-only writes & safe uninstall
// ---------------------------------------------------------------------------

static TMP_SEQ: AtomicU64 = AtomicU64::new(1);

fn rename_replace(tmp_path: &Path, dest: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        let mut last_err = None;
        for delay_ms in [0u64, 20, 50] {
            if delay_ms > 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
            }
            match fs::rename(tmp_path, dest) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    let retryable = err.kind() == io::ErrorKind::PermissionDenied
                        || matches!(err.raw_os_error(), Some(5 | 32));
                    if !retryable {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| io::Error::other("rename failed")))
    }
    #[cfg(not(windows))]
    {
        fs::rename(tmp_path, dest)
    }
}

fn check_dest_writable(dest: &Path, replace_symlink: bool) -> io::Result<()> {
    match fs::symlink_metadata(dest) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                if fs::metadata(dest).is_ok_and(|tm| tm.is_dir()) || meta.is_dir() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "destination is a directory symlink, not a file",
                    ));
                }
                if !replace_symlink {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        "destination is a symlink; refusing to write through it without --force",
                    ));
                }
            } else if meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "destination is a directory, not a file",
                ));
            }
            Ok(())
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

fn atomic_write_lf(dest: &Path, content: &str, replace_symlink: bool) -> io::Result<()> {
    let parent = dest
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "destination has no parent directory",
            )
        })?;
    let file_name = dest
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "destination has no file name"))?
        .to_string_lossy();

    fs::create_dir_all(parent)?;
    check_dest_writable(dest, replace_symlink)?;

    let lf = normalize_lf(content);
    let pid = std::process::id();
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!("{file_name}.{pid}.{seq}.tmp"));

    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o644);
    }
    // Open with create_new before entering cleanup so we never remove an unowned pre-existing file.
    let mut file = opts.open(&tmp_path)?;

    let write_res = (|| -> io::Result<()> {
        file.write_all(lf.as_bytes())?;
        file.sync_all()?;
        drop(file);

        // Re-check right before rename so we never write through a symlink.
        check_dest_writable(dest, replace_symlink)?;

        rename_replace(&tmp_path, dest)
    })();

    if write_res.is_err() {
        let _ = fs::remove_file(&tmp_path);
    }
    write_res
}

fn safe_remove_skill(dest: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(dest)?;
    if meta.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "destination is a directory, refusing to remove",
        ));
    }
    fs::remove_file(dest)?;
    // Remove only the immediate `riont` directory if empty and not a symlink/junction.
    if let Some(parent) = dest.parent() {
        let is_skill_dir = parent
            .file_name()
            .is_some_and(|n| names_equal_for_platform(&n.to_string_lossy(), SKILL_NAME));
        let is_real_dir =
            fs::symlink_metadata(parent).is_ok_and(|m| m.is_dir() && !m.file_type().is_symlink());
        if is_skill_dir && is_real_dir {
            let _ = fs::remove_dir(parent);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Status JSON
// ---------------------------------------------------------------------------

fn encode_target_status(
    scope: &str,
    id: &str,
    label: &str,
    path: &Path,
    inspection: &Inspection,
    agents_dir_exists: Option<bool>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("scope".into(), Value::String(scope.to_string()));
    obj.insert("id".into(), Value::String(id.to_string()));
    obj.insert("label".into(), Value::String(label.to_string()));
    obj.insert(
        "path".into(),
        Value::String(path.to_string_lossy().into_owned()),
    );
    obj.insert(
        "status".into(),
        Value::String(inspection.status.as_str().to_string()),
    );
    obj.insert(
        "installed_sha256".into(),
        inspection
            .installed_sha256
            .clone()
            .map_or(Value::Null, Value::String),
    );
    if let Some(exists) = agents_dir_exists {
        obj.insert("agents_dir_exists".into(), Value::Bool(exists));
    }
    if let Some(ref err) = inspection.error {
        obj.insert("error".into(), Value::String(err.clone()));
    }
    Value::Object(obj)
}

fn build_status_json(env: &EnvContext) -> Value {
    let current_hash = embedded_hash();
    let mut root = serde_json::Map::new();
    root.insert("skill".into(), Value::String(SKILL_NAME.to_string()));
    root.insert(
        "embedded_sha256".into(),
        Value::String(current_hash.clone()),
    );

    match env.cwd.as_deref() {
        Some(cwd) => {
            let path = project_skill_path(cwd);
            let insp = inspect_skill_file(&path, &current_hash);
            let agents_exists = cwd.join(".agents").is_dir();
            root.insert(
                "project".into(),
                encode_target_status(
                    "project",
                    "project",
                    "Current directory (.agents)",
                    &path,
                    &insp,
                    Some(agents_exists),
                ),
            );
        }
        None => {
            root.insert("project".into(), Value::Null);
            root.insert(
                "project_error".into(),
                Value::String("could not determine current working directory".to_string()),
            );
        }
    }

    match env.home.as_deref() {
        Ok(home) => {
            let entries: Vec<Value> = GLOBAL_AGENTS
                .iter()
                .map(|def| {
                    let path = global_skill_path(home, def);
                    let insp = inspect_skill_file(&path, &current_hash);
                    encode_target_status("global", def.id, def.label, &path, &insp, None)
                })
                .collect();
            root.insert("global".into(), Value::Array(entries));
        }
        Err(err) => {
            root.insert("global".into(), Value::Array(Vec::new()));
            root.insert("home_error".into(), Value::String(err.to_string()));
        }
    }

    Value::Object(root)
}

// ---------------------------------------------------------------------------
// Interactive cooked line-based prompts
// ---------------------------------------------------------------------------

fn prompt_line(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    prompt: &str,
) -> io::Result<ReadOutcome> {
    write!(writer, "{prompt}")?;
    writer.flush()?;
    let mut line = String::new();
    match reader.read_line(&mut line) {
        Ok(0) => Ok(ReadOutcome::Cancelled),
        Ok(_) => Ok(ReadOutcome::Line(line.trim().to_string())),
        Err(err) if err.kind() == io::ErrorKind::Interrupted => Ok(ReadOutcome::Cancelled),
        Err(err) => Err(err),
    }
}

fn prompt_yes_no(
    reader: &mut impl BufRead,
    writer: &mut impl Write,
    prompt: &str,
) -> io::Result<Option<bool>> {
    loop {
        match prompt_line(reader, writer, prompt)? {
            ReadOutcome::Cancelled => return Ok(None),
            ReadOutcome::Line(ans) => {
                let lower = ans.to_ascii_lowercase();
                match lower.as_str() {
                    "" | "n" | "no" => return Ok(Some(false)),
                    "y" | "yes" => return Ok(Some(true)),
                    "q" | "quit" => return Ok(None),
                    _ => {
                        writeln!(writer, "Please answer 'y', 'n', or 'q' to cancel.")?;
                    }
                }
            }
        }
    }
}

fn prompt_custom_dir(
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> io::Result<CustomDirResult> {
    let home = env.home.as_deref().ok();
    loop {
        match prompt_line(reader, writer, "Custom skills directory (q to cancel): ")? {
            ReadOutcome::Cancelled => return Ok(CustomDirResult::Cancelled),
            ReadOutcome::Line(raw) => {
                if raw.eq_ignore_ascii_case("q") || raw.eq_ignore_ascii_case("quit") {
                    return Ok(CustomDirResult::Cancelled);
                }
                match resolve_custom_dir(&raw, env.cwd.as_deref(), home) {
                    Ok(target) => return Ok(CustomDirResult::Selected(target)),
                    Err(msg) => {
                        writeln!(writer, "Error: {msg}")?;
                    }
                }
            }
        }
    }
}

fn prompt_global_targets(
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> Result<Option<Vec<SkillTarget>>, ActionOutcome> {
    let home = match env.home.as_deref() {
        Ok(h) => h,
        Err(msg) => {
            write_error_json("home_unavailable", None, None, msg, None);
            return Err(ActionOutcome {
                exit_code: EXIT_USAGE,
                payload: None,
            });
        }
    };

    writeln_io(writer, "Select global target(s):")?;
    for (idx, def) in GLOBAL_AGENTS.iter().enumerate() {
        let path = global_skill_path(home, def);
        writeln_io(
            writer,
            &format!("  {}) {} — {}", idx + 1, def.label, path.display()),
        )?;
    }
    let custom_idx = GLOBAL_AGENTS.len() + 1;
    writeln_io(writer, &format!("  {custom_idx}) Custom directory"))?;

    loop {
        let outcome = prompt_line(reader, writer, "Choices (e.g. 1,2, all, q to cancel): ")
            .map_err(io_action_err)?;
        let raw = match outcome {
            ReadOutcome::Cancelled => return Ok(None),
            ReadOutcome::Line(s) => s,
        };
        let lower = raw.to_ascii_lowercase();
        if lower == "q" || lower == "quit" {
            return Ok(None);
        }
        if lower == "all" {
            let targets = GLOBAL_AGENTS
                .iter()
                .map(|def| make_global_target(home, def))
                .collect();
            return Ok(Some(targets));
        }

        let mut selected = Vec::new();
        let mut need_custom = false;
        let mut valid = !raw.is_empty();
        for tok in raw.split(',') {
            let tok = tok.trim();
            if tok.is_empty() {
                valid = false;
                break;
            }
            match tok.parse::<usize>() {
                Ok(n) if (1..=GLOBAL_AGENTS.len()).contains(&n) => {
                    selected.push(make_global_target(home, &GLOBAL_AGENTS[n - 1]));
                }
                Ok(n) if n == custom_idx => {
                    need_custom = true;
                }
                _ => {
                    valid = false;
                    break;
                }
            }
        }

        if !valid {
            writeln_io(
                writer,
                &format!("Please enter numbers 1-{custom_idx} separated by commas, 'all', or 'q'."),
            )?;
            continue;
        }

        if need_custom {
            match prompt_custom_dir(env, reader, writer).map_err(io_action_err)? {
                CustomDirResult::Selected(t) => selected.push(t),
                CustomDirResult::Cancelled => return Ok(None),
            }
        }

        return Ok(Some(dedup_targets(selected)));
    }
}

fn prompt_top_level_targets(
    verb: &str,
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> Result<Option<Vec<SkillTarget>>, ActionOutcome> {
    let cwd_display = env.cwd.as_deref().map_or_else(
        || "<unavailable>".to_string(),
        |c| project_skill_path(c).display().to_string(),
    );
    writeln_io(
        writer,
        &format!("Where would you like to {verb} the RIONT agent skill?"),
    )?;
    writeln_io(writer, &format!("  1) Current directory ({cwd_display})"))?;
    writeln_io(writer, "  2) Globally (choose agent / shared directory)")?;
    writeln_io(writer, "  3) Custom directory")?;

    loop {
        let outcome =
            prompt_line(reader, writer, "Choice [1-3, q to cancel]: ").map_err(io_action_err)?;
        let raw = match outcome {
            ReadOutcome::Cancelled => return Ok(None),
            ReadOutcome::Line(s) => s,
        };
        match raw.to_ascii_lowercase().as_str() {
            "1" => {
                let cwd = env.cwd.as_deref().ok_or_else(|| {
                    write_error_json(
                        "cwd_unavailable",
                        None,
                        None,
                        "could not determine current working directory",
                        None,
                    );
                    ActionOutcome {
                        exit_code: EXIT_USAGE,
                        payload: None,
                    }
                })?;
                return Ok(Some(vec![make_project_target(cwd)]));
            }
            "2" => return prompt_global_targets(env, reader, writer),
            "3" => match prompt_custom_dir(env, reader, writer).map_err(io_action_err)? {
                CustomDirResult::Selected(t) => return Ok(Some(vec![t])),
                CustomDirResult::Cancelled => return Ok(None),
            },
            "q" | "quit" => return Ok(None),
            _ => {
                writeln_io(writer, "Please enter 1, 2, 3, or 'q' to cancel.")?;
            }
        }
    }
}

fn writeln_io(writer: &mut impl Write, line: &str) -> Result<(), ActionOutcome> {
    writeln!(writer, "{line}").map_err(io_action_err)
}

fn io_action_err(err: io::Error) -> ActionOutcome {
    write_error_json(
        "io_error",
        None,
        None,
        &format!("terminal I/O error: {err}"),
        None,
    );
    ActionOutcome {
        exit_code: 1,
        payload: None,
    }
}

fn make_project_target(cwd: &Path) -> SkillTarget {
    SkillTarget {
        scope: "project",
        id: "project".to_string(),
        label: "Current directory (.agents)".to_string(),
        path: project_skill_path(cwd),
        warn_agent_root: None,
    }
}

fn make_global_target(home: &Path, def: &GlobalAgentDef) -> SkillTarget {
    SkillTarget {
        scope: "global",
        id: def.id.to_string(),
        label: def.label.to_string(),
        path: global_skill_path(home, def),
        warn_agent_root: None,
    }
}

fn resolve_cli_targets(
    verb: &str,
    opts: &ActionOptions,
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> Result<Option<Vec<SkillTarget>>, ActionOutcome> {
    let any_flag = opts.project || opts.global || !opts.agents.is_empty() || opts.dir.is_some();
    if !any_flag {
        if env.is_tty {
            return prompt_top_level_targets(verb, env, reader, writer);
        }
        write_error_json(
            "usage",
            None,
            None,
            &format!("no target specified for `riont skill {verb}` in non-interactive mode"),
            Some("Pass --project, --global --agent <agents|claude|codex|cursor|gemini|antigravity|all>, or --dir <path>. Use --yes to confirm prompts and --force to overwrite modified files or symlinks."),
        );
        return Err(ActionOutcome {
            exit_code: EXIT_USAGE,
            payload: None,
        });
    }

    let mut targets = Vec::new();
    if opts.project {
        let cwd = env.cwd.as_deref().ok_or_else(|| {
            write_error_json(
                "cwd_unavailable",
                None,
                None,
                "could not determine current working directory",
                None,
            );
            ActionOutcome {
                exit_code: EXIT_USAGE,
                payload: None,
            }
        })?;
        targets.push(make_project_target(cwd));
    }

    if opts.global || !opts.agents.is_empty() {
        if opts.agents.is_empty() {
            if env.is_tty {
                match prompt_global_targets(env, reader, writer)? {
                    Some(selected) => targets.extend(selected),
                    None => return Ok(None),
                }
            } else {
                write_error_json(
                    "usage",
                    None,
                    None,
                    "--global requires --agent in non-interactive mode",
                    Some("Pass --agent <agents|claude|codex|cursor|gemini|antigravity|all>."),
                );
                return Err(ActionOutcome {
                    exit_code: EXIT_USAGE,
                    payload: None,
                });
            }
        } else {
            let home = match env.home.as_deref() {
                Ok(h) => h,
                Err(msg) => {
                    write_error_json("home_unavailable", None, None, msg, None);
                    return Err(ActionOutcome {
                        exit_code: EXIT_USAGE,
                        payload: None,
                    });
                }
            };
            for arg in &opts.agents {
                if *arg == SkillAgentArg::All {
                    for def in GLOBAL_AGENTS {
                        targets.push(make_global_target(home, def));
                    }
                } else if let Some(def) = GLOBAL_AGENTS.iter().find(|d| d.arg == *arg) {
                    targets.push(make_global_target(home, def));
                }
            }
        }
    }

    if let Some(ref raw_dir) = opts.dir {
        match resolve_custom_dir(raw_dir, env.cwd.as_deref(), env.home.as_deref().ok()) {
            Ok(target) => targets.push(target),
            Err(msg) => {
                write_error_json("invalid_dir", None, None, &msg, None);
                return Err(ActionOutcome {
                    exit_code: EXIT_USAGE,
                    payload: None,
                });
            }
        }
    }

    Ok(Some(dedup_targets(targets)))
}

// ---------------------------------------------------------------------------
// Install and Uninstall execution
// ---------------------------------------------------------------------------

fn result_entry(
    target: &SkillTarget,
    status_before: InstallStatus,
    action: &str,
    message: Option<String>,
    hint: Option<String>,
) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("scope".into(), Value::String(target.scope.to_string()));
    obj.insert("id".into(), Value::String(target.id.clone()));
    obj.insert("label".into(), Value::String(target.label.clone()));
    obj.insert(
        "path".into(),
        Value::String(target.path.to_string_lossy().into_owned()),
    );
    obj.insert(
        "status_before".into(),
        Value::String(status_before.as_str().to_string()),
    );
    obj.insert("action".into(), Value::String(action.to_string()));
    obj.insert("message".into(), message.map_or(Value::Null, Value::String));
    if let Some(h) = hint {
        obj.insert("hint".into(), Value::String(h));
    }
    Value::Object(obj)
}

fn execute_install(
    opts: &ActionOptions,
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> ActionOutcome {
    let targets = match resolve_cli_targets("install", opts, env, reader, writer) {
        Ok(Some(t)) => t,
        Ok(None) => {
            let _ = writeln!(writer, "Cancelled.");
            return ActionOutcome {
                exit_code: EXIT_OK,
                payload: Some(json!({
                    "command": "install",
                    "dry_run": opts.dry_run,
                    "cancelled": true,
                    "results": [],
                })),
            };
        }
        Err(outcome) => return outcome,
    };

    let (installed_content, current_hash) = format_installed_content(EMBEDDED_SKILL);
    let mut results = Vec::with_capacity(targets.len());
    let mut exit_code = EXIT_OK;
    let mut cancelled = false;

    for target in &targets {
        let insp = inspect_skill_file(&target.path, &current_hash);
        if insp.status == InstallStatus::Error {
            exit_code = 1;
            results.push(result_entry(target, insp.status, "error", insp.error, None));
            continue;
        }
        if insp.is_dir {
            exit_code = 1;
            results.push(result_entry(
                target,
                insp.status,
                "error",
                Some("destination is a directory, not a file".to_string()),
                None,
            ));
            continue;
        }

        let mut agent_root_dry_note: Option<String> = None;
        if let Some(ref root_dir) = target.warn_agent_root {
            if insp.status != InstallStatus::Installed && !opts.yes {
                let warn = format_agent_root_warning(root_dir);
                if let Err(err) = writeln!(writer, "{warn}") {
                    return io_action_err(err);
                }
                if opts.dry_run {
                    agent_root_dry_note =
                        Some("agent root directory; real run requires --yes".to_string());
                } else if env.is_tty {
                    let prompt =
                        format!("Install into '{}' anyway? [y/N]: ", target.path.display());
                    match prompt_yes_no(reader, writer, &prompt) {
                        Ok(Some(true)) => {}
                        Ok(Some(false)) => {
                            results.push(result_entry(
                                target,
                                insp.status,
                                "skipped",
                                Some("user declined agent root directory path".to_string()),
                                None,
                            ));
                            continue;
                        }
                        Ok(None) => {
                            if let Err(err) = writeln!(writer, "Cancelled.") {
                                return io_action_err(err);
                            }
                            cancelled = true;
                            break;
                        }
                        Err(err) => return io_action_err(err),
                    }
                } else {
                    let hint = format!(
                        "pass --yes to install directly under an agent root directory, or pass '{}'",
                        root_dir.join("skills").display()
                    );
                    if let Err(err) = writeln!(writer, "Hint: {hint}") {
                        return io_action_err(err);
                    }
                    if exit_code == EXIT_OK {
                        exit_code = EXIT_USAGE;
                    }
                    results.push(result_entry(
                        target,
                        insp.status,
                        "refused",
                        Some(warn),
                        Some(hint),
                    ));
                    continue;
                }
            }
        }

        match insp.status {
            InstallStatus::Installed => {
                results.push(result_entry(target, insp.status, "up_to_date", None, None));
            }
            InstallStatus::NotInstalled => {
                let mut note = agent_root_dry_note;
                if target.scope == "project" {
                    if let Some(cwd) = env.cwd.as_deref() {
                        let info = inspect_project_agents(cwd);
                        if !info.local_agents_exists {
                            let warn = format_missing_agents_warning(cwd, &info);
                            if let Err(err) = writeln!(writer, "{warn}") {
                                return io_action_err(err);
                            }
                            if !opts.yes {
                                if opts.dry_run {
                                    let extra = "no .agents directory; real run requires --yes";
                                    note = Some(match note {
                                        Some(prev) => format!("{prev}; {extra}"),
                                        None => extra.to_string(),
                                    });
                                } else if env.is_tty {
                                    let prompt =
                                        format!("Create {}? [y/N]: ", target.path.display());
                                    match prompt_yes_no(reader, writer, &prompt) {
                                        Ok(Some(true)) => {}
                                        Ok(Some(false)) => {
                                            results.push(result_entry(
                                                target,
                                                insp.status,
                                                "skipped",
                                                Some("user declined creating .agents".to_string()),
                                                None,
                                            ));
                                            continue;
                                        }
                                        Ok(None) => {
                                            if let Err(err) = writeln!(writer, "Cancelled.") {
                                                return io_action_err(err);
                                            }
                                            cancelled = true;
                                            break;
                                        }
                                        Err(err) => return io_action_err(err),
                                    }
                                } else {
                                    let hint = "pass --yes to confirm creating .agents".to_string();
                                    if let Err(err) = writeln!(writer, "Hint: {hint}") {
                                        return io_action_err(err);
                                    }
                                    if exit_code == EXIT_OK {
                                        exit_code = EXIT_USAGE;
                                    }
                                    results.push(result_entry(
                                        target,
                                        insp.status,
                                        "refused",
                                        Some(warn),
                                        Some(hint),
                                    ));
                                    continue;
                                }
                            }
                        }
                    }
                }

                if opts.dry_run {
                    results.push(result_entry(
                        target,
                        insp.status,
                        "would_install",
                        note,
                        None,
                    ));
                } else {
                    match atomic_write_lf(&target.path, &installed_content, false) {
                        Ok(()) => {
                            results.push(result_entry(
                                target,
                                insp.status,
                                "installed",
                                None,
                                None,
                            ));
                        }
                        Err(err) => {
                            exit_code = 1;
                            results.push(result_entry(
                                target,
                                insp.status,
                                "error",
                                Some(err.to_string()),
                                None,
                            ));
                        }
                    }
                }
            }
            InstallStatus::Outdated => {
                if opts.dry_run {
                    let mut note = agent_root_dry_note;
                    if !opts.yes && !opts.force {
                        let extra = "real run requires --yes or --force";
                        note = Some(match note {
                            Some(prev) => format!("{prev}; {extra}"),
                            None => extra.to_string(),
                        });
                    }
                    results.push(result_entry(
                        target,
                        insp.status,
                        "would_upgrade",
                        note,
                        None,
                    ));
                    continue;
                }
                let allowed = if opts.yes || opts.force {
                    true
                } else if env.is_tty {
                    let prompt = format!(
                        "Outdated RIONT skill found at '{}'. Upgrade? [y/N]: ",
                        target.path.display()
                    );
                    match prompt_yes_no(reader, writer, &prompt) {
                        Ok(Some(yes)) => yes,
                        Ok(None) => {
                            if let Err(err) = writeln!(writer, "Cancelled.") {
                                return io_action_err(err);
                            }
                            cancelled = true;
                            break;
                        }
                        Err(err) => return io_action_err(err),
                    }
                } else {
                    let hint = "pass --yes to upgrade outdated installs".to_string();
                    if let Err(err) = writeln!(writer, "Hint: {hint}") {
                        return io_action_err(err);
                    }
                    if exit_code == EXIT_OK {
                        exit_code = EXIT_USAGE;
                    }
                    results.push(result_entry(
                        target,
                        insp.status,
                        "refused",
                        Some("installed SKILL.md is outdated".to_string()),
                        Some(hint),
                    ));
                    continue;
                };
                if !allowed {
                    results.push(result_entry(
                        target,
                        insp.status,
                        "skipped",
                        Some("user declined upgrade".to_string()),
                        None,
                    ));
                    continue;
                }
                match atomic_write_lf(&target.path, &installed_content, false) {
                    Ok(()) => {
                        results.push(result_entry(target, insp.status, "upgraded", None, None));
                    }
                    Err(err) => {
                        exit_code = 1;
                        results.push(result_entry(
                            target,
                            insp.status,
                            "error",
                            Some(err.to_string()),
                            None,
                        ));
                    }
                }
            }
            InstallStatus::Modified | InstallStatus::Symlink => {
                let is_symlink = insp.status == InstallStatus::Symlink;
                if opts.dry_run {
                    let action = if is_symlink {
                        "would_replace_symlink"
                    } else {
                        "would_overwrite"
                    };
                    let mut note = agent_root_dry_note;
                    if !opts.force {
                        let extra = "real run requires --force";
                        note = Some(match note {
                            Some(prev) => format!("{prev}; {extra}"),
                            None => extra.to_string(),
                        });
                    }
                    results.push(result_entry(target, insp.status, action, note, None));
                    continue;
                }
                let allowed = if opts.force {
                    true
                } else if env.is_tty {
                    let prompt = if is_symlink {
                        format!(
                            "Path '{}' is a symlink. Replace it with a regular file (target untouched)? [y/N]: ",
                            target.path.display()
                        )
                    } else {
                        format!(
                            "Locally modified SKILL.md at '{}'. Overwrite? [y/N]: ",
                            target.path.display()
                        )
                    };
                    match prompt_yes_no(reader, writer, &prompt) {
                        Ok(Some(yes)) => yes,
                        Ok(None) => {
                            if let Err(err) = writeln!(writer, "Cancelled.") {
                                return io_action_err(err);
                            }
                            cancelled = true;
                            break;
                        }
                        Err(err) => return io_action_err(err),
                    }
                } else {
                    let hint = if is_symlink {
                        "pass --force to replace symlinks".to_string()
                    } else {
                        "pass --force to overwrite locally modified files".to_string()
                    };
                    let msg = if is_symlink {
                        "destination is a symlink"
                    } else {
                        "destination SKILL.md is locally modified"
                    };
                    if let Err(err) = writeln!(writer, "Hint: {hint}") {
                        return io_action_err(err);
                    }
                    if exit_code == EXIT_OK {
                        exit_code = EXIT_USAGE;
                    }
                    results.push(result_entry(
                        target,
                        insp.status,
                        "refused",
                        Some(msg.to_string()),
                        Some(hint),
                    ));
                    continue;
                };
                if !allowed {
                    results.push(result_entry(
                        target,
                        insp.status,
                        "skipped",
                        Some("user declined overwrite".to_string()),
                        None,
                    ));
                    continue;
                }
                match atomic_write_lf(&target.path, &installed_content, is_symlink) {
                    Ok(()) => {
                        let action = if is_symlink {
                            "replaced_symlink"
                        } else {
                            "overwritten"
                        };
                        results.push(result_entry(target, insp.status, action, None, None));
                    }
                    Err(err) => {
                        exit_code = 1;
                        results.push(result_entry(
                            target,
                            insp.status,
                            "error",
                            Some(err.to_string()),
                            None,
                        ));
                    }
                }
            }
            InstallStatus::Error => unreachable!("handled above"),
        }
    }

    let mut payload = serde_json::Map::new();
    payload.insert("command".into(), Value::String("install".into()));
    payload.insert("dry_run".into(), Value::Bool(opts.dry_run));
    if cancelled {
        payload.insert("cancelled".into(), Value::Bool(true));
    }
    payload.insert("embedded_sha256".into(), Value::String(current_hash));
    payload.insert("results".into(), Value::Array(results));
    ActionOutcome {
        exit_code,
        payload: Some(Value::Object(payload)),
    }
}

fn execute_uninstall(
    opts: &ActionOptions,
    env: &EnvContext,
    reader: &mut impl BufRead,
    writer: &mut impl Write,
) -> ActionOutcome {
    let targets = match resolve_cli_targets("uninstall", opts, env, reader, writer) {
        Ok(Some(t)) => t,
        Ok(None) => {
            if let Err(err) = writeln!(writer, "Cancelled.") {
                return io_action_err(err);
            }
            return ActionOutcome {
                exit_code: EXIT_OK,
                payload: Some(json!({
                    "command": "uninstall",
                    "dry_run": opts.dry_run,
                    "cancelled": true,
                    "results": [],
                })),
            };
        }
        Err(outcome) => return outcome,
    };

    let current_hash = embedded_hash();
    let mut results = Vec::with_capacity(targets.len());
    let mut exit_code = EXIT_OK;
    let mut cancelled = false;

    for target in &targets {
        let insp = inspect_skill_file(&target.path, &current_hash);
        if insp.status == InstallStatus::Error {
            exit_code = 1;
            results.push(result_entry(target, insp.status, "error", insp.error, None));
            continue;
        }
        if insp.is_dir {
            exit_code = 1;
            results.push(result_entry(
                target,
                insp.status,
                "error",
                Some("destination is a directory, refusing to remove".to_string()),
                None,
            ));
            continue;
        }

        match insp.status {
            InstallStatus::NotInstalled => {
                results.push(result_entry(
                    target,
                    insp.status,
                    "not_installed",
                    None,
                    None,
                ));
            }
            InstallStatus::Installed | InstallStatus::Outdated => {
                if opts.dry_run {
                    results.push(result_entry(
                        target,
                        insp.status,
                        "would_remove",
                        None,
                        None,
                    ));
                } else {
                    match safe_remove_skill(&target.path) {
                        Ok(()) => {
                            results.push(result_entry(target, insp.status, "removed", None, None));
                        }
                        Err(err) => {
                            exit_code = 1;
                            results.push(result_entry(
                                target,
                                insp.status,
                                "error",
                                Some(err.to_string()),
                                None,
                            ));
                        }
                    }
                }
            }
            InstallStatus::Modified | InstallStatus::Symlink => {
                let is_symlink = insp.status == InstallStatus::Symlink;
                if opts.dry_run {
                    let note = (!opts.force).then(|| "real run requires --force".to_string());
                    results.push(result_entry(
                        target,
                        insp.status,
                        "would_remove",
                        note,
                        None,
                    ));
                    continue;
                }
                let allowed = if opts.force {
                    true
                } else if env.is_tty {
                    let prompt = if is_symlink {
                        format!(
                            "Path '{}' is a symlink. Remove the symlink (target untouched)? [y/N]: ",
                            target.path.display()
                        )
                    } else {
                        format!(
                            "Locally modified SKILL.md at '{}'. Delete anyway? [y/N]: ",
                            target.path.display()
                        )
                    };
                    match prompt_yes_no(reader, writer, &prompt) {
                        Ok(Some(yes)) => yes,
                        Ok(None) => {
                            if let Err(err) = writeln!(writer, "Cancelled.") {
                                return io_action_err(err);
                            }
                            cancelled = true;
                            break;
                        }
                        Err(err) => return io_action_err(err),
                    }
                } else {
                    let hint = if is_symlink {
                        "pass --force to remove a symlinked SKILL.md".to_string()
                    } else {
                        "pass --force to remove a locally modified SKILL.md".to_string()
                    };
                    let msg = if is_symlink {
                        "destination is a symlink"
                    } else {
                        "destination SKILL.md is locally modified"
                    };
                    if let Err(err) = writeln!(writer, "Hint: {hint}") {
                        return io_action_err(err);
                    }
                    if exit_code == EXIT_OK {
                        exit_code = EXIT_USAGE;
                    }
                    results.push(result_entry(
                        target,
                        insp.status,
                        "refused",
                        Some(msg.to_string()),
                        Some(hint),
                    ));
                    continue;
                };
                if !allowed {
                    results.push(result_entry(
                        target,
                        insp.status,
                        "skipped",
                        Some("user declined removal".to_string()),
                        None,
                    ));
                    continue;
                }
                match safe_remove_skill(&target.path) {
                    Ok(()) => {
                        let action = if is_symlink {
                            "removed_symlink"
                        } else {
                            "removed_forced"
                        };
                        results.push(result_entry(target, insp.status, action, None, None));
                    }
                    Err(err) => {
                        exit_code = 1;
                        results.push(result_entry(
                            target,
                            insp.status,
                            "error",
                            Some(err.to_string()),
                            None,
                        ));
                    }
                }
            }
            InstallStatus::Error => unreachable!("handled above"),
        }
    }

    let mut payload = serde_json::Map::new();
    payload.insert("command".into(), Value::String("uninstall".into()));
    payload.insert("dry_run".into(), Value::Bool(opts.dry_run));
    if cancelled {
        payload.insert("cancelled".into(), Value::Bool(true));
    }
    payload.insert("results".into(), Value::Array(results));
    ActionOutcome {
        exit_code,
        payload: Some(Value::Object(payload)),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(tag: &str) -> Self {
            static COUNTER: AtomicU64 = AtomicU64::new(1);
            let id = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "riont-skill-test-{tag}-{}-{id}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }

        fn path(&self) -> &Path {
            &self.path
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn default_opts() -> ActionOptions {
        ActionOptions {
            project: false,
            global: false,
            agents: Vec::new(),
            dir: None,
            yes: false,
            force: false,
            dry_run: false,
        }
    }

    fn env_with(cwd: &Path, home: &Path, is_tty: bool) -> EnvContext {
        EnvContext {
            cwd: Some(cwd.to_path_buf()),
            home: Ok(home.to_path_buf()),
            is_tty,
            stderr_is_tty: is_tty,
        }
    }

    fn parse_frontmatter(md: &str) -> (Vec<String>, Option<String>, Option<String>, &str) {
        let rest = md
            .strip_prefix("---\n")
            .expect("SKILL.md must begin with YAML frontmatter '---\\n'");
        let (fm, body) = rest
            .split_once("\n---\n")
            .or_else(|| rest.strip_suffix("\n---").map(|f| (f, "")))
            .expect("SKILL.md frontmatter must close with '---'");

        let lines: Vec<&str> = fm.lines().collect();
        let mut keys = Vec::new();
        let mut name = None;
        let mut description = None;
        let mut i = 0;
        while i < lines.len() {
            let line = lines[i];
            if line.trim().is_empty() || line.trim_start().starts_with('#') {
                i += 1;
                continue;
            }
            if line.starts_with(' ') || line.starts_with('\t') {
                i += 1;
                continue;
            }
            let (raw_key, raw_val) = line
                .split_once(':')
                .unwrap_or_else(|| panic!("invalid frontmatter line: {line:?}"));
            let key = raw_key.trim().to_string();
            let val_trimmed = raw_val.trim();

            let collected = if matches!(val_trimmed, ">" | "|" | ">-" | "|-" | ">+" | "|+") {
                let mut block_lines = Vec::new();
                i += 1;
                while i < lines.len() {
                    let next = lines[i];
                    if next.trim().is_empty() {
                        block_lines.push("");
                        i += 1;
                    } else if next.starts_with(' ') || next.starts_with('\t') {
                        block_lines.push(next.trim());
                        i += 1;
                    } else {
                        break;
                    }
                }
                block_lines.join(" ").trim().to_string()
            } else {
                let unquoted = val_trimmed
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| {
                        val_trimmed
                            .strip_prefix('\'')
                            .and_then(|s| s.strip_suffix('\''))
                    })
                    .unwrap_or(val_trimmed);
                let mut buf = String::from(unquoted);
                i += 1;
                while i < lines.len() && (lines[i].starts_with(' ') || lines[i].starts_with('\t')) {
                    if key == "description" {
                        if !buf.is_empty() {
                            buf.push(' ');
                        }
                        buf.push_str(lines[i].trim());
                    }
                    i += 1;
                }
                buf
            };

            if key == "name" {
                name = Some(collected);
            } else if key == "description" {
                description = Some(collected);
            }
            keys.push(key);
        }
        (keys, name, description, body)
    }

    fn contains_word(haystack: &str, needle: &str) -> bool {
        let mut start = 0;
        while let Some(idx) = haystack[start..].find(needle) {
            let abs = start + idx;
            let end = abs + needle.len();
            let before_ok = haystack[..abs]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            let after_ok = haystack[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            if before_ok && after_ok {
                return true;
            }
            start = abs + needle.len();
        }
        false
    }

    #[test]
    fn embedded_skill_is_valid_agentskill() {
        assert!(
            !EMBEDDED_SKILL.starts_with('\u{feff}'),
            "SKILL.md must not have a UTF-8 BOM"
        );
        assert!(
            !EMBEDDED_SKILL.contains('\r'),
            "SKILL.md must use LF-only line endings"
        );

        let allowed = [
            "name",
            "description",
            "license",
            "allowed-tools",
            "metadata",
            "compatibility",
        ];
        let (keys, name, description, body) = parse_frontmatter(EMBEDDED_SKILL);
        assert!(!keys.is_empty(), "frontmatter must declare keys");
        for k in &keys {
            assert!(
                allowed.contains(&k.as_str()),
                "disallowed frontmatter key: {k}"
            );
        }
        assert_eq!(name.as_deref(), Some("riont"));

        let desc = description.expect("frontmatter must include description");
        assert!(!desc.is_empty(), "description must not be empty");
        assert!(
            desc.len() <= 1024,
            "description exceeds 1024 bytes: {}",
            desc.len()
        );
        assert!(
            !desc.contains('<') && !desc.contains('>'),
            "description must not contain '<' or '>': {desc:?}"
        );

        let pkg_version = env!("CARGO_PKG_VERSION");
        assert!(
            !EMBEDDED_SKILL.contains(pkg_version),
            "SKILL.md must not hardcode Cargo.toml version {pkg_version}"
        );

        for subcmd in [
            "status", "tree", "ls", "get", "watch", "choosers", "schema", "skill",
        ] {
            assert!(
                contains_word(body, subcmd),
                "SKILL.md body must mention CLI subcommand '{subcmd}'"
            );
        }
    }

    #[test]
    fn print_outputs_raw_lf_without_marker() {
        let mut buf = Vec::new();
        let code = run_print(&mut buf);
        assert_eq!(code, EXIT_OK);
        let out = String::from_utf8(buf).unwrap();
        assert_eq!(out, normalize_lf(EMBEDDED_SKILL));
        assert!(!out.contains("riont-skill-sha256:"));
        assert!(!out.contains('\r'));
    }

    #[test]
    fn sha256_matches_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(&[b'a'; 55]),
            "9f4390f8d30c2dd92ec9f095b65e2b9ae9b0a925a5258e241c9f1e910f734318"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            sha256_hex(&[b'a'; 64]),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
        assert_eq!(
            sha256_hex(&[b'a'; 65]),
            "635361c48bb9eab14198e76ea8ab7f1a41685d6ad62aa9146d301d4f17eb0ae0"
        );
        assert_eq!(
            sha256_hex(
                b"abcdefghbcdefghicdefghijdefghijkefghijklfghijklmghijklmnhijklmnoijklmnopjklmnopqklmnopqrlmnopqrsmnopqrstnopqrstu"
            ),
            "cf5b16a778af8380036ce59e7b0492370b249b11e8f07a51afac45037afee9d1"
        );
    }

    #[test]
    fn expand_tilde_handles_valid_and_invalid_inputs() {
        let home = Path::new("/home/tester");
        assert_eq!(expand_tilde("~", Some(home)).unwrap(), home);
        assert_eq!(expand_tilde(" ~ ", Some(home)).unwrap(), home);
        assert_eq!(expand_tilde("~/", Some(home)).unwrap(), home);
        assert_eq!(expand_tilde("~///", Some(home)).unwrap(), home);
        assert_eq!(
            expand_tilde("~/foo/bar", Some(home)).unwrap(),
            home.join("foo/bar")
        );
        assert_eq!(
            expand_tilde("~//tmp/foo", Some(home)).unwrap(),
            home.join("tmp/foo")
        );
        assert_eq!(
            expand_tilde("~/\\foo", Some(home)).unwrap(),
            home.join("foo")
        );
        assert_eq!(
            expand_tilde("~\\foo", Some(home)).unwrap(),
            home.join("foo")
        );
        assert_eq!(
            expand_tilde("/explicit/path", Some(home)).unwrap(),
            PathBuf::from("/explicit/path")
        );
        assert!(expand_tilde("~otheruser/foo", Some(home)).is_err());
        assert!(expand_tilde("", Some(home)).is_err());
        assert!(expand_tilde("   ", Some(home)).is_err());
        assert!(expand_tilde("~/foo", None).is_err());

        #[cfg(windows)]
        {
            assert!(expand_tilde("~/C:/foo", Some(Path::new(r"C:\Users\tester"))).is_err());
            assert_eq!(
                normalize_path(Path::new(r"C:..\foo")),
                PathBuf::from(r"C:..\foo")
            );
            assert_eq!(
                normalize_path(Path::new(r"C:\..\foo")),
                PathBuf::from(r"C:\foo")
            );
        }
        #[cfg(not(windows))]
        {
            assert_eq!(normalize_path(Path::new("/../foo")), PathBuf::from("/foo"));
            assert_eq!(normalize_path(Path::new("../foo")), PathBuf::from("../foo"));
        }
    }

    #[test]
    fn resolve_custom_dir_safety_and_warnings() {
        let tmp = TempDir::new("custom-dir");
        let base = tmp.path();

        // Normal dir -> <dir>/riont/SKILL.md
        let normal = resolve_custom_dir(
            &base.join("custom").to_string_lossy(),
            Some(base),
            Some(base),
        )
        .unwrap();
        assert_eq!(normal.path, base.join("custom/riont/SKILL.md"));
        assert!(normal.warn_agent_root.is_none());

        // .../skills/riont -> .../skills/riont/SKILL.md
        let skills_riont = resolve_custom_dir(
            &base.join("my/skills/riont").to_string_lossy(),
            Some(base),
            Some(base),
        )
        .unwrap();
        assert_eq!(skills_riont.path, base.join("my/skills/riont/SKILL.md"));

        // Trailing slash still resolves to .../skills/riont/SKILL.md
        let trailing = resolve_custom_dir(
            &format!("{}/", base.join("my/skills/riont").display()),
            Some(base),
            Some(base),
        )
        .unwrap();
        assert_eq!(trailing.path, base.join("my/skills/riont/SKILL.md"));

        // Bare .../riont NOT under skills -> .../riont/riont/SKILL.md (never clobbered)
        let bare_riont = resolve_custom_dir(
            &base.join("checkout/riont").to_string_lossy(),
            Some(base),
            Some(base),
        )
        .unwrap();
        assert_eq!(bare_riont.path, base.join("checkout/riont/riont/SKILL.md"));

        // `--dir .` inside a checkout named RIoNT must NOT write ./SKILL.md at repo root
        let checkout = base.join("RIoNT");
        fs::create_dir_all(&checkout).unwrap();
        let dot_in_checkout = resolve_custom_dir(".", Some(&checkout), Some(base)).unwrap();
        assert_eq!(dot_in_checkout.path, checkout.join("riont/SKILL.md"));

        // Regular file rejected
        let file_path = base.join("not-a-dir");
        fs::write(&file_path, b"hello").unwrap();
        assert!(resolve_custom_dir(&file_path.to_string_lossy(), Some(base), Some(base)).is_err());

        // Agent root directory warning detected
        for root_name in [".agents", ".claude", ".codex", ".cursor", ".gemini"] {
            let root = resolve_custom_dir(
                &base.join(root_name).to_string_lossy(),
                Some(base),
                Some(base),
            )
            .unwrap();
            assert_eq!(root.warn_agent_root, Some(base.join(root_name)));
        }
    }

    #[test]
    fn project_install_requires_yes_when_agents_missing() {
        let tmp = TempDir::new("proj-yes");
        let cwd = tmp.path().join("repo");
        let home = tmp.path().join("home");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();

        let env = env_with(&cwd, &home, false);
        let mut opts = default_opts();
        opts.project = true;

        let mut stderr = Vec::new();
        let refused = execute_install(&opts, &env, &mut Cursor::new(b""), &mut stderr);
        assert_eq!(refused.exit_code, EXIT_USAGE);
        assert!(!project_skill_path(&cwd).exists());
        assert!(String::from_utf8(stderr).unwrap().contains("no .agents"));

        opts.yes = true;
        let mut stderr = Vec::new();
        let ok = execute_install(&opts, &env, &mut Cursor::new(b""), &mut stderr);
        assert_eq!(ok.exit_code, EXIT_OK);
        assert!(project_skill_path(&cwd).exists());
    }

    #[test]
    fn ancestor_agents_and_git_root_detection() {
        let tmp = TempDir::new("ancestor");
        // Put a decoy .agents ABOVE the repo root; walk must stop at .git.
        fs::create_dir_all(tmp.path().join(".agents")).unwrap();
        let repo = tmp.path().join("repo");
        let sub = repo.join("a/b");
        fs::create_dir_all(repo.join(".git")).unwrap();
        fs::create_dir_all(&sub).unwrap();

        let info_no_agents = inspect_project_agents(&sub);
        assert!(!info_no_agents.local_agents_exists);
        assert_eq!(info_no_agents.ancestor_agents, None);
        assert_eq!(info_no_agents.git_root, Some(repo.clone()));

        fs::create_dir_all(repo.join(".agents")).unwrap();
        let info_with_agents = inspect_project_agents(&sub);
        assert!(!info_with_agents.local_agents_exists);
        assert_eq!(info_with_agents.ancestor_agents, Some(repo.join(".agents")));
        assert_eq!(info_with_agents.git_root, Some(repo));
    }

    #[test]
    fn status_transitions_crlf_and_force_policies() {
        let tmp = TempDir::new("transitions");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(cwd.join(".agents")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let dest = project_skill_path(&cwd);
        let current_hash = embedded_hash();

        // not_installed
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::NotInstalled
        );

        // installed
        let env = env_with(&cwd, &home, false);
        let mut opts = default_opts();
        opts.project = true;
        let out = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(out.exit_code, EXIT_OK);
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Installed
        );

        // Repeat install is up_to_date
        let repeat = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(repeat.exit_code, EXIT_OK);
        assert_eq!(
            repeat.payload.unwrap()["results"][0]["action"],
            "up_to_date"
        );

        // CRLF line endings still classify as installed
        let installed_lf = fs::read_to_string(&dest).unwrap();
        assert!(!installed_lf.contains('\r'));
        fs::write(&dest, installed_lf.replace('\n', "\r\n")).unwrap();
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Installed
        );

        // outdated (synthetic older valid body + matching SHA-256)
        let (older_content, older_hash) =
            format_installed_content("---\nname: riont\ndescription: Old version.\n---\n\nOld.\n");
        fs::write(&dest, older_content).unwrap();
        let insp_old = inspect_skill_file(&dest, &current_hash);
        assert_eq!(insp_old.status, InstallStatus::Outdated);
        assert_eq!(
            insp_old.installed_sha256.as_deref(),
            Some(older_hash.as_str())
        );

        // Outdated upgrade refused without --yes/--force, succeeds with --yes
        let refuse_old = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(refuse_old.exit_code, EXIT_USAGE);
        opts.yes = true;
        let upgrade_ok = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(upgrade_ok.exit_code, EXIT_OK);
        assert_eq!(
            upgrade_ok.payload.unwrap()["results"][0]["action"],
            "upgraded"
        );
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Installed
        );

        // modified (body edited while preserving integrity marker -> hash mismatch)
        let modified_body = format!("local pit note\n{installed_lf}");
        fs::write(&dest, modified_body).unwrap();
        let insp_mod = inspect_skill_file(&dest, &current_hash);
        assert_eq!(insp_mod.status, InstallStatus::Modified);
        assert_eq!(
            insp_mod.installed_sha256.as_deref(),
            Some(current_hash.as_str())
        );

        // modified (content appended after marker -> missing trailing marker)
        let modified_text = format!("{installed_lf}\nlocal pit note\n");
        fs::write(&dest, modified_text).unwrap();
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Modified
        );

        // Refuses overwrite without --force; overwrites with --force
        opts.yes = false;
        let refuse_mod = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(refuse_mod.exit_code, EXIT_USAGE);
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Modified
        );

        opts.force = true;
        let force_ok = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(force_ok.exit_code, EXIT_OK);
        assert_eq!(
            force_ok.payload.unwrap()["results"][0]["action"],
            "overwritten"
        );
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Installed
        );
    }

    #[cfg(unix)]
    #[test]
    fn symlink_detection_and_safe_replacement() {
        use std::os::unix::fs::symlink;

        let tmp = TempDir::new("symlink");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        let dest = project_skill_path(&cwd);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::create_dir_all(&home).unwrap();
        let current_hash = embedded_hash();

        // Dangling symlink still classified as "symlink"
        symlink(tmp.path().join("does-not-exist"), &dest).unwrap();
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Symlink
        );
        fs::remove_file(&dest).unwrap();

        // Live symlink: target must remain untouched when replaced with --force
        let target = tmp.path().join("target.md");
        fs::write(&target, b"original target").unwrap();
        symlink(&target, &dest).unwrap();
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Symlink
        );

        let env = env_with(&cwd, &home, false);
        let mut opts = default_opts();
        opts.project = true;
        let refused = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(refused.exit_code, EXIT_USAGE);
        assert!(fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink());

        opts.force = true;
        let replaced = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(replaced.exit_code, EXIT_OK);
        assert!(!fs::symlink_metadata(&dest)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(&target).unwrap(), "original target");
        assert_eq!(
            inspect_skill_file(&dest, &current_hash).status,
            InstallStatus::Installed
        );
    }

    #[test]
    fn uninstall_guards_modified_and_preserves_siblings_and_parents() {
        let tmp = TempDir::new("uninstall");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(cwd.join(".agents")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let env = env_with(&cwd, &home, false);

        let mut opts = default_opts();
        opts.project = true;
        assert_eq!(
            execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new()).exit_code,
            EXIT_OK
        );
        let dest = project_skill_path(&cwd);
        let riont_dir = dest.parent().unwrap().to_path_buf();
        let skills_dir = riont_dir.parent().unwrap().to_path_buf();

        // Modified file refused without --force
        fs::write(&dest, b"hand edited").unwrap();
        assert_eq!(
            execute_uninstall(&opts, &env, &mut Cursor::new(b""), &mut Vec::new()).exit_code,
            EXIT_USAGE
        );
        assert!(dest.exists());

        // With sibling file present inside riont/, uninstall deletes SKILL.md only
        let sibling = riont_dir.join("notes.txt");
        fs::write(&sibling, b"keep me").unwrap();
        opts.force = true;
        let out = execute_uninstall(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(out.exit_code, EXIT_OK);
        assert!(!dest.exists());
        assert!(sibling.exists());
        assert!(riont_dir.is_dir());

        // Reinstall, remove sibling, uninstall removes empty riont/ but keeps skills/ and .agents/
        assert_eq!(
            execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new()).exit_code,
            EXIT_OK
        );
        fs::remove_file(&sibling).unwrap();
        opts.force = false;
        let clean = execute_uninstall(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(clean.exit_code, EXIT_OK);
        assert!(!dest.exists());
        assert!(!riont_dir.exists());
        assert!(skills_dir.is_dir());
        assert!(cwd.join(".agents").is_dir());
    }

    #[test]
    fn deduplicates_dir_matching_global_target() {
        let tmp = TempDir::new("dedup");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();
        let env = env_with(&cwd, &home, false);

        let mut opts = default_opts();
        opts.agents = vec![SkillAgentArg::Claude];
        opts.dir = Some(home.join(".claude/skills").to_string_lossy().into_owned());

        let out = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(out.exit_code, EXIT_OK);
        let results = out.payload.unwrap()["results"].as_array().unwrap().clone();
        assert_eq!(results.len(), 1);
        assert!(home.join(".claude/skills/riont/SKILL.md").exists());
    }

    #[test]
    fn interactive_prompts_cover_project_global_and_eof() {
        let tmp = TempDir::new("interactive");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();
        let env = env_with(&cwd, &home, true);
        let opts = default_opts();

        // Choice 1 declining missing .agents
        let mut out_buf = Vec::new();
        let res = execute_install(&opts, &env, &mut Cursor::new(b"1\nn\n"), &mut out_buf);
        assert_eq!(res.exit_code, EXIT_OK);
        assert!(!project_skill_path(&cwd).exists());
        assert_eq!(res.payload.unwrap()["results"][0]["action"], "skipped");

        // Choice 1 confirming missing .agents
        let mut out_buf = Vec::new();
        let res = execute_install(&opts, &env, &mut Cursor::new(b"1\ny\n"), &mut out_buf);
        assert_eq!(res.exit_code, EXIT_OK);
        assert!(project_skill_path(&cwd).exists());

        // Choice 2 selecting 1,3 (agents + codex)
        let mut out_buf = Vec::new();
        let res = execute_install(&opts, &env, &mut Cursor::new(b"2\n1,3\n"), &mut out_buf);
        assert_eq!(res.exit_code, EXIT_OK);
        assert!(home.join(".agents/skills/riont/SKILL.md").exists());
        assert!(home.join(".codex/skills/riont/SKILL.md").exists());
        assert!(!home.join(".claude/skills/riont/SKILL.md").exists());

        // EOF cancels cleanly without panicking or spinning
        let mut out_buf = Vec::new();
        let res = execute_install(&opts, &env, &mut Cursor::new(b""), &mut out_buf);
        assert_eq!(res.exit_code, EXIT_OK);
        assert_eq!(res.payload.unwrap()["cancelled"], true);
    }

    #[test]
    fn non_tty_without_flags_returns_usage_error() {
        let tmp = TempDir::new("non-tty");
        let env = env_with(tmp.path(), tmp.path(), false);
        let opts = default_opts();
        let res = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(res.exit_code, EXIT_USAGE);
        assert!(res.payload.is_none());
    }

    #[test]
    fn relative_custom_dir_requires_cwd() {
        assert!(resolve_custom_dir("skills", None, Some(Path::new("/home/u"))).is_err());
    }

    #[test]
    fn non_tty_agent_root_dir_refuses_without_yes_and_allows_with_yes() {
        let tmp = TempDir::new("agent-root");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        let agent_root = tmp.path().join(".claude");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&agent_root).unwrap();

        let env = env_with(&cwd, &home, false);
        let mut opts = default_opts();
        opts.dir = Some(agent_root.to_string_lossy().into_owned());

        let mut stderr = Vec::new();
        let refused = execute_install(&opts, &env, &mut Cursor::new(b""), &mut stderr);
        assert_eq!(refused.exit_code, EXIT_USAGE);
        assert_eq!(refused.payload.unwrap()["results"][0]["action"], "refused");
        assert!(!agent_root.join("riont/SKILL.md").exists());
        assert!(String::from_utf8(stderr).unwrap().contains("Warning:"));

        opts.dry_run = true;
        let dry = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(dry.exit_code, EXIT_OK);
        assert_eq!(
            dry.payload.unwrap()["results"][0]["action"],
            "would_install"
        );
        assert!(!agent_root.join("riont/SKILL.md").exists());

        opts.dry_run = false;
        opts.yes = true;
        let ok = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        assert_eq!(ok.exit_code, EXIT_OK);
        assert_eq!(ok.payload.unwrap()["results"][0]["action"], "installed");
        assert!(agent_root.join("riont/SKILL.md").exists());
    }

    #[test]
    fn per_target_cancel_stops_remaining_prompts() {
        let tmp = TempDir::new("multi-cancel");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        let claude_path = global_skill_path(&home, &GLOBAL_AGENTS[1]);
        let codex_path = global_skill_path(&home, &GLOBAL_AGENTS[2]);
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(claude_path.parent().unwrap()).unwrap();
        fs::create_dir_all(codex_path.parent().unwrap()).unwrap();
        fs::write(&claude_path, b"modified claude").unwrap();
        fs::write(&codex_path, b"modified codex").unwrap();

        let env = env_with(&cwd, &home, true);
        let mut opts = default_opts();
        opts.agents = vec![SkillAgentArg::Claude, SkillAgentArg::Codex];

        // 'q' during install cancels immediately without prompting/modifying Codex.
        let mut stderr = Vec::new();
        let res = execute_install(&opts, &env, &mut Cursor::new(b"q\n"), &mut stderr);
        assert_eq!(res.exit_code, EXIT_OK);
        let payload = res.payload.unwrap();
        assert_eq!(payload["cancelled"], true);
        assert!(payload["results"].as_array().unwrap().is_empty());
        assert_eq!(fs::read_to_string(&claude_path).unwrap(), "modified claude");
        assert_eq!(fs::read_to_string(&codex_path).unwrap(), "modified codex");
        let stderr_text = String::from_utf8(stderr).unwrap();
        assert!(stderr_text.contains("Cancelled."));
        assert!(!stderr_text.contains(".codex"));

        // EOF during uninstall cancels immediately without prompting/deleting Codex.
        let mut stderr = Vec::new();
        let res = execute_uninstall(&opts, &env, &mut Cursor::new(b""), &mut stderr);
        assert_eq!(res.exit_code, EXIT_OK);
        let payload = res.payload.unwrap();
        assert_eq!(payload["cancelled"], true);
        assert!(payload["results"].as_array().unwrap().is_empty());
        assert!(claude_path.exists());
        assert!(codex_path.exists());
    }

    struct FailingWriter {
        kind: io::ErrorKind,
    }

    impl Write for FailingWriter {
        fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(self.kind, "simulated write failure"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::Error::new(self.kind, "simulated flush failure"))
        }
    }

    #[test]
    fn finish_action_with_prints_summary_on_tty_and_keeps_stdout_pure_json() {
        let tmp = TempDir::new("summary-tty");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();
        let env = env_with(&cwd, &home, true);

        // Single-target install
        let mut single_opts = default_opts();
        single_opts.agents = vec![SkillAgentArg::Antigravity];
        let outcome = execute_install(&single_opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        let antigravity_path = home.join(".gemini/config/skills/riont/SKILL.md");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = finish_action_with(outcome, true, &mut stdout, &mut stderr);
        assert_eq!(code, EXIT_OK);

        let parsed: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(parsed["results"].as_array().unwrap().len(), 1);
        assert_eq!(parsed["results"][0]["action"], "installed");
        assert_eq!(
            String::from_utf8(stderr).unwrap(),
            format!(
                "Success: Installed RIONT agent skill (Antigravity): {}\n",
                antigravity_path.display()
            )
        );

        // Multi-target install (fresh Generic (.agents) + fresh Antigravity after removing it)
        fs::remove_file(&antigravity_path).unwrap();
        let mut multi_opts = default_opts();
        multi_opts.agents = vec![SkillAgentArg::Antigravity, SkillAgentArg::Agents];
        let outcome = execute_install(&multi_opts, &env, &mut Cursor::new(b""), &mut Vec::new());
        let agents_path = home.join(".agents/skills/riont/SKILL.md");

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = finish_action_with(outcome, true, &mut stdout, &mut stderr);
        assert_eq!(code, EXIT_OK);

        let parsed: Value = serde_json::from_slice(&stdout).unwrap();
        let results = parsed["results"].as_array().unwrap();
        assert_eq!(results.len(), 2);
        assert_eq!(results[0]["action"], "installed");
        assert_eq!(results[1]["action"], "installed");
        let stderr_text = String::from_utf8(stderr).unwrap();
        assert!(stderr_text.contains(&format!(
            "Success: Installed RIONT agent skill (Antigravity): {}\n",
            antigravity_path.display()
        )));
        assert!(stderr_text.contains(&format!(
            "Success: Installed RIONT agent skill (Generic (.agents)): {}\n",
            agents_path.display()
        )));
    }

    #[test]
    fn finish_action_with_suppresses_summary_when_not_tty() {
        let tmp = TempDir::new("summary-non-tty");
        let cwd = tmp.path().join("proj");
        let home = tmp.path().join("home");
        fs::create_dir_all(&cwd).unwrap();
        fs::create_dir_all(&home).unwrap();
        let env = env_with(&cwd, &home, false);

        let mut opts = default_opts();
        opts.agents = vec![SkillAgentArg::Antigravity];
        let outcome = execute_install(&opts, &env, &mut Cursor::new(b""), &mut Vec::new());

        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = finish_action_with(outcome, false, &mut stdout, &mut stderr);
        assert_eq!(code, EXIT_OK);

        let parsed: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(parsed["results"][0]["action"], "installed");
        assert!(stderr.is_empty());
    }

    #[test]
    fn finish_action_with_ignores_stderr_errors_and_skips_summary_on_stdout_broken_pipe() {
        let payload = json!({
            "command": "install",
            "results": [{
                "action": "installed",
                "label": "Antigravity",
                "path": "/tmp/skill/SKILL.md",
                "message": null,
            }]
        });

        let mut stdout = Vec::new();
        let mut failing_stderr = FailingWriter {
            kind: io::ErrorKind::BrokenPipe,
        };
        let code = finish_action_with(
            ActionOutcome {
                exit_code: EXIT_OK,
                payload: Some(payload.clone()),
            },
            true,
            &mut stdout,
            &mut failing_stderr,
        );
        assert_eq!(code, EXIT_OK);
        let parsed: Value = serde_json::from_slice(&stdout).unwrap();
        assert_eq!(parsed["results"][0]["action"], "installed");

        let mut broken_stdout = FailingWriter {
            kind: io::ErrorKind::BrokenPipe,
        };
        let mut stderr = Vec::new();
        let code = finish_action_with(
            ActionOutcome {
                exit_code: EXIT_USAGE,
                payload: Some(payload),
            },
            true,
            &mut broken_stdout,
            &mut stderr,
        );
        assert_eq!(code, EXIT_USAGE);
        assert!(stderr.is_empty());
    }

    #[test]
    fn write_action_summary_formats_all_actions_and_handles_empty() {
        // Empty and missing/cancelled results emit nothing.
        for payload in [
            json!({ "command": "install", "cancelled": true, "results": [] }),
            json!({ "command": "install" }),
        ] {
            let mut buf = Vec::new();
            write_action_summary(&payload, &mut buf).unwrap();
            assert!(buf.is_empty());
        }

        let cases = [
            (
                "upgraded",
                Some("ignored note"),
                "Success: Upgraded RIONT agent skill (L): /p",
            ),
            (
                "overwritten",
                Some("ignored note"),
                "Success: Overwrote RIONT agent skill (L): /p",
            ),
            (
                "replaced_symlink",
                Some("ignored note"),
                "Success: Replaced symlink and installed RIONT agent skill (L): /p",
            ),
            (
                "up_to_date",
                Some("ignored note"),
                "Success: RIONT agent skill already up to date (L): /p",
            ),
            (
                "removed",
                Some("ignored note"),
                "Success: Removed RIONT agent skill (L): /p",
            ),
            (
                "removed_forced",
                Some("ignored note"),
                "Success: Removed RIONT agent skill (L): /p",
            ),
            (
                "removed_symlink",
                Some("ignored note"),
                "Success: Removed RIONT agent skill symlink (L): /p",
            ),
            (
                "would_install",
                None,
                "Dry run: Would install RIONT agent skill (L): /p",
            ),
            (
                "would_install",
                Some("no .agents directory"),
                "Dry run: Would install RIONT agent skill (L): /p — no .agents directory",
            ),
            (
                "would_upgrade",
                Some("real run requires --yes or --force"),
                "Dry run: Would upgrade RIONT agent skill (L): /p — real run requires --yes or --force",
            ),
            (
                "would_overwrite",
                Some("real run requires --force"),
                "Dry run: Would overwrite RIONT agent skill (L): /p — real run requires --force",
            ),
            (
                "would_replace_symlink",
                Some("real run requires --force"),
                "Dry run: Would replace symlink for RIONT agent skill (L): /p — real run requires --force",
            ),
            (
                "would_remove",
                Some("real run requires --force"),
                "Dry run: Would remove RIONT agent skill (L): /p — real run requires --force",
            ),
            (
                "not_installed",
                Some("ignored note"),
                "Not installed (L): /p",
            ),
            ("skipped", None, "Skipped (L): /p"),
            ("skipped", Some(""), "Skipped (L): /p"),
            (
                "skipped",
                Some("user declined upgrade"),
                "Skipped (L): /p — user declined upgrade",
            ),
            (
                "refused",
                Some("destination is a symlink"),
                "Refused (L): /p — destination is a symlink",
            ),
            (
                "error",
                Some("permission denied"),
                "Error (L): /p — permission denied",
            ),
            ("custom_action", None, "custom_action (L): /p"),
            (
                "custom_action",
                Some("extra detail"),
                "custom_action (L): /p — extra detail",
            ),
        ];

        for (action, msg, expected) in cases {
            let payload = json!({
                "results": [{
                    "action": action,
                    "label": "L",
                    "path": "/p",
                    "message": msg,
                }]
            });
            let mut buf = Vec::new();
            write_action_summary(&payload, &mut buf).unwrap();
            assert_eq!(String::from_utf8(buf).unwrap(), format!("{expected}\n"));
        }
    }
}
