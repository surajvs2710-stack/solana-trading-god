//! CPython-compatible primitives shared by the data-tools ports:
//! `random.Random` (MT19937 seeded via init_by_array), SHA-256,
//! `json.dumps` formatting, `repr(float)` and `round()` (half-even).
//!
//! Only `serde_json` (preserve_order) is used; SHA-256 and the Mersenne
//! Twister are implemented here so no extra crates are needed.

use serde_json::Value;

// ---------------------------------------------------------------------------
// PyRandom: CPython random.Random with an int seed.
// ---------------------------------------------------------------------------

const N: usize = 624;
const M: usize = 397;
const MATRIX_A: u32 = 0x9908_b0df;
const UPPER_MASK: u32 = 0x8000_0000;
const LOWER_MASK: u32 = 0x7fff_ffff;

pub struct PyRandom {
    mt: [u32; N],
    index: usize,
}

impl PyRandom {
    /// `random.Random(seed)` for a non-negative int seed: CPython splits the
    /// seed into little-endian 32-bit key words (seed 0 => key `[0]`) and
    /// runs MT19937 `init_by_array`.
    pub fn new(seed: u64) -> Self {
        let mut key: Vec<u32> = Vec::new();
        let mut s = seed;
        while s > 0 {
            key.push((s & 0xffff_ffff) as u32);
            s >>= 32;
        }
        if key.is_empty() {
            key.push(0);
        }
        let mut rng = PyRandom {
            mt: [0; N],
            index: N,
        };
        rng.init_by_array(&key);
        rng
    }

    fn init_genrand(&mut self, seed: u32) {
        self.mt[0] = seed;
        for i in 1..N {
            self.mt[i] = 1812433253u32
                .wrapping_mul(self.mt[i - 1] ^ (self.mt[i - 1] >> 30))
                .wrapping_add(i as u32);
        }
        self.index = N;
    }

    fn init_by_array(&mut self, key: &[u32]) {
        self.init_genrand(19650218);
        let mut i = 1usize;
        let mut j = 0usize;
        let mut k = N.max(key.len());
        while k > 0 {
            self.mt[i] = (self.mt[i]
                ^ (self.mt[i - 1] ^ (self.mt[i - 1] >> 30)).wrapping_mul(1664525))
            .wrapping_add(key[j])
            .wrapping_add(j as u32);
            i += 1;
            j += 1;
            if i >= N {
                self.mt[0] = self.mt[N - 1];
                i = 1;
            }
            if j >= key.len() {
                j = 0;
            }
            k -= 1;
        }
        let mut k = N - 1;
        while k > 0 {
            self.mt[i] = (self.mt[i]
                ^ (self.mt[i - 1] ^ (self.mt[i - 1] >> 30)).wrapping_mul(1566083941))
            .wrapping_sub(i as u32);
            i += 1;
            if i >= N {
                self.mt[0] = self.mt[N - 1];
                i = 1;
            }
            k -= 1;
        }
        self.mt[0] = 0x8000_0000;
    }

    fn genrand_uint32(&mut self) -> u32 {
        if self.index >= N {
            for i in 0..N {
                let y = (self.mt[i] & UPPER_MASK) | (self.mt[(i + 1) % N] & LOWER_MASK);
                let mut x = self.mt[(i + M) % N] ^ (y >> 1);
                if y & 1 != 0 {
                    x ^= MATRIX_A;
                }
                self.mt[i] = x;
            }
            self.index = 0;
        }
        let mut y = self.mt[self.index];
        self.index += 1;
        y ^= y >> 11;
        y ^= (y << 7) & 0x9d2c_5680;
        y ^= (y << 15) & 0xefc6_0000;
        y ^= y >> 18;
        y
    }

    /// CPython `getrandbits(k)`. For `k > 64` all words are still drawn (so
    /// the stream stays in sync) but only the low 64 bits are returned.
    pub fn getrandbits(&mut self, k: u32) -> u64 {
        if k == 0 {
            return 0;
        }
        if k <= 32 {
            return (self.genrand_uint32() >> (32 - k)) as u64;
        }
        let words = ((k - 1) / 32 + 1) as usize;
        let mut result: u64 = 0;
        for i in 0..words {
            let mut word = self.genrand_uint32();
            if i == words - 1 {
                let excess = words as u32 * 32 - k;
                if excess > 0 {
                    word >>= excess;
                }
            }
            if i < 2 {
                result |= (word as u64) << (32 * i);
            }
        }
        result
    }

    /// CPython `_randbelow_with_getrandbits`.
    fn randbelow(&mut self, n: u64) -> u64 {
        debug_assert!(n > 0);
        let k = 64 - n.leading_zeros(); // n.bit_length()
        let mut r = self.getrandbits(k);
        while r >= n {
            r = self.getrandbits(k);
        }
        r
    }

    /// CPython `random()`: 53-bit float in [0.0, 1.0).
    pub fn random(&mut self) -> f64 {
        let a = (self.genrand_uint32() >> 5) as f64;
        let b = (self.genrand_uint32() >> 6) as f64;
        (a * 67108864.0 + b) * (1.0 / 9007199254740992.0)
    }

    /// CPython `shuffle`: Fisher-Yates from the end using `_randbelow`.
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        if v.len() < 2 {
            return;
        }
        for i in (1..v.len()).rev() {
            let j = self.randbelow((i + 1) as u64) as usize;
            v.swap(i, j);
        }
    }
}

// ---------------------------------------------------------------------------
// SHA-256 (FIPS 180-4), hex digest.
// ---------------------------------------------------------------------------

const SHA_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

pub fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bit_len = (data.len() as u64).wrapping_mul(8);
    let mut msg = Vec::with_capacity(data.len() + 72);
    msg.extend_from_slice(data);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[4 * i],
                chunk[4 * i + 1],
                chunk[4 * i + 2],
                chunk[4 * i + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    let mut out = String::with_capacity(64);
    for word in h {
        out.push_str(&format!("{word:08x}"));
    }
    out
}

// ---------------------------------------------------------------------------
// Python float repr / round.
// ---------------------------------------------------------------------------

/// Python `repr(float)`: shortest round-trip digits (Rust's `{:e}` also
/// produces shortest digits), reformatted with CPython's rules: scientific
/// notation iff decimal exponent < -4 or >= 16, exponent always signed and
/// at least two digits, fixed notation always carries a `.0` for integers.
pub fn py_float_str(x: f64) -> String {
    if x.is_nan() {
        return "nan".to_string();
    }
    if x.is_infinite() {
        return if x > 0.0 { "inf" } else { "-inf" }.to_string();
    }
    if x == 0.0 {
        return if x.is_sign_negative() { "-0.0" } else { "0.0" }.to_string();
    }
    // Shortest digits via LowerExp: "d.dddde<exp>" or "de<exp>".
    let sci = format!("{:e}", x.abs());
    let (mantissa, exp_str) = sci.split_once('e').expect("LowerExp has exponent");
    let exp: i32 = exp_str.parse().expect("exponent is an integer");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let digits = digits.trim_end_matches('0');
    let digits = if digits.is_empty() { "0" } else { digits };
    let sign = if x < 0.0 { "-" } else { "" };

    if !(-4..16).contains(&exp) {
        // Scientific: d[.ddd]e±XX
        let mut out = String::new();
        out.push_str(sign);
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
        out
    } else if exp >= 0 {
        // Fixed, integer part has exp+1 digits.
        let int_len = (exp + 1) as usize;
        let mut out = String::new();
        out.push_str(sign);
        if digits.len() <= int_len {
            out.push_str(digits);
            for _ in digits.len()..int_len {
                out.push('0');
            }
            out.push_str(".0");
        } else {
            out.push_str(&digits[..int_len]);
            out.push('.');
            out.push_str(&digits[int_len..]);
        }
        out
    } else {
        // Fixed, 0.00ddd with -exp-1 leading zeros after the point.
        let mut out = String::new();
        out.push_str(sign);
        out.push_str("0.");
        for _ in 0..(-exp - 1) {
            out.push('0');
        }
        out.push_str(digits);
        out
    }
}

/// Python `round(x, ndigits)`: round-half-even on the exact binary value.
/// Rust's fixed-precision formatting is also exact and half-even, so format
/// then parse back. Negative ndigits scale by a power of ten first.
pub fn py_round(x: f64, ndigits: i32) -> f64 {
    if !x.is_finite() || x == 0.0 {
        return x;
    }
    if ndigits >= 0 {
        if ndigits > 1100 {
            return x;
        }
        format!("{:.*}", ndigits as usize, x)
            .parse::<f64>()
            .unwrap_or(x)
    } else {
        let k = -ndigits;
        if k > 400 {
            return if x < 0.0 { -0.0 } else { 0.0 };
        }
        let scale = 10f64.powi(k);
        let scaled = x / scale;
        if !scaled.is_finite() {
            return x;
        }
        let r: f64 = format!("{:.0}", scaled).parse().unwrap_or(scaled);
        r * scale
    }
}

// ---------------------------------------------------------------------------
// Python json.dumps.
// ---------------------------------------------------------------------------

fn escape_str(s: &str, ensure_ascii: bool, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c if ensure_ascii && !(' '..='~').contains(&c) => {
                let cp = c as u32;
                if cp <= 0xffff {
                    out.push_str(&format!("\\u{cp:04x}"));
                } else {
                    // UTF-16 surrogate pair, like CPython's encoder.
                    let v = cp - 0x10000;
                    out.push_str(&format!("\\u{:04x}\\u{:04x}", 0xd800 + (v >> 10), 0xdc00 + (v & 0x3ff)));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

fn write_scalar(v: &Value, ensure_ascii: bool, out: &mut String) -> bool {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                out.push_str(&i.to_string());
            } else if let Some(u) = n.as_u64() {
                out.push_str(&u.to_string());
            } else {
                let f = n.as_f64().expect("number is i64, u64 or f64");
                if f.is_nan() {
                    out.push_str("NaN");
                } else if f.is_infinite() {
                    out.push_str(if f > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    out.push_str(&py_float_str(f));
                }
            }
        }
        Value::String(s) => escape_str(s, ensure_ascii, out),
        _ => return false,
    }
    true
}

fn write_compact(v: &Value, ensure_ascii: bool, out: &mut String) {
    if write_scalar(v, ensure_ascii, out) {
        return;
    }
    match v {
        Value::Array(items) => {
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                write_compact(item, ensure_ascii, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                escape_str(k, ensure_ascii, out);
                out.push_str(": ");
                write_compact(val, ensure_ascii, out);
            }
            out.push('}');
        }
        _ => unreachable!(),
    }
}

/// `json.dumps(v)` with defaults: ensure_ascii=true, separators (', ', ': ').
pub fn py_dumps(v: &Value) -> String {
    let mut out = String::new();
    write_compact(v, true, &mut out);
    out
}

/// `json.dumps(v, ensure_ascii=False)`.
pub fn py_dumps_no_ascii(v: &Value) -> String {
    let mut out = String::new();
    write_compact(v, false, &mut out);
    out
}

fn write_indent1(v: &Value, level: usize, out: &mut String) {
    if write_scalar(v, true, out) {
        return;
    }
    let inner = " ".repeat(level + 1);
    let outer = " ".repeat(level);
    match v {
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                out.push_str(&inner);
                write_indent1(item, level + 1, out);
            }
            out.push('\n');
            out.push_str(&outer);
            out.push(']');
        }
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push_str("{\n");
            for (i, (k, val)) in map.iter().enumerate() {
                if i > 0 {
                    out.push_str(",\n");
                }
                out.push_str(&inner);
                escape_str(k, true, out);
                out.push_str(": ");
                write_indent1(val, level + 1, out);
            }
            out.push('\n');
            out.push_str(&outer);
            out.push('}');
        }
        _ => unreachable!(),
    }
}

/// `json.dumps(v, indent=1)`: separators (',', ': '), ensure_ascii=true,
/// one space of indent per level, empty containers as `{}` / `[]`.
pub fn py_dumps_indent1(v: &Value) -> String {
    let mut out = String::new();
    write_indent1(v, 0, &mut out);
    out
}

// ---------------------------------------------------------------------------
// Small helpers shared by the two builders in this slice (not public API).
// ---------------------------------------------------------------------------

/// Expand a leading `~/` (or bare `~`) using $HOME, like os.path.expanduser.
pub(crate) fn expand_user(path: &str) -> String {
    if path == "~" || path.starts_with("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return format!("{home}{}", &path[1..]);
        }
    }
    path.to_string()
}

/// Lexically absolutize `path` (expanduser, join cwd, resolve `.`/`..`)
/// for live-output refusal comparisons; canonicalizes when the file exists
/// so symlinks to the live file are also refused.
pub(crate) fn normalized_abs(path: &str) -> std::path::PathBuf {
    let expanded = expand_user(path);
    let p = std::path::Path::new(&expanded);
    if let Ok(canon) = std::fs::canonicalize(p) {
        return canon;
    }
    let abs = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .unwrap_or_else(|_| std::path::PathBuf::from("/"))
            .join(p)
    };
    let mut out = std::path::PathBuf::new();
    for comp in abs.components() {
        use std::path::Component::*;
        match comp {
            CurDir => {}
            ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Python `Counter` repr: `Counter({'FLAT': 2, 'LONG': 1})`, first-seen order.
pub(crate) fn counter_repr(counts: &[(String, u64)]) -> String {
    if counts.is_empty() {
        return "Counter()".to_string();
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(k, n)| format!("{}: {n}", py_str_repr(k)))
        .collect();
    format!("Counter({{{}}})", parts.join(", "))
}

/// Python `repr(str)` (single quotes unless the string contains one).
pub(crate) fn py_str_repr(s: &str) -> String {
    let quote = if s.contains('\'') && !s.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || (c as u32) == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// Count occurrences preserving first-seen order (Python Counter order).
pub(crate) fn counter_of<'a, I: Iterator<Item = &'a str>>(items: I) -> Vec<(String, u64)> {
    let mut counts: Vec<(String, u64)> = Vec::new();
    for item in items {
        if let Some(entry) = counts.iter_mut().find(|(k, _)| k == item) {
            entry.1 += 1;
        } else {
            counts.push((item.to_string(), 1));
        }
    }
    counts
}
