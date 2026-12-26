//! Terminal escape and control-character sanitization for rendered NT data.
//!
//! Rogue NetworkTables topic names, values, schemas, or diagnostics must never
//! inject ANSI escape sequences or control characters into the terminal.
//! Both helpers take a zero-allocation `Cow::Borrowed` fast path when the
//! input contains no ASCII/C1 control characters (valid UTF-8 such as `°`,
//! `…`, `ω`, `→` stays borrowed).

use std::borrow::Cow;
use std::iter::Peekable;
use std::str::Chars;

/// Sanitize text for single-line rendering.
///
/// Strips ANSI CSI (`ESC [` / 8-bit `0x9B` through final byte `0x40..=0x7E`)
/// and OSC (`ESC ]` through BEL, `0x9C`, or `ESC \`) sequences, replaces
/// `\r`, `\n`, and `\t` with `' '`, and drops all other control characters.
pub(crate) fn sanitize_inline(s: &str) -> Cow<'_, str> {
    if is_clean(s, false) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(sanitize_slow(s, false))
}

/// Sanitize an owned-or-borrowed string for single-line rendering without
/// cloning an already-clean `Cow::Owned` buffer.
pub(crate) fn sanitize_inline_cow(input: Cow<'_, str>) -> Cow<'_, str> {
    match input {
        Cow::Borrowed(s) => sanitize_inline(s),
        Cow::Owned(s) => {
            if is_clean(&s, false) {
                Cow::Owned(s)
            } else {
                Cow::Owned(sanitize_slow(&s, false))
            }
        }
    }
}

/// Sanitize text for multi-line rendering.
///
/// Uses the same zero-allocation fast path as [`sanitize_inline`] (allowing
/// `\n`). Strips ANSI CSI/OSC sequences and all non-`\n` control characters
/// while preserving `\n`.
pub(crate) fn sanitize_multiline(s: &str) -> Cow<'_, str> {
    if is_clean(s, true) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(sanitize_slow(s, true))
}

fn is_clean(s: &str, allow_newline: bool) -> bool {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if (b < 0x20 && !(allow_newline && b == b'\n')) || b == 0x7F {
            return false;
        }
        // UTF-8 encoding of C1 control characters U+0080..=U+009F is 0xC2 0x80..=0x9F.
        if b == 0xC2 && i + 1 < bytes.len() && (0x80..=0x9F).contains(&bytes[i + 1]) {
            return false;
        }
        i += 1;
    }
    true
}

fn sanitize_slow(s: &str, allow_newline: bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.peek() {
                Some('[') => {
                    chars.next();
                    skip_csi(&mut chars);
                }
                Some(']') => {
                    chars.next();
                    skip_osc(&mut chars);
                }
                _ => {}
            },
            '\u{009B}' => skip_csi(&mut chars),
            '\u{009D}' => skip_osc(&mut chars),
            '\n' if allow_newline => out.push('\n'),
            '\r' | '\n' | '\t' if !allow_newline => out.push(' '),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

fn skip_csi(chars: &mut Peekable<Chars<'_>>) {
    while let Some(&c) = chars.peek() {
        let code = c as u32;
        if (0x20..=0x3F).contains(&code) {
            chars.next();
        } else if (0x40..=0x7E).contains(&code) {
            chars.next();
            break;
        } else {
            break;
        }
    }
}

fn skip_osc(chars: &mut Peekable<Chars<'_>>) {
    while let Some(&c) = chars.peek() {
        if c == '\x07' || c == '\u{009C}' {
            chars.next();
            break;
        }
        if c == '\x1b' {
            let mut lookahead = chars.clone();
            lookahead.next();
            if lookahead.peek() == Some(&'\\') {
                chars.next();
                chars.next();
            }
            break;
        }
        chars.next();
    }
}
