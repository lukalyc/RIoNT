//! Stateless value parsing, clipboard, and target resolution helpers.

use riont_store::store::{NtType, NtValue};

/// Parse user input into an NtValue, guided by the topic's current type.
pub(crate) fn parse_value(s: &str, hint: Option<NtType>) -> Result<NtValue, String> {
    let s = s.trim();
    if s.is_empty() {
        return Err("empty value".into());
    }
    match hint {
        Some(NtType::Boolean) | None
            if s.eq_ignore_ascii_case("true") || s.eq_ignore_ascii_case("false") =>
        {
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
        // Explicit boolean failure BEFORE the catch-all: a bool topic IS
        // editable, so "only boolean/int/double/string topics are editable"
        // reads as a lie when it is the INPUT (not the topic) that is invalid.
        Some(NtType::Boolean) => Err("enter true or false".into()),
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

/// Turn user input (team number, host, or host:port) into a `host:port`
/// target, mirroring the CLI argument handling in main.
pub fn resolve_target(input: &str) -> String {
    let input = input.trim();
    let port = riont_nt4::NT_PORT;
    // Team number -> 10.TE.AM.2 (valid for team < 10000).
    if let Ok(team) = input.parse::<u32>() {
        if team < 100 {
            return format!("10.{}.{}.2:{}", team / 100, team % 100, port);
        }
        if team < 10000 {
            return format!("10.{}.{:02}.2:{}", team / 100, team % 100, port);
        }
    }
    if input.contains(':') {
        input.to_string()
    } else {
        format!("{}:{}", input, port)
    }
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
}
