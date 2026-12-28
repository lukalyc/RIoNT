//! Non-backtracking glob matcher for NT4 topic paths.

/// Canonicalizes an NT4 topic path by trimming outer whitespace and stripping
/// all leading and trailing `/` characters. Returns an empty string for root
/// or blank inputs.
pub fn normalize_topic_path(raw: &str) -> String {
    raw.trim().trim_matches('/').to_string()
}

/// Returns `true` if `pattern` contains a glob wildcard (`*` or `?`).
pub fn is_glob_pattern(pattern: &str) -> bool {
    pattern.contains(['*', '?'])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token {
    /// Matches one exact character.
    Literal(char),
    /// Matches any single character except `/` (`?`).
    AnyNonSlash,
    /// Matches zero or more characters except `/` (`*`).
    Star,
    /// Matches zero or more characters including `/` (standalone `**` or inline `**`).
    DoubleStar,
    /// Matches `""` or `<any>/` (leading `**/` segment).
    LeadingDoubleStar,
    /// Matches `""` or `/<any>` (trailing `/**` segment).
    TrailingDoubleStar,
    /// Matches `/` or `/<any>/` (interior `/**/` segment).
    MiddleDoubleStar,
}

/// Compiled, non-backtracking (O(N*M) DP) glob matcher for NT4 topic paths.
#[derive(Debug, Clone)]
pub struct CompiledGlob {
    normalized: String,
    exact: bool,
    tokens: Vec<Token>,
}

impl CompiledGlob {
    /// Normalizes and validates a glob pattern, returning a compiled matcher.
    ///
    /// Rejects empty/root-only patterns and `***` wildcard runs.
    pub fn validate_glob(pattern: &str) -> Result<Self, String> {
        let normalized = normalize_topic_path(pattern);
        if normalized.is_empty() {
            return Err("glob pattern must not be empty".to_string());
        }
        if normalized.contains("***") {
            return Err("invalid glob pattern: use '**' for recursive wildcard".to_string());
        }

        let exact = !is_glob_pattern(&normalized);
        let tokens = if exact {
            Vec::new()
        } else {
            compile_tokens(&normalized)
        };

        Ok(Self {
            normalized,
            exact,
            tokens,
        })
    }

    /// Returns `true` when the pattern has no wildcards (`*` or `?`).
    pub fn is_exact(&self) -> bool {
        self.exact
    }

    /// Returns the canonical slashless pattern string.
    pub fn normalized(&self) -> &str {
        &self.normalized
    }

    /// Returns the literal prefix before the first `*` or `?`, with trailing
    /// `/` stripped, or `None` if the pattern starts with a wildcard.
    pub fn literal_prefix(&self) -> Option<String> {
        let end = self
            .normalized
            .find(['*', '?'])
            .unwrap_or(self.normalized.len());
        let prefix = self.normalized[..end].trim_end_matches('/');
        if prefix.is_empty() {
            None
        } else {
            Some(prefix.to_string())
        }
    }

    /// Normalizes `topic` and matches it against this pattern in O(N*M) time.
    pub fn matches(&self, topic: &str) -> bool {
        let topic_norm = normalize_topic_path(topic);
        if self.exact {
            return topic_norm == self.normalized;
        }

        let chars: Vec<char> = topic_norm.chars().collect();
        let n = chars.len();
        let mut prev = vec![false; n + 1];
        let mut curr = vec![false; n + 1];
        prev[0] = true;

        for &token in &self.tokens {
            match token {
                Token::Literal(expected) => {
                    curr[0] = false;
                    for j in 1..=n {
                        curr[j] = prev[j - 1] && chars[j - 1] == expected;
                    }
                }
                Token::AnyNonSlash => {
                    curr[0] = false;
                    for j in 1..=n {
                        curr[j] = prev[j - 1] && chars[j - 1] != '/';
                    }
                }
                Token::Star => {
                    curr[0] = prev[0];
                    for j in 1..=n {
                        curr[j] = prev[j] || (curr[j - 1] && chars[j - 1] != '/');
                    }
                }
                Token::DoubleStar => {
                    curr[0] = prev[0];
                    for j in 1..=n {
                        curr[j] = prev[j] || curr[j - 1];
                    }
                }
                Token::LeadingDoubleStar => {
                    let mut seen_prev = prev[0];
                    curr[0] = prev[0];
                    for j in 1..=n {
                        curr[j] = prev[j] || (seen_prev && chars[j - 1] == '/');
                        seen_prev = seen_prev || prev[j];
                    }
                }
                Token::TrailingDoubleStar => {
                    let mut after_slash = false;
                    curr[0] = prev[0];
                    for j in 1..=n {
                        after_slash = after_slash || (prev[j - 1] && chars[j - 1] == '/');
                        curr[j] = prev[j] || after_slash;
                    }
                }
                Token::MiddleDoubleStar => {
                    let mut after_slash = false;
                    curr[0] = false;
                    for j in 1..=n {
                        after_slash = after_slash || (prev[j - 1] && chars[j - 1] == '/');
                        curr[j] = after_slash && chars[j - 1] == '/';
                    }
                }
            }
            std::mem::swap(&mut prev, &mut curr);
        }

        prev[n]
    }
}

fn compile_tokens(normalized: &str) -> Vec<Token> {
    // Collapse consecutive standalone `**` segments so `a/**/**/b` and `**/**`
    // behave identically to `a/**/b` and `**`.
    let mut segs: Vec<&str> = Vec::new();
    for seg in normalized.split('/') {
        if seg == "**" && segs.last() == Some(&"**") {
            continue;
        }
        segs.push(seg);
    }

    if segs.len() == 1 && segs[0] == "**" {
        return vec![Token::DoubleStar];
    }

    let mut tokens = Vec::new();
    for (i, seg) in segs.iter().enumerate() {
        if *seg == "**" {
            if i == 0 {
                tokens.push(Token::LeadingDoubleStar);
            } else if i == segs.len() - 1 {
                tokens.push(Token::TrailingDoubleStar);
            } else {
                tokens.push(Token::MiddleDoubleStar);
            }
        } else {
            parse_segment_tokens(seg, &mut tokens);
            if i + 1 < segs.len() && segs[i + 1] != "**" {
                tokens.push(Token::Literal('/'));
            }
        }
    }

    tokens
}

fn parse_segment_tokens(seg: &str, out: &mut Vec<Token>) {
    let mut chars = seg.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    out.push(Token::DoubleStar);
                } else {
                    out.push(Token::Star);
                }
            }
            '?' => out.push(Token::AnyNonSlash),
            c => out.push(Token::Literal(c)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_topic_path_strips_whitespace_and_outer_slashes() {
        assert_eq!(normalize_topic_path("/a/b/"), "a/b");
        assert_eq!(normalize_topic_path("///a/b"), "a/b");
        assert_eq!(normalize_topic_path("/"), "");
        assert_eq!(normalize_topic_path(""), "");
        assert_eq!(normalize_topic_path("  /foo/bar  "), "foo/bar");
        assert_eq!(normalize_topic_path("  ///  "), "");
    }

    #[test]
    fn is_glob_pattern_detects_wildcards() {
        assert!(!is_glob_pattern("SmartDashboard/kP"));
        assert!(is_glob_pattern("SmartDashboard/*"));
        assert!(is_glob_pattern("SmartDashboard/k?"));
        assert!(is_glob_pattern("**/Pose"));
    }

    #[test]
    fn exact_match_and_sibling_rejection() {
        let glob = CompiledGlob::validate_glob("/SmartDashboard/kP").unwrap();
        assert!(glob.is_exact());
        assert_eq!(glob.normalized(), "SmartDashboard/kP");
        assert!(glob.matches("SmartDashboard/kP"));
        assert!(glob.matches("/SmartDashboard/kP"));
        assert!(glob.matches("  /SmartDashboard/kP/  "));
        assert!(!glob.matches("SmartDashboard/kP2"));
        assert!(!glob.matches("SmartDashboard/k"));
        assert!(!glob.matches("Other/SmartDashboard/kP"));
    }

    #[test]
    fn single_segment_star_and_question_mark() {
        let star = CompiledGlob::validate_glob("Drive/*/Speed").unwrap();
        assert!(!star.is_exact());
        assert!(star.matches("Drive/Left/Speed"));
        assert!(star.matches("/Drive/Right/Speed"));
        assert!(star.matches("Drive//Speed"));
        assert!(!star.matches("Drive/A/B/Speed"));
        assert!(!star.matches("Drive/Speed"));

        let q = CompiledGlob::validate_glob("Drive/k?").unwrap();
        assert!(q.matches("Drive/kP"));
        assert!(q.matches("Drive/kI"));
        assert!(!q.matches("Drive/k"));
        assert!(!q.matches("Drive/kPD"));
        assert!(!q.matches("Drive/k/"));

        let q_slash = CompiledGlob::validate_glob("a?b").unwrap();
        assert!(q_slash.matches("axb"));
        assert!(!q_slash.matches("a/b"));
        assert!(!q_slash.matches("ab"));

        let unicode = CompiledGlob::validate_glob("bot/?").unwrap();
        assert!(unicode.matches("bot/α"));
        assert!(!unicode.matches("bot/αβ"));
    }

    #[test]
    fn recursive_double_star_segment_semantics() {
        let mid = CompiledGlob::validate_glob("a/**/b").unwrap();
        assert!(mid.matches("a/b"));
        assert!(mid.matches("a/x/b"));
        assert!(mid.matches("a/x/y/b"));
        assert!(mid.matches("/a/x/y/b/"));
        assert!(!mid.matches("ab"));
        assert!(!mid.matches("ax/b"));
        assert!(!mid.matches("a/xb"));
        assert!(!mid.matches("a/b/c"));

        let collapsed = CompiledGlob::validate_glob("a/**/**/b").unwrap();
        assert!(collapsed.matches("a/b"));
        assert!(collapsed.matches("a/x/y/b"));
        assert!(!collapsed.matches("ab"));

        let trailing = CompiledGlob::validate_glob("a/**").unwrap();
        assert!(trailing.matches("a"));
        assert!(trailing.matches("/a/"));
        assert!(trailing.matches("a/x"));
        assert!(trailing.matches("a/x/y"));
        assert!(!trailing.matches("ab"));
        assert!(!trailing.matches("ax/y"));
        assert!(!trailing.matches("b/a"));

        let leading = CompiledGlob::validate_glob("**/x").unwrap();
        assert!(leading.matches("x"));
        assert!(leading.matches("a/x"));
        assert!(leading.matches("a/b/x"));
        assert!(!leading.matches("ax"));
        assert!(!leading.matches("a/bx"));
        assert!(!leading.matches("x/y"));

        let both = CompiledGlob::validate_glob("**/a/**").unwrap();
        assert!(both.matches("a"));
        assert!(both.matches("x/a"));
        assert!(both.matches("a/y"));
        assert!(both.matches("x/a/y"));
        assert!(!both.matches("xa"));
        assert!(!both.matches("ay"));
        assert!(!both.matches("xay"));

        let any = CompiledGlob::validate_glob("**").unwrap();
        assert!(any.matches(""));
        assert!(any.matches("/"));
        assert!(any.matches("a"));
        assert!(any.matches("a/b/c"));

        let any_dup = CompiledGlob::validate_glob("/**/**/").unwrap();
        assert!(any_dup.matches(""));
        assert!(any_dup.matches("a/b/c"));
    }

    #[test]
    fn inline_double_star_crosses_slashes() {
        let inline = CompiledGlob::validate_glob("foo**bar").unwrap();
        assert!(inline.matches("foobar"));
        assert!(inline.matches("fooxbar"));
        assert!(inline.matches("foo/bar"));
        assert!(inline.matches("foo/a/b/bar"));
        assert!(!inline.matches("foobaz"));
    }

    #[test]
    fn literal_prefix_extraction() {
        assert_eq!(
            CompiledGlob::validate_glob("SmartDashboard/kP")
                .unwrap()
                .literal_prefix(),
            Some("SmartDashboard/kP".to_string())
        );
        assert_eq!(
            CompiledGlob::validate_glob("Drive/Swerve/*")
                .unwrap()
                .literal_prefix(),
            Some("Drive/Swerve".to_string())
        );
        assert_eq!(
            CompiledGlob::validate_glob("Drive/k*")
                .unwrap()
                .literal_prefix(),
            Some("Drive/k".to_string())
        );
        assert_eq!(
            CompiledGlob::validate_glob("**/Pose")
                .unwrap()
                .literal_prefix(),
            None
        );
        assert_eq!(
            CompiledGlob::validate_glob("*Pose")
                .unwrap()
                .literal_prefix(),
            None
        );
        assert_eq!(
            CompiledGlob::validate_glob("?Pose")
                .unwrap()
                .literal_prefix(),
            None
        );
    }

    #[test]
    fn pathological_pattern_does_not_backtrack() {
        let glob = CompiledGlob::validate_glob("a*a*a*a*a*a*a*a*a*b").unwrap();
        let input = format!("{}c", "a".repeat(200));
        assert!(!glob.matches(&input));

        let matching = format!("{}b", "a".repeat(200));
        assert!(glob.matches(&matching));
    }

    #[test]
    fn invalid_patterns_are_rejected() {
        assert!(CompiledGlob::validate_glob("").is_err());
        assert!(CompiledGlob::validate_glob("/").is_err());
        assert!(CompiledGlob::validate_glob("   ").is_err());
        assert!(CompiledGlob::validate_glob("///").is_err());
        let err = CompiledGlob::validate_glob("a/***/b").unwrap_err();
        assert!(
            err.contains("use '**' for recursive wildcard"),
            "got: {err}"
        );
        assert!(CompiledGlob::validate_glob("****").is_err());
    }
}
