//! Lua 5.2 syntax check for the mod compat check (S1a): the Rust counterpart of
//! `parser.parse(text, { luaVersion: "5.2" })` from `luaparse`, as the TypeScript compat check called it in
//! `src/modCompat/fileSyntaxChecks.ts` (ported from there; the TypeScript check was removed in S1b-3b).
//!
//! Only the first error is reported. Position convention (matches luaparse's `[line:col]`):
//! `line` is 1-based, lines end at `\n`, `\r\n`, `\n\r` or a lone `\r`; `col` is the 0-based offset of the
//! offending token in UTF-16 code units from the start of its line (what luaparse reports for token errors).
use std::fmt;
use std::sync::OnceLock;

use full_moon::{ast::AstResult, tokenizer::TokenizerErrorType, Error as FmError, LuaVersion};
use rayon::prelude::*;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaSyntaxError {
    pub line: u32,
    pub col: u32,
    pub message: String,
}

impl fmt::Display for LuaSyntaxError {
    /// luaparse's shape: `[line:col] message`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "[{}:{}] {}", self.line, self.col, self.message)
    }
}

/// Maximum structural nesting (brackets and block keywords) we hand to the parser. Real Lua caps C levels at 200
/// and luaparse overflows the JS stack in the low thousands, so this only rejects pathological input.
const MAX_NESTING: usize = 6000;
/// Maximum length of a run of prefix operators (`not not not ...`, `- - -`) or right-associative chain (`..`, `^`).
const MAX_OPERATOR_RUN: usize = 20_000;
/// Stack for parser threads. Virtual reservation only; 6000 levels need a few MB.
const STACK_BYTES: usize = 256 * 1024 * 1024;

/// Checks `text` as Lua 5.2. Safe to call from any thread, but the parser recurses: use [`check_lua_many`]
/// (big-stack pool) for untrusted input.
pub fn check_lua(text: &str) -> Result<(), LuaSyntaxError> {
    if let Some(offset) = too_deep(text) {
        return Err(error_at(text, offset, "nesting too deep".to_string()));
    }
    let parsed = std::panic::catch_unwind(|| full_moon::parse_fallible(text, LuaVersion::lua52()));
    let result = match parsed {
        Ok(r) => r,
        Err(_) => return Err(LuaSyntaxError { line: 0, col: 0, message: "internal parser panic".to_string() }),
    };
    // full_moon does not validate string escapes (luaparse in 5.2 mode does, like the reference Lua lexer).
    let escape = first_bad_escape(text);
    match AstResult::into_result(result) {
        Ok(_) => match escape {
            Some((offset, message)) => Err(error_at(text, offset, message)),
            None => Ok(()),
        },
        Err(errors) => {
            let parse_error = first_error(text, &errors);
            match escape {
                Some((offset, message)) if (offset as u64) < errors[0].range().0.bytes() as u64 => {
                    Err(error_at(text, offset, message))
                }
                _ => Err(parse_error),
            }
        }
    }
}

/// First invalid escape in a quoted string (Lua 5.2: `\a \b \f \n \r \t \v \\ \" \' \<newline> \ddd \xXX \z`).
fn first_bad_escape(text: &str) -> Option<(usize, String)> {
    let b = text.as_bytes();
    let n = b.len();
    let mut i = 0usize;
    while i < n {
        let c = b[i];
        match c {
            b'-' if i + 1 < n && b[i + 1] == b'-' => {
                i += 2;
                if let Some(level) = long_bracket_level(b, i) {
                    i = skip_long(b, i, level);
                } else {
                    while i < n && b[i] != b'\n' && b[i] != b'\r' {
                        i += 1;
                    }
                }
            }
            b'[' => match long_bracket_level(b, i) {
                Some(level) => i = skip_long(b, i, level),
                None => i += 1,
            },
            b'"' | b'\'' => {
                i += 1;
                while i < n && b[i] != c && b[i] != b'\n' && b[i] != b'\r' {
                    if b[i] != b'\\' {
                        i += 1;
                        continue;
                    }
                    let esc = i;
                    i += 1;
                    let Some(&e) = b.get(i) else { break };
                    let near = |end: usize| String::from_utf8_lossy(&b[esc..end.min(n)]).into_owned();
                    match e {
                        b'a' | b'b' | b'f' | b'n' | b'r' | b't' | b'v' | b'\\' | b'"' | b'\'' | b'\n' | b'\r' => {
                            i += 1;
                            if (e == b'\n' && b.get(i) == Some(&b'\r')) || (e == b'\r' && b.get(i) == Some(&b'\n')) {
                                i += 1;
                            }
                        }
                        b'z' => {
                            i += 1;
                            while i < n && matches!(b[i], b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c) {
                                i += 1;
                            }
                        }
                        b'x' => {
                            if b.get(i + 1).is_some_and(u8::is_ascii_hexdigit) && b.get(i + 2).is_some_and(u8::is_ascii_hexdigit) {
                                i += 3;
                            } else {
                                return Some((esc, format!("hexadecimal digit expected near '{}'", near(i + 3))));
                            }
                        }
                        b'0'..=b'9' => {
                            let s = i;
                            while i < n && b[i].is_ascii_digit() && i - s < 3 {
                                i += 1;
                            }
                            let v: u32 = std::str::from_utf8(&b[s..i]).unwrap_or("0").parse().unwrap_or(0);
                            if v > 255 {
                                return Some((esc, format!("decimal escape too large near '\\{v}'")));
                            }
                        }
                        _ => {
                            // The offending character may be multi-byte: take the whole char.
                            let len = text[i..].chars().next().map_or(1, char::len_utf8);
                            return Some((esc, format!("invalid escape sequence near '{}'", near(i + len))));
                        }
                    }
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn first_error(text: &str, errors: &[FmError]) -> LuaSyntaxError {
    let Some(first) = errors.first() else {
        return LuaSyntaxError { line: 0, col: 0, message: "unknown error".to_string() };
    };
    let offset = first.range().0.bytes();
    let message = match first {
        FmError::TokenizerError(t) => match t.error() {
            TokenizerErrorType::UnexpectedToken(c) => format!("unexpected character '{c}'"),
            other => other.to_string(),
        },
        FmError::AstError(a) => {
            let extra = a.error_message();
            let tok = a.token().to_string();
            if extra.is_empty() {
                format!("unexpected token '{tok}'")
            } else {
                format!("{extra} near '{tok}'")
            }
        }
    };
    error_at(text, offset, message)
}

/// Line and UTF-16 column of byte `offset`, luaparse style.
fn error_at(text: &str, offset: usize, message: String) -> LuaSyntaxError {
    let mut offset = offset.min(text.len());
    while !text.is_char_boundary(offset) {
        offset -= 1;
    }
    let bytes = text.as_bytes();
    let mut line = 1u32;
    let mut line_start = 0usize;
    let mut i = 0usize;
    while i < offset {
        match bytes[i] {
            b'\n' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'\r' {
                    i += 1;
                }
                line += 1;
                line_start = i;
            }
            b'\r' => {
                i += 1;
                if i < bytes.len() && bytes[i] == b'\n' {
                    i += 1;
                }
                line += 1;
                line_start = i;
            }
            _ => i += 1,
        }
    }
    // An offset in the middle of a CRLF pair counts as the start of the next line only if past it; fine.
    let col = if line_start <= offset { text[line_start..offset].encode_utf16().count() as u32 } else { 0 };
    LuaSyntaxError { line, col, message }
}

/// Cheap lexical pre-scan that returns the byte offset where structural nesting or an operator chain
/// (prefix operators, right-associative `..` / `^`) exceeds the limits, skipping comments and strings.
fn too_deep(text: &str) -> Option<usize> {
    let b = text.as_bytes();
    let n = b.len();
    let mut i = 0usize;
    let mut depth = 0usize;
    let mut run = 0usize;
    while i < n {
        let c = b[i];
        let start = i;
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => {
                i += 1;
                continue;
            }
            b'-' if i + 1 < n && b[i + 1] == b'-' => {
                i += 2;
                if let Some(level) = long_bracket_level(b, i) {
                    i = skip_long(b, i, level);
                } else {
                    while i < n && b[i] != b'\n' && b[i] != b'\r' {
                        i += 1;
                    }
                }
                continue;
            }
            b'"' | b'\'' => {
                i += 1;
                while i < n && b[i] != c && b[i] != b'\n' && b[i] != b'\r' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i += 1;
            }
            b'[' => {
                if let Some(level) = long_bracket_level(b, i) {
                    i = skip_long(b, i, level);
                } else {
                    depth += 1;
                    i += 1;
                    run = 0;
                }
            }
            b'(' | b'{' => {
                depth += 1;
                i += 1;
                run = 0;
            }
            b')' | b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            b'-' | b'#' | b'+' | b'*' | b'/' | b'%' | b'^' | b'<' | b'>' | b'~' => {
                run += 1;
                i += 1;
                if i < n && (b[i] == b'=' || (c == b'/' && b[i] == b'/')) {
                    i += 1;
                }
            }
            b'.' if i + 1 < n && b[i + 1] == b'.' => {
                run += 1;
                i += if i + 2 < n && b[i + 2] == b'.' { 3 } else { 2 };
            }
            b'=' if i + 1 < n && b[i + 1] == b'=' => {
                run += 1;
                i += 2;
            }
            b';' | b',' | b'=' => {
                run = 0;
                i += 1;
            }
            c if c.is_ascii_alphanumeric() || c == b'_' => {
                let number = c.is_ascii_digit();
                while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || (number && b[i] == b'.')) {
                    i += 1;
                }
                match &b[start..i] {
                    b"function" | b"if" | b"do" | b"repeat" => {
                        depth += 1;
                        run = 0;
                    }
                    b"end" | b"until" => {
                        depth = depth.saturating_sub(1);
                        run = 0;
                    }
                    b"not" => {
                        run += 1;
                    }
                    b"and" | b"or" => {
                        run += 1;
                    }
                    b"local" | b"return" | b"then" | b"else" | b"elseif" | b"for" | b"while" | b"in" => {
                        run = 0;
                    }
                    _ => {}
                }
            }
            _ => {
                i += 1;
            }
        }
        if depth > MAX_NESTING || run > MAX_OPERATOR_RUN {
            return Some(start);
        }
    }
    None
}

/// `[=*[` at `i` returns the `=` count.
fn long_bracket_level(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let mut j = i + 1;
    while b.get(j) == Some(&b'=') {
        j += 1;
    }
    (b.get(j) == Some(&b'[')).then_some(j - i - 1)
}

/// Index after the closing bracket of the long bracket opened at `i` (or end of input).
fn skip_long(b: &[u8], i: usize, level: usize) -> usize {
    let mut j = i + level + 2;
    while j < b.len() {
        if b[j] == b']' {
            let mut k = j + 1;
            while b.get(k) == Some(&b'=') {
                k += 1;
            }
            if k - j - 1 == level && b.get(k) == Some(&b']') {
                return k + 1;
            }
        }
        j += 1;
    }
    b.len()
}

fn pool() -> &'static rayon::ThreadPool {
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .stack_size(STACK_BYTES)
            .thread_name(|i| format!("whmm-lua-check-{i}"))
            .build()
            .expect("lua check thread pool")
    })
}

/// Checks all texts in parallel on a dedicated pool whose threads have a large stack.
pub fn check_lua_many<S: AsRef<str> + Sync>(texts: &[S]) -> Vec<Result<(), LuaSyntaxError>> {
    pool().install(|| texts.par_iter().map(|t| check_lua(t.as_ref())).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ok(s: &str) {
        let r = check_lua(s);
        assert!(r.is_ok(), "expected valid: {s:?} -> {r:?}");
    }
    fn bad(s: &str) -> LuaSyntaxError {
        check_lua(s).expect_err(&format!("expected invalid: {s:?}"))
    }

    #[test]
    fn valid_basics() {
        ok("");
        ok("local a = 1 return a");
        ok("goto done ::done::");
        ok("for i = 1, 10 do if i == 2 then break end end");
        ok("local s = [==[ ]] ]=] ]==] --[[ c ]] --[=[ c ]=]");
        ok("local f = function(...) return select('#', ...) end");
        ok("x = 0x1p4 + 0xA.8 + 1e-3 + .5");
        ok("o:m(1)'s'{t}");
    }

    #[test]
    fn string_escapes_match_lua_52() {
        ok(r#"x = "a\n\t\\\"\'\65\065\x41\z   b""#);
        let e = bad("x = 1\ny = \"ui\\skins\"");
        assert_eq!((e.line, e.message.as_str()), (2, "invalid escape sequence near '\\s'"));
        assert!(bad(r#"x = "\256""#).message.starts_with("decimal escape too large"));
        assert!(bad(r#"x = "\xZ1""#).message.starts_with("hexadecimal digit expected"));
        bad(r#"x = "\u{41}""#);
        ok(r#"x = [[\q]] -- "\q""#);
    }

    #[test]
    fn invalid_basics() {
        bad("local = 1");
        bad("if x then");
        bad("x = 'abc");
        bad("x = [[abc");
        bad("x = = 1");
        bad("goto");
    }

    #[test]
    fn error_position() {
        let e = bad("local a = 1\nlocal b = 2 $");
        assert_eq!(e.line, 2);
        assert_eq!(e.col, 12);
        assert_eq!(e.to_string(), format!("[2:12] {}", e.message));
    }

    #[test]
    fn column_counts_utf16_units() {
        // U+1F600 is 2 UTF-16 units (4 UTF-8 bytes); U+00E9 is 1 unit (2 bytes).
        let e = bad("-- \u{e9}\nx = '\u{1F600}' $");
        assert_eq!(e.line, 2);
        assert_eq!(e.col, 9, "{e:?}");
    }

    #[test]
    fn lone_cr_is_a_line_break() {
        let e = bad("a = 1\rb = = 2");
        assert_eq!(e.line, 2);
    }

    #[test]
    fn deep_nesting_does_not_overflow() {
        for src in [
            "x = ".to_string() + &"(".repeat(200_000) + "1" + &")".repeat(200_000),
            "x = ".to_string() + &"{".repeat(200_000),
            "x = ".to_string() + &"not ".repeat(2_000_000) + "1",
            "x = ".to_string() + &"-".repeat(2_000_000) + "1",
            "x = ".to_string() + &"a..".repeat(2_000_000) + "a",
            "x = ".to_string() + &"a^".repeat(2_000_000) + "a",
            "x = ".to_string() + &"a+".repeat(2_000_000) + "a",
            "x = ".to_string() + &"function() return ".repeat(100_000),
            "do ".repeat(100_000),
        ]
        .iter()
        {
            let r = check_lua_many(&[src.as_str()]);
            assert_eq!(r.len(), 1);
        }
    }

    #[test]
    fn many_in_parallel_keeps_order() {
        let texts: Vec<String> = (0..200).map(|i| if i % 2 == 0 { "x = 1".to_string() } else { "x = =".to_string() }).collect();
        let r = check_lua_many(&texts);
        for (i, r) in r.iter().enumerate() {
            assert_eq!(r.is_ok(), i % 2 == 0);
        }
    }
}
