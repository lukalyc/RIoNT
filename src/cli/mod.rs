pub mod commands;
pub mod glob;
pub mod json;
pub mod session;

pub use commands::NtArgs;

/// Root CLI parser supporting either the interactive TUI or a read-only
/// headless subcommand.
#[derive(clap::Parser, Debug)]
#[command(
    name = "riont",
    version,
    about = "RIONT — Robot Inspection Over Network Tables",
    long_about = "RIONT — Robot Inspection Over Network Tables.\n\nRun `riont [target]` in a terminal for the interactive TUI, or use a read-only headless subcommand (`status`, `tree`, `ls`, `get`, `watch`, `choosers`, `schema`) for compact JSON/NDJSON output.\n\nExit codes: 0 ok, 2 usage/read-only error, 3 connection/timeout failure, 4 topic/schema not found.",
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
    /// Show NT4 connection status and summary metadata.
    Status {
        #[command(flatten)]
        nt: NtArgs,
        #[arg(long)]
        pretty: bool,
    },
    /// Show the topic hierarchy as a tree.
    Tree {
        #[command(flatten)]
        nt: NtArgs,
        prefix: Option<String>,
        #[arg(long, default_value_t = 2)]
        depth: usize,
        #[arg(long = "include-internal")]
        include_internal: bool,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        pretty: bool,
    },
    /// List topics matching an optional glob pattern or search filter.
    Ls {
        #[command(flatten)]
        nt: NtArgs,
        pattern: Option<String>,
        #[arg(long)]
        search: Option<String>,
        #[arg(long = "type")]
        type_filter: Option<String>,
        #[arg(long = "include-internal")]
        include_internal: bool,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        pretty: bool,
    },
    /// Read current values for topics matching one or more glob patterns.
    Get {
        #[command(flatten)]
        nt: NtArgs,
        #[arg(required = true)]
        patterns: Vec<String>,
        #[arg(long = "include-internal")]
        include_internal: bool,
        #[arg(long = "max-array", default_value_t = 32)]
        max_array: usize,
        #[arg(long)]
        full: bool,
        #[arg(long)]
        raw: bool,
        #[arg(long)]
        sample: Option<String>,
        #[arg(long)]
        pretty: bool,
    },
    /// Stream topic updates as NDJSON.
    Watch {
        #[command(flatten)]
        nt: NtArgs,
        #[arg(required = true)]
        patterns: Vec<String>,
        #[arg(long, default_value = "5s")]
        duration: String,
        #[arg(long)]
        count: Option<usize>,
        #[arg(long = "no-initial")]
        no_initial: bool,
        #[arg(long = "changes-only")]
        changes_only: bool,
        #[arg(long, default_value = "20ms")]
        interval: String,
        #[arg(long = "include-internal")]
        include_internal: bool,
        #[arg(long = "max-array", default_value_t = 32)]
        max_array: usize,
        #[arg(long)]
        full: bool,
        #[arg(long)]
        raw: bool,
    },
    /// List SendableChooser topics and their selected/available options.
    Choosers {
        #[command(flatten)]
        nt: NtArgs,
        #[arg(long)]
        pretty: bool,
    },
    /// Inspect built-in and live struct schemas.
    Schema {
        #[command(flatten)]
        nt: NtArgs,
        name: Option<String>,
        #[arg(long = "builtin-only")]
        builtin_only: bool,
        #[arg(long)]
        pretty: bool,
    },
}

/// Mutating verbs explicitly rejected because headless CLI v1 is read-only.
pub const READ_ONLY_REJECTED_VERBS: &[&str] = &["set", "put", "publish", "write"];

/// Intercept mutating verbs before clap treats them as a positional TUI target.
pub fn reject_write_verb_if_present(first_arg: Option<&str>) -> Option<i32> {
    let verb = first_arg?;
    if READ_ONLY_REJECTED_VERBS
        .iter()
        .any(|v| verb.eq_ignore_ascii_case(v))
    {
        json::write_error_json(
            "read_only",
            None,
            None,
            &format!("'{verb}' is unavailable: RIONT headless CLI v1 is strictly read-only"),
            Some("Use the interactive `riont` TUI to edit values, or inspect with `riont get`."),
        );
        return Some(session::EXIT_USAGE);
    }
    None
}

/// Execute a parsed headless subcommand and return the process exit code.
pub fn run_headless(cmd: Command) -> i32 {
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
        for verb in [
            "set", "SET", "put", "Put", "publish", "PUBLISH", "write", "Write",
        ] {
            assert_eq!(
                reject_write_verb_if_present(Some(verb)),
                Some(session::EXIT_USAGE)
            );
        }
        assert_eq!(reject_write_verb_if_present(None), None);
        assert_eq!(reject_write_verb_if_present(Some("9986")), None);
        assert_eq!(reject_write_verb_if_present(Some("localhost")), None);
        assert_eq!(reject_write_verb_if_present(Some("status")), None);
    }

    #[test]
    fn help_and_version_match_packaging_contract() {
        let help = Cli::command().render_help().to_string();
        assert!(help.contains("RIONT"));
        assert!(!help.contains("skill"));
        assert_eq!(
            Cli::command().render_version().trim(),
            format!("riont {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
