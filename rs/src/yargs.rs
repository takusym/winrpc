//! yargs, as src/index.ts uses it: the command line read as the TypeScript
//! reads it, and everything yargs answers before a command's handler runs
//! (the help pages, the version, the usage errors of `.strict()`).
//!
//! A port of yargs 18 and yargs-parser 22, limited to what src/index.ts asks
//! of them, taken from slack-hub's (its rs/src/yargs.rs), which has more. The
//! commands, their options and the pages come from `cli_table.rs`, which
//! rs/cli.gen.mjs writes from the chain of src/index.ts itself; the same
//! script records what yargs does with some 10,000 command lines, which the
//! tests below replay. What the table has no word for (arrays, counts,
//! aliases, demanded options, subcommands) makes that script fail.
//!
//! In yargs's own order:
//!
//! 1. every level parses the whole line again with its own options; a first
//!    positional that names a command enters it, else the default command
//!    (`serve`) runs;
//! 2. `--help`, or `help` as the last positional, prints the page of the
//!    level reached; else `--version` the version;
//! 3. the positionals are filled, then `.strict()` looks for arguments
//!    nobody declared, then the choices are checked: a usage error is the
//!    page, an empty line and the message on standard error, exit code 1;
//! 4. the command's handler runs with the argv.
//!
//! Easy to get wrong, and held by the recorded lines:
//!
//! - a usage error of `serve` that was not named (`winrpc --bogus`) shows a
//!   page of its own: `winrpc serve` on top of the program's commands;
//! - an option given twice is an array;
//! - `--name` with nothing after it is its default, else `""` for a string
//!   and `undefined` for a number;
//! - what follows `--` is no positional of the command (`lock -- show` is
//!   `lock`), and `.strict()` does not complain about it;
//! - yargs throws a TypeError while it builds the page when an unknown
//!   option camel-cases to a member of Object.prototype (`--to-string`).
//!
//! `Outcome::HandBack` is for such a line, and for an option's name with a
//! letter beyond ASCII (camel case then follows a Unicode version).

use crate::cli_table::{COMMANDS, LEVELS, PAGE_DEFAULT};
use crate::js;

// ─────────────────────────────── the table ───────────────────────────────

/// A default value, as `.option(…, { default })` gives it.
#[derive(Clone, Copy, Debug)]
pub enum Lit {
    Num(f64),
    Str(&'static str),
}

/// A command of the program.
#[derive(Debug)]
pub struct Command {
    pub name: &'static str,
    /// Its positionals, every one of them optional and single.
    pub positionals: &'static [&'static str],
    /// The one that runs when none is named.
    pub is_default: bool,
}

/// What yargs holds once a command's builder has run (`yargs.getOptions()`),
/// in its order.
#[derive(Debug)]
pub struct Level {
    /// The command, `""` for the program itself.
    pub name: &'static str,
    pub keys: &'static [&'static str],
    pub boolean: &'static [&'static str],
    pub string: &'static [&'static str],
    pub number: &'static [&'static str],
    pub defaults: &'static [(&'static str, Lit)],
    pub choices: &'static [(&'static str, &'static [&'static str])],
    /// Its `--help`, wrapped at 80 columns, in English.
    pub page: &'static str,
}

// ─────────────────────────────── JavaScript values ───────────────────────────────

/// A JavaScript value as yargs-parser builds them.
#[derive(Clone, Debug)]
pub enum V {
    Undef,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<V>),
    Obj(Obj),
}

/// A plain object: keys in insertion order; [`Obj::keys`] lists them as
/// JavaScript enumerates them (array indices first, ascending).
#[derive(Clone, Debug, Default)]
pub struct Obj(Vec<(String, V)>);

/// `"5"` is an array index: JavaScript lists such keys first, in numeric order.
fn index_key(k: &str) -> Option<u64> {
    if k == "0" {
        return Some(0);
    }
    if k.is_empty() || k.starts_with('0') || k.len() > 10 || !k.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    k.parse::<u64>().ok().filter(|n| *n < 4_294_967_295)
}

impl Obj {
    pub fn get(&self, k: &str) -> Option<&V> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
    fn get_mut(&mut self, k: &str) -> Option<&mut V> {
        self.0.iter_mut().find(|(x, _)| x == k).map(|(_, v)| v)
    }
    fn has(&self, k: &str) -> bool {
        self.0.iter().any(|(x, _)| x == k)
    }
    fn set(&mut self, k: &str, v: V) {
        match self.get_mut(k) {
            Some(slot) => *slot = v,
            None => self.0.push((k.to_string(), v)),
        }
    }
    /// `Object.keys`.
    fn keys(&self) -> Vec<String> {
        let mut idx: Vec<(u64, &String)> = self.0.iter().filter_map(|(k, _)| index_key(k).map(|n| (n, k))).collect();
        idx.sort_by_key(|(n, _)| *n);
        let mut out: Vec<String> = idx.into_iter().map(|(_, k)| k.clone()).collect();
        out.extend(self.0.iter().filter(|(k, _)| index_key(k).is_none()).map(|(k, _)| k.clone()));
        out
    }
    /// `o[k] === undefined`.
    fn undefined(&self, k: &str) -> bool {
        matches!(self.get(k), None | Some(V::Undef))
    }
}

impl V {
    fn s(x: &str) -> V {
        V::Str(x.to_string())
    }
    /// JavaScript truthiness.
    fn truthy(&self) -> bool {
        match self {
            V::Undef => false,
            V::Bool(b) => *b,
            V::Num(n) => *n != 0.0 && !n.is_nan(),
            V::Str(s) => !s.is_empty(),
            V::Arr(_) | V::Obj(_) => true,
        }
    }
    /// `String(v)` (and `'' + v`).
    fn to_js_string(&self) -> String {
        match self {
            V::Undef => "undefined".into(),
            V::Bool(b) => b.to_string(),
            V::Num(n) => js::num_to_string(*n),
            V::Str(s) => s.clone(),
            V::Arr(a) => a.iter().map(|e| match e {
                V::Undef => String::new(),
                e => e.to_js_string(),
            }).collect::<Vec<_>>().join(","),
            V::Obj(_) => "[object Object]".into(),
        }
    }
    /// `Number(v)`.
    fn to_js_number(&self) -> f64 {
        match self {
            V::Undef | V::Obj(_) => f64::NAN,
            V::Bool(b) => f64::from(u8::from(*b)),
            V::Num(n) => *n,
            V::Str(s) => js::string_to_number(s),
            V::Arr(_) => js::string_to_number(&self.to_js_string()),
        }
    }
}

/// `JSON.stringify(v)`.
fn stringify(v: &V) -> String {
    fn quote(out: &mut String, s: &str) {
        out.push('"');
        for c in s.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\u{8}' => out.push_str("\\b"),
                '\u{C}' => out.push_str("\\f"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
    }
    fn write(out: &mut String, v: &V, in_array: bool) {
        match v {
            V::Undef => out.push_str(if in_array { "null" } else { "undefined" }),
            V::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            V::Num(n) => out.push_str(&if n.is_finite() { js::num_to_string(*n) } else { "null".into() }),
            V::Str(s) => quote(out, s),
            V::Arr(a) => {
                out.push('[');
                for (i, e) in a.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write(out, e, true);
                }
                out.push(']');
            }
            V::Obj(o) => {
                out.push('{');
                let mut first = true;
                for k in o.keys() {
                    let e = o.get(&k).expect("listed key");
                    if matches!(e, V::Undef) {
                        continue;
                    }
                    if !first {
                        out.push(',');
                    }
                    first = false;
                    quote(out, &k);
                    out.push(':');
                    write(out, e, false);
                }
                out.push('}');
            }
        }
    }
    let mut out = String::new();
    write(&mut out, v, false);
    out
}

/// An insertion-ordered map with string keys, standing for the
/// `Object.create(null)` maps yargs-parser keeps.
#[derive(Clone, Debug)]
struct OMap<T>(Vec<(String, T)>);

impl<T> Default for OMap<T> {
    fn default() -> Self {
        OMap(Vec::new())
    }
}

impl<T: Clone> OMap<T> {
    fn get(&self, k: &str) -> Option<&T> {
        self.0.iter().find(|(x, _)| x == k).map(|(_, v)| v)
    }
    fn has(&self, k: &str) -> bool {
        self.0.iter().any(|(x, _)| x == k)
    }
    fn set(&mut self, k: &str, v: T) {
        match self.0.iter_mut().find(|(x, _)| x == k) {
            Some(slot) => slot.1 = v,
            None => self.0.push((k.to_string(), v)),
        }
    }
    /// `Object.keys` (none of these maps holds an array index for long:
    /// their keys are option names).
    fn keys(&self) -> Vec<String> {
        let mut idx: Vec<(u64, &String)> = self.0.iter().filter_map(|(k, _)| index_key(k).map(|n| (n, k))).collect();
        idx.sort_by_key(|(n, _)| *n);
        let mut out: Vec<String> = idx.into_iter().map(|(_, k)| k.clone()).collect();
        out.extend(self.0.iter().filter(|(k, _)| index_key(k).is_none()).map(|(k, _)| k.clone()));
        out
    }
}

// ─────────────────────────────── string helpers ───────────────────────────────

/// What `.` does not match in a JavaScript RegExp.
fn line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Object.prototype members: a key that names one finds it where yargs looks
/// a key up in a plain object.
const PROTO_KEYS: &[&str] = &[
    "__proto__", "constructor", "hasOwnProperty", "isPrototypeOf", "propertyIsEnumerable", "toLocaleString",
    "toString", "valueOf", "__defineGetter__", "__defineSetter__", "__lookupGetter__", "__lookupSetter__",
];

/// yargs-parser's camelCase.
fn camel_case(s: &str) -> String {
    let lower = s.to_lowercase();
    let is_camel = s != lower && s != s.to_uppercase();
    let s: String = if is_camel { s.to_string() } else { lower };
    if !s.contains('-') && !s.contains('_') {
        return s;
    }
    let chars: Vec<char> = s.chars().collect();
    let lead = chars.iter().take_while(|c| **c == '-').count();
    let mut out = String::new();
    let mut upper_next = false;
    for (i, &c) in chars.iter().enumerate().skip(lead) {
        let mut piece: String = c.to_string();
        if upper_next {
            upper_next = false;
            piece = c.to_uppercase().collect();
        }
        if i != 0 && (c == '-' || c == '_') {
            upper_next = true;
        } else if c != '-' && c != '_' {
            out.push_str(&piece);
        }
    }
    out
}

/// `^-([0-9]+(\.[0-9]+)?|\.[0-9]+)$`
fn negative(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('-') else { return false };
    let digits = |t: &str| !t.is_empty() && t.bytes().all(|b| b.is_ascii_digit());
    if let Some(frac) = rest.strip_prefix('.') {
        return digits(frac);
    }
    match rest.split_once('.') {
        Some((int, frac)) => digits(int) && digits(frac),
        None => digits(rest),
    }
}

/// `^-?\d+(\.\d*)?(e-?\d+)?$`
fn short_number(s: &str) -> bool {
    let b = s.as_bytes();
    let mut i = usize::from(b.first() == Some(&b'-'));
    let start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == start {
        return false;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
    }
    if i < b.len() && b[i] == b'e' {
        i += 1;
        if i < b.len() && b[i] == b'-' {
            i += 1;
        }
        let es = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == es {
            return false;
        }
    }
    i == b.len()
}

/// yargs-parser's looksLikeNumber.
fn looks_like_number(v: &V) -> bool {
    let s = match v {
        V::Num(_) => return true,
        V::Str(s) => s.as_str(),
        _ => return false,
    };
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        if !hex.is_empty() && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return true;
        }
    }
    let b = s.as_bytes();
    if b.len() >= 2 && b[0] == b'0' && b[1] != b'.' {
        return false;
    }
    // ^[-]?(?:\d+(?:\.\d*)?|\.\d+)(e[-+]?\d+)?$
    let mut i = usize::from(b.first() == Some(&b'-'));
    let int_start = i;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i > int_start {
        if i < b.len() && b[i] == b'.' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
        }
    } else {
        if i >= b.len() || b[i] != b'.' {
            return false;
        }
        i += 1;
        let fs = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == fs {
            return false;
        }
    }
    if i < b.len() && b[i] == b'e' {
        i += 1;
        if i < b.len() && (b[i] == b'-' || b[i] == b'+') {
            i += 1;
        }
        let es = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == es {
            return false;
        }
    }
    i == b.len()
}

/// `parseFloat(s)`.
fn parse_float(s: &str) -> f64 {
    let t = s.trim_start_matches(js::is_space);
    let (sign, body) = match t.as_bytes().first() {
        Some(b'-') => (-1.0, &t[1..]),
        Some(b'+') => (1.0, &t[1..]),
        _ => (1.0, t),
    };
    if body.starts_with("Infinity") {
        return sign * f64::INFINITY;
    }
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    let mut digits = i;
    let mut end = i;
    if i < b.len() && b[i] == b'.' {
        let mut j = i + 1;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        digits += j - i - 1;
        if digits > 0 {
            end = j;
        }
    }
    if digits == 0 {
        return f64::NAN;
    }
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut j = end + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let es = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > es {
            end = j;
        }
    }
    sign * body[..end].parse::<f64>().unwrap_or(f64::NAN)
}

fn safe_integer(x: f64) -> bool {
    x.is_finite() && x.fract() == 0.0 && x.abs() <= 9_007_199_254_740_991.0
}

// ─────────────────────────────── yargs-parser ───────────────────────────────

/// A command line this port does not answer: handed back to the JavaScript.
#[derive(Debug)]
pub struct Unsupported;

/// What yargs gives yargs-parser for one parse.
struct ParserOpts {
    keys: Vec<String>,
    boolean: Vec<String>,
    string: Vec<String>,
    number: Vec<String>,
    defaults: OMap<V>,
    populate_double_dash: bool,
    parse_positional_numbers: bool,
}

impl ParserOpts {
    fn of(level: &Level, populate_double_dash: bool, parse_positional_numbers: bool) -> ParserOpts {
        let own = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let mut defaults = OMap::default();
        for (k, lit) in level.defaults {
            defaults.set(k, lit_value(*lit));
        }
        ParserOpts {
            keys: own(level.keys),
            boolean: own(level.boolean),
            string: own(level.string),
            number: own(level.number),
            defaults,
            populate_double_dash,
            parse_positional_numbers,
        }
    }
}

fn lit_value(l: Lit) -> V {
    match l {
        Lit::Num(n) => V::Num(n),
        Lit::Str(s) => V::s(s),
    }
}

/// yargs-parser's `detailed()` result.
struct Detailed {
    argv: Obj,
    aliases: OMap<Vec<String>>,
    new_aliases: OMap<bool>,
}

struct Parser {
    aliases: OMap<Vec<String>>,
    bools: Vec<String>,
    strings: Vec<String>,
    numbers: Vec<String>,
    defaults: OMap<V>,
    new_aliases: OMap<bool>,
    argv: Obj,
    parse_positional_numbers: bool,
}

/// yargs-parser's parse, for the configuration yargs runs it with here.
fn parse_args(args: &[String], o: &ParserOpts) -> Result<Detailed, Unsupported> {
    // The names of options follow Unicode's cases, and JavaScript cuts short
    // options by UTF-16 units: only ASCII names are read here.
    if args.iter().any(|arg| arg.starts_with('-') && !arg.split('=').next().unwrap_or("").is_ascii()) {
        return Err(Unsupported);
    }
    let mut p = Parser {
        aliases: OMap::default(),
        bools: o.boolean.clone(),
        strings: o.string.clone(),
        numbers: o.number.clone(),
        defaults: o.defaults.clone(),
        new_aliases: OMap::default(),
        argv: Obj::default(),
        parse_positional_numbers: o.parse_positional_numbers,
    };
    p.argv.set("_", V::Arr(Vec::new()));
    // extendAliases: the options of the table are plain lower-case words, so
    // each has an empty list of aliases (rs/cli.gen.mjs holds that).
    for key in &o.keys {
        p.aliases.set(key, Vec::new());
    }

    let mut not_flags: Vec<String> = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let a: Vec<char> = arg.chars().collect();
        let lead = a.iter().take_while(|c| **c == '-').count();
        let next = args.get(i + 1).map(String::as_str);
        if lead >= 3 && (a.len() == lead || a[lead] == '=') {
            // ---, ---=, ----: options without a name.
            p.push_positional(arg);
        } else if arg.starts_with("--") && eq_after(&a, 2, 3) {
            // --key=value
            let (key, value): (String, String) = if a[2] != '=' {
                let e = (2..a.len()).find(|&j| a[j] == '=').expect("checked");
                (a[2..e].iter().collect(), a[e + 1..].iter().collect())
            } else {
                ("-".into(), a[3..].iter().collect())
            };
            p.set_arg(&key, V::Str(value), true)?;
        } else if arg.starts_with("--no-") && a.len() > 5 && !line_terminator(a[5]) {
            let key: String = a[5..].iter().take_while(|c| !line_terminator(**c)).collect();
            p.set_arg(&key, V::Bool(false), false)?;
        } else if arg.starts_with("--") && a.len() > 2 && !line_terminator(a[2]) {
            let key: String = a[2..].iter().take_while(|c| !line_terminator(**c)).collect();
            if (next.is_some_and(|n| !n.starts_with('-') || negative(n)) && !p.check(&key, Flag::Bool))
                || matches!(next, Some("true" | "false"))
            {
                // A value, or `true`/`false` for a boolean.
                p.set_arg(&key, V::s(next.expect("checked")), false)?;
                i += 1;
            } else {
                let d = p.default_value(&key);
                p.set_arg(&key, d, false)?;
            }
        } else if a.len() >= 4 && a[0] == '-' && !line_terminator(a[1]) && a[2] == '.' && eq_after(&a, 3, 4) {
            // -a.b=value
            if a[1] != '=' {
                let e = (1..a.len()).find(|&j| a[j] == '=').expect("checked");
                let key: String = a[1..e].iter().collect();
                p.set_arg(&key, V::Str(a[e + 1..].iter().collect()), false)?;
            }
        } else if a.len() >= 4 && a[0] == '-' && !line_terminator(a[1]) && a[2] == '.' && !line_terminator(a[3]) && !negative(arg) {
            // -a.b value
            let key: String = std::iter::once(a[1]).chain(a[2..].iter().copied().take_while(|c| !line_terminator(*c))).collect();
            if next.is_some_and(|n| !n.starts_with('-')) && !p.check(&key, Flag::Bool) {
                p.set_arg(&key, V::s(next.expect("checked")), false)?;
                i += 1;
            } else {
                let d = p.default_value(&key);
                p.set_arg(&key, d, false)?;
            }
        } else if a.len() >= 2 && a[0] == '-' && a[1] != '-' && !negative(arg) {
            // -abc, -n10, -n=10
            let letters = &a[1..a.len() - 1];
            let mut broken = false;
            let mut j = 0;
            while j < letters.len() {
                let rest: String = a[j + 2..].iter().collect();
                let letter = letters[j].to_string();
                if letters.get(j + 1) == Some(&'=') || rest == "=" {
                    let value: String = a[j + 3..].iter().collect();
                    p.set_arg(&letter, V::Str(value), false)?;
                    broken = true;
                    break;
                }
                if rest == "-" {
                    p.set_arg(&letter, V::Str(rest), false)?;
                    j += 1;
                    continue;
                }
                if letters[j].is_ascii_alphabetic() && short_number(&rest) && !p.check(&rest, Flag::Bool) {
                    p.set_arg(&letter, V::Str(rest), false)?;
                    broken = true;
                    break;
                }
                if letters.get(j + 1).is_some_and(|c| !(c.is_ascii_alphanumeric() || *c == '_')) {
                    p.set_arg(&letter, V::Str(rest), false)?;
                    broken = true;
                    break;
                }
                let d = p.default_value(&letter);
                p.set_arg(&letter, d, false)?;
                j += 1;
            }
            let key = a[a.len() - 1].to_string();
            if !broken && key != "-" {
                if (next.is_some_and(|n| n != "--" && (!option_like(n) || negative(n))) && !p.check(&key, Flag::Bool))
                    || matches!(next, Some("true" | "false"))
                {
                    p.set_arg(&key, V::s(next.expect("checked")), false)?;
                    i += 1;
                } else {
                    let d = p.default_value(&key);
                    p.set_arg(&key, d, false)?;
                }
            }
        } else if a.len() == 2 && a[0] == '-' && a[1].is_ascii_digit() && p.check(&a[1].to_string(), Flag::Bool) {
            let key = a[1].to_string();
            let d = p.default_value(&key);
            p.set_arg(&key, d, false)?;
        } else if arg == "--" {
            not_flags = args[i + 1..].to_vec();
            break;
        } else {
            p.push_positional(arg);
        }
        i += 1;
    }

    // applyDefaultsAndAliases(argv, flags.aliases, defaults, true)
    for key in p.defaults.keys() {
        if p.has_key(&split(&key)) {
            continue;
        }
        let value = p.defaults.get(&key).cloned().expect("listed key");
        p.set_key(&split(&key), value.clone())?;
        for x in p.aliases.get(&key).cloned().unwrap_or_default() {
            if p.has_key(&split(&x)) {
                continue;
            }
            p.set_key(&split(&x), value.clone())?;
        }
    }
    let rest: Vec<V> = not_flags.into_iter().map(V::Str).collect();
    if o.populate_double_dash {
        if !rest.is_empty() {
            p.argv.set("--", V::Arr(rest));
        }
    } else if let Some(V::Arr(u)) = p.argv.get_mut("_") {
        u.extend(rest);
    }
    let mut argv = Obj::default();
    for k in p.argv.keys() {
        argv.set(&k, p.argv.get(&k).cloned().expect("listed key"));
    }
    Ok(Detailed { argv, aliases: p.aliases, new_aliases: p.new_aliases })
}

/// A `=` at some index ≥ `min` with no line terminator from `from` up to it
/// (`/^--.+=/` with from 2, min 3).
fn eq_after(a: &[char], from: usize, min: usize) -> bool {
    for (j, c) in a.iter().enumerate().skip(from) {
        if line_terminator(*c) {
            return false;
        }
        if *c == '=' && j >= min {
            return true;
        }
    }
    false
}

/// `/^(-|--)[^-]/`
fn option_like(s: &str) -> bool {
    let b: Vec<char> = s.chars().take(3).collect();
    (b.len() >= 2 && b[0] == '-' && b[1] != '-') || (b.len() >= 3 && b[0] == '-' && b[1] == '-' && b[2] != '-')
}

fn split(key: &str) -> Vec<String> {
    key.split('.').map(str::to_string).collect()
}

#[derive(Clone, Copy)]
enum Flag {
    Bool,
    Str,
    Num,
}

impl Parser {
    /// checkAllAliases(key, flag)
    fn check(&self, key: &str, flag: Flag) -> bool {
        let list = match flag {
            Flag::Bool => &self.bools,
            Flag::Str => &self.strings,
            Flag::Num => &self.numbers,
        };
        list.iter().any(|k| k == key) || self.aliases.get(key).is_some_and(|a| a.iter().any(|x| list.contains(x)))
    }

    fn push_positional(&mut self, arg: &str) {
        let v = self.maybe_coerce_number("_", V::s(arg));
        if let Some(V::Arr(u)) = self.argv.get_mut("_") {
            u.push(v);
        }
    }

    /// defaultValue(key)
    fn default_value(&self, key: &str) -> V {
        if !self.check(key, Flag::Bool) {
            if let Some(d) = self.defaults.get(key) {
                return d.clone();
            }
        }
        if self.check(key, Flag::Str) {
            V::s("")
        } else if self.check(key, Flag::Num) {
            V::Undef
        } else {
            V::Bool(true)
        }
    }

    fn maybe_coerce_number(&self, key: &str, value: V) -> V {
        if !self.parse_positional_numbers && key == "_" {
            return value;
        }
        if !self.check(key, Flag::Str) && !self.check(key, Flag::Bool) && !matches!(value, V::Arr(_)) {
            let should = looks_like_number(&value) && safe_integer(parse_float(&value.to_js_string()).floor());
            if should || (!matches!(value, V::Undef) && self.check(key, Flag::Num)) {
                return V::Num(value.to_js_number());
            }
        }
        value
    }

    fn process_value(&self, key: &str, val: V, strip_quotes: bool) -> V {
        let mut val = val;
        if strip_quotes {
            if let V::Str(s) = &val {
                let c: Vec<char> = s.chars().collect();
                if c.len() >= 2 && (c[0] == '\'' || c[0] == '"') && c[c.len() - 1] == c[0] {
                    val = V::Str(c[1..c.len() - 1].iter().collect());
                }
            }
        }
        if self.check(key, Flag::Bool) {
            if let V::Str(s) = &val {
                val = V::Bool(s == "true");
            }
        }
        match val {
            V::Arr(items) => V::Arr(items.into_iter().map(|v| self.maybe_coerce_number(key, v)).collect()),
            v => self.maybe_coerce_number(key, v),
        }
    }

    fn add_new_alias(&mut self, key: &str, alias: &str) {
        if self.aliases.get(key).is_none_or(Vec::is_empty) {
            self.aliases.set(key, vec![alias.to_string()]);
            self.new_aliases.set(alias, true);
        }
        if self.aliases.get(alias).is_none_or(Vec::is_empty) {
            self.add_new_alias(alias, key);
        }
    }

    fn set_arg(&mut self, key: &str, val: V, strip_quotes: bool) -> Result<(), Unsupported> {
        if key.contains('-') {
            let alias = key.split('.').map(camel_case).collect::<Vec<_>>().join(".");
            self.add_new_alias(key, &alias);
        }
        let value = self.process_value(key, val, strip_quotes);
        let split_key = split(key);
        self.set_key(&split_key, value.clone())?;
        let own = self.aliases.get(key).cloned().unwrap_or_default();
        for x in &own {
            self.set_key(&split(x), value.clone())?;
        }
        if split_key.len() > 1 {
            for x in self.aliases.get(&split_key[0]).cloned().unwrap_or_default() {
                let mut props = split(&x);
                props.extend(split_key[1..].iter().cloned());
                if !own.contains(&props.join(".")) {
                    self.set_key(&props, value.clone())?;
                }
            }
        }
        Ok(())
    }

    /// hasKey(argv, keys)
    fn has_key(&self, keys: &[String]) -> bool {
        let mut o: &Obj = &self.argv;
        for k in &keys[..keys.len() - 1] {
            // `o = o[key] || {}`, then `typeof o !== 'object'`: only an object
            // can hold the key (an array never holds an option name).
            match o.get(k) {
                Some(V::Obj(inner)) => o = inner,
                _ => return false,
            }
        }
        o.has(&keys[keys.len() - 1])
    }

    /// setKey(argv, keys, value)
    fn set_key(&mut self, keys: &[String], value: V) -> Result<(), Unsupported> {
        // Nested objects inherit Object.prototype; yargs-parser's lookups then
        // find its members. Not answered here.
        if keys.len() > 1 && keys[1..].iter().any(|k| PROTO_KEYS.contains(&k.as_str())) {
            return Err(Unsupported);
        }
        let sanitize = |k: &str| if k == "__proto__" { "___proto___".to_string() } else { k.to_string() };
        let last = sanitize(&keys[keys.len() - 1]);
        let last_is_bool = self.check(&last, Flag::Bool);
        let mut o: &mut Obj = &mut self.argv;
        for k in &keys[..keys.len() - 1] {
            let k = sanitize(k);
            if o.undefined(&k) {
                o.set(&k, V::Obj(Obj::default()));
            }
            let slot = o.get_mut(&k).expect("set above");
            match &mut *slot {
                V::Obj(_) => {}
                V::Arr(items) => items.push(V::Obj(Obj::default())),
                other => {
                    let prev = std::mem::replace(other, V::Undef);
                    *other = V::Arr(vec![prev, V::Obj(Obj::default())]);
                }
            }
            o = match slot {
                V::Obj(inner) => inner,
                V::Arr(items) => match items.last_mut() {
                    Some(V::Obj(inner)) => inner,
                    _ => unreachable!("pushed an object"),
                },
                _ => unreachable!("an object or an array"),
            };
        }
        let current = o.get(&last).cloned();
        let new = match current {
            Some(V::Arr(mut items)) => {
                items.push(value);
                V::Arr(items)
            }
            Some(cur) if !matches!(cur, V::Undef) && !last_is_bool => V::Arr(vec![cur, value]),
            _ => value,
        };
        o.set(&last, new);
        Ok(())
    }
}

// ─────────────────────────────── yargs ───────────────────────────────

/// Where yargs stopped.
#[derive(Debug)]
pub enum Outcome {
    /// `--help`: this page on standard output, exit code 0.
    Help(&'static str),
    /// `--version`: the version on standard output, exit code 0.
    Version,
    /// A usage error: the page, an empty line and the message on standard
    /// error, exit code 1.
    Fail { page: &'static str, message: String },
    /// The command's handler runs with this argv.
    Run { command: &'static str, argv: Obj },
    /// A command line yargs itself chokes on, or this port does not read.
    HandBack,
}

/// Reads a command line (`hideBin(process.argv)`) as yargs does.
pub fn parse(args: &[String]) -> Outcome {
    run(args).unwrap_or(Outcome::HandBack)
}

enum Step {
    Done(Outcome),
    Parsed(Detailed),
    Enter(&'static Command, bool),
}

/// kRunYargsParserAndExecuteCommands for one level: the program's own
/// (`command` None), or a command's, named on the line or not.
fn run_level(args: &[String], level: &'static Level, command: Option<bool>) -> Result<Step, Unsupported> {
    let mut parsed = parse_args(args, &ParserOpts::of(level, true, false))?;
    let set = |key: &str| parsed.argv.get(key).is_some_and(V::truthy);
    let (mut help, version) = (set("help"), set("version"));
    if let Some(V::Arr(words)) = parsed.argv.get_mut("_") {
        if words.last().is_some_and(|word| word.to_js_string() == "help") {
            words.pop();
            help = true;
        }
    }
    if command.is_none() {
        if let Some(V::Arr(words)) = parsed.argv.get("_") {
            if let Some(word) = words.first().map(V::to_js_string) {
                if let Some(command) = COMMANDS.iter().find(|c| c.name == word) {
                    return Ok(Step::Enter(command, true));
                }
            }
        }
        if !help {
            return COMMANDS.iter().find(|c| c.is_default).map(|c| Step::Enter(c, false)).ok_or(Unsupported);
        }
    }
    if help {
        if chokes(&parsed) {
            return Err(Unsupported);
        }
        return Ok(Step::Done(Outcome::Help(level.page)));
    }
    if version {
        return Ok(Step::Done(Outcome::Version));
    }
    Ok(Step::Parsed(parsed))
}

/// yargs throws while it builds a page: `options.alias[alias]` is a function
/// of Object.prototype.
fn chokes(parsed: &Detailed) -> bool {
    parsed.new_aliases.0.iter().any(|(name, _)| PROTO_KEYS.contains(&name.as_str()))
}

fn run(args: &[String]) -> Result<Outcome, Unsupported> {
    let program = &LEVELS[0];
    let (command, named) = match run_level(args, program, None)? {
        Step::Done(outcome) => return Ok(outcome),
        Step::Enter(command, named) => (command, named),
        Step::Parsed(_) => return Err(Unsupported),
    };
    let level = LEVELS.iter().find(|level| level.name == command.name).ok_or(Unsupported)?;
    let parsed = match run_level(args, level, Some(named))? {
        Step::Done(outcome) => return Ok(outcome),
        Step::Parsed(parsed) => parsed,
        Step::Enter(..) => return Err(Unsupported),
    };
    let page = if named { level.page } else { PAGE_DEFAULT };
    let broken_page = chokes(&parsed);
    let Detailed { mut argv, aliases, new_aliases } = parsed;

    // populatePositionals
    let mut rest: Vec<V> = match argv.get("_") {
        Some(V::Arr(words)) => words.iter().skip(usize::from(named)).cloned().collect(),
        _ => Vec::new(),
    };
    let mut filled: Vec<String> = Vec::new();
    let mut unparsed: Vec<String> = Vec::new();
    for name in command.positionals {
        if !rest.is_empty() {
            filled.push(name.to_string());
            unparsed.push(format!("--{name}"));
            unparsed.push(rest.remove(0).to_js_string());
        }
    }
    // postProcessPositionals: the positionals parsed again as `--name value`,
    // and put over the options of the same name, or beside an array of them.
    if !unparsed.is_empty() {
        let again = parse_args(&unparsed, &ParserOpts::of(level, false, true))?;
        for key in again.argv.keys() {
            if !filled.contains(&key) {
                continue;
            }
            let value = again.argv.get(&key).cloned().ok_or(Unsupported)?;
            let defaulted = level.defaults.iter().any(|(name, _)| *name == key);
            match argv.get(&key).cloned() {
                Some(V::Arr(mut items)) if !defaulted => {
                    match value {
                        V::Arr(more) => items.extend(more),
                        one => items.push(one),
                    }
                    argv.set(&key, V::Arr(items));
                }
                _ => argv.set(&key, value),
            }
        }
    }

    // unknownArguments (.strict())
    let mut unknown: Vec<String> = Vec::new();
    for key in argv.keys() {
        let declared = aliases.get(&key).is_some_and(|others| {
            let new = |name: &str| new_aliases.has(name);
            !new(&key) || others.iter().any(|other| !new(other))
        });
        if !["$0", "--", "_"].contains(&key.as_str()) && !filled.contains(&key) && !declared {
            unknown.push(key);
        }
    }
    unknown.extend(rest.iter().map(V::to_js_string));
    let fail = |message: String| if broken_page { Err(Unsupported) } else { Ok(Outcome::Fail { page, message }) };
    if !unknown.is_empty() {
        let list: Vec<String> = unknown.iter().map(|name| if js::trim(name).is_empty() { format!("\"{name}\"") } else { name.clone() }).collect();
        let what = if unknown.len() == 1 { "Unknown argument" } else { "Unknown arguments" };
        return fail(format!("{what}: {}", list.join(", ")));
    }

    // limitedChoices
    let mut invalid = String::new();
    for key in argv.keys() {
        let Some((_, choices)) = level.choices.iter().find(|(name, _)| *name == key) else { continue };
        let given = match argv.get(&key) {
            Some(V::Arr(items)) => items.clone(),
            Some(value) => vec![value.clone()],
            None => Vec::new(),
        };
        let wrong: Vec<String> =
            given.iter().filter(|value| !matches!(value, V::Undef)).filter(|value| !matches!(value, V::Str(text) if choices.contains(&text.as_str()))).map(stringify).collect();
        if !wrong.is_empty() {
            let choices: Vec<String> = choices.iter().map(|choice| stringify(&V::s(choice))).collect();
            invalid.push_str(&format!("\n  Argument: {key}, Given: {}, Choices: {}", wrong.join(", "), choices.join(", ")));
        }
    }
    if !invalid.is_empty() {
        return fail(format!("Invalid values:{invalid}"));
    }
    Ok(Outcome::Run { command: command.name, argv })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::json::{self, Json};

    fn tagged(value: Option<&V>) -> String {
        match value {
            None => "absent".into(),
            Some(V::Undef) => r#"{"$":"undefined"}"#.into(),
            Some(V::Num(n)) if !n.is_finite() || (*n == 0.0 && n.is_sign_negative()) => format!(r#"{{"$":"{}"}}"#, if *n == 0.0 { "-0".into() } else { js::num_to_string(*n) }),
            Some(V::Obj(_)) => r#"{"$":"object"}"#.into(),
            Some(V::Arr(items)) => format!("[{}]", items.iter().map(|item| tagged(Some(item))).collect::<Vec<_>>().join(",")),
            Some(value) => stringify(value),
        }
    }

    /// Every command line rs/cli.gen.mjs recorded, read again.
    #[test]
    fn as_yargs_does() {
        let text = include_str!("testdata/cli.json");
        let Ok(Json::Arr(lines)) = json::parse_js(text) else { panic!("cli.json") };
        assert!(lines.len() > 5000);
        let page_of = |name: &str| if name == "$0" { PAGE_DEFAULT } else { LEVELS.iter().find(|l| l.name == name).unwrap().page };
        let text_of = |value: &Json| if let Json::Str(text) = value { text.clone() } else { panic!("{value:?}") };
        let (mut wrong, mut given_back) = (Vec::new(), 0);
        for line in &lines {
            let Json::Arr(line) = line else { panic!("{line:?}") };
            let Json::Arr(args) = &line[0] else { panic!("{line:?}") };
            let args: Vec<String> = args.iter().map(text_of).collect();
            let expected = text_of(&line[1]);
            let did = parse(&args);
            let same = match &did {
                Outcome::HandBack => {
                    // Only where yargs crashes, or the name of an option is not ASCII.
                    given_back += 1;
                    expected == "crash" || args.iter().any(|arg| arg.starts_with('-') && !arg.is_ascii())
                }
                Outcome::Help(page) => expected == "help" && *page == page_of(&text_of(&line[2])),
                Outcome::Version => expected == "version",
                Outcome::Fail { page, message } => expected == "fail" && *page == page_of(&text_of(&line[2])) && *message == text_of(&line[3]),
                Outcome::Run { command, argv } => {
                    expected == "run" && *command == text_of(&line[2]) && {
                        let Json::Obj(known) = &line[3] else { panic!("{line:?}") };
                        let level = LEVELS.iter().find(|l| l.name == *command).unwrap();
                        level.keys.iter().filter(|key| !["help", "version"].contains(key)).all(|key| {
                            let recorded = known.iter().find(|(name, _)| name == key).map_or("absent".to_string(), |(_, value)| compact(value));
                            tagged(argv.get(key)) == recorded
                        })
                    }
                }
            };
            if !same {
                wrong.push(format!("{args:?}: recorded {:?}, here {did:?}", &line[1..]));
            }
        }
        assert!(wrong.is_empty(), "{} of {} differ:\n{}", wrong.len(), lines.len(), wrong[..wrong.len().min(12)].join("\n"));
        assert!(given_back * 8 < lines.len(), "{given_back} of {} go back", lines.len());
    }

    /// The recorded value without spaces.
    fn compact(value: &Json) -> String {
        match value {
            Json::Arr(items) => format!("[{}]", items.iter().map(compact).collect::<Vec<_>>().join(",")),
            Json::Obj(members) => format!("{{{}}}", members.iter().map(|(k, v)| format!("{}:{}", stringify(&V::s(k)), compact(v))).collect::<Vec<_>>().join(",")),
            Json::Str(text) => stringify(&V::s(text)),
            Json::Num(text) => js::num_to_string(text.parse().unwrap()),
            Json::Bool(b) => b.to_string(),
            Json::Null => "null".into(),
        }
    }
}
