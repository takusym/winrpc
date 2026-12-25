//! The JavaScript rules what the client reads and prints depends on. Each
//! function names the JavaScript it stands for; rs/vectors.gen.mjs records
//! what bun does with some thousands of values, and rs/src/vectors.rs
//! compares.

/// `String(x)` of a number: the shortest digits that read back as the same
/// number, and of two equally near the even one, laid out as ECMAScript's
/// Number::toString has it.
pub fn num_to_string(x: f64) -> String {
    ryu_js::Buffer::new().format(x).to_string()
}

/// What `String.prototype.trim()` removes: WhiteSpace and LineTerminator.
/// Not Rust's `char::is_whitespace`, which has U+0085 and not U+FEFF.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\u{9}'..='\u{d}' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}'
    )
}

/// `text.trim()`
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `Number(text)`
pub fn string_to_number(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    if let [b'0', kind, digits @ ..] = text.as_bytes() {
        let radix = match kind {
            b'x' | b'X' => 16,
            b'o' | b'O' => 8,
            b'b' | b'B' => 2,
            _ => 0,
        };
        if radix != 0 {
            return radix_number(digits, radix);
        }
    }
    let (sign, body) = match text.as_bytes()[0] {
        b'+' => (1.0, &text[1..]),
        b'-' => (-1.0, &text[1..]),
        _ => (1.0, text),
    };
    if body == "Infinity" {
        return sign * f64::INFINITY;
    }
    // What Rust reads and JavaScript does not: a sign of its own, inf, nan.
    if !body.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) || body.starts_with(['+', '-', 'e', 'E']) {
        return f64::NAN;
    }
    sign * body.parse::<f64>().unwrap_or(f64::NAN)
}

/// `0x…`, `0o…` and `0b…`, rounded to the nearest number as JavaScript does
/// (beyond 128 bits digit by digit, where the last bit may differ).
fn radix_number(digits: &[u8], radix: u32) -> f64 {
    if digits.is_empty() || !digits.iter().all(|&d| (d as char).is_digit(radix)) {
        return f64::NAN;
    }
    // ASCII digits, all of them.
    let text = std::str::from_utf8(digits).unwrap_or("");
    match u128::from_str_radix(text, radix) {
        Ok(value) => value as f64,
        Err(_) => digits.iter().fold(0.0, |value, &d| value * f64::from(radix) + f64::from((d as char).to_digit(radix).unwrap_or(0))),
    }
}

/// `parseInt(text)`
pub fn parse_int(text: &str) -> f64 {
    let text = text.trim_start_matches(is_space);
    let (sign, body) = match text.as_bytes().first() {
        Some(b'-') => (-1.0, &text[1..]),
        Some(b'+') => (1.0, &text[1..]),
        _ => (1.0, text),
    };
    let (radix, body) = match body.as_bytes() {
        [b'0', b'x' | b'X', ..] => (16, &body[2..]),
        _ => (10, body),
    };
    let digits = &body[..body.bytes().take_while(|&b| (b as char).is_digit(radix)).count()];
    match radix {
        16 => sign * radix_number(digits.as_bytes(), 16),
        _ => sign * digits.parse::<f64>().unwrap_or(f64::NAN),
    }
}
