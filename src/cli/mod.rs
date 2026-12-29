pub mod commands;
pub mod glob;
pub mod json;
pub mod session;
pub mod skill;

pub use commands::NtArgs;

/// Root CLI parser supporting either the interactive TUI or a read-only
/// headless subcommand.
#[derive(clap::Parser, Debug)]
#[command(
    name = "riont",
    version,
    about = "RIONT — Robot Inspection Over Network Tables",
    long_about = "RIONT — Robot Inspection Over Network Tables.\n\nRun `riont [target]` in a terminal for the interactive TUI, use a read-only headless NT4 subcommand (`status`, `tree`, `ls`, `get`, `watch`, `choosers`, `schema`) for compact JSON/NDJSON output, or run `riont skill` to print, install, check, or remove the built-in `SKILL.md`.\n\nExit codes: 0 ok, 1 local I/O error, 2 usage/read-only error, 3 connection/timeout failure, 4 topic/schema not found.",
    args_conflicts_with_subcommands = true
)]
pub struct Cli {
    /// Team number, IP, or IP:port for the interactive TUI. Falls back to last target / USB tether.
    pub target: Option<String>,
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Read-only headless subcommands emitting JSON or NDJSON.
#[derive(clap::Subcommand, Debug)]
pub enum Command {
    /// Show NT4 connection status and summary metadata (writes failure JSON to stdout with exit code 3).
    Status {
        #[command(flatten)]
        nt: NtArgs,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Show the topic hierarchy as a tree.
    Tree {
        #[command(flatten)]
        nt: NtArgs,
        /// Optional topic prefix to root the tree at.
        prefix: Option<String>,
        /// Maximum directory depth to expand (0 = unlimited).
        #[arg(long, default_value_t = 2)]
        depth: usize,
        /// Unhide internal '.' / '$' metadata topics.
        #[arg(long = "include-internal")]
        include_internal: bool,
        /// Maximum number of tree nodes (directories and leaf topics) to include (0 = unlimited).
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// List topics matching an optional glob pattern or search filter.
    Ls {
        #[command(flatten)]
        nt: NtArgs,
        /// Optional glob pattern to filter topic names.
        pattern: Option<String>,
        /// Case-insensitive substring or fuzzy topic-name filter.
        #[arg(long)]
        search: Option<String>,
        /// Filter topics by NT4 type name.
        #[arg(long = "type")]
        type_filter: Option<String>,
        /// Unhide internal '.' / '$' metadata topics.
        #[arg(long = "include-internal")]
        include_internal: bool,
        /// Maximum number of topics to return (0 = unlimited).
        #[arg(long, default_value_t = 200)]
        limit: usize,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Read current values for topics matching one or more glob patterns.
    Get {
        #[command(flatten)]
        nt: NtArgs,
        /// One or more topic names or glob patterns to read.
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Unhide internal '.' / '$' metadata topics.
        #[arg(long = "include-internal")]
        include_internal: bool,
        /// Maximum array elements to emit before truncating (0 = unlimited).
        #[arg(long = "max-array", default_value_t = 32)]
        max_array: usize,
        /// Disable both array-element and 256-byte raw hex caps.
        #[arg(long)]
        full: bool,
        /// Attach `raw_hex` on dynamically decoded struct values.
        #[arg(long)]
        raw: bool,
        /// Keep collecting for this window to compute `hz` (omitted otherwise).
        #[arg(long)]
        sample: Option<String>,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Stream topic updates as compact NDJSON (bounded to 5s by default).
    Watch {
        #[command(flatten)]
        nt: NtArgs,
        /// One or more topic names or glob patterns to watch.
        #[arg(required = true)]
        patterns: Vec<String>,
        /// Stop watching after this duration (0s = unlimited).
        #[arg(long, default_value = "5s")]
        duration: String,
        /// Stop after emitting this many events (`snapshot`, `update`, and `removed` combined).
        #[arg(long)]
        count: Option<usize>,
        /// Skip initial snapshot events on connect.
        #[arg(long = "no-initial")]
        no_initial: bool,
        /// Skip events whose value did not change.
        #[arg(long = "changes-only")]
        changes_only: bool,
        /// NT4 periodic subscription rate.
        #[arg(long, default_value = "20ms")]
        interval: String,
        /// Unhide internal '.' / '$' metadata topics.
        #[arg(long = "include-internal")]
        include_internal: bool,
        /// Maximum array elements to emit before truncating (0 = unlimited).
        #[arg(long = "max-array", default_value_t = 32)]
        max_array: usize,
        /// Disable both array-element and 256-byte raw hex caps.
        #[arg(long)]
        full: bool,
        /// Attach `raw_hex` on dynamically decoded struct values.
        #[arg(long)]
        raw: bool,
    },
    /// List SendableChooser and 2027 Selectable choosers and their active/selected options.
    Choosers {
        #[command(flatten)]
        nt: NtArgs,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Inspect built-in and live struct schemas.
    Schema {
        #[command(flatten)]
        nt: NtArgs,
        /// Optional schema name to inspect.
        name: Option<String>,
        /// Run offline without connecting to NT4, listing built-in schemas only.
        #[arg(long = "builtin-only")]
        builtin_only: bool,
        /// Pretty-print JSON output (compact single-line by default).
        #[arg(long)]
        pretty: bool,
    },
    /// Manage or print the built-in AI agent skill (`SKILL.md`).
    Skill {
        #[command(subcommand)]
        action: skill::SkillCommand,
    },
}

/// Mutating verbs explicitly rejected because headless CLI v1 is read-only.
pub const READ_ONLY_REJECTED_VERBS: &[&str] =
    &["set", "put", "publish", "write", "delete", "unset"];

/// Return the canonical rejected mutating verb if `first_arg` matches one case-insensitively.
pub fn is_read_only_rejected_verb(first_arg: Option<&str>) -> Option<&'static str> {
    let verb = first_arg?;
    READ_ONLY_REJECTED_VERBS
        .iter()
        .copied()
        .find(|v| verb.eq_ignore_ascii_case(v))
}

/// Intercept mutating verbs before clap treats them as a positional TUI target.
pub fn reject_write_verb_if_present(first_arg: Option<&str>) -> Option<i32> {
    let verb = first_arg?;
    is_read_only_rejected_verb(Some(verb))?;
    json::write_error_json(
        "read_only",
        None,
        None,
        &format!("'{verb}' is unavailable: RIONT headless CLI v1 is strictly read-only"),
        Some("Use the interactive `riont` TUI to edit values, or inspect with `riont get`."),
    );
    Some(session::EXIT_USAGE)
}

/// Execute a parsed headless subcommand and return the process exit code.
pub fn run_headless(cmd: Command) -> i32 {
    if let Command::Skill { action } = cmd {
        // `skill::run` is purely local/synchronous and never calls `Config::load()`.
        return skill::run(action);
    }
    let rt = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(rt) => rt,
        Err(err) => {
            json::write_error_json(
                "runtime_error",
                None,
                None,
                &format!("failed to initialize async runtime: {err}"),
                None,
            );
            return 1;
        }
    };

    let result = rt.block_on(async move {
        match cmd {
            Command::Status { nt, pretty } => commands::cmd_status(nt, pretty).await,
            Command::Tree {
                nt,
                prefix,
                depth,
                include_internal,
                limit,
                pretty,
            } => commands::cmd_tree(nt, prefix, depth, include_internal, limit, pretty).await,
            Command::Ls {
                nt,
                pattern,
                search,
                type_filter,
                include_internal,
                limit,
                pretty,
            } => {
                commands::cmd_ls(
                    nt,
                    pattern,
                    search,
                    type_filter,
                    include_internal,
                    limit,
                    pretty,
                )
                .await
            }
            Command::Get {
                nt,
                patterns,
                include_internal,
                max_array,
                full,
                raw,
                sample,
                pretty,
            } => {
                commands::cmd_get(
                    nt,
                    patterns,
                    include_internal,
                    max_array,
                    full,
                    raw,
                    sample,
                    pretty,
                )
                .await
            }
            Command::Watch {
                nt,
                patterns,
                duration,
                count,
                no_initial,
                changes_only,
                interval,
                include_internal,
                max_array,
                full,
                raw,
            } => {
                commands::cmd_watch(
                    nt,
                    patterns,
                    duration,
                    count,
                    no_initial,
                    changes_only,
                    interval,
                    include_internal,
                    max_array,
                    full,
                    raw,
                )
                .await
            }
            Command::Choosers { nt, pretty } => commands::cmd_choosers(nt, pretty).await,
            Command::Schema {
                nt,
                name,
                builtin_only,
                pretty,
            } => commands::cmd_schema(nt, name, builtin_only, pretty).await,
            Command::Skill { .. } => unreachable!("handled synchronously before runtime init"),
        }
    });

    match result {
        Ok(code) => code,
        Err(e) => {
            json::write_error_json(
                e.code,
                e.target.as_deref(),
                e.target_source,
                &e.message,
                e.hint.as_deref(),
            );
            e.exit_code
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::{CommandFactory, Parser};

    #[test]
    fn parse_tui_no_args() {
        let cli = Cli::try_parse_from(["riont"]).unwrap();
        assert_eq!(cli.target, None);
        assert!(cli.command.is_none());
    }

    #[test]
    fn parse_tui_team_number() {
        let cli = Cli::try_parse_from(["riont", "9986"]).unwrap();
        assert_eq!(cli.target.as_deref(), Some("9986"));
        assert!(cli.command.is_none());
    }

    #[test]
    fn parse_tui_ip_port() {
        let cli = Cli::try_parse_from(["riont", "127.0.0.1:5814"]).unwrap();
        assert_eq!(cli.target.as_deref(), Some("127.0.0.1:5814"));
        assert!(cli.command.is_none());
    }

    #[test]
    fn reject_target_with_subcommand() {
        assert!(Cli::try_parse_from(["riont", "9986", "status"]).is_err());
    }

    #[test]
    fn parse_status_subcommand() {
        let cli = Cli::try_parse_from([
            "riont",
            "status",
            "-t",
            "9986",
            "--timeout",
            "5s",
            "--settle",
            "100ms",
            "--pretty",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Status { nt, pretty }) => {
                assert_eq!(nt.target.as_deref(), Some("9986"));
                assert_eq!(nt.timeout, "5s");
                assert_eq!(nt.settle, "100ms");
                assert!(pretty);
            }
            other => panic!("expected Status, got {other:?}"),
        }
    }

    #[test]
    fn parse_tree_subcommand() {
        let cli = Cli::try_parse_from([
            "riont",
            "tree",
            "/SmartDashboard",
            "-t",
            "127.0.0.1:5814",
            "--depth",
            "3",
            "--include-internal",
            "--limit",
            "50",
            "--pretty",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Tree {
                nt,
                prefix,
                depth,
                include_internal,
                limit,
                pretty,
            }) => {
                assert_eq!(nt.target.as_deref(), Some("127.0.0.1:5814"));
                assert_eq!(prefix.as_deref(), Some("/SmartDashboard"));
                assert_eq!(depth, 3);
                assert!(include_internal);
                assert_eq!(limit, 50);
                assert!(pretty);
            }
            other => panic!("expected Tree, got {other:?}"),
        }
    }

    #[test]
    fn parse_ls_subcommand() {
        let cli = Cli::try_parse_from([
            "riont",
            "ls",
            "/Drive/*",
            "--search",
            "gyro",
            "--type",
            "double",
            "--include-internal",
            "--limit",
            "25",
            "--pretty",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Ls {
                pattern,
                search,
                type_filter,
                include_internal,
                limit,
                pretty,
                ..
            }) => {
                assert_eq!(pattern.as_deref(), Some("/Drive/*"));
                assert_eq!(search.as_deref(), Some("gyro"));
                assert_eq!(type_filter.as_deref(), Some("double"));
                assert!(include_internal);
                assert_eq!(limit, 25);
                assert!(pretty);
            }
            other => panic!("expected Ls, got {other:?}"),
        }
    }

    #[test]
    fn parse_get_subcommand() {
        let cli = Cli::try_parse_from([
            "riont",
            "get",
            "/Robot/Pose",
            "/FMSInfo/*",
            "--include-internal",
            "--max-array",
            "8",
            "--full",
            "--raw",
            "--sample",
            "100ms",
            "--pretty",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Get {
                patterns,
                include_internal,
                max_array,
                full,
                raw,
                sample,
                pretty,
                ..
            }) => {
                assert_eq!(patterns, vec!["/Robot/Pose", "/FMSInfo/*"]);
                assert!(include_internal);
                assert_eq!(max_array, 8);
                assert!(full);
                assert!(raw);
                assert_eq!(sample.as_deref(), Some("100ms"));
                assert!(pretty);
            }
            other => panic!("expected Get, got {other:?}"),
        }
    }

    #[test]
    fn parse_watch_subcommand() {
        let cli = Cli::try_parse_from([
            "riont",
            "watch",
            "/Drive/*",
            "--duration",
            "2s",
            "--count",
            "10",
            "--no-initial",
            "--changes-only",
            "--interval",
            "50ms",
            "--include-internal",
            "--max-array",
            "16",
            "--full",
            "--raw",
        ])
        .unwrap();
        match cli.command {
            Some(Command::Watch {
                patterns,
                duration,
                count,
                no_initial,
                changes_only,
                interval,
                include_internal,
                max_array,
                full,
                raw,
                ..
            }) => {
                assert_eq!(patterns, vec!["/Drive/*"]);
                assert_eq!(duration, "2s");
                assert_eq!(count, Some(10));
                assert!(no_initial);
                assert!(changes_only);
                assert_eq!(interval, "50ms");
                assert!(include_internal);
                assert_eq!(max_array, 16);
                assert!(full);
                assert!(raw);
            }
            other => panic!("expected Watch, got {other:?}"),
        }
    }

    #[test]
    fn parse_choosers_subcommand() {
        let cli =
            Cli::try_parse_from(["riont", "choosers", "-t", "localhost", "--pretty"]).unwrap();
        match cli.command {
            Some(Command::Choosers { nt, pretty }) => {
                assert_eq!(nt.target.as_deref(), Some("localhost"));
                assert!(pretty);
            }
            other => panic!("expected Choosers, got {other:?}"),
        }
    }

    #[test]
    fn parse_schema_subcommand() {
        let cli = Cli::try_parse_from(["riont", "schema", "Pose2d", "--builtin-only", "--pretty"])
            .unwrap();
        match cli.command {
            Some(Command::Schema {
                name,
                builtin_only,
                pretty,
                ..
            }) => {
                assert_eq!(name.as_deref(), Some("Pose2d"));
                assert!(builtin_only);
                assert!(pretty);
            }
            other => panic!("expected Schema, got {other:?}"),
        }
    }

    #[test]
    fn write_verb_guard() {
        for (verb, expected) in [
            ("set", "set"),
            ("SET", "set"),
            ("put", "put"),
            ("Put", "put"),
            ("publish", "publish"),
            ("PUBLISH", "publish"),
            ("write", "write"),
            ("Write", "write"),
            ("delete", "delete"),
            ("DELETE", "delete"),
            ("unset", "unset"),
            ("Unset", "unset"),
        ] {
            assert_eq!(is_read_only_rejected_verb(Some(verb)), Some(expected));
        }
        assert_eq!(is_read_only_rejected_verb(None), None);
        assert_eq!(is_read_only_rejected_verb(Some("9986")), None);
        assert_eq!(is_read_only_rejected_verb(Some("localhost")), None);
        assert_eq!(is_read_only_rejected_verb(Some("status")), None);
    }

    #[test]
    fn parse_skill_subcommands() {
        let cases: &[&[&str]] = &[
            &["riont", "skill", "print"],
            &["riont", "skill", "status", "--pretty"],
            &[
                "riont",
                "skill",
                "install",
                "--global",
                "--agent",
                "claude",
                "--agent",
                "cursor",
                "--dry-run",
            ],
            &["riont", "skill", "install", "--project", "-y", "--force"],
            &["riont", "skill", "uninstall", "--dir", "/tmp/x"],
        ];
        for args in cases {
            let cli = Cli::try_parse_from(*args)
                .unwrap_or_else(|err| panic!("failed to parse {args:?}: {err}"));
            assert!(
                matches!(cli.command, Some(Command::Skill { .. })),
                "expected Skill for {args:?}, got {:?}",
                cli.command
            );
        }
    }

    #[test]
    fn help_and_version_match_packaging_contract() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("RIONT"));
        assert!(help.contains("skill"));
        assert_eq!(
            Cli::command().render_version().trim(),
            format!("riont {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
