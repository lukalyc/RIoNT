//! Stateless value parsing, clipboard, and target resolution helpers.

use riont_store::store::{NtType, NtValue, Store, TopicData};

/// Look up a topic in `store` accepting keys stored with or without a leading `/`.
pub(crate) fn lookup_store_topic<'a>(
    store: &'a Store,
    path: &str,
) -> Option<(&'a String, &'a TopicData)> {
    let stripped = path.strip_prefix('/').unwrap_or(path);
    if let Some(pair) = store.topics.get_key_value(stripped) {
        return Some(pair);
    }
    let with_slash = format!("/{stripped}");
    store.topics.get_key_value(&with_slash)
}

/// Parse user input into an NtValue, guided by the topic's current type.
pub(crate) fn parse_value(s: &str, hint: Option<NtType>) -> Result<NtValue, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty value".into());
    }
    match hint {
        Some(NtType::Boolean) => {
            if s.eq_ignore_ascii_case("true")
                || s.eq_ignore_ascii_case("t")
                || s == "1"
                || s.eq_ignore_ascii_case("on")
                || s.eq_ignore_ascii_case("yes")
            {
                Ok(NtValue::Boolean(true))
            } else if s.eq_ignore_ascii_case("false")
                || s.eq_ignore_ascii_case("f")
                || s == "0"
                || s.eq_ignore_ascii_case("off")
                || s.eq_ignore_ascii_case("no")
            {
                Ok(NtValue::Boolean(false))
            } else {
                Err("enter true/false (or t/f, 1/0, on/off, yes/no)".into())
            }
        }
        None if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") => {
            Ok(NtValue::Boolean(s.eq_ignore_ascii_case("true")))
        }
        Some(NtType::Int) => s
            .parse::<i64>()
            .map(NtValue::Int)
            .map_err(|_| format!("not an int: {}", s)),
        Some(NtType::Double) => s
            .parse::<f64>()
            .map(NtValue::Double)
            .map_err(|_| format!("not a number: {}", s)),
        Some(NtType::Str) => Ok(NtValue::Str(s.to_string())),
        None => {
            // Unknown type: try int, then double, then string.
            if let Ok(i) = s.parse::<i64>() {
                Ok(NtValue::Int(i))
            } else if let Ok(f) = s.parse::<f64>() {
                Ok(NtValue::Double(f))
            } else {
                Ok(NtValue::Str(s.to_string()))
            }
        }
        Some(_) => Err("only boolean/int/double/string topics are editable".into()),
    }
}

/// System clipboard via arboard (Windows/macOS/X11/Wayland).
pub(super) fn copy_to_clipboard(text: &str) -> Result<(), String> {
    arboard::Clipboard::new()
        .and_then(|mut c| c.set_text(text.to_string()))
        .map_err(|e| e.to_string())
}

/// Turn user input (team number, team:port, host, or host:port) into a
/// `host:port` target, mirroring the CLI argument handling in main.
pub fn resolve_target(input: &str) -> String {
    let input = input.trim();
    // Team number -> 10.TE.AM.2 (valid for 1 <= team < 25600, since team / 100 <= 255).
    if !input.is_empty() && input.bytes().all(|b| b.is_ascii_digit()) {
        if let Ok(team) = input.parse::<u32>() {
            if (1..25600).contains(&team) {
                return format!("10.{}.{}.2:{}", team / 100, team % 100, riont_nt4::NT_PORT);
            }
        }
    }
    // Team number with explicit port (<team>:<port>) -> 10.TE.AM.2:<port>.
    if let Some((lhs, rhs)) = input.split_once(':') {
        if !rhs.contains(':')
            && !lhs.is_empty()
            && lhs.bytes().all(|b| b.is_ascii_digit())
            && !rhs.is_empty()
            && rhs.bytes().all(|b| b.is_ascii_digit())
        {
            if let (Ok(team), Ok(port)) = (lhs.parse::<u32>(), rhs.parse::<u16>()) {
                if (1..25600).contains(&team) && port != 0 {
                    return format!("10.{}.{}.2:{}", team / 100, team % 100, port);
                }
            }
        }
    }
    riont_nt4::normalize_target_port(input)
}

/// Infer the WPILib generation from a target's host and port before live NT4
/// signals arrive.
pub fn infer_generation_from_target(target: &str) -> riont_store::store::WpilibGeneration {
    use riont_store::store::WpilibGeneration;
    let (host, port) = riont_nt4::split_target_host_port(target);
    let host = host.to_ascii_lowercase();
    let host = host.strip_suffix('.').unwrap_or(&host);
    if matches!(
        host,
        "172.26.0.1" | "172.27.0.1" | "172.30.0.1" | "robot.local"
    ) || (host.starts_with("systemcore") && host.ends_with(".local"))
        || port == Some(6810)
    {
        WpilibGeneration::Wpilib2027
    } else if host == "172.22.11.2"
        || (host.starts_with("roborio-") && host.ends_with("-frc.local"))
    {
        WpilibGeneration::Wpilib2026
    } else {
        WpilibGeneration::Unknown
    }
}

/// Return `true` if `host` (without port or IPv6 brackets) refers to loopback.
pub fn is_loopback_host(host: &str) -> bool {
    let host = host.strip_suffix('.').unwrap_or(host);
    if let Ok(ip) = host.parse::<std::net::IpAddr>() {
        return match ip {
            std::net::IpAddr::V4(v4) => v4.is_loopback(),
            std::net::IpAddr::V6(v6) => {
                v6.is_loopback() || v6.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback())
            }
        };
    }
    host.eq_ignore_ascii_case("localhost")
}

/// Where the resolved external editor command came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditorSource {
    Config,
    EnvVisual,
    EnvEditor,
}

impl EditorSource {
    pub fn label(self) -> &'static str {
        match self {
            EditorSource::Config => "configured",
            EditorSource::EnvVisual => "$VISUAL",
            EditorSource::EnvEditor => "$EDITOR",
        }
    }
}

/// Resolve the external editor command using priority:
/// `config_editor` -> `$VISUAL` -> `$EDITOR`. Empty/whitespace entries are
/// skipped; returns `None` when none are set (no hardcoded fallback).
pub fn resolve_editor_from(
    config_editor: Option<&str>,
    visual: Option<&str>,
    editor: Option<&str>,
) -> Option<(String, EditorSource)> {
    for (candidate, source) in [
        (config_editor, EditorSource::Config),
        (visual, EditorSource::EnvVisual),
        (editor, EditorSource::EnvEditor),
    ] {
        if let Some(trimmed) = candidate.map(str::trim).filter(|s| !s.is_empty()) {
            return Some((trimmed.to_string(), source));
        }
    }
    None
}

fn is_path_like_dir(p: &str) -> bool {
    (p.contains('/') || p.contains('\\') || p == "." || p == "..")
        && std::path::Path::new(p).is_dir()
}

pub(super) fn parse_editor_command_detailed(
    raw: &str,
) -> Result<(String, Vec<String>), &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("invalid editor command (check quotes)");
    }
    if is_path_like_dir(trimmed) {
        return Err("editor path is a directory, not an executable");
    }
    if std::path::Path::new(trimmed).is_file() {
        return Ok((trimmed.to_string(), vec![]));
    }
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut in_token = false;
    for c in trimmed.chars() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else {
                current.push(c);
            }
        } else if c == '"' || c == '\'' {
            quote = Some(c);
            in_token = true;
        } else if c.is_whitespace() {
            if in_token {
                tokens.push(std::mem::take(&mut current));
                in_token = false;
            }
        } else {
            current.push(c);
            in_token = true;
        }
    }
    if quote.is_some() {
        return Err("invalid editor command (check quotes)");
    }
    if in_token {
        tokens.push(current);
    }
    let mut iter = tokens.into_iter();
    let program = iter.next().ok_or("invalid editor command (check quotes)")?;
    if program.trim().is_empty() {
        return Err("invalid editor command (check quotes)");
    }
    if is_path_like_dir(&program) {
        return Err("editor path is a directory, not an executable");
    }
    Ok((program, iter.collect()))
}

/// Parse an editor command line into `(program, args)`.
/// Existing file paths (including unquoted Windows paths with spaces) are
/// returned intact as the program with no extra arguments. Otherwise tokens are
/// split on whitespace respecting `"..."` and `'...'` quotes without stripping
/// Windows `\` path separators. Returns `None` if empty, program is empty, or
/// quotes are unmatched.
pub fn parse_editor_command(raw: &str) -> Option<(String, Vec<String>)> {
    parse_editor_command_detailed(raw).ok()
}

#[cfg(test)]
mod tests {
    use crate::app::{App, MatrixSource};
    use riont_store::store::NtValue;

    #[test]
    fn overlay_group_collapses_cells_and_expands_members() {
        let mut app = App::new("127.0.0.1:5810".into());
        // Isolate from the developer's real ~/.config/riont/config.json.
        app.config = crate::config::Config::with_defaults();
        // Two pose topics: botpose (auto-classified) + targetpose (forced).
        app.apply_values(
            vec![
                (
                    "SmartDashboard/botpose_wpiblue".into(),
                    NtValue::DoubleArray(vec![1.0, 2.0, 0.0, 0.0, 0.0, 90.0]),
                    1_000,
                ),
                (
                    "SmartDashboard/targetpose".into(),
                    NtValue::DoubleArray(vec![3.0, 4.0, 0.0, 0.0, 0.0, 45.0]),
                    2_000,
                ),
            ],
            std::time::Instant::now(),
        );
        app.config
            .field
            .force_pose_topics
            .push("SmartDashboard/targetpose".into());
        app.watchlist = vec![
            MatrixSource::Topic("SmartDashboard/botpose_wpiblue".into()),
            MatrixSource::Topic("SmartDashboard/targetpose".into()),
        ];
        // Not overlaid yet: two cells, two single-member cards.
        assert_eq!(app.watchlist_cells().len(), 2);
        // Overlay both.
        app.config.field.overlay_topics = vec![
            "SmartDashboard/botpose_wpiblue".into(),
            "SmartDashboard/targetpose".into(),
        ];
        let cells = app.watchlist_cells();
        assert_eq!(cells.len(), 1, "cells: {:?}", cells);
        let members = app.field_members("SmartDashboard/botpose_wpiblue");
        assert_eq!(members.len(), 2, "members: {:?}", members);
    }

    #[test]
    fn parse_value_boolean_shorthands_and_strict_untyped_hint() {
        use super::parse_value;
        use riont_store::store::NtType;

        for s in ["true", "TRUE", "t", "T", "1", "on", "ON", "yes", " Yes "] {
            assert_eq!(
                parse_value(s, Some(NtType::Boolean)),
                Ok(NtValue::Boolean(true)),
                "{s:?}"
            );
        }
        for s in ["false", "FALSE", "f", "F", "0", "off", "OFF", "no", " No "] {
            assert_eq!(
                parse_value(s, Some(NtType::Boolean)),
                Ok(NtValue::Boolean(false)),
                "{s:?}"
            );
        }
        assert_eq!(
            parse_value("maybe", Some(NtType::Boolean)),
            Err("enter true/false (or t/f, 1/0, on/off, yes/no)".into())
        );

        // Untyped topics keep 1/0 as Int and shorthands like "t"/"yes" as Str.
        assert_eq!(parse_value("1", None), Ok(NtValue::Int(1)));
        assert_eq!(parse_value("0", None), Ok(NtValue::Int(0)));
        assert_eq!(parse_value("t", None), Ok(NtValue::Str("t".into())));
        assert_eq!(parse_value("yes", None), Ok(NtValue::Str("yes".into())));
        assert_eq!(parse_value("true", None), Ok(NtValue::Boolean(true)));
        assert_eq!(parse_value("false", None), Ok(NtValue::Boolean(false)));
    }

    #[test]
    fn resolve_editor_priority_and_blanks() {
        use super::{resolve_editor_from, EditorSource};

        assert_eq!(EditorSource::Config.label(), "configured");
        assert_eq!(EditorSource::EnvVisual.label(), "$VISUAL");
        assert_eq!(EditorSource::EnvEditor.label(), "$EDITOR");

        assert_eq!(
            resolve_editor_from(Some("  nvim  "), Some("vim"), Some("nano")),
            Some(("nvim".into(), EditorSource::Config))
        );
        assert_eq!(
            resolve_editor_from(Some("   "), Some(" vim "), Some("nano")),
            Some(("vim".into(), EditorSource::EnvVisual))
        );
        assert_eq!(
            resolve_editor_from(None, Some(""), Some("  code --wait ")),
            Some(("code --wait".into(), EditorSource::EnvEditor))
        );
        assert_eq!(
            resolve_editor_from(Some("   "), Some(" \t "), Some("nano")),
            Some(("nano".into(), EditorSource::EnvEditor))
        );
        assert_eq!(resolve_editor_from(None, None, None), None);
        assert_eq!(resolve_editor_from(Some(""), Some("  \t "), Some("")), None);
    }

    #[test]
    fn parse_editor_command_cases() {
        use super::parse_editor_command;

        assert_eq!(parse_editor_command(""), None);
        assert_eq!(parse_editor_command("   "), None);
        assert_eq!(parse_editor_command(r#""""#), None);
        assert_eq!(parse_editor_command("''"), None);
        assert_eq!(parse_editor_command(r#""" --wait"#), None);
        assert_eq!(parse_editor_command(r#""   ""#), None);
        assert_eq!(parse_editor_command(r#""   " --wait"#), None);
        assert_eq!(parse_editor_command(r#"code "unclosed"#), None);
        assert_eq!(parse_editor_command("'unclosed"), None);

        assert_eq!(parse_editor_command("nvim"), Some(("nvim".into(), vec![])));
        assert_eq!(
            parse_editor_command("  code --wait "),
            Some(("code".into(), vec!["--wait".into()]))
        );
        assert_eq!(
            parse_editor_command(r#"code --arg="a b""#),
            Some(("code".into(), vec!["--arg=a b".into()]))
        );
        assert_eq!(
            parse_editor_command(r#""C:\Program Files\VS Code\code.exe" --wait"#),
            Some((
                r"C:\Program Files\VS Code\code.exe".into(),
                vec!["--wait".into()]
            ))
        );
        assert_eq!(
            parse_editor_command(r#""C:\Program Files\VS Code\" --wait"#),
            Some((r"C:\Program Files\VS Code\".into(), vec!["--wait".into()]))
        );
        assert_eq!(
            parse_editor_command(r"'/Applications/My Editor/ed' --flag -n"),
            Some((
                "/Applications/My Editor/ed".into(),
                vec!["--flag".into(), "-n".into()]
            ))
        );
        assert_eq!(
            parse_editor_command(r"C:\Tools\ed.exe --wait"),
            Some((r"C:\Tools\ed.exe".into(), vec!["--wait".into()]))
        );

        use super::{is_path_like_dir, parse_editor_command_detailed};

        let sys_tmp = std::env::temp_dir().to_string_lossy().into_owned();
        assert!(!is_path_like_dir("code"));
        assert!(is_path_like_dir("."));
        assert!(is_path_like_dir(".."));
        assert!(is_path_like_dir(&sys_tmp));
        assert_eq!(parse_editor_command(&sys_tmp), None);
        assert_eq!(
            parse_editor_command_detailed(&format!("\"{}\" --wait", sys_tmp)),
            Err("editor path is a directory, not an executable")
        );
        assert_eq!(
            parse_editor_command_detailed(r#"code "unclosed"#),
            Err("invalid editor command (check quotes)")
        );

        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let dir =
            TempDir(std::env::temp_dir().join(format!("riont-editor-path-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&dir.0);
        let spaced_dir = dir.0.join("dir with spaces");
        std::fs::create_dir_all(&spaced_dir).expect("create spaced dir");
        let spaced_str = spaced_dir.to_string_lossy();
        assert!(is_path_like_dir(&spaced_str));
        if let Some(base) = spaced_dir.file_name().and_then(|n| n.to_str()) {
            assert!(!is_path_like_dir(base));
        }
        assert_eq!(parse_editor_command(&spaced_str), None);
        assert_eq!(
            parse_editor_command_detailed(&format!("\"{}\" --wait", spaced_str)),
            Err("editor path is a directory, not an executable")
        );
        let file = spaced_dir.join("my editor.sh");
        std::fs::write(&file, "#!/bin/sh\n").expect("write dummy editor");
        let raw = file.to_string_lossy().into_owned();
        assert_eq!(parse_editor_command(&raw), Some((raw, vec![])));
    }

    #[test]
    fn resolve_target_teams_ipv6_and_trimming() {
        use super::resolve_target;

        let p = riont_nt4::NT_PORT;
        for (input, expected) in [
            ("0", format!("0:{p}")),
            ("+118", format!("+118:{p}")),
            ("1", format!("10.0.1.2:{p}")),
            ("42", format!("10.0.42.2:{p}")),
            ("105", format!("10.1.5.2:{p}")),
            ("1008", format!("10.10.8.2:{p}")),
            ("9986", format!("10.99.86.2:{p}")),
            ("10234", format!("10.102.34.2:{p}")),
            ("25599", format!("10.255.99.2:{p}")),
            ("25600", format!("25600:{p}")),
            ("localhost", format!("localhost:{p}")),
            ("127.0.0.1:5814", "127.0.0.1:5814".to_string()),
            ("::1", format!("[::1]:{p}")),
            ("[::1]", format!("[::1]:{p}")),
            ("[::1]:5810", "[::1]:5810".to_string()),
            ("fe80::1", format!("[fe80::1]:{p}")),
            ("  1008  ", format!("10.10.8.2:{p}")),
            ("  ::1\t", format!("[::1]:{p}")),
            ("\t[::1]\n", format!("[::1]:{p}")),
            ("  localhost  ", format!("localhost:{p}")),
        ] {
            assert_eq!(resolve_target(input), expected, "input={input:?}");
        }
    }

    #[test]
    fn resolve_target_team_with_explicit_port() {
        use super::resolve_target;

        for (input, expected) in [
            ("1:6810", "10.0.1.2:6810"),
            ("9986:6810", "10.99.86.2:6810"),
            ("9986:5810", "10.99.86.2:5810"),
            ("25599:6810", "10.255.99.2:6810"),
            ("  9986:6810  ", "10.99.86.2:6810"),
            ("9986:0", "9986:0"),
            ("9986:+6810", "9986:+6810"),
            ("0:6810", "0:6810"),
            ("25600:6810", "25600:6810"),
            ("9986:65536", "9986:65536"),
            ("9986:", "9986:"),
            (":6810", ":6810"),
        ] {
            assert_eq!(resolve_target(input), expected, "input={input:?}");
        }
    }

    #[test]
    fn infer_generation_from_target_cases() {
        use super::infer_generation_from_target;
        use riont_store::store::WpilibGeneration;

        for (target, expected) in [
            ("172.26.0.1", WpilibGeneration::Wpilib2027),
            ("172.27.0.1:5810", WpilibGeneration::Wpilib2027),
            ("172.30.0.1:5810", WpilibGeneration::Wpilib2027),
            ("robot.local", WpilibGeneration::Wpilib2027),
            ("robot.local.", WpilibGeneration::Wpilib2027),
            ("ROBOT.LOCAL:5810", WpilibGeneration::Wpilib2027),
            ("systemcore.local:5810", WpilibGeneration::Wpilib2027),
            ("systemcore.local.:5810", WpilibGeneration::Wpilib2027),
            ("Systemcore-9986.LOCAL:5810", WpilibGeneration::Wpilib2027),
            ("10.99.86.2:6810", WpilibGeneration::Wpilib2027),
            ("[::1]:6810", WpilibGeneration::Wpilib2027),
            ("roborio-9986-frc.local:6810", WpilibGeneration::Wpilib2027),
            ("172.22.11.2", WpilibGeneration::Wpilib2026),
            ("172.22.11.2:5810", WpilibGeneration::Wpilib2026),
            ("roborio-9986-frc.local", WpilibGeneration::Wpilib2026),
            ("roborio-1234-frc.local.:5810", WpilibGeneration::Wpilib2026),
            ("ROBORIO-118-FRC.LOCAL:5810", WpilibGeneration::Wpilib2026),
            ("127.0.0.1:5810", WpilibGeneration::Unknown),
            ("10.99.86.2:5810", WpilibGeneration::Unknown),
            ("localhost:5810", WpilibGeneration::Unknown),
            ("[::1]:5810", WpilibGeneration::Unknown),
            ("my-robot.local:5810", WpilibGeneration::Unknown),
        ] {
            assert_eq!(
                infer_generation_from_target(target),
                expected,
                "target={target:?}"
            );
        }
    }

    #[test]
    fn is_loopback_host_cases() {
        use super::is_loopback_host;

        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("127.0.0.2"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("0:0:0:0:0:0:0:1"));
        assert!(is_loopback_host("::ffff:127.0.0.1"));
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("localhost."));
        assert!(is_loopback_host("LocalHost"));
        assert!(is_loopback_host("LOCALHOST"));

        assert!(!is_loopback_host("::ffff:10.99.86.2"));
        assert!(!is_loopback_host("[::1]"));
        assert!(!is_loopback_host("10.99.86.2"));
        assert!(!is_loopback_host("robot.local"));
        assert!(!is_loopback_host(""));
    }
}
