//! The Lua function selector of Edit Text File: where a `function name` declaration sits in a script.
//!
//! TypeScript asks `luaparse` (Lua 5.1, the default) for `FunctionDeclaration.range` and walks `statement.body` arrays
//! only, so a function inside an `if`/`else` clause is never found. Here full_moon parses and its ranges are converted to
//! UTF-16 offsets; what luaparse accepts is replayed on top of it:
//!
//! * Lua 5.1 first. It refuses what luaparse refuses and accepts `goto` as a name. luaparse also takes hex floats and a
//!   backslash before CRLF in a quoted string, which full_moon's 5.1 refuses; only then is 5.2 tried, and a `goto` or a
//!   label in what it parses is refused again (the one residual difference: a script using `goto` as a name *and* a hex
//!   float is refused).
//! * what full_moon accepts and luaparse refuses: a call whose `(` is on another line than the callee's last token
//!   (`ambiguous syntax`), `break` outside a loop (a function body starts a new context), `...` outside a vararg
//!   function, a decimal escape above 255, an assignment to a parenthesised name, and `0x.8`.
//!
//! Messages are luaparse's wording with a best-effort position (`[line:col]`); callers keep only the stable prefix.
use full_moon::ast::{self, Ast, Block, Expression, FunctionArgs, LastStmt, Parameter, Prefix, Stmt, Var};
use full_moon::node::Node;
use full_moon::tokenizer::{StringLiteralQuoteType, Symbol, TokenReference, TokenType};
use full_moon::visitors::Visitor;
use full_moon::LuaVersion;

/// A `FunctionDeclaration` found by the walk: its rebuilt name and its range in UTF-16 units (`[start, end)`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LuaFunction {
    pub name: String,
    pub start: usize,
    pub end: usize,
}

/// luaparse's line numbering: `\n`, `\r`, `\r\n` and `\n\r` each end a line.
fn line_starts(text: &str) -> Vec<usize> {
    let bytes = text.as_bytes();
    let mut starts = vec![0usize];
    let mut at = 0;
    while at < bytes.len() {
        let byte = bytes[at];
        if byte == b'\n' || byte == b'\r' {
            let pair = bytes.get(at + 1).is_some_and(|next| (*next == b'\n' || *next == b'\r') && *next != byte);
            at += if pair { 2 } else { 1 };
            starts.push(at);
        } else {
            at += 1;
        }
    }
    starts
}

fn line_of(starts: &[usize], offset: usize) -> usize {
    starts.partition_point(|start| *start <= offset)
}

struct Frame {
    vararg: bool,
    loops: usize,
}

struct Checks<'a> {
    text: &'a str,
    lines: Vec<usize>,
    /// Start offsets of the tokens that are not trivia, in order.
    significant: Vec<usize>,
    frames: Vec<Frame>,
    errors: Vec<(usize, String)>,
}

impl Checks<'_> {
    fn error(&mut self, offset: usize, message: &str) {
        self.errors.push((offset, message.to_string()));
    }

    fn loops(&mut self, enter: bool) {
        if let Some(frame) = self.frames.last_mut() {
            frame.loops = if enter { frame.loops + 1 } else { frame.loops - 1 };
        }
    }

    fn near(&self, offset: usize, length: usize) -> String {
        let end = (offset + length).min(self.text.len());
        let end = (end..=self.text.len()).find(|at| self.text.is_char_boundary(*at)).unwrap_or(self.text.len());
        self.text[offset..end].to_string()
    }
}

fn start_of(token: &TokenReference) -> usize {
    token.token().start_position().bytes()
}

impl Visitor for Checks<'_> {
    fn visit_function_body(&mut self, body: &ast::FunctionBody) {
        let vararg = body.parameters().iter().any(|parameter| matches!(parameter, Parameter::Ellipsis(_)));
        self.frames.push(Frame { vararg, loops: 0 });
    }

    fn visit_function_body_end(&mut self, _: &ast::FunctionBody) {
        self.frames.pop();
    }

    fn visit_while(&mut self, _: &ast::While) {
        self.loops(true);
    }

    fn visit_while_end(&mut self, _: &ast::While) {
        self.loops(false);
    }

    fn visit_repeat(&mut self, _: &ast::Repeat) {
        self.loops(true);
    }

    fn visit_repeat_end(&mut self, _: &ast::Repeat) {
        self.loops(false);
    }

    fn visit_numeric_for(&mut self, _: &ast::NumericFor) {
        self.loops(true);
    }

    fn visit_numeric_for_end(&mut self, _: &ast::NumericFor) {
        self.loops(false);
    }

    fn visit_generic_for(&mut self, _: &ast::GenericFor) {
        self.loops(true);
    }

    fn visit_generic_for_end(&mut self, _: &ast::GenericFor) {
        self.loops(false);
    }

    fn visit_last_stmt(&mut self, statement: &LastStmt) {
        if let LastStmt::Break(token) = statement {
            if self.frames.last().is_some_and(|frame| frame.loops == 0) {
                // luaparse reports the token after the `break`; the stable part is the wording.
                let at = token.token().end_position().bytes();
                let message = format!("no loop to break near '{}'", self.near(at, 0));
                self.error(start_of(token), &message);
            }
        }
    }

    fn visit_expression(&mut self, expression: &Expression) {
        if let Expression::Symbol(token) = expression {
            if matches!(token.token_type(), TokenType::Symbol { symbol: Symbol::Ellipsis }) && self.frames.last().is_some_and(|frame| !frame.vararg) {
                self.error(start_of(token), "cannot use '...' outside a vararg function near '...'");
            }
        }
    }

    fn visit_function_args(&mut self, args: &FunctionArgs) {
        let FunctionArgs::Parentheses { parentheses, .. } = args else { return };
        let open = start_of(parentheses.tokens().0);
        let before = self.significant.partition_point(|start| *start < open);
        if before == 0 {
            return;
        }
        let previous = self.significant[before - 1];
        if line_of(&self.lines, previous) != line_of(&self.lines, open) {
            self.error(open, "ambiguous syntax (function call x new statement) near '('");
        }
    }

    fn visit_assignment(&mut self, assignment: &ast::Assignment) {
        for variable in assignment.variables() {
            if let Var::Expression(expression) = variable {
                if expression.suffixes().next().is_none() && matches!(expression.prefix(), Prefix::Expression(_)) {
                    let at = start_of_prefix(expression.prefix());
                    self.error(at, "unexpected symbol '=' near '1'");
                }
            }
        }
    }
}

fn start_of_prefix(prefix: &Prefix) -> usize {
    prefix.start_position().map_or(0, |position| position.bytes())
}

/// Tokens with a decimal escape above 255 (`'\400'`) and hex numbers without a digit before the point (`0x.8`).
fn token_errors(ast: &Ast, check_hex_point: bool, checks: &mut Checks<'_>) {
    for token in ast.nodes().tokens() {
        match token.token_type() {
            TokenType::StringLiteral { literal, quote_type, .. } if *quote_type != StringLiteralQuoteType::Brackets => {
                let bytes = literal.as_bytes();
                let mut at = 0;
                while at < bytes.len() {
                    if bytes[at] != b'\\' {
                        at += 1;
                        continue;
                    }
                    at += 1;
                    let start = at;
                    while at < bytes.len() && bytes[at].is_ascii_digit() && at - start < 3 {
                        at += 1;
                    }
                    if at == start {
                        // Any other escape: the escaped character is not looked at again (so `\\` is one escape).
                        at += literal[at..].chars().next().map_or(1, char::len_utf8);
                        continue;
                    }
                    let value: u32 = literal[start..at].parse().unwrap_or(0);
                    if value > 255 {
                        checks.error(start_of(token), &format!("decimal escape too large near '\\{value}'"));
                    }
                }
            }
            TokenType::Number { text } if check_hex_point => {
                let text = text.as_str();
                if (text.starts_with("0x") || text.starts_with("0X")) && text.as_bytes().get(2) == Some(&b'.') {
                    checks.error(start_of(token), "malformed number near '0x'");
                }
            }
            _ => {}
        }
    }
}

fn message_at(text: &str, offset: usize, message: &str) -> String {
    let starts = line_starts(text);
    let line = line_of(&starts, offset);
    let column = text[starts[line - 1]..offset.min(text.len())].encode_utf16().count();
    format!("[{line}:{column}] {message}")
}

fn parse_error(text: &str, errors: &[full_moon::Error]) -> String {
    let first = &errors[0];
    message_at(text, first.range().0.bytes(), first.error_message().as_ref())
}

fn has_goto_or_label(ast: &Ast) -> Option<usize> {
    struct Found(Option<usize>);
    impl Visitor for Found {
        fn visit_goto(&mut self, goto: &full_moon::ast::lua52::Goto) {
            self.0.get_or_insert(start_of(goto.goto_token()));
        }
        fn visit_label(&mut self, label: &full_moon::ast::lua52::Label) {
            self.0.get_or_insert(start_of(label.left_colons()));
        }
    }
    let mut found = Found(None);
    found.visit_ast(ast);
    found.0
}

/// `luaparse.parse(text)` accepted or refused; the refusal carries a `[line:col] message` text.
pub fn parse_like_luaparse(text: &str) -> Result<Ast, String> {
    let parsed = std::panic::catch_unwind(|| full_moon::parse_fallible(text, LuaVersion::lua51()).into_result());
    let (ast, relaxed) = match parsed {
        Ok(Ok(ast)) => (ast, false),
        Ok(Err(errors)) => {
            let again = std::panic::catch_unwind(|| full_moon::parse_fallible(text, LuaVersion::lua52()).into_result());
            match again {
                Ok(Ok(ast)) => {
                    if let Some(at) = has_goto_or_label(&ast) {
                        return Err(message_at(text, at, "unexpected symbol near 'goto'"));
                    }
                    (ast, true)
                }
                _ => return Err(parse_error(text, &errors)),
            }
        }
        Err(_) => return Err("[1:0] internal parser panic".to_string()),
    };
    // full_moon can drop a trailing token it cannot place (`return return`); a lossless tree prints back as the source.
    if ast.to_string() != text {
        let printed = ast.to_string();
        let at = text.bytes().zip(printed.bytes()).position(|(a, b)| a != b).unwrap_or_else(|| printed.len().min(text.len()));
        return Err(message_at(text, at.min(text.len()), "unexpected symbol"));
    }
    let mut significant: Vec<usize> = Vec::new();
    for token in ast.nodes().tokens() {
        if !matches!(token.token_type(), TokenType::Eof) {
            significant.push(start_of(token));
        }
    }
    let mut checks = Checks { text, lines: line_starts(text), significant, frames: vec![Frame { vararg: true, loops: 0 }], errors: Vec::new() };
    checks.visit_ast(&ast);
    token_errors(&ast, relaxed, &mut checks);
    match checks.errors.iter().min_by_key(|(offset, _)| *offset) {
        Some((offset, message)) => Err(message_at(text, *offset, message)),
        None => Ok(ast),
    }
}

/// The dotted name luaparse's `identifierName` rebuilds (`a.b.c:d` is `a.b.c.d`).
fn declared_name(name: &ast::FunctionName) -> String {
    let mut out: Vec<String> = name.names().iter().map(|token| token.token().to_string()).collect();
    if let Some(method) = name.method_name() {
        out.push(method.token().to_string());
    }
    out.join(".")
}

fn byte_to_unit(text: &str, byte: usize) -> usize {
    text[..byte].encode_utf16().count()
}

fn walk(block: &Block, text: &str, out: &mut Vec<LuaFunction>) {
    for statement in block.stmts() {
        match statement {
            Stmt::FunctionDeclaration(declaration) => {
                let start = start_of(declaration.function_token());
                let end = declaration.body().end_token().token().end_position().bytes();
                out.push(LuaFunction { name: declared_name(declaration.name()), start: byte_to_unit(text, start), end: byte_to_unit(text, end) });
                walk(declaration.body().block(), text, out);
            }
            Stmt::LocalFunction(declaration) => {
                let start = start_of(declaration.local_token());
                let end = declaration.body().end_token().token().end_position().bytes();
                out.push(LuaFunction { name: declaration.name().token().to_string(), start: byte_to_unit(text, start), end: byte_to_unit(text, end) });
                walk(declaration.body().block(), text, out);
            }
            Stmt::Do(statement) => walk(statement.block(), text, out),
            Stmt::While(statement) => walk(statement.block(), text, out),
            Stmt::Repeat(statement) => walk(statement.block(), text, out),
            Stmt::NumericFor(statement) => walk(statement.block(), text, out),
            Stmt::GenericFor(statement) => walk(statement.block(), text, out),
            // `if` keeps its bodies in `clauses`, which luaparse's `body` walk never reaches.
            _ => {}
        }
    }
}

/// Every function declaration the TypeScript walk reaches, in source order of discovery.
pub fn function_declarations(text: &str) -> Result<Vec<LuaFunction>, String> {
    let ast = parse_like_luaparse(text)?;
    let mut out = Vec::new();
    walk(ast.nodes(), text, &mut out);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::Json;

    /// Every case from real luaparse 0.3.1 (Lua 5.1): accepted or refused, and the functions its `body` walk reaches
    /// with their `range`s in UTF-16 units. Generated with `node` from `node_modules/luaparse`.
    const BATTERY: &str = include_str!("luafn_battery.json");

    #[test]
    fn acceptance_and_ranges_match_luaparse() {
        let cases = Json::parse(BATTERY).unwrap();
        let mut failures: Vec<String> = Vec::new();
        for case in cases.as_arr().unwrap() {
            let text = case.get("text").and_then(Json::as_str).unwrap();
            let expected_ok = matches!(case.get("ok"), Some(Json::Bool(true)));
            match function_declarations(text) {
                Ok(found) => {
                    if !expected_ok {
                        failures.push(format!("{text:?}: accepted, luaparse: {}", case.get("error").and_then(Json::as_str).unwrap_or("")));
                        continue;
                    }
                    let expected: Vec<(String, usize, usize)> = case
                        .get("functions")
                        .and_then(Json::as_arr)
                        .unwrap()
                        .iter()
                        .map(|entry| {
                            let parts = entry.as_arr().unwrap();
                            (parts[0].as_str().unwrap().to_string(), crate::js_coerce::to_number(parts.get(1)) as usize, crate::js_coerce::to_number(parts.get(2)) as usize)
                        })
                        .collect();
                    let actual: Vec<(String, usize, usize)> = found.into_iter().map(|function| (function.name, function.start, function.end)).collect();
                    if actual != expected {
                        failures.push(format!("{text:?}: {actual:?} != {expected:?}"));
                    }
                }
                Err(message) => {
                    if expected_ok {
                        failures.push(format!("{text:?}: refused ({message})"));
                    }
                }
            }
        }
        assert!(failures.is_empty(), "{} differences:\n{}", failures.len(), failures.join("\n"));
    }

    /// D-LUA-EDGE: luaparse takes `goto` as a name and a hex float; Lua 5.1 in full_moon refuses the float and 5.2 the name.
    #[test]
    fn goto_as_a_name_together_with_a_hex_float_is_refused() {
        assert!(function_declarations("local goto = 1\nfunction f() end").is_ok());
        assert!(function_declarations("x = 0x1p4\nfunction f() end").is_ok());
        assert!(function_declarations("local goto = 1\nx = 0x1p4\nfunction f() end").is_err());
    }
}
