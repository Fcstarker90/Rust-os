//! Fixed-point expression calculator (milliunits, `i64` value * 1000).
//!
//! Self-contained (core only, no crate dependencies, no floating point)
//! so the module can be built and tested standalone with
//! `rustc --edition 2021 --test` and also be included unchanged as a
//! module of the `win32k` crate.
//!
//! Grammar (recursive descent, usual precedence, left-associative):
//!
//! ```text
//! expr   := term { ('+' | '-') term }
//! term   := factor { ('*' | '/') factor }
//! factor := '-' factor | '(' expr ')' | number
//! number := digits ['.' [digits]] | '.' digits
//! ```
//!
//! Notes on the numeric model and rules:
//!
//! * All values are milliunits (`value * 1000`) in `i64`. Multiplication
//!   and division go through `i128` intermediates and range-check back
//!   to `i64`; addition/subtraction use checked ops. Any overflow is
//!   reported as [`CalcError::Overflow`], never wrapped or saturated.
//! * Multiplication/division truncate toward zero (plain integer
//!   division). Fractional literals with more than 3 decimal digits are
//!   likewise truncated toward zero (`1.2345` -> `1234` milliunits).
//!   Hence `1/3` is `333` milliunits and displays as `0.333`.
//! * Unary minus is supported (including before parentheses and nested,
//!   e.g. `--3`); unary plus is *not* — `+3` and `1++2` are malformed.
//! * `evaluate` skips spaces/tabs between tokens; trailing garbage,
//!   empty input, a bare `.`, and unbalanced parentheses are malformed.
//! * Nesting (parentheses / unary minus) is capped at [`MAX_DEPTH`]
//!   levels to bound kernel stack use; deeper input is
//!   [`CalcError::Overflow`]. Pressed expressions are at most
//!   [`MAX_EXPR`] bytes, so the cap is unreachable via [`Calculator::press`].
//!
//! [`Calculator::press`] state machine:
//!
//! * Digits, `.`, `(`, `)`, `+`, `-`, `*`, `/` append to the expression
//!   (ignored once 48 bytes are held). Any other byte is ignored,
//!   except `C`/`c` (clear) and backspace (`0x08`, also `0x7F`).
//! * `=` evaluates: on success the expression buffer is replaced by the
//!   formatted result text and `result` is set; on failure `error` is
//!   set (the offending expression is retained, and `display` shows
//!   `Error`). `=` on an empty expression is a no-op.
//! * After a result, a digit/`.`/`(` starts a fresh expression, while
//!   an operator continues from the result (`1+2=`, then `+4=` -> `7`);
//!   `)` is ignored.
//! * In the error state, `C` clears, backspace clears the error and
//!   deletes the last character (expression editing), a digit/`.`/`(`
//!   resets `len` to 0 and starts fresh, and everything else is ignored.
//! * `display` returns `Error` in the error state, `0` when empty,
//!   otherwise the expression/result text.

/// Maximum expression length held by [`Calculator`].
pub const MAX_EXPR: usize = 48;

/// Maximum parser nesting depth (parentheses / unary minus) accepted by
/// [`Calculator::evaluate`]; deeper input yields [`CalcError::Overflow`].
pub const MAX_DEPTH: usize = 32;

/// Fixed-point scale: stored value = real value * 1000.
pub const SCALE: i64 = 1000;

/// Errors returned by [`Calculator::evaluate`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalcError {
    /// Division by zero (including a computed zero divisor).
    DivByZero,
    /// Empty input, unexpected/missing token, unbalanced parentheses,
    /// trailing garbage, a bare `.`, unary `+`, etc.
    Malformed,
    /// A literal or an operation exceeded the `i64` milliunit range,
    /// or the nesting depth cap was exceeded.
    Overflow,
}

/// Alias for [`CalcError`].
pub type EvalError = CalcError;

/// Calculator key-press state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Calculator {
    /// Expression (or, after `=`, formatted result) bytes; only
    /// `expr[..len]` is meaningful.
    pub expr: [u8; MAX_EXPR],
    /// Number of valid bytes in `expr`, `0..=48`.
    pub len: usize,
    /// Set when `expr` holds a just-computed result.
    pub result: bool,
    /// Set when the last evaluation failed; `display` shows `Error`.
    pub error: bool,
}

impl Calculator {
    /// Empty calculator: no expression, no result, no error.
    pub const fn new() -> Self {
        Self {
            expr: [0; MAX_EXPR],
            len: 0,
            result: false,
            error: false,
        }
    }

    /// Handle one key press: digits, `.`, `+`, `-`, `*`, `/`, `(`, `)`,
    /// `=` (evaluate), `C`/`c` (clear), `0x08`/`0x7F` (backspace).
    /// See the module docs for the full state machine.
    pub fn press(&mut self, b: u8) {
        // Defensive: `len` is a public field and could be poked > 48.
        if self.len > MAX_EXPR {
            self.len = MAX_EXPR;
        }

        if b == b'C' || b == b'c' {
            self.clear();
            return;
        }

        if b == 0x08 || b == 0x7F {
            // Backspace: in the error state it also leaves that state,
            // so the retained expression can be edited.
            self.error = false;
            self.result = false;
            if self.len > 0 {
                self.len -= 1;
                self.expr[self.len] = 0;
            }
            return;
        }

        if self.error {
            match b {
                // Recovery on next digit (also `.` / `(`): reset and
                // fall through to append into the fresh expression.
                b'0'..=b'9' | b'.' | b'(' => self.clear(),
                // Operators, `)`, `=`, and anything else: ignored
                // while the error is displayed.
                _ => return,
            }
        }

        match b {
            b'0'..=b'9' | b'.' | b'(' => {
                if self.result {
                    self.clear();
                }
                self.push(b);
            }
            b'+' | b'-' | b'*' | b'/' => {
                // After a result, an operator keeps the result text as
                // the left operand and continues the expression.
                self.result = false;
                self.push(b);
            }
            b')' => {
                if !self.result {
                    self.push(b);
                }
            }
            b'=' => {
                if self.len == 0 {
                    return;
                }
                match Self::evaluate(&self.expr[..self.len]) {
                    Ok(v) => {
                        self.store_milli(v);
                        self.result = true;
                        self.error = false;
                    }
                    Err(_) => {
                        // Retain expr/len for inspection/editing;
                        // display() shows "Error" and the next digit
                        // resets len (see module docs).
                        self.error = true;
                        self.result = false;
                    }
                }
            }
            _ => {}
        }
    }

    /// Copy the text to show into `out`, returning the byte count
    /// (truncated to `out.len()`): `Error` in the error state, `0`
    /// when empty, otherwise the expression/result text.
    /// No NUL terminator is written.
    pub fn display(&self, out: &mut [u8]) -> usize {
        if out.is_empty() {
            return 0;
        }
        let text: &[u8] = if self.error {
            b"Error"
        } else if self.len == 0 {
            b"0"
        } else {
            let n = if self.len > MAX_EXPR {
                MAX_EXPR
            } else {
                self.len
            };
            &self.expr[..n]
        };
        let n = if text.len() > out.len() {
            out.len()
        } else {
            text.len()
        };
        out[..n].copy_from_slice(&text[..n]);
        n
    }

    /// Evaluate an infix expression to milliunits (`value * 1000`).
    /// See the module docs for the grammar and error rules.
    pub fn evaluate(expr: &[u8]) -> Result<i64, CalcError> {
        let mut parser = Parser {
            bytes: expr,
            pos: 0,
        };
        let value = parser.parse_expr(0)?;
        parser.skip_ws();
        if parser.pos != parser.bytes.len() {
            return Err(CalcError::Malformed);
        }
        Ok(value)
    }

    fn clear(&mut self) {
        self.expr = [0; MAX_EXPR];
        self.len = 0;
        self.result = false;
        self.error = false;
    }

    fn push(&mut self, b: u8) {
        if self.len < MAX_EXPR {
            self.expr[self.len] = b;
            self.len += 1;
        }
    }

    fn store_milli(&mut self, value: i64) {
        let mut buf = [0u8; 32];
        let n = format_milli(value, &mut buf);
        self.expr = [0; MAX_EXPR];
        self.expr[..n].copy_from_slice(&buf[..n]);
        self.len = n;
    }
}

impl Default for Calculator {
    fn default() -> Self {
        Self::new()
    }
}

/// Format a milliunit value (`value * 1000`) as decimal text into `out`,
/// trimming trailing zeros in the fraction (and the dot if the fraction
/// becomes empty): `2500 -> "2.5"`, `2005 -> "2.005"`, `-1 -> "-0.001"`.
/// Returns the number of bytes written; if `out` is too small the text
/// is truncated (no NUL terminator is ever written).
pub fn format_milli(value: i64, out: &mut [u8]) -> usize {
    let mut buf = [0u8; 32];
    let mut n = 0usize;

    if value < 0 {
        buf[n] = b'-';
        n += 1;
    }
    let mag = value.unsigned_abs();
    let int_part = mag / 1000;
    let frac = mag % 1000;

    // Integer part digits, least significant first, into a scratch array.
    let mut rev = [0u8; 20];
    let mut rlen = 0usize;
    let mut v = int_part;
    loop {
        rev[rlen] = b'0' + (v % 10) as u8;
        rlen += 1;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    while rlen > 0 {
        rlen -= 1;
        buf[n] = rev[rlen];
        n += 1;
    }

    if frac != 0 {
        buf[n] = b'.';
        n += 1;
        // Exactly 3 fraction digits, then trim trailing zeros
        // (frac != 0 guarantees at least one digit survives).
        let digits = [
            b'0' + (frac / 100) as u8,
            b'0' + ((frac / 10) % 10) as u8,
            b'0' + (frac % 10) as u8,
        ];
        let mut dlen = 3usize;
        while dlen > 1 && digits[dlen - 1] == b'0' {
            dlen -= 1;
        }
        let mut i = 0;
        while i < dlen {
            buf[n] = digits[i];
            n += 1;
            i += 1;
        }
    }

    let count = if n > out.len() { out.len() } else { n };
    out[..count].copy_from_slice(&buf[..count]);
    count
}

/// Range-check an `i128` intermediate back into `i64` milliunits.
fn from_i128(v: i128) -> Result<i64, CalcError> {
    if v > i64::MAX as i128 || v < i64::MIN as i128 {
        Err(CalcError::Overflow)
    } else {
        Ok(v as i64)
    }
}

fn checked_add(a: i64, b: i64) -> Result<i64, CalcError> {
    a.checked_add(b).ok_or(CalcError::Overflow)
}

fn checked_sub(a: i64, b: i64) -> Result<i64, CalcError> {
    a.checked_sub(b).ok_or(CalcError::Overflow)
}

fn checked_mul(a: i64, b: i64) -> Result<i64, CalcError> {
    from_i128(a as i128 * b as i128 / SCALE as i128)
}

fn checked_div(a: i64, b: i64) -> Result<i64, CalcError> {
    if b == 0 {
        return Err(CalcError::DivByZero);
    }
    from_i128(a as i128 * SCALE as i128 / b as i128)
}

/// Recursive-descent parser over a byte slice (see module grammar).
struct Parser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        if self.pos < self.bytes.len() {
            Some(self.bytes[self.pos])
        } else {
            None
        }
    }

    fn bump(&mut self) -> Option<u8> {
        let b = self.peek()?;
        self.pos += 1;
        Some(b)
    }

    fn parse_expr(&mut self, depth: usize) -> Result<i64, CalcError> {
        let mut value = self.parse_term(depth)?;
        loop {
            match self.peek() {
                Some(b'+') => {
                    self.bump();
                    let rhs = self.parse_term(depth)?;
                    value = checked_add(value, rhs)?;
                }
                Some(b'-') => {
                    self.bump();
                    let rhs = self.parse_term(depth)?;
                    value = checked_sub(value, rhs)?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn parse_term(&mut self, depth: usize) -> Result<i64, CalcError> {
        let mut value = self.parse_factor(depth)?;
        loop {
            match self.peek() {
                Some(b'*') => {
                    self.bump();
                    let rhs = self.parse_factor(depth)?;
                    value = checked_mul(value, rhs)?;
                }
                Some(b'/') => {
                    self.bump();
                    let rhs = self.parse_factor(depth)?;
                    value = checked_div(value, rhs)?;
                }
                _ => return Ok(value),
            }
        }
    }

    fn parse_factor(&mut self, depth: usize) -> Result<i64, CalcError> {
        match self.peek() {
            Some(b'-') => {
                if depth >= MAX_DEPTH {
                    return Err(CalcError::Overflow);
                }
                self.bump();
                let v = self.parse_factor(depth + 1)?;
                v.checked_neg().ok_or(CalcError::Overflow)
            }
            Some(b'(') => {
                if depth >= MAX_DEPTH {
                    return Err(CalcError::Overflow);
                }
                self.bump();
                let v = self.parse_expr(depth + 1)?;
                if self.bump() != Some(b')') {
                    return Err(CalcError::Malformed);
                }
                Ok(v)
            }
            Some(b'0'..=b'9') | Some(b'.') => self.parse_number(),
            _ => Err(CalcError::Malformed),
        }
    }

    fn parse_number(&mut self) -> Result<i64, CalcError> {
        // Integer part (before the optional '.').
        let mut int_part: i64 = 0;
        let mut any_digits = false;
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if !(b'0'..=b'9').contains(&b) {
                break;
            }
            any_digits = true;
            let digit = (b - b'0') as i64;
            int_part = int_part
                .checked_mul(10)
                .and_then(|v| v.checked_add(digit))
                .ok_or(CalcError::Overflow)?;
            self.pos += 1;
        }

        // Fraction part: place weights 100, 10, 1 milliunits; digits
        // past the third decimal place are consumed but truncated away.
        let mut frac_milli: i64 = 0;
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            let mut place: i64 = 100;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if !(b'0'..=b'9').contains(&b) {
                    break;
                }
                any_digits = true;
                if place > 0 {
                    frac_milli += (b - b'0') as i64 * place;
                    place /= 10;
                }
                self.pos += 1;
            }
        }

        if !any_digits {
            return Err(CalcError::Malformed);
        }
        int_part
            .checked_mul(SCALE)
            .and_then(|v| v.checked_add(frac_milli))
            .ok_or(CalcError::Overflow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Press every byte of `keys` in order.
    fn type_keys(calc: &mut Calculator, keys: &[u8]) {
        for &b in keys {
            calc.press(b);
        }
    }

    /// `display()` output as a byte slice (no String needed, no_std-safe).
    fn shown(calc: &Calculator) -> ([u8; 64], usize) {
        let mut buf = [0u8; 64];
        let n = calc.display(&mut buf);
        (buf, n)
    }

    fn assert_display(calc: &Calculator, expected: &[u8]) {
        let (buf, n) = shown(calc);
        assert_eq!(&buf[..n], expected);
    }

    #[test]
    fn defaults_and_const_new() {
        const C: Calculator = Calculator::new();
        assert_eq!(C.len, 0);
        assert!(!C.result);
        assert!(!C.error);
        let calc = Calculator::new();
        assert_eq!(calc, Calculator::default());
        assert_display(&calc, b"0");
    }

    #[test]
    fn simple_addition_press_and_evaluate() {
        assert_eq!(Calculator::evaluate(b"1+2"), Ok(3000));
        let mut c = Calculator::new();
        type_keys(&mut c, b"1+2=");
        assert!(c.result);
        assert!(!c.error);
        assert_display(&c, b"3");
    }

    #[test]
    fn precedence_mul_before_add() {
        assert_eq!(Calculator::evaluate(b"2+3*4"), Ok(14000));
        let mut c = Calculator::new();
        type_keys(&mut c, b"2+3*4=");
        assert_display(&c, b"14");
    }

    #[test]
    fn parentheses_override_precedence() {
        assert_eq!(Calculator::evaluate(b"(2+3)*4"), Ok(20000));
        let mut c = Calculator::new();
        type_keys(&mut c, b"(2+3)*4=");
        assert_display(&c, b"20");
    }

    #[test]
    fn division_exact_and_truncated_thirds() {
        assert_eq!(Calculator::evaluate(b"10/4"), Ok(2500));
        let mut c = Calculator::new();
        type_keys(&mut c, b"10/4=");
        assert_display(&c, b"2.5");

        assert_eq!(Calculator::evaluate(b"1/3"), Ok(333));
        let mut c = Calculator::new();
        type_keys(&mut c, b"1/3=");
        assert_display(&c, b"0.333");
    }

    #[test]
    fn left_associativity() {
        assert_eq!(Calculator::evaluate(b"10-4-3"), Ok(3000));
        assert_eq!(Calculator::evaluate(b"100/10/2"), Ok(5000));
        assert_eq!(Calculator::evaluate(b"2*3*4"), Ok(24000));
    }

    #[test]
    fn decimals() {
        assert_eq!(Calculator::evaluate(b"1.5*2"), Ok(3000));
        assert_eq!(Calculator::evaluate(b".5+.25"), Ok(750));
        assert_eq!(Calculator::evaluate(b"1."), Ok(1000));
        assert_eq!(Calculator::evaluate(b"0.333"), Ok(333));
        // Beyond milli precision: truncated toward zero.
        assert_eq!(Calculator::evaluate(b"1.2345"), Ok(1234));
        assert_eq!(Calculator::evaluate(b"0.3339"), Ok(333));
        assert_eq!(Calculator::evaluate(b"-0.3339"), Ok(-333));

        let mut c = Calculator::new();
        type_keys(&mut c, b"1.5*2=");
        assert_display(&c, b"3");
        let mut c = Calculator::new();
        type_keys(&mut c, b".5+.25=");
        assert_display(&c, b"0.75");
    }

    #[test]
    fn unary_minus() {
        let mut c = Calculator::new();
        type_keys(&mut c, b"-5+3=");
        assert_display(&c, b"-2");

        assert_eq!(Calculator::evaluate(b"-(2+3)*4"), Ok(-20000));
        assert_eq!(Calculator::evaluate(b"3*-2"), Ok(-6000));
        assert_eq!(Calculator::evaluate(b"--3"), Ok(3000));
        assert_eq!(Calculator::evaluate(b"5--2"), Ok(7000));
        assert_eq!(Calculator::evaluate(b"10/-2"), Ok(-5000));
    }

    #[test]
    fn division_by_zero_error_and_recovery_on_digit() {
        assert_eq!(Calculator::evaluate(b"1/0"), Err(CalcError::DivByZero));
        assert_eq!(Calculator::evaluate(b"1/(2-2)"), Err(CalcError::DivByZero));

        let mut c = Calculator::new();
        type_keys(&mut c, b"1/0=");
        assert!(c.error);
        assert!(!c.result);
        assert_display(&c, b"Error");

        // Operators are ignored while the error is shown.
        c.press(b'+');
        assert!(c.error);
        assert_display(&c, b"Error");

        // Next digit resets len and starts a fresh expression.
        c.press(b'5');
        assert!(!c.error);
        assert_eq!(c.len, 1);
        assert_display(&c, b"5");
        type_keys(&mut c, b"+1=");
        assert_display(&c, b"6");
    }

    #[test]
    fn malformed_inputs_error_state() {
        for bad in [
            b"1++".as_slice(),
            b"1+",
            b"(1+2",
            b"()",
            b"",
            b".",
            b"1+2)",
            b"+3",
            b"1++2",
            b"2**3",
            b"(/2)",
            b"1+(2*",
        ] {
            assert_eq!(
                Calculator::evaluate(bad),
                Err(CalcError::Malformed),
                "input {:?}",
                bad
            );
        }

        // Pressed "1++" then '=' enters the error state.
        let mut c = Calculator::new();
        type_keys(&mut c, b"1++=");
        assert!(c.error);
        assert_display(&c, b"Error");
        // Recovery via digit still works from a malformed error.
        c.press(b'7');
        assert!(!c.error);
        assert_display(&c, b"7");
    }

    #[test]
    fn overflow_errors() {
        // Literal whose milliunit form exceeds i64.
        assert_eq!(
            Calculator::evaluate(b"9223372036854775807"),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            Calculator::evaluate(b"99999999999999999999"),
            Err(CalcError::Overflow)
        );
        // Product / quotient overflow via i128 intermediates.
        assert_eq!(
            Calculator::evaluate(b"9999999999*9999999999"),
            Err(CalcError::Overflow)
        );
        assert_eq!(
            Calculator::evaluate(b"9999999999+9999999999+9999999999"),
            Ok(29999999997000)
        );
        // Overflow on '=' enters the error state, like other errors.
        let mut c = Calculator::new();
        type_keys(&mut c, b"9999999999*9999999999=");
        assert!(c.error);
        assert_display(&c, b"Error");
    }

    #[test]
    fn backspace_edits_and_clears_error() {
        let mut c = Calculator::new();
        type_keys(&mut c, b"12");
        c.press(0x08);
        assert_display(&c, b"1");
        c.press(0x08);
        assert_display(&c, b"0");
        // Backspace on empty is a harmless no-op.
        c.press(0x08);
        assert_eq!(c.len, 0);
        assert_display(&c, b"0");

        let mut c = Calculator::new();
        type_keys(&mut c, b"1+29");
        c.press(0x08);
        assert_display(&c, b"1+2");

        // Backspace in the retained error expression drops its last char.
        let mut c = Calculator::new();
        type_keys(&mut c, b"1/0=");
        assert!(c.error);
        c.press(0x08);
        assert!(!c.error);
        assert_display(&c, b"1/");
    }

    #[test]
    fn clear_resets_everything() {
        let mut c = Calculator::new();
        type_keys(&mut c, b"12+3");
        c.press(b'C');
        assert_eq!(c.len, 0);
        assert!(!c.result);
        assert!(!c.error);
        assert_display(&c, b"0");

        // 'C' also clears a displayed result and an error.
        type_keys(&mut c, b"1+2=");
        assert!(c.result);
        c.press(b'C');
        assert!(!c.result);
        assert_display(&c, b"0");

        type_keys(&mut c, b"1/0=");
        assert!(c.error);
        c.press(b'C');
        assert!(!c.error);
        assert_display(&c, b"0");

        // Lowercase 'c' is accepted as clear too.
        type_keys(&mut c, b"99c");
        assert_eq!(c.len, 0);
    }

    #[test]
    fn expression_capped_at_48() {
        let mut c = Calculator::new();
        for _ in 0..60 {
            c.press(b'1');
        }
        assert_eq!(c.len, 48);
        let (buf, n) = shown(&c);
        assert_eq!(n, 48);
        assert_eq!(&buf[..n], &[b'1'; 48][..]);

        // Mixed content also stops at 48 ("1+" repeated, capped mid-pair).
        let mut c = Calculator::new();
        for _ in 0..30 {
            type_keys(&mut c, b"1+");
        }
        assert_eq!(c.len, 48);
    }

    #[test]
    fn result_chaining_and_fresh_start() {
        // Operator after a result continues from it.
        let mut c = Calculator::new();
        type_keys(&mut c, b"1+2=");
        assert_display(&c, b"3");
        type_keys(&mut c, b"+4=");
        assert_display(&c, b"7");

        // Digit after a result starts fresh (does not append to "7").
        c.press(b'9');
        assert!(!c.result);
        assert_display(&c, b"9");

        // Re-pressing '=' on a result is idempotent.
        let mut c = Calculator::new();
        type_keys(&mut c, b"2*3==");
        assert!(c.result);
        assert_display(&c, b"6");

        // Negative results chain and keep their sign.
        let mut c = Calculator::new();
        type_keys(&mut c, b"3-5=");
        assert_display(&c, b"-2");
        type_keys(&mut c, b"*10=");
        assert_display(&c, b"-20");
    }

    #[test]
    fn equals_on_empty_is_noop_and_junk_keys_ignored() {
        let mut c = Calculator::new();
        c.press(b'=');
        assert!(!c.error);
        assert_eq!(c.len, 0);
        assert_display(&c, b"0");

        for junk in [b'x', b' ', b'\n', b'\r', b'%', b'a', 0x00, 0x1B] {
            c.press(junk);
        }
        assert_eq!(c.len, 0);
        assert_display(&c, b"0");
    }

    #[test]
    fn whitespace_and_nesting_in_evaluate() {
        assert_eq!(Calculator::evaluate(b" 1 + 2 "), Ok(3000));
        assert_eq!(Calculator::evaluate(b"(((1+2)))"), Ok(3000));
        assert_eq!(Calculator::evaluate(b"((2+3))*((4))"), Ok(20000));

        // Beyond MAX_DEPTH nesting is rejected (stack bound), not a crash.
        let mut expr = [b')'; 81];
        for slot in &mut expr[..40] {
            *slot = b'(';
        }
        expr[40] = b'1';
        assert_eq!(Calculator::evaluate(&expr), Err(CalcError::Overflow));
    }

    #[test]
    fn format_milli_cases() {
        let cases: &[(i64, &[u8])] = &[
            (0, b"0"),
            (1000, b"1"),
            (-1000, b"-1"),
            (2500, b"2.5"),
            (-2500, b"-2.5"),
            (2005, b"2.005"),
            (2050, b"2.05"),
            (2010, b"2.01"),
            (-1, b"-0.001"),
            (1, b"0.001"),
            (333, b"0.333"),
            (i64::MAX, b"9223372036854775.807"),
            (i64::MIN, b"-9223372036854775.808"),
        ];
        for &(value, expected) in cases {
            let mut buf = [0u8; 32];
            let n = format_milli(value, &mut buf);
            assert_eq!(&buf[..n], expected, "value {value}");
        }
        // Truncation into a short buffer.
        let mut small = [0u8; 2];
        assert_eq!(format_milli(123456, &mut small), 2);
        assert_eq!(&small, b"12");
        assert_eq!(format_milli(1, &mut []), 0);
    }

    #[test]
    fn display_truncates_to_out_buffer() {
        let mut c = Calculator::new();
        type_keys(&mut c, b"12345");
        let mut out = [0u8; 3];
        assert_eq!(c.display(&mut out), 3);
        assert_eq!(&out, b"123");
        assert_eq!(c.display(&mut []), 0);
    }

    #[test]
    fn display_while_typing_shows_expression() {
        let mut c = Calculator::new();
        type_keys(&mut c, b"12+3");
        assert_display(&c, b"12+3");
        type_keys(&mut c, b"=");
        assert_display(&c, b"15");
    }
}
