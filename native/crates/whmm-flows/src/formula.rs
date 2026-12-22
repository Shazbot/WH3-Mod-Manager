//! `evaluateFormula` (`src/utility/formulaEvaluation.ts`): a JS-compatible evaluator for what `new Function("return " +
//! expression)()` makes of the sanitised formula. The TypeScript strips whitespace, turns `^` into `**`, drops every
//! character outside `x0-9+-*/().`, replaces `x` by `x.toString()` and hands the rest to the JS parser, so this module
//! reproduces the JS grammar and number semantics on that alphabet (audit B10):
//!
//! * `--` and `++` are update operators with no valid target (SyntaxError); a unary operator directly before `**` is a
//!   SyntaxError (`-5**2`, which is what a negative `x` gives for `x**2`), `2**-1` is fine, `**` is right associative;
//! * `//` starts a comment (`5//2` is 5), `/* ... */` is a block comment, an unterminated one a SyntaxError;
//! * a leading-zero integer is legacy octal (`010` is 8, `08` is 8, `08.5` is 8.5, `010.5` is two literals: SyntaxError);
//! * `(a)(b)` is a call of a number (TypeError); a regex literal (`/5/`) is a non-number value;
//! * `x` becomes its decimal text, so `2x` with x = 3 is `23`; an exponent-notation value (`1e-7`, `1e+21`) or `Infinity`
//!   contains a character outside the set and is refused as unsafe;
//! * the result must be a finite number: division by zero and the like are errors.
//!
//! Engine-worded texts (the V8 message of a SyntaxError) are not reproduced exactly (accepted difference
//! D-ENGINE-TEXT); the prefixes `Invalid formula: contains unsafe characters` and `Formula evaluation failed: ` are.
use whmm_core::js::{is_js_whitespace, number_to_string};

const UNSAFE: &str = "Invalid formula: contains unsafe characters";

fn failed(message: impl AsRef<str>) -> String {
    format!("Formula evaluation failed: {}", message.as_ref())
}

#[derive(Debug, Clone, PartialEq)]
enum Token {
    Num(f64),
    Op(&'static str),
    Open,
    Close,
    /// A regex literal (a non-number value).
    Regex,
}

fn digits_end(chars: &[char], mut at: usize) -> usize {
    while at < chars.len() && chars[at].is_ascii_digit() {
        at += 1;
    }
    at
}

fn tokenize(expression: &str) -> Result<Vec<Token>, String> {
    let chars: Vec<char> = expression.chars().collect();
    let mut tokens: Vec<Token> = Vec::new();
    let mut at = 0;
    // A value (number, `)`, regex) before the cursor decides whether `/` divides or opens a regex literal.
    let after_value = |tokens: &[Token]| matches!(tokens.last(), Some(Token::Num(_) | Token::Close | Token::Regex));
    while at < chars.len() {
        let ch = chars[at];
        match ch {
            '0'..='9' | '.' => {
                let start = at;
                if ch == '.' {
                    let end = digits_end(&chars, at + 1);
                    if end == at + 1 {
                        return Err("Unexpected token '.'".into());
                    }
                    at = end;
                } else {
                    let int_end = digits_end(&chars, at);
                    let digits: String = chars[start..int_end].iter().collect();
                    if digits.len() > 1 && digits.starts_with('0') && digits.chars().all(|d| ('0'..='7').contains(&d)) {
                        // Legacy octal: no fraction belongs to it.
                        tokens.push(Token::Num(u64::from_str_radix(&digits, 8).map_or(f64::NAN, |value| value as f64)));
                        at = int_end;
                        continue;
                    }
                    at = int_end;
                    if at < chars.len() && chars[at] == '.' {
                        at = digits_end(&chars, at + 1);
                    }
                }
                let text: String = chars[start..at].iter().collect();
                tokens.push(Token::Num(text.parse::<f64>().map_err(|_| "Invalid or unexpected token".to_string())?));
            }
            '(' => {
                tokens.push(Token::Open);
                at += 1;
            }
            ')' => {
                tokens.push(Token::Close);
                at += 1;
            }
            '+' | '-' => {
                if chars.get(at + 1) == Some(&ch) {
                    return Err(if ch == '+' || ch == '-' { "Invalid left-hand side expression in prefix operation".into() } else { String::new() });
                }
                tokens.push(Token::Op(if ch == '+' { "+" } else { "-" }));
                at += 1;
            }
            '*' => {
                if chars.get(at + 1) == Some(&'*') {
                    tokens.push(Token::Op("**"));
                    at += 2;
                } else {
                    tokens.push(Token::Op("*"));
                    at += 1;
                }
            }
            '/' => match chars.get(at + 1) {
                // Comments win over everything, in either goal.
                Some('/') => break,
                Some('*') => match expression.chars().skip(at + 2).collect::<String>().find("*/") {
                    Some(found) => at += 2 + expression.chars().skip(at + 2).collect::<String>()[..found].chars().count() + 2,
                    None => return Err("Invalid or unexpected token".into()),
                },
                _ if after_value(&tokens) => {
                    tokens.push(Token::Op("/"));
                    at += 1;
                }
                _ => {
                    // A regex literal: up to the next `/`, then flags (identifier characters, digits included).
                    let Some(close) = chars[at + 1..].iter().position(|c| *c == '/') else {
                        return Err("Invalid regular expression: missing /".into());
                    };
                    let after = at + 1 + close + 1;
                    if after < chars.len() && chars[after].is_ascii_digit() {
                        return Err("Invalid regular expression flags".into());
                    }
                    if close == 0 {
                        return Err("Unexpected token '/'".into());
                    }
                    tokens.push(Token::Regex);
                    at = after;
                }
            },
            other => return Err(format!("Unexpected token '{other}'")),
        }
    }
    Ok(tokens)
}

/// A JS value of the little the grammar can make: a number, or anything else (a string from `+`, a regex).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Value {
    Num(f64),
    Other,
}

impl Value {
    fn number(self) -> f64 {
        match self {
            Value::Num(value) => value,
            Value::Other => f64::NAN,
        }
    }
}

struct Parser {
    tokens: Vec<Token>,
    at: usize,
}

/// `Math.pow` / `**` as V8 runs them (`v8::internal::math::pow`, `src/numbers/ieee754.cc`, V8 13.6.233 as in Node 24;
/// the flag `use_std_math_pow` is on by default): the ECMAScript special cases first, then `x * x` for an exponent of 2,
/// `sqrt(x + 0)` for 0.5, then the platform's `pow` (the C runtime's, which is also what Rust's `powf` calls, so the
/// result is the platform's, exactly as it is for V8 itself).
fn js_pow(mut base: f64, exponent: f64) -> f64 {
    if exponent.is_nan() {
        return f64::NAN;
    }
    if exponent.is_infinite() && (base == 1.0 || base == -1.0) {
        return f64::NAN;
    }
    if base.is_nan() {
        base = f64::NAN;
    }
    if exponent == 2.0 {
        return base * base;
    }
    if exponent == 0.5 {
        // `x ** 0.5` is `sqrt(x)` except for -Infinity; the `+ 0` turns -0 into +0.
        return if base.is_infinite() { f64::INFINITY } else { (base + 0.0).sqrt() };
    }
    base.powf(exponent)
}

impl Parser {
    fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.at)
    }

    fn unexpected(&self) -> String {
        match self.peek() {
            Some(Token::Op(op)) => format!("Unexpected token '{op}'"),
            Some(Token::Open) => "Unexpected token '('".into(),
            Some(Token::Close) => "Unexpected token ')'".into(),
            Some(Token::Num(_)) => "Unexpected number".into(),
            Some(Token::Regex) => "Unexpected token '/'".into(),
            None => "Unexpected end of input".into(),
        }
    }

    fn additive(&mut self) -> Result<Value, String> {
        let mut left = self.multiplicative()?;
        while let Some(Token::Op(op @ ("+" | "-"))) = self.peek().cloned() {
            self.at += 1;
            let right = self.multiplicative()?;
            left = if op == "+" {
                match (left, right) {
                    (Value::Num(a), Value::Num(b)) => Value::Num(a + b),
                    _ => Value::Other,
                }
            } else {
                Value::Num(left.number() - right.number())
            };
        }
        Ok(left)
    }

    fn multiplicative(&mut self) -> Result<Value, String> {
        let mut left = self.exponent()?;
        while let Some(Token::Op(op @ ("*" | "/"))) = self.peek().cloned() {
            self.at += 1;
            let right = self.exponent()?;
            left = Value::Num(if op == "*" { left.number() * right.number() } else { left.number() / right.number() });
        }
        Ok(left)
    }

    /// `ExponentiationExpression`: `UnaryExpression | UpdateExpression ** ExponentiationExpression`.
    fn exponent(&mut self) -> Result<Value, String> {
        if let Some(Token::Op(op @ ("+" | "-"))) = self.peek().cloned() {
            self.at += 1;
            let operand = self.exponent_operand_after_unary()?;
            if matches!(self.peek(), Some(Token::Op("**"))) {
                return Err("Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence".into());
            }
            return Ok(Value::Num(if op == "-" { -operand.number() } else { operand.number() }));
        }
        let base = self.call_expression()?;
        if matches!(self.peek(), Some(Token::Op("**"))) {
            self.at += 1;
            let exponent = self.exponent()?;
            return Ok(Value::Num(js_pow(base.number(), exponent.number())));
        }
        Ok(base)
    }

    /// The operand of a unary operator: another unary expression or a primary (never an exponentiation: that is the
    /// SyntaxError above).
    fn exponent_operand_after_unary(&mut self) -> Result<Value, String> {
        if let Some(Token::Op(op @ ("+" | "-"))) = self.peek().cloned() {
            self.at += 1;
            let operand = self.exponent_operand_after_unary()?;
            return Ok(Value::Num(if op == "-" { -operand.number() } else { operand.number() }));
        }
        self.call_expression()
    }

    /// A primary, then calls: any call is a call of a non-function.
    fn call_expression(&mut self) -> Result<Value, String> {
        let value = self.primary()?;
        if matches!(self.peek(), Some(Token::Open)) {
            return Err("is not a function".into());
        }
        Ok(value)
    }

    fn primary(&mut self) -> Result<Value, String> {
        match self.peek().cloned() {
            Some(Token::Num(value)) => {
                self.at += 1;
                Ok(Value::Num(value))
            }
            Some(Token::Regex) => {
                self.at += 1;
                Ok(Value::Other)
            }
            Some(Token::Open) => {
                self.at += 1;
                let value = self.additive()?;
                if !matches!(self.peek(), Some(Token::Close)) {
                    return Err(self.unexpected());
                }
                self.at += 1;
                Ok(value)
            }
            _ => Err(self.unexpected()),
        }
    }
}

/// `evaluateFormula(formula, x)`.
pub fn evaluate_formula(formula: &str, x: f64) -> Result<f64, String> {
    let without_whitespace: String = formula.chars().filter(|ch| !((*ch as u32) <= 0xffff && is_js_whitespace(*ch as u32 as u16))).collect();
    let sanitized: String = without_whitespace
        .replace('^', "**")
        .chars()
        .filter(|ch| matches!(ch, 'x' | '0'..='9' | '+' | '-' | '*' | '/' | '(' | ')' | '.'))
        .collect();
    let expression = sanitized.replace('x', &number_to_string(x));
    if expression.is_empty() || !expression.chars().all(|ch| matches!(ch, '0'..='9' | '+' | '-' | '*' | '/' | '(' | ')' | '.')) {
        return Err(UNSAFE.into());
    }
    let tokens = tokenize(&expression).map_err(failed)?;
    if tokens.is_empty() {
        // Only a comment: `return` yields undefined.
        return Err(failed("Formula evaluation resulted in invalid number"));
    }
    let mut parser = Parser { tokens, at: 0 };
    let value = match parser.additive() {
        Ok(value) if parser.at == parser.tokens.len() => value,
        Ok(_) => return Err(failed(parser.unexpected())),
        Err(message) => return Err(failed(message)),
    };
    match value {
        Value::Num(result) if result.is_finite() => Ok(result),
        // `//` alone leaves no tokens: `return` gives undefined, also not a number.
        _ => Err(failed("Formula evaluation resulted in invalid number")),
    }
}

#[cfg(test)]
#[allow(clippy::approx_constant)]
mod tests {
    use super::*;

    fn ok(formula: &str, x: f64) -> f64 {
        evaluate_formula(formula, x).unwrap_or_else(|error| panic!("{formula:?} with {x}: {error}"))
    }

    fn fails(formula: &str, x: f64) -> String {
        evaluate_formula(formula, x).expect_err(&format!("{formula:?} with {x} should fail"))
    }

    #[test]
    fn arithmetic_precedence_and_associativity() {
        assert_eq!(ok("x * 1.5", 100.0), 150.0);
        assert_eq!(ok("1 + 2 * 3", 0.0), 7.0);
        assert_eq!(ok("(1 + 2) * 3", 0.0), 9.0);
        assert_eq!(ok("10 - 4 - 3", 0.0), 3.0);
        assert_eq!(ok("100 / 10 / 5", 0.0), 2.0);
        assert_eq!(ok("2 ** 3 ** 2", 0.0), 512.0);
        assert_eq!(ok("2 ^ 10", 0.0), 1024.0);
        assert_eq!(ok("2 * 3 ** 2", 0.0), 18.0);
        assert_eq!(ok("x / 3", 10.0), 10.0 / 3.0);
        assert_eq!(ok("+-+5", 0.0), -5.0);
        assert_eq!(ok("5 + -3", 0.0), 2.0);
        assert_eq!(ok("2 ** -1", 0.0), 0.5);
    }

    // B10: the quirks of `new Function`.
    #[test]
    fn a_negative_x_before_a_power_is_a_syntax_error() {
        assert!(fails("x ** 2", -5.0).starts_with("Formula evaluation failed: Unary operator used immediately before exponentiation"));
        assert_eq!(ok("x ** 2", 5.0), 25.0);
        assert_eq!(ok("(x) ** 2", -5.0), 25.0);
        assert_eq!(ok("2 ** x", -2.0), 0.25);
    }

    #[test]
    fn double_signs_are_update_operators() {
        assert!(fails("5--3", 0.0).starts_with("Formula evaluation failed: "));
        assert!(fails("5++3", 0.0).starts_with("Formula evaluation failed: "));
        // `-x` with a negative x is `--5`.
        assert!(fails("-x", -5.0).starts_with("Formula evaluation failed: "));
        assert_eq!(ok("-x", 5.0), -5.0);
        assert_eq!(ok("5 - (-3)", 0.0), 8.0);
    }

    #[test]
    fn line_and_block_comments() {
        assert_eq!(ok("x + 1 // 2", 4.0), 5.0);
        assert_eq!(ok("5//2", 0.0), 5.0);
        assert_eq!(ok("1/*2*/+3", 0.0), 4.0);
        assert!(fails("5/*2", 0.0).starts_with("Formula evaluation failed: "));
        assert!(fails("//", 0.0).ends_with("invalid number"));
        // `/*` after a value is a comment, not a division by a product.
        assert_eq!(ok("8 /* 2 */ / 2", 0.0), 4.0);
    }

    #[test]
    fn legacy_octal_and_leading_zero_decimals() {
        assert_eq!(ok("x + 010", 1.0), 9.0);
        assert_eq!(ok("08", 0.0), 8.0);
        assert_eq!(ok("08.5", 0.0), 8.5);
        assert_eq!(ok("00", 1.0), 0.0);
        assert_eq!(ok("0.5 + 1.", 0.0), 1.5);
        assert!(fails("010.5", 0.0).starts_with("Formula evaluation failed: Unexpected number"));
        assert!(fails("1.5.2", 0.0).starts_with("Formula evaluation failed: "));
        assert!(fails("1..2", 0.0).starts_with("Formula evaluation failed: "));
    }

    #[test]
    fn x_is_replaced_by_its_text() {
        assert_eq!(ok("2x", 3.0), 23.0);
        assert_eq!(ok("x2", 3.0), 32.0);
        assert_eq!(ok("xx", 3.0), 33.0);
        // `1.5` twice is `1.51.5`: two literals.
        assert!(fails("xx", 1.5).starts_with("Formula evaluation failed: Unexpected number"));
        assert_eq!(ok("x - 0.5", 10.0), 9.5);
        // A value printed in exponent notation (or Infinity) leaves the safe alphabet.
        assert_eq!(fails("x + 1", 1e21), UNSAFE);
        assert_eq!(fails("x * 2", 1e-7), UNSAFE);
        assert_eq!(fails("x", f64::INFINITY), UNSAFE);
    }

    #[test]
    fn characters_outside_the_alphabet_are_dropped_and_an_empty_result_is_unsafe() {
        assert_eq!(ok("x + 1 alert", 1.0), 2.0);
        // `alert(1)` loses its letters and is `(1)`.
        assert_eq!(ok("alert(1)", 0.0), 1.0);
        assert_eq!(fails("", 0.0), UNSAFE);
        assert_eq!(fails("abc", 0.0), UNSAFE);
        assert_eq!(ok("X + 1", 0.0), 1.0);
        assert_eq!(ok("1\u{a0}+\n1", 0.0), 2.0);
    }

    #[test]
    fn syntax_errors_and_runtime_errors_are_failures_with_the_stable_prefix() {
        for formula in ["x +", "* 3", "(1", "1)", "()", "(1)(2)", "2(3)", "1 + * 2", "3 ***"] {
            let message = fails(formula, 1.0);
            assert!(message.starts_with("Formula evaluation failed: "), "{formula:?}: {message}");
        }
        assert_eq!(fails("1 / 0", 0.0), "Formula evaluation failed: Formula evaluation resulted in invalid number");
        assert_eq!(fails("0 / 0", 0.0), "Formula evaluation failed: Formula evaluation resulted in invalid number");
        assert_eq!(fails("10 ** 400", 0.0), "Formula evaluation failed: Formula evaluation resulted in invalid number");
        assert!(ok("0 * -1", 0.0).is_sign_negative());
    }

    #[test]
    fn regex_literals_are_not_numbers() {
        assert!(fails("/5/", 0.0).ends_with("invalid number"));
        assert!(fails("2 + /5/", 0.0).ends_with("invalid number"));
        assert!(fails("/5", 0.0).starts_with("Formula evaluation failed: Invalid regular expression"));
        assert!(fails("/5/1", 0.0).contains("flags"));
        // NaN ** 0 is 1.
        assert_eq!(ok("/5/ ** 0", 0.0), 1.0);
    }

    #[test]
    fn pow_special_cases_follow_math_pow() {
        assert_eq!(js_pow(f64::NEG_INFINITY, 0.5), f64::INFINITY);
        assert!(js_pow(-0.0, 0.5).is_sign_positive());
        assert!(js_pow(1.0, f64::INFINITY).is_nan());
        assert!(js_pow(-1.0, f64::NEG_INFINITY).is_nan());
        assert_eq!(js_pow(f64::NAN, 0.0), 1.0);
        assert!(js_pow(2.0, f64::NAN).is_nan());
    }

    /// Every row was produced by the real `evaluateFormula` in Node (the expected value, or whether it was refused as
    /// unsafe or failed): `("formula", x, "ok" | "unsafe" | "fail", result)`.
    #[test]
    fn agrees_with_node_on_a_battery() {
        let rows: &[(&str, f64, &str, f64)] = &[
        ("x*2", 0.0, "ok", 0.0),
        ("x*2", 1.0, "ok", 2.0),
        ("x*2", 5.0, "ok", 10.0),
        ("x*2", -5.0, "ok", -10.0),
        ("x*2", 2.5, "ok", 5.0),
        ("x*2", -0.5, "ok", -1.0),
        ("x*2", 100.0, "ok", 200.0),
        ("x*2", 1e21, "unsafe", 0.0),
        ("x*2", 1e-7, "unsafe", 0.0),
        ("x*2", 123456789.0, "ok", 246913578.0),
        ("x*2", 0.1, "ok", 0.2),
        ("x+1", 0.0, "ok", 1.0),
        ("x+1", 1.0, "ok", 2.0),
        ("x+1", 5.0, "ok", 6.0),
        ("x+1", -5.0, "ok", -4.0),
        ("x+1", 2.5, "ok", 3.5),
        ("x+1", -0.5, "ok", 0.5),
        ("x+1", 100.0, "ok", 101.0),
        ("x+1", 1e21, "unsafe", 0.0),
        ("x+1", 1e-7, "unsafe", 0.0),
        ("x+1", 123456789.0, "ok", 123456790.0),
        ("x+1", 0.1, "ok", 1.1),
        ("x-1", 0.0, "ok", -1.0),
        ("x-1", 1.0, "ok", 0.0),
        ("x-1", 5.0, "ok", 4.0),
        ("x-1", -5.0, "ok", -6.0),
        ("x-1", 2.5, "ok", 1.5),
        ("x-1", -0.5, "ok", -1.5),
        ("x-1", 100.0, "ok", 99.0),
        ("x-1", 1e21, "unsafe", 0.0),
        ("x-1", 1e-7, "unsafe", 0.0),
        ("x-1", 123456789.0, "ok", 123456788.0),
        ("x-1", 0.1, "ok", -0.9),
        ("x/3", 0.0, "ok", 0.0),
        ("x/3", 1.0, "ok", 0.3333333333333333),
        ("x/3", 5.0, "ok", 1.6666666666666667),
        ("x/3", -5.0, "ok", -1.6666666666666667),
        ("x/3", 2.5, "ok", 0.8333333333333334),
        ("x/3", -0.5, "ok", -0.16666666666666666),
        ("x/3", 100.0, "ok", 33.333333333333336),
        ("x/3", 1e21, "unsafe", 0.0),
        ("x/3", 1e-7, "unsafe", 0.0),
        ("x/3", 123456789.0, "ok", 41152263.0),
        ("x/3", 0.1, "ok", 0.03333333333333333),
        ("x**2", 0.0, "ok", 0.0),
        ("x**2", 1.0, "ok", 1.0),
        ("x**2", 5.0, "ok", 25.0),
        ("x**2", -5.0, "fail", 0.0),
        ("x**2", 2.5, "ok", 6.25),
        ("x**2", -0.5, "fail", 0.0),
        ("x**2", 100.0, "ok", 10000.0),
        ("x**2", 1e21, "unsafe", 0.0),
        ("x**2", 1e-7, "unsafe", 0.0),
        ("x**2", 123456789.0, "ok", 1.524157875019052e+16),
        ("x**2", 0.1, "ok", 0.010000000000000002),
        ("x^2", 0.0, "ok", 0.0),
        ("x^2", 1.0, "ok", 1.0),
        ("x^2", 5.0, "ok", 25.0),
        ("x^2", -5.0, "fail", 0.0),
        ("x^2", 2.5, "ok", 6.25),
        ("x^2", -0.5, "fail", 0.0),
        ("x^2", 100.0, "ok", 10000.0),
        ("x^2", 1e21, "unsafe", 0.0),
        ("x^2", 1e-7, "unsafe", 0.0),
        ("x^2", 123456789.0, "ok", 1.524157875019052e+16),
        ("x^2", 0.1, "ok", 0.010000000000000002),
        ("(x)**2", 0.0, "ok", 0.0),
        ("(x)**2", 1.0, "ok", 1.0),
        ("(x)**2", 5.0, "ok", 25.0),
        ("(x)**2", -5.0, "ok", 25.0),
        ("(x)**2", 2.5, "ok", 6.25),
        ("(x)**2", -0.5, "ok", 0.25),
        ("(x)**2", 100.0, "ok", 10000.0),
        ("(x)**2", 1e21, "unsafe", 0.0),
        ("(x)**2", 1e-7, "unsafe", 0.0),
        ("(x)**2", 123456789.0, "ok", 1.524157875019052e+16),
        ("(x)**2", 0.1, "ok", 0.010000000000000002),
        ("-x", 0.0, "ok", 0.0),
        ("-x", 1.0, "ok", -1.0),
        ("-x", 5.0, "ok", -5.0),
        ("-x", -5.0, "fail", 0.0),
        ("-x", 2.5, "ok", -2.5),
        ("-x", -0.5, "fail", 0.0),
        ("-x", 100.0, "ok", -100.0),
        ("-x", 1e21, "unsafe", 0.0),
        ("-x", 1e-7, "unsafe", 0.0),
        ("-x", 123456789.0, "ok", -123456789.0),
        ("-x", 0.1, "ok", -0.1),
        ("+x", 0.0, "ok", 0.0),
        ("+x", 1.0, "ok", 1.0),
        ("+x", 5.0, "ok", 5.0),
        ("+x", -5.0, "ok", -5.0),
        ("+x", 2.5, "ok", 2.5),
        ("+x", -0.5, "ok", -0.5),
        ("+x", 100.0, "ok", 100.0),
        ("+x", 1e21, "unsafe", 0.0),
        ("+x", 1e-7, "unsafe", 0.0),
        ("+x", 123456789.0, "ok", 123456789.0),
        ("+x", 0.1, "ok", 0.1),
        ("x--1", 0.0, "fail", 0.0),
        ("x--1", 1.0, "fail", 0.0),
        ("x--1", 5.0, "fail", 0.0),
        ("x--1", -5.0, "fail", 0.0),
        ("x--1", 2.5, "fail", 0.0),
        ("x--1", -0.5, "fail", 0.0),
        ("x--1", 100.0, "fail", 0.0),
        ("x--1", 1e21, "unsafe", 0.0),
        ("x--1", 1e-7, "unsafe", 0.0),
        ("x--1", 123456789.0, "fail", 0.0),
        ("x--1", 0.1, "fail", 0.0),
        ("x- -1", 0.0, "fail", 0.0),
        ("x- -1", 1.0, "fail", 0.0),
        ("x- -1", 5.0, "fail", 0.0),
        ("x- -1", -5.0, "fail", 0.0),
        ("x- -1", 2.5, "fail", 0.0),
        ("x- -1", -0.5, "fail", 0.0),
        ("x- -1", 100.0, "fail", 0.0),
        ("x- -1", 1e21, "unsafe", 0.0),
        ("x- -1", 1e-7, "unsafe", 0.0),
        ("x- -1", 123456789.0, "fail", 0.0),
        ("x- -1", 0.1, "fail", 0.0),
        ("x-(-1)", 0.0, "ok", 1.0),
        ("x-(-1)", 1.0, "ok", 2.0),
        ("x-(-1)", 5.0, "ok", 6.0),
        ("x-(-1)", -5.0, "ok", -4.0),
        ("x-(-1)", 2.5, "ok", 3.5),
        ("x-(-1)", -0.5, "ok", 0.5),
        ("x-(-1)", 100.0, "ok", 101.0),
        ("x-(-1)", 1e21, "unsafe", 0.0),
        ("x-(-1)", 1e-7, "unsafe", 0.0),
        ("x-(-1)", 123456789.0, "ok", 123456790.0),
        ("x-(-1)", 0.1, "ok", 1.1),
        ("x*-1", 0.0, "ok", 0.0),
        ("x*-1", 1.0, "ok", -1.0),
        ("x*-1", 5.0, "ok", -5.0),
        ("x*-1", -5.0, "ok", 5.0),
        ("x*-1", 2.5, "ok", -2.5),
        ("x*-1", -0.5, "ok", 0.5),
        ("x*-1", 100.0, "ok", -100.0),
        ("x*-1", 1e21, "unsafe", 0.0),
        ("x*-1", 1e-7, "unsafe", 0.0),
        ("x*-1", 123456789.0, "ok", -123456789.0),
        ("x*-1", 0.1, "ok", -0.1),
        ("x**-1", 0.0, "fail", 0.0),
        ("x**-1", 1.0, "ok", 1.0),
        ("x**-1", 5.0, "ok", 0.2),
        ("x**-1", -5.0, "fail", 0.0),
        ("x**-1", 2.5, "ok", 0.4),
        ("x**-1", -0.5, "fail", 0.0),
        ("x**-1", 100.0, "ok", 0.01),
        ("x**-1", 1e21, "unsafe", 0.0),
        ("x**-1", 1e-7, "unsafe", 0.0),
        ("x**-1", 123456789.0, "ok", 8.100000073710001e-09),
        ("x**-1", 0.1, "ok", 10.0),
        ("2**3**2", 0.0, "ok", 512.0),
        ("2**3**2", 1.0, "ok", 512.0),
        ("2**3**2", 5.0, "ok", 512.0),
        ("2**3**2", -5.0, "ok", 512.0),
        ("2**3**2", 2.5, "ok", 512.0),
        ("2**3**2", -0.5, "ok", 512.0),
        ("2**3**2", 100.0, "ok", 512.0),
        ("2**3**2", 1e21, "ok", 512.0),
        ("2**3**2", 1e-7, "ok", 512.0),
        ("2**3**2", 123456789.0, "ok", 512.0),
        ("2**3**2", 0.1, "ok", 512.0),
        ("2**x", 0.0, "ok", 1.0),
        ("2**x", 1.0, "ok", 2.0),
        ("2**x", 5.0, "ok", 32.0),
        ("2**x", -5.0, "ok", 0.03125),
        ("2**x", 2.5, "ok", 5.656854249492381),
        ("2**x", -0.5, "ok", 0.7071067811865476),
        ("2**x", 100.0, "ok", 1.2676506002282294e+30),
        ("2**x", 1e21, "unsafe", 0.0),
        ("2**x", 1e-7, "unsafe", 0.0),
        ("2**x", 123456789.0, "fail", 0.0),
        ("2**x", 0.1, "ok", 1.0717734625362931),
        ("x+010", 0.0, "ok", 8.0),
        ("x+010", 1.0, "ok", 9.0),
        ("x+010", 5.0, "ok", 13.0),
        ("x+010", -5.0, "ok", 3.0),
        ("x+010", 2.5, "ok", 10.5),
        ("x+010", -0.5, "ok", 7.5),
        ("x+010", 100.0, "ok", 108.0),
        ("x+010", 1e21, "unsafe", 0.0),
        ("x+010", 1e-7, "unsafe", 0.0),
        ("x+010", 123456789.0, "ok", 123456797.0),
        ("x+010", 0.1, "ok", 8.1),
        ("x+08", 0.0, "ok", 8.0),
        ("x+08", 1.0, "ok", 9.0),
        ("x+08", 5.0, "ok", 13.0),
        ("x+08", -5.0, "ok", 3.0),
        ("x+08", 2.5, "ok", 10.5),
        ("x+08", -0.5, "ok", 7.5),
        ("x+08", 100.0, "ok", 108.0),
        ("x+08", 1e21, "unsafe", 0.0),
        ("x+08", 1e-7, "unsafe", 0.0),
        ("x+08", 123456789.0, "ok", 123456797.0),
        ("x+08", 0.1, "ok", 8.1),
        ("x+08.5", 0.0, "ok", 8.5),
        ("x+08.5", 1.0, "ok", 9.5),
        ("x+08.5", 5.0, "ok", 13.5),
        ("x+08.5", -5.0, "ok", 3.5),
        ("x+08.5", 2.5, "ok", 11.0),
        ("x+08.5", -0.5, "ok", 8.0),
        ("x+08.5", 100.0, "ok", 108.5),
        ("x+08.5", 1e21, "unsafe", 0.0),
        ("x+08.5", 1e-7, "unsafe", 0.0),
        ("x+08.5", 123456789.0, "ok", 123456797.5),
        ("x+08.5", 0.1, "ok", 8.6),
        ("x+010.5", 0.0, "fail", 0.0),
        ("x+010.5", 1.0, "fail", 0.0),
        ("x+010.5", 5.0, "fail", 0.0),
        ("x+010.5", -5.0, "fail", 0.0),
        ("x+010.5", 2.5, "fail", 0.0),
        ("x+010.5", -0.5, "fail", 0.0),
        ("x+010.5", 100.0, "fail", 0.0),
        ("x+010.5", 1e21, "unsafe", 0.0),
        ("x+010.5", 1e-7, "unsafe", 0.0),
        ("x+010.5", 123456789.0, "fail", 0.0),
        ("x+010.5", 0.1, "fail", 0.0),
        ("x+1//2", 0.0, "ok", 1.0),
        ("x+1//2", 1.0, "ok", 2.0),
        ("x+1//2", 5.0, "ok", 6.0),
        ("x+1//2", -5.0, "ok", -4.0),
        ("x+1//2", 2.5, "ok", 3.5),
        ("x+1//2", -0.5, "ok", 0.5),
        ("x+1//2", 100.0, "ok", 101.0),
        ("x+1//2", 1e21, "unsafe", 0.0),
        ("x+1//2", 1e-7, "unsafe", 0.0),
        ("x+1//2", 123456789.0, "ok", 123456790.0),
        ("x+1//2", 0.1, "ok", 1.1),
        ("x/*c*/+1", 0.0, "ok", 1.0),
        ("x/*c*/+1", 1.0, "ok", 2.0),
        ("x/*c*/+1", 5.0, "ok", 6.0),
        ("x/*c*/+1", -5.0, "ok", -4.0),
        ("x/*c*/+1", 2.5, "ok", 3.5),
        ("x/*c*/+1", -0.5, "ok", 0.5),
        ("x/*c*/+1", 100.0, "ok", 101.0),
        ("x/*c*/+1", 1e21, "unsafe", 0.0),
        ("x/*c*/+1", 1e-7, "unsafe", 0.0),
        ("x/*c*/+1", 123456789.0, "ok", 123456790.0),
        ("x/*c*/+1", 0.1, "ok", 1.1),
        ("x/*c", 0.0, "fail", 0.0),
        ("x/*c", 1.0, "fail", 0.0),
        ("x/*c", 5.0, "fail", 0.0),
        ("x/*c", -5.0, "fail", 0.0),
        ("x/*c", 2.5, "fail", 0.0),
        ("x/*c", -0.5, "fail", 0.0),
        ("x/*c", 100.0, "fail", 0.0),
        ("x/*c", 1e21, "unsafe", 0.0),
        ("x/*c", 1e-7, "unsafe", 0.0),
        ("x/*c", 123456789.0, "fail", 0.0),
        ("x/*c", 0.1, "fail", 0.0),
        ("x+/2/", 0.0, "fail", 0.0),
        ("x+/2/", 1.0, "fail", 0.0),
        ("x+/2/", 5.0, "fail", 0.0),
        ("x+/2/", -5.0, "fail", 0.0),
        ("x+/2/", 2.5, "fail", 0.0),
        ("x+/2/", -0.5, "fail", 0.0),
        ("x+/2/", 100.0, "fail", 0.0),
        ("x+/2/", 1e21, "unsafe", 0.0),
        ("x+/2/", 1e-7, "unsafe", 0.0),
        ("x+/2/", 123456789.0, "fail", 0.0),
        ("x+/2/", 0.1, "fail", 0.0),
        ("/x/", 0.0, "fail", 0.0),
        ("/x/", 1.0, "fail", 0.0),
        ("/x/", 5.0, "fail", 0.0),
        ("/x/", -5.0, "fail", 0.0),
        ("/x/", 2.5, "fail", 0.0),
        ("/x/", -0.5, "fail", 0.0),
        ("/x/", 100.0, "fail", 0.0),
        ("/x/", 1e21, "unsafe", 0.0),
        ("/x/", 1e-7, "unsafe", 0.0),
        ("/x/", 123456789.0, "fail", 0.0),
        ("/x/", 0.1, "fail", 0.0),
        ("/x", 0.0, "fail", 0.0),
        ("/x", 1.0, "fail", 0.0),
        ("/x", 5.0, "fail", 0.0),
        ("/x", -5.0, "fail", 0.0),
        ("/x", 2.5, "fail", 0.0),
        ("/x", -0.5, "fail", 0.0),
        ("/x", 100.0, "fail", 0.0),
        ("/x", 1e21, "unsafe", 0.0),
        ("/x", 1e-7, "unsafe", 0.0),
        ("/x", 123456789.0, "fail", 0.0),
        ("/x", 0.1, "fail", 0.0),
        ("x//", 0.0, "ok", 0.0),
        ("x//", 1.0, "ok", 1.0),
        ("x//", 5.0, "ok", 5.0),
        ("x//", -5.0, "ok", -5.0),
        ("x//", 2.5, "ok", 2.5),
        ("x//", -0.5, "ok", -0.5),
        ("x//", 100.0, "ok", 100.0),
        ("x//", 1e21, "unsafe", 0.0),
        ("x//", 1e-7, "unsafe", 0.0),
        ("x//", 123456789.0, "ok", 123456789.0),
        ("x//", 0.1, "ok", 0.1),
        ("//", 0.0, "fail", 0.0),
        ("//", 1.0, "fail", 0.0),
        ("//", 5.0, "fail", 0.0),
        ("//", -5.0, "fail", 0.0),
        ("//", 2.5, "fail", 0.0),
        ("//", -0.5, "fail", 0.0),
        ("//", 100.0, "fail", 0.0),
        ("//", 1e21, "fail", 0.0),
        ("//", 1e-7, "fail", 0.0),
        ("//", 123456789.0, "fail", 0.0),
        ("//", 0.1, "fail", 0.0),
        ("1/0", 0.0, "fail", 0.0),
        ("1/0", 1.0, "fail", 0.0),
        ("1/0", 5.0, "fail", 0.0),
        ("1/0", -5.0, "fail", 0.0),
        ("1/0", 2.5, "fail", 0.0),
        ("1/0", -0.5, "fail", 0.0),
        ("1/0", 100.0, "fail", 0.0),
        ("1/0", 1e21, "fail", 0.0),
        ("1/0", 1e-7, "fail", 0.0),
        ("1/0", 123456789.0, "fail", 0.0),
        ("1/0", 0.1, "fail", 0.0),
        ("0/0", 0.0, "fail", 0.0),
        ("0/0", 1.0, "fail", 0.0),
        ("0/0", 5.0, "fail", 0.0),
        ("0/0", -5.0, "fail", 0.0),
        ("0/0", 2.5, "fail", 0.0),
        ("0/0", -0.5, "fail", 0.0),
        ("0/0", 100.0, "fail", 0.0),
        ("0/0", 1e21, "fail", 0.0),
        ("0/0", 1e-7, "fail", 0.0),
        ("0/0", 123456789.0, "fail", 0.0),
        ("0/0", 0.1, "fail", 0.0),
        ("x/0", 0.0, "fail", 0.0),
        ("x/0", 1.0, "fail", 0.0),
        ("x/0", 5.0, "fail", 0.0),
        ("x/0", -5.0, "fail", 0.0),
        ("x/0", 2.5, "fail", 0.0),
        ("x/0", -0.5, "fail", 0.0),
        ("x/0", 100.0, "fail", 0.0),
        ("x/0", 1e21, "unsafe", 0.0),
        ("x/0", 1e-7, "unsafe", 0.0),
        ("x/0", 123456789.0, "fail", 0.0),
        ("x/0", 0.1, "fail", 0.0),
        ("(x", 0.0, "fail", 0.0),
        ("(x", 1.0, "fail", 0.0),
        ("(x", 5.0, "fail", 0.0),
        ("(x", -5.0, "fail", 0.0),
        ("(x", 2.5, "fail", 0.0),
        ("(x", -0.5, "fail", 0.0),
        ("(x", 100.0, "fail", 0.0),
        ("(x", 1e21, "unsafe", 0.0),
        ("(x", 1e-7, "unsafe", 0.0),
        ("(x", 123456789.0, "fail", 0.0),
        ("(x", 0.1, "fail", 0.0),
        ("x)", 0.0, "fail", 0.0),
        ("x)", 1.0, "fail", 0.0),
        ("x)", 5.0, "fail", 0.0),
        ("x)", -5.0, "fail", 0.0),
        ("x)", 2.5, "fail", 0.0),
        ("x)", -0.5, "fail", 0.0),
        ("x)", 100.0, "fail", 0.0),
        ("x)", 1e21, "unsafe", 0.0),
        ("x)", 1e-7, "unsafe", 0.0),
        ("x)", 123456789.0, "fail", 0.0),
        ("x)", 0.1, "fail", 0.0),
        ("()", 0.0, "fail", 0.0),
        ("()", 1.0, "fail", 0.0),
        ("()", 5.0, "fail", 0.0),
        ("()", -5.0, "fail", 0.0),
        ("()", 2.5, "fail", 0.0),
        ("()", -0.5, "fail", 0.0),
        ("()", 100.0, "fail", 0.0),
        ("()", 1e21, "fail", 0.0),
        ("()", 1e-7, "fail", 0.0),
        ("()", 123456789.0, "fail", 0.0),
        ("()", 0.1, "fail", 0.0),
        ("x()", 0.0, "fail", 0.0),
        ("x()", 1.0, "fail", 0.0),
        ("x()", 5.0, "fail", 0.0),
        ("x()", -5.0, "fail", 0.0),
        ("x()", 2.5, "fail", 0.0),
        ("x()", -0.5, "fail", 0.0),
        ("x()", 100.0, "fail", 0.0),
        ("x()", 1e21, "unsafe", 0.0),
        ("x()", 1e-7, "unsafe", 0.0),
        ("x()", 123456789.0, "fail", 0.0),
        ("x()", 0.1, "fail", 0.0),
        ("(x)(2)", 0.0, "fail", 0.0),
        ("(x)(2)", 1.0, "fail", 0.0),
        ("(x)(2)", 5.0, "fail", 0.0),
        ("(x)(2)", -5.0, "fail", 0.0),
        ("(x)(2)", 2.5, "fail", 0.0),
        ("(x)(2)", -0.5, "fail", 0.0),
        ("(x)(2)", 100.0, "fail", 0.0),
        ("(x)(2)", 1e21, "unsafe", 0.0),
        ("(x)(2)", 1e-7, "unsafe", 0.0),
        ("(x)(2)", 123456789.0, "fail", 0.0),
        ("(x)(2)", 0.1, "fail", 0.0),
        ("2(x)", 0.0, "fail", 0.0),
        ("2(x)", 1.0, "fail", 0.0),
        ("2(x)", 5.0, "fail", 0.0),
        ("2(x)", -5.0, "fail", 0.0),
        ("2(x)", 2.5, "fail", 0.0),
        ("2(x)", -0.5, "fail", 0.0),
        ("2(x)", 100.0, "fail", 0.0),
        ("2(x)", 1e21, "unsafe", 0.0),
        ("2(x)", 1e-7, "unsafe", 0.0),
        ("2(x)", 123456789.0, "fail", 0.0),
        ("2(x)", 0.1, "fail", 0.0),
        ("x.5", 0.0, "ok", 0.5),
        ("x.5", 1.0, "ok", 1.5),
        ("x.5", 5.0, "ok", 5.5),
        ("x.5", -5.0, "ok", -5.5),
        ("x.5", 2.5, "fail", 0.0),
        ("x.5", -0.5, "fail", 0.0),
        ("x.5", 100.0, "ok", 100.5),
        ("x.5", 1e21, "unsafe", 0.0),
        ("x.5", 1e-7, "unsafe", 0.0),
        ("x.5", 123456789.0, "ok", 123456789.5),
        ("x.5", 0.1, "fail", 0.0),
        ("x..5", 0.0, "fail", 0.0),
        ("x..5", 1.0, "fail", 0.0),
        ("x..5", 5.0, "fail", 0.0),
        ("x..5", -5.0, "fail", 0.0),
        ("x..5", 2.5, "fail", 0.0),
        ("x..5", -0.5, "fail", 0.0),
        ("x..5", 100.0, "fail", 0.0),
        ("x..5", 1e21, "unsafe", 0.0),
        ("x..5", 1e-7, "unsafe", 0.0),
        ("x..5", 123456789.0, "fail", 0.0),
        ("x..5", 0.1, "fail", 0.0),
        (".5x", 0.0, "ok", 0.5),
        (".5x", 1.0, "ok", 0.51),
        (".5x", 5.0, "ok", 0.55),
        (".5x", -5.0, "ok", -4.5),
        (".5x", 2.5, "fail", 0.0),
        (".5x", -0.5, "ok", 0.0),
        (".5x", 100.0, "ok", 0.51),
        (".5x", 1e21, "unsafe", 0.0),
        (".5x", 1e-7, "unsafe", 0.0),
        (".5x", 123456789.0, "ok", 0.5123456789),
        (".5x", 0.1, "fail", 0.0),
        ("x.", 0.0, "ok", 0.0),
        ("x.", 1.0, "ok", 1.0),
        ("x.", 5.0, "ok", 5.0),
        ("x.", -5.0, "ok", -5.0),
        ("x.", 2.5, "fail", 0.0),
        ("x.", -0.5, "fail", 0.0),
        ("x.", 100.0, "ok", 100.0),
        ("x.", 1e21, "unsafe", 0.0),
        ("x.", 1e-7, "unsafe", 0.0),
        ("x.", 123456789.0, "ok", 123456789.0),
        ("x.", 0.1, "fail", 0.0),
        ("1.5.2", 0.0, "fail", 0.0),
        ("1.5.2", 1.0, "fail", 0.0),
        ("1.5.2", 5.0, "fail", 0.0),
        ("1.5.2", -5.0, "fail", 0.0),
        ("1.5.2", 2.5, "fail", 0.0),
        ("1.5.2", -0.5, "fail", 0.0),
        ("1.5.2", 100.0, "fail", 0.0),
        ("1.5.2", 1e21, "fail", 0.0),
        ("1.5.2", 1e-7, "fail", 0.0),
        ("1.5.2", 123456789.0, "fail", 0.0),
        ("1.5.2", 0.1, "fail", 0.0),
        ("x+", 0.0, "fail", 0.0),
        ("x+", 1.0, "fail", 0.0),
        ("x+", 5.0, "fail", 0.0),
        ("x+", -5.0, "fail", 0.0),
        ("x+", 2.5, "fail", 0.0),
        ("x+", -0.5, "fail", 0.0),
        ("x+", 100.0, "fail", 0.0),
        ("x+", 1e21, "unsafe", 0.0),
        ("x+", 1e-7, "unsafe", 0.0),
        ("x+", 123456789.0, "fail", 0.0),
        ("x+", 0.1, "fail", 0.0),
        ("*x", 0.0, "fail", 0.0),
        ("*x", 1.0, "fail", 0.0),
        ("*x", 5.0, "fail", 0.0),
        ("*x", -5.0, "fail", 0.0),
        ("*x", 2.5, "fail", 0.0),
        ("*x", -0.5, "fail", 0.0),
        ("*x", 100.0, "fail", 0.0),
        ("*x", 1e21, "unsafe", 0.0),
        ("*x", 1e-7, "unsafe", 0.0),
        ("*x", 123456789.0, "fail", 0.0),
        ("*x", 0.1, "fail", 0.0),
        ("x**", 0.0, "fail", 0.0),
        ("x**", 1.0, "fail", 0.0),
        ("x**", 5.0, "fail", 0.0),
        ("x**", -5.0, "fail", 0.0),
        ("x**", 2.5, "fail", 0.0),
        ("x**", -0.5, "fail", 0.0),
        ("x**", 100.0, "fail", 0.0),
        ("x**", 1e21, "unsafe", 0.0),
        ("x**", 1e-7, "unsafe", 0.0),
        ("x**", 123456789.0, "fail", 0.0),
        ("x**", 0.1, "fail", 0.0),
        ("x***2", 0.0, "fail", 0.0),
        ("x***2", 1.0, "fail", 0.0),
        ("x***2", 5.0, "fail", 0.0),
        ("x***2", -5.0, "fail", 0.0),
        ("x***2", 2.5, "fail", 0.0),
        ("x***2", -0.5, "fail", 0.0),
        ("x***2", 100.0, "fail", 0.0),
        ("x***2", 1e21, "unsafe", 0.0),
        ("x***2", 1e-7, "unsafe", 0.0),
        ("x***2", 123456789.0, "fail", 0.0),
        ("x***2", 0.1, "fail", 0.0),
        ("x+++1", 0.0, "fail", 0.0),
        ("x+++1", 1.0, "fail", 0.0),
        ("x+++1", 5.0, "fail", 0.0),
        ("x+++1", -5.0, "fail", 0.0),
        ("x+++1", 2.5, "fail", 0.0),
        ("x+++1", -0.5, "fail", 0.0),
        ("x+++1", 100.0, "fail", 0.0),
        ("x+++1", 1e21, "unsafe", 0.0),
        ("x+++1", 1e-7, "unsafe", 0.0),
        ("x+++1", 123456789.0, "fail", 0.0),
        ("x+++1", 0.1, "fail", 0.0),
        ("x+-+1", 0.0, "ok", -1.0),
        ("x+-+1", 1.0, "ok", 0.0),
        ("x+-+1", 5.0, "ok", 4.0),
        ("x+-+1", -5.0, "ok", -6.0),
        ("x+-+1", 2.5, "ok", 1.5),
        ("x+-+1", -0.5, "ok", -1.5),
        ("x+-+1", 100.0, "ok", 99.0),
        ("x+-+1", 1e21, "unsafe", 0.0),
        ("x+-+1", 1e-7, "unsafe", 0.0),
        ("x+-+1", 123456789.0, "ok", 123456788.0),
        ("x+-+1", 0.1, "ok", -0.9),
        ("10**400", 0.0, "fail", 0.0),
        ("10**400", 1.0, "fail", 0.0),
        ("10**400", 5.0, "fail", 0.0),
        ("10**400", -5.0, "fail", 0.0),
        ("10**400", 2.5, "fail", 0.0),
        ("10**400", -0.5, "fail", 0.0),
        ("10**400", 100.0, "fail", 0.0),
        ("10**400", 1e21, "fail", 0.0),
        ("10**400", 1e-7, "fail", 0.0),
        ("10**400", 123456789.0, "fail", 0.0),
        ("10**400", 0.1, "fail", 0.0),
        ("x*1e3", 0.0, "ok", 0.0),
        ("x*1e3", 1.0, "ok", 13.0),
        ("x*1e3", 5.0, "ok", 65.0),
        ("x*1e3", -5.0, "ok", -65.0),
        ("x*1e3", 2.5, "ok", 32.5),
        ("x*1e3", -0.5, "ok", -6.5),
        ("x*1e3", 100.0, "ok", 1300.0),
        ("x*1e3", 1e21, "unsafe", 0.0),
        ("x*1e3", 1e-7, "unsafe", 0.0),
        ("x*1e3", 123456789.0, "ok", 1604938257.0),
        ("x*1e3", 0.1, "ok", 1.3),
        ("x e 2", 0.0, "ok", 2.0),
        ("x e 2", 1.0, "ok", 12.0),
        ("x e 2", 5.0, "ok", 52.0),
        ("x e 2", -5.0, "ok", -52.0),
        ("x e 2", 2.5, "ok", 2.52),
        ("x e 2", -0.5, "ok", -0.52),
        ("x e 2", 100.0, "ok", 1002.0),
        ("x e 2", 1e21, "unsafe", 0.0),
        ("x e 2", 1e-7, "unsafe", 0.0),
        ("x e 2", 123456789.0, "ok", 1234567892.0),
        ("x e 2", 0.1, "ok", 0.12),
        ("abc", 0.0, "unsafe", 0.0),
        ("abc", 1.0, "unsafe", 0.0),
        ("abc", 5.0, "unsafe", 0.0),
        ("abc", -5.0, "unsafe", 0.0),
        ("abc", 2.5, "unsafe", 0.0),
        ("abc", -0.5, "unsafe", 0.0),
        ("abc", 100.0, "unsafe", 0.0),
        ("abc", 1e21, "unsafe", 0.0),
        ("abc", 1e-7, "unsafe", 0.0),
        ("abc", 123456789.0, "unsafe", 0.0),
        ("abc", 0.1, "unsafe", 0.0),
        ("", 0.0, "unsafe", 0.0),
        ("", 1.0, "unsafe", 0.0),
        ("", 5.0, "unsafe", 0.0),
        ("", -5.0, "unsafe", 0.0),
        ("", 2.5, "unsafe", 0.0),
        ("", -0.5, "unsafe", 0.0),
        ("", 100.0, "unsafe", 0.0),
        ("", 1e21, "unsafe", 0.0),
        ("", 1e-7, "unsafe", 0.0),
        ("", 123456789.0, "unsafe", 0.0),
        ("", 0.1, "unsafe", 0.0),
        ("x x", 0.0, "ok", 0.0),
        ("x x", 1.0, "ok", 11.0),
        ("x x", 5.0, "ok", 55.0),
        ("x x", -5.0, "ok", -10.0),
        ("x x", 2.5, "fail", 0.0),
        ("x x", -0.5, "ok", -1.0),
        ("x x", 100.0, "ok", 100100.0),
        ("x x", 1e21, "unsafe", 0.0),
        ("x x", 1e-7, "unsafe", 0.0),
        ("x x", 123456789.0, "ok", 1.2345678912345678e+17),
        ("x x", 0.1, "fail", 0.0),
        ("xx", 0.0, "ok", 0.0),
        ("xx", 1.0, "ok", 11.0),
        ("xx", 5.0, "ok", 55.0),
        ("xx", -5.0, "ok", -10.0),
        ("xx", 2.5, "fail", 0.0),
        ("xx", -0.5, "ok", -1.0),
        ("xx", 100.0, "ok", 100100.0),
        ("xx", 1e21, "unsafe", 0.0),
        ("xx", 1e-7, "unsafe", 0.0),
        ("xx", 123456789.0, "ok", 1.2345678912345678e+17),
        ("xx", 0.1, "fail", 0.0),
        ("x*x*x", 0.0, "ok", 0.0),
        ("x*x*x", 1.0, "ok", 1.0),
        ("x*x*x", 5.0, "ok", 125.0),
        ("x*x*x", -5.0, "ok", -125.0),
        ("x*x*x", 2.5, "ok", 15.625),
        ("x*x*x", -0.5, "ok", -0.125),
        ("x*x*x", 100.0, "ok", 1000000.0),
        ("x*x*x", 1e21, "unsafe", 0.0),
        ("x*x*x", 1e-7, "unsafe", 0.0),
        ("x*x*x", 123456789.0, "ok", 1.8816763717891548e+24),
        ("x*x*x", 0.1, "ok", 0.0010000000000000002),
        ("(x+1)*(x-1)", 0.0, "ok", -1.0),
        ("(x+1)*(x-1)", 1.0, "ok", 0.0),
        ("(x+1)*(x-1)", 5.0, "ok", 24.0),
        ("(x+1)*(x-1)", -5.0, "ok", 24.0),
        ("(x+1)*(x-1)", 2.5, "ok", 5.25),
        ("(x+1)*(x-1)", -0.5, "ok", -0.75),
        ("(x+1)*(x-1)", 100.0, "ok", 9999.0),
        ("(x+1)*(x-1)", 1e21, "unsafe", 0.0),
        ("(x+1)*(x-1)", 1e-7, "unsafe", 0.0),
        ("(x+1)*(x-1)", 123456789.0, "ok", 1.524157875019052e+16),
        ("(x+1)*(x-1)", 0.1, "ok", -0.9900000000000001),
        ("x/(x-x)", 0.0, "fail", 0.0),
        ("x/(x-x)", 1.0, "fail", 0.0),
        ("x/(x-x)", 5.0, "fail", 0.0),
        ("x/(x-x)", -5.0, "fail", 0.0),
        ("x/(x-x)", 2.5, "fail", 0.0),
        ("x/(x-x)", -0.5, "fail", 0.0),
        ("x/(x-x)", 100.0, "fail", 0.0),
        ("x/(x-x)", 1e21, "unsafe", 0.0),
        ("x/(x-x)", 1e-7, "unsafe", 0.0),
        ("x/(x-x)", 123456789.0, "fail", 0.0),
        ("x/(x-x)", 0.1, "fail", 0.0),
        ("0*-1", 0.0, "ok", 0.0),
        ("0*-1", 1.0, "ok", 0.0),
        ("0*-1", 5.0, "ok", 0.0),
        ("0*-1", -5.0, "ok", 0.0),
        ("0*-1", 2.5, "ok", 0.0),
        ("0*-1", -0.5, "ok", 0.0),
        ("0*-1", 100.0, "ok", 0.0),
        ("0*-1", 1e21, "ok", 0.0),
        ("0*-1", 1e-7, "ok", 0.0),
        ("0*-1", 123456789.0, "ok", 0.0),
        ("0*-1", 0.1, "ok", 0.0),
        ("-0", 0.0, "ok", 0.0),
        ("-0", 1.0, "ok", 0.0),
        ("-0", 5.0, "ok", 0.0),
        ("-0", -5.0, "ok", 0.0),
        ("-0", 2.5, "ok", 0.0),
        ("-0", -0.5, "ok", 0.0),
        ("-0", 100.0, "ok", 0.0),
        ("-0", 1e21, "ok", 0.0),
        ("-0", 1e-7, "ok", 0.0),
        ("-0", 123456789.0, "ok", 0.0),
        ("-0", 0.1, "ok", 0.0),
        ("x%2", 0.0, "ok", 2.0),
        ("x%2", 1.0, "ok", 12.0),
        ("x%2", 5.0, "ok", 52.0),
        ("x%2", -5.0, "ok", -52.0),
        ("x%2", 2.5, "ok", 2.52),
        ("x%2", -0.5, "ok", -0.52),
        ("x%2", 100.0, "ok", 1002.0),
        ("x%2", 1e21, "unsafe", 0.0),
        ("x%2", 1e-7, "unsafe", 0.0),
        ("x%2", 123456789.0, "ok", 1234567892.0),
        ("x%2", 0.1, "ok", 0.12),
        ("x&1", 0.0, "ok", 1.0),
        ("x&1", 1.0, "ok", 11.0),
        ("x&1", 5.0, "ok", 51.0),
        ("x&1", -5.0, "ok", -51.0),
        ("x&1", 2.5, "ok", 2.51),
        ("x&1", -0.5, "ok", -0.51),
        ("x&1", 100.0, "ok", 1001.0),
        ("x&1", 1e21, "unsafe", 0.0),
        ("x&1", 1e-7, "unsafe", 0.0),
        ("x&1", 123456789.0, "ok", 1234567891.0),
        ("x&1", 0.1, "ok", 0.11),
        ("x==x", 0.0, "ok", 0.0),
        ("x==x", 1.0, "ok", 11.0),
        ("x==x", 5.0, "ok", 55.0),
        ("x==x", -5.0, "ok", -10.0),
        ("x==x", 2.5, "fail", 0.0),
        ("x==x", -0.5, "ok", -1.0),
        ("x==x", 100.0, "ok", 100100.0),
        ("x==x", 1e21, "unsafe", 0.0),
        ("x==x", 1e-7, "unsafe", 0.0),
        ("x==x", 123456789.0, "ok", 1.2345678912345678e+17),
        ("x==x", 0.1, "fail", 0.0),
        ("x>1?1:2", 0.0, "ok", 74.0),
        ("x>1?1:2", 1.0, "ok", 1112.0),
        ("x>1?1:2", 5.0, "ok", 5112.0),
        ("x>1?1:2", -5.0, "ok", -5112.0),
        ("x>1?1:2", 2.5, "ok", 2.5112),
        ("x>1?1:2", -0.5, "ok", -0.5112),
        ("x>1?1:2", 100.0, "ok", 100112.0),
        ("x>1?1:2", 1e21, "unsafe", 0.0),
        ("x>1?1:2", 1e-7, "unsafe", 0.0),
        ("x>1?1:2", 123456789.0, "ok", 123456789112.0),
        ("x>1?1:2", 0.1, "ok", 0.1112),
        ("2**0.5", 0.0, "ok", 1.4142135623730951),
        ("2**0.5", 1.0, "ok", 1.4142135623730951),
        ("2**0.5", 5.0, "ok", 1.4142135623730951),
        ("2**0.5", -5.0, "ok", 1.4142135623730951),
        ("2**0.5", 2.5, "ok", 1.4142135623730951),
        ("2**0.5", -0.5, "ok", 1.4142135623730951),
        ("2**0.5", 100.0, "ok", 1.4142135623730951),
        ("2**0.5", 1e21, "ok", 1.4142135623730951),
        ("2**0.5", 1e-7, "ok", 1.4142135623730951),
        ("2**0.5", 123456789.0, "ok", 1.4142135623730951),
        ("2**0.5", 0.1, "ok", 1.4142135623730951),
        ("0.1+0.2", 0.0, "ok", 0.30000000000000004),
        ("0.1+0.2", 1.0, "ok", 0.30000000000000004),
        ("0.1+0.2", 5.0, "ok", 0.30000000000000004),
        ("0.1+0.2", -5.0, "ok", 0.30000000000000004),
        ("0.1+0.2", 2.5, "ok", 0.30000000000000004),
        ("0.1+0.2", -0.5, "ok", 0.30000000000000004),
        ("0.1+0.2", 100.0, "ok", 0.30000000000000004),
        ("0.1+0.2", 1e21, "ok", 0.30000000000000004),
        ("0.1+0.2", 1e-7, "ok", 0.30000000000000004),
        ("0.1+0.2", 123456789.0, "ok", 0.30000000000000004),
        ("0.1+0.2", 0.1, "ok", 0.30000000000000004),
        ("1-0.9", 0.0, "ok", 0.09999999999999998),
        ("1-0.9", 1.0, "ok", 0.09999999999999998),
        ("1-0.9", 5.0, "ok", 0.09999999999999998),
        ("1-0.9", -5.0, "ok", 0.09999999999999998),
        ("1-0.9", 2.5, "ok", 0.09999999999999998),
        ("1-0.9", -0.5, "ok", 0.09999999999999998),
        ("1-0.9", 100.0, "ok", 0.09999999999999998),
        ("1-0.9", 1e21, "ok", 0.09999999999999998),
        ("1-0.9", 1e-7, "ok", 0.09999999999999998),
        ("1-0.9", 123456789.0, "ok", 0.09999999999999998),
        ("1-0.9", 0.1, "ok", 0.09999999999999998),
        ("999999999999999999999", 0.0, "ok", 1e+21),
        ("999999999999999999999", 1.0, "ok", 1e+21),
        ("999999999999999999999", 5.0, "ok", 1e+21),
        ("999999999999999999999", -5.0, "ok", 1e+21),
        ("999999999999999999999", 2.5, "ok", 1e+21),
        ("999999999999999999999", -0.5, "ok", 1e+21),
        ("999999999999999999999", 100.0, "ok", 1e+21),
        ("999999999999999999999", 1e21, "ok", 1e+21),
        ("999999999999999999999", 1e-7, "ok", 1e+21),
        ("999999999999999999999", 123456789.0, "ok", 1e+21),
        ("999999999999999999999", 0.1, "ok", 1e+21),
        ("0.0000001", 0.0, "ok", 1e-07),
        ("0.0000001", 1.0, "ok", 1e-07),
        ("0.0000001", 5.0, "ok", 1e-07),
        ("0.0000001", -5.0, "ok", 1e-07),
        ("0.0000001", 2.5, "ok", 1e-07),
        ("0.0000001", -0.5, "ok", 1e-07),
        ("0.0000001", 100.0, "ok", 1e-07),
        ("0.0000001", 1e21, "ok", 1e-07),
        ("0.0000001", 1e-7, "ok", 1e-07),
        ("0.0000001", 123456789.0, "ok", 1e-07),
        ("0.0000001", 0.1, "ok", 1e-07),
        ("1/3", 0.0, "ok", 0.3333333333333333),
        ("1/3", 1.0, "ok", 0.3333333333333333),
        ("1/3", 5.0, "ok", 0.3333333333333333),
        ("1/3", -5.0, "ok", 0.3333333333333333),
        ("1/3", 2.5, "ok", 0.3333333333333333),
        ("1/3", -0.5, "ok", 0.3333333333333333),
        ("1/3", 100.0, "ok", 0.3333333333333333),
        ("1/3", 1e21, "ok", 0.3333333333333333),
        ("1/3", 1e-7, "ok", 0.3333333333333333),
        ("1/3", 123456789.0, "ok", 0.3333333333333333),
        ("1/3", 0.1, "ok", 0.3333333333333333),
        ("7/2", 0.0, "ok", 3.5),
        ("7/2", 1.0, "ok", 3.5),
        ("7/2", 5.0, "ok", 3.5),
        ("7/2", -5.0, "ok", 3.5),
        ("7/2", 2.5, "ok", 3.5),
        ("7/2", -0.5, "ok", 3.5),
        ("7/2", 100.0, "ok", 3.5),
        ("7/2", 1e21, "ok", 3.5),
        ("7/2", 1e-7, "ok", 3.5),
        ("7/2", 123456789.0, "ok", 3.5),
        ("7/2", 0.1, "ok", 3.5),
        ("x*0.0000001", 0.0, "ok", 0.0),
        ("x*0.0000001", 1.0, "ok", 1e-07),
        ("x*0.0000001", 5.0, "ok", 5e-07),
        ("x*0.0000001", -5.0, "ok", -5e-07),
        ("x*0.0000001", 2.5, "ok", 2.5e-07),
        ("x*0.0000001", -0.5, "ok", -5e-08),
        ("x*0.0000001", 100.0, "ok", 9.999999999999999e-06),
        ("x*0.0000001", 1e21, "unsafe", 0.0),
        ("x*0.0000001", 1e-7, "unsafe", 0.0),
        ("x*0.0000001", 123456789.0, "ok", 12.3456789),
        ("x*0.0000001", 0.1, "ok", 1e-08),
        ("100*1.1", 0.0, "ok", 110.00000000000001),
        ("100*1.1", 1.0, "ok", 110.00000000000001),
        ("100*1.1", 5.0, "ok", 110.00000000000001),
        ("100*1.1", -5.0, "ok", 110.00000000000001),
        ("100*1.1", 2.5, "ok", 110.00000000000001),
        ("100*1.1", -0.5, "ok", 110.00000000000001),
        ("100*1.1", 100.0, "ok", 110.00000000000001),
        ("100*1.1", 1e21, "ok", 110.00000000000001),
        ("100*1.1", 1e-7, "ok", 110.00000000000001),
        ("100*1.1", 123456789.0, "ok", 110.00000000000001),
        ("100*1.1", 0.1, "ok", 110.00000000000001),
        ("(2)**(3)", 0.0, "ok", 8.0),
        ("(2)**(3)", 1.0, "ok", 8.0),
        ("(2)**(3)", 5.0, "ok", 8.0),
        ("(2)**(3)", -5.0, "ok", 8.0),
        ("(2)**(3)", 2.5, "ok", 8.0),
        ("(2)**(3)", -0.5, "ok", 8.0),
        ("(2)**(3)", 100.0, "ok", 8.0),
        ("(2)**(3)", 1e21, "ok", 8.0),
        ("(2)**(3)", 1e-7, "ok", 8.0),
        ("(2)**(3)", 123456789.0, "ok", 8.0),
        ("(2)**(3)", 0.1, "ok", 8.0),
        ("-(2)**2", 0.0, "fail", 0.0),
        ("-(2)**2", 1.0, "fail", 0.0),
        ("-(2)**2", 5.0, "fail", 0.0),
        ("-(2)**2", -5.0, "fail", 0.0),
        ("-(2)**2", 2.5, "fail", 0.0),
        ("-(2)**2", -0.5, "fail", 0.0),
        ("-(2)**2", 100.0, "fail", 0.0),
        ("-(2)**2", 1e21, "fail", 0.0),
        ("-(2)**2", 1e-7, "fail", 0.0),
        ("-(2)**2", 123456789.0, "fail", 0.0),
        ("-(2)**2", 0.1, "fail", 0.0),
        ("(-2)**2", 0.0, "ok", 4.0),
        ("(-2)**2", 1.0, "ok", 4.0),
        ("(-2)**2", 5.0, "ok", 4.0),
        ("(-2)**2", -5.0, "ok", 4.0),
        ("(-2)**2", 2.5, "ok", 4.0),
        ("(-2)**2", -0.5, "ok", 4.0),
        ("(-2)**2", 100.0, "ok", 4.0),
        ("(-2)**2", 1e21, "ok", 4.0),
        ("(-2)**2", 1e-7, "ok", 4.0),
        ("(-2)**2", 123456789.0, "ok", 4.0),
        ("(-2)**2", 0.1, "ok", 4.0),
        ("+2**2", 0.0, "fail", 0.0),
        ("+2**2", 1.0, "fail", 0.0),
        ("+2**2", 5.0, "fail", 0.0),
        ("+2**2", -5.0, "fail", 0.0),
        ("+2**2", 2.5, "fail", 0.0),
        ("+2**2", -0.5, "fail", 0.0),
        ("+2**2", 100.0, "fail", 0.0),
        ("+2**2", 1e21, "fail", 0.0),
        ("+2**2", 1e-7, "fail", 0.0),
        ("+2**2", 123456789.0, "fail", 0.0),
        ("+2**2", 0.1, "fail", 0.0),
        ("-(x)", 0.0, "ok", 0.0),
        ("-(x)", 1.0, "ok", -1.0),
        ("-(x)", 5.0, "ok", -5.0),
        ("-(x)", -5.0, "ok", 5.0),
        ("-(x)", 2.5, "ok", -2.5),
        ("-(x)", -0.5, "ok", 0.5),
        ("-(x)", 100.0, "ok", -100.0),
        ("-(x)", 1e21, "unsafe", 0.0),
        ("-(x)", 1e-7, "unsafe", 0.0),
        ("-(x)", 123456789.0, "ok", -123456789.0),
        ("-(x)", 0.1, "ok", -0.1),
        ("1+", 0.0, "fail", 0.0),
        ("1+", 1.0, "fail", 0.0),
        ("1+", 5.0, "fail", 0.0),
        ("1+", -5.0, "fail", 0.0),
        ("1+", 2.5, "fail", 0.0),
        ("1+", -0.5, "fail", 0.0),
        ("1+", 100.0, "fail", 0.0),
        ("1+", 1e21, "fail", 0.0),
        ("1+", 1e-7, "fail", 0.0),
        ("1+", 123456789.0, "fail", 0.0),
        ("1+", 0.1, "fail", 0.0),
        ("++1", 0.0, "fail", 0.0),
        ("++1", 1.0, "fail", 0.0),
        ("++1", 5.0, "fail", 0.0),
        ("++1", -5.0, "fail", 0.0),
        ("++1", 2.5, "fail", 0.0),
        ("++1", -0.5, "fail", 0.0),
        ("++1", 100.0, "fail", 0.0),
        ("++1", 1e21, "fail", 0.0),
        ("++1", 1e-7, "fail", 0.0),
        ("++1", 123456789.0, "fail", 0.0),
        ("++1", 0.1, "fail", 0.0),
        ("1++", 0.0, "fail", 0.0),
        ("1++", 1.0, "fail", 0.0),
        ("1++", 5.0, "fail", 0.0),
        ("1++", -5.0, "fail", 0.0),
        ("1++", 2.5, "fail", 0.0),
        ("1++", -0.5, "fail", 0.0),
        ("1++", 100.0, "fail", 0.0),
        ("1++", 1e21, "fail", 0.0),
        ("1++", 1e-7, "fail", 0.0),
        ("1++", 123456789.0, "fail", 0.0),
        ("1++", 0.1, "fail", 0.0),
        ("2**-2**2", 0.0, "fail", 0.0),
        ("2**-2**2", 1.0, "fail", 0.0),
        ("2**-2**2", 5.0, "fail", 0.0),
        ("2**-2**2", -5.0, "fail", 0.0),
        ("2**-2**2", 2.5, "fail", 0.0),
        ("2**-2**2", -0.5, "fail", 0.0),
        ("2**-2**2", 100.0, "fail", 0.0),
        ("2**-2**2", 1e21, "fail", 0.0),
        ("2**-2**2", 1e-7, "fail", 0.0),
        ("2**-2**2", 123456789.0, "fail", 0.0),
        ("2**-2**2", 0.1, "fail", 0.0),
        ("(1)+(2)(3)", 0.0, "fail", 0.0),
        ("(1)+(2)(3)", 1.0, "fail", 0.0),
        ("(1)+(2)(3)", 5.0, "fail", 0.0),
        ("(1)+(2)(3)", -5.0, "fail", 0.0),
        ("(1)+(2)(3)", 2.5, "fail", 0.0),
        ("(1)+(2)(3)", -0.5, "fail", 0.0),
        ("(1)+(2)(3)", 100.0, "fail", 0.0),
        ("(1)+(2)(3)", 1e21, "fail", 0.0),
        ("(1)+(2)(3)", 1e-7, "fail", 0.0),
        ("(1)+(2)(3)", 123456789.0, "fail", 0.0),
        ("(1)+(2)(3)", 0.1, "fail", 0.0),
        ("1 /* c */ * 3", 0.0, "ok", 3.0),
        ("1 /* c */ * 3", 1.0, "ok", 3.0),
        ("1 /* c */ * 3", 5.0, "ok", 3.0),
        ("1 /* c */ * 3", -5.0, "ok", 3.0),
        ("1 /* c */ * 3", 2.5, "ok", 3.0),
        ("1 /* c */ * 3", -0.5, "ok", 3.0),
        ("1 /* c */ * 3", 100.0, "ok", 3.0),
        ("1 /* c */ * 3", 1e21, "ok", 3.0),
        ("1 /* c */ * 3", 1e-7, "ok", 3.0),
        ("1 /* c */ * 3", 123456789.0, "ok", 3.0),
        ("1 /* c */ * 3", 0.1, "ok", 3.0),
        ("4/ /2/", 0.0, "ok", 4.0),
        ("4/ /2/", 1.0, "ok", 4.0),
        ("4/ /2/", 5.0, "ok", 4.0),
        ("4/ /2/", -5.0, "ok", 4.0),
        ("4/ /2/", 2.5, "ok", 4.0),
        ("4/ /2/", -0.5, "ok", 4.0),
        ("4/ /2/", 100.0, "ok", 4.0),
        ("4/ /2/", 1e21, "ok", 4.0),
        ("4/ /2/", 1e-7, "ok", 4.0),
        ("4/ /2/", 123456789.0, "ok", 4.0),
        ("4/ /2/", 0.1, "ok", 4.0),
        ];
        for (formula, x, kind, expected) in rows {
            match (evaluate_formula(formula, *x), *kind) {
                (Ok(value), "ok") => assert!(value == *expected, "{formula:?} x={x}: {value} vs {expected}"),
                (Err(message), "unsafe") => assert_eq!(message, UNSAFE, "{formula:?} x={x}"),
                (Err(message), "fail") => assert!(message.starts_with("Formula evaluation failed: "), "{formula:?} x={x}: {message}"),
                (other, kind) => panic!("{formula:?} x={x}: Rust gave {other:?}, Node gave {kind} {expected}"),
            }
        }
    }

    /// 1484 cases generated by `Math.pow` in Node 24 (V8 13.6): every pair of 28 special values (zeros, ones, infinities,
    /// NaN, subnormals, the largest finite values, halves, thirds) and 700 random pairs (integer and fractional
    /// exponents, negative bases, huge and tiny magnitudes). One line each: base, exponent, result, as big-endian hex.
    ///
    /// V8 13.6 calls the platform's `std::pow` (`--use-std-math-pow`, on by default) after its own special cases, so the
    /// last bit of a result is the platform's: on this Windows machine one case differs from Node's by one ulp
    /// (`1e21 ** 10`), all others agree bit for bit.
    #[test]
    fn pow_agrees_with_node_bit_for_bit_except_the_platform_difference() {
        let bits = |text: &str| f64::from_bits(u64::from_str_radix(text, 16).expect("hex"));
        let mut checked = 0;
        let mut differences = Vec::new();
        for line in include_str!("pow_battery.txt").lines() {
            let mut parts = line.split(' ').map(bits);
            let (base, exponent, expected) = (parts.next().unwrap(), parts.next().unwrap(), parts.next().unwrap());
            let actual = js_pow(base, exponent);
            if !((actual.is_nan() && expected.is_nan()) || actual.to_bits() == expected.to_bits()) {
                differences.push(format!("{base:e} ** {exponent:e}"));
            }
            checked += 1;
        }
        assert_eq!(checked, 1484);
        // Windows' `pow` is off by one bit on one line of the battery; other systems' agrees with Node on it.
        let expected: &[&str] = if cfg!(windows) { &["1e21 ** 1e1"] } else { &[] };
        assert_eq!(differences, expected);
    }
}
