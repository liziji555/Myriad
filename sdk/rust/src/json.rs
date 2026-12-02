//! Minimal, zero-dependency, safe RFC-8259 JSON parser and encoder for `myriad-plugin-sdk`.

use std::collections::BTreeMap;
use std::fmt::Write as _;

pub type JsonObject = BTreeMap<String, JsonValue>;

const MAX_JSON_DEPTH: usize = 128;

#[derive(Debug, Clone, PartialEq)]
pub enum JsonNumber {
    Int(i64),
    Uint(u64),
    Float(f64),
}

impl JsonNumber {
    pub fn as_i64(&self) -> Option<i64> {
        match *self {
            Self::Int(v) => Some(v),
            Self::Uint(v) => i64::try_from(v).ok(),
            Self::Float(v) if v.is_finite() && v.fract() == 0.0 => {
                if v >= i64::MIN as f64 && v <= i64::MAX as f64 {
                    Some(v as i64)
                } else {
                    None
                }
            }
            Self::Float(_) => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match *self {
            Self::Int(v) if v >= 0 => Some(v as u64),
            Self::Int(_) => None,
            Self::Uint(v) => Some(v),
            Self::Float(v) if v.is_finite() && v >= 0.0 && v.fract() == 0.0 => {
                if v <= u64::MAX as f64 {
                    Some(v as u64)
                } else {
                    None
                }
            }
            Self::Float(_) => None,
        }
    }

    pub fn as_f64(&self) -> f64 {
        match *self {
            Self::Int(v) => v as f64,
            Self::Uint(v) => v as f64,
            Self::Float(v) => v,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum JsonValue {
    #[default]
    Null,
    Bool(bool),
    Number(JsonNumber),
    String(String),
    Array(Vec<JsonValue>),
    Object(JsonObject),
}

impl JsonValue {
    pub fn object() -> Self {
        Self::Object(JsonObject::new())
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match *self {
            Self::Bool(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Number(n) => n.as_i64(),
            _ => None,
        }
    }

    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(n) => n.as_u64(),
            _ => None,
        }
    }

    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(n.as_f64()),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&Vec<JsonValue>> {
        match self {
            Self::Array(arr) => Some(arr),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&JsonObject> {
        match self {
            Self::Object(obj) => Some(obj),
            _ => None,
        }
    }

    pub fn parse(input: &str) -> Result<Self, String> {
        let mut p = Parser {
            input,
            bytes: input.as_bytes(),
            pos: 0,
        };
        let value = p.parse_value(0)?;
        p.skip_ws();
        if p.pos != p.bytes.len() {
            return Err(format!("trailing characters at byte {}", p.pos));
        }
        Ok(value)
    }

    pub fn to_json_string(&self) -> String {
        let mut out = String::with_capacity(128);
        self.write_to(&mut out);
        out
    }

    fn write_to(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(true) => out.push_str("true"),
            Self::Bool(false) => out.push_str("false"),
            Self::Number(JsonNumber::Int(n)) => {
                let _ = write!(out, "{n}");
            }
            Self::Number(JsonNumber::Uint(n)) => {
                let _ = write!(out, "{n}");
            }
            Self::Number(JsonNumber::Float(n)) => {
                if n.is_finite() {
                    let _ = write!(out, "{n}");
                } else {
                    out.push_str("null");
                }
            }
            Self::String(s) => write_escaped_string(s, out),
            Self::Array(arr) => {
                out.push('[');
                for (i, item) in arr.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    item.write_to(out);
                }
                out.push(']');
            }
            Self::Object(map) => {
                out.push('{');
                for (i, (k, v)) in map.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    write_escaped_string(k, out);
                    out.push(':');
                    v.write_to(out);
                }
                out.push('}');
            }
        }
    }
}

fn write_escaped_string(s: &str, out: &mut String) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x08' => out.push_str("\\b"),
            '\x0c' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

struct Parser<'a> {
    input: &'a str,
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn next(&mut self) -> Result<u8, String> {
        let b = self.peek().ok_or_else(|| "unexpected EOF".to_string())?;
        self.pos += 1;
        Ok(b)
    }

    fn expect(&mut self, expected: &[u8]) -> Result<(), String> {
        for &b in expected {
            if self.next()? != b {
                return Err(format!("unexpected token near byte {}", self.pos));
            }
        }
        Ok(())
    }

    fn parse_value(&mut self, depth: usize) -> Result<JsonValue, String> {
        if depth > MAX_JSON_DEPTH {
            return Err("maximum JSON nesting depth exceeded".into());
        }
        self.skip_ws();
        let b = self.peek().ok_or_else(|| "unexpected EOF".to_string())?;
        match b {
            b'n' => {
                self.expect(b"null")?;
                Ok(JsonValue::Null)
            }
            b't' => {
                self.expect(b"true")?;
                Ok(JsonValue::Bool(true))
            }
            b'f' => {
                self.expect(b"false")?;
                Ok(JsonValue::Bool(false))
            }
            b'"' => Ok(JsonValue::String(self.parse_string()?)),
            b'[' => self.parse_array(depth + 1),
            b'{' => self.parse_object(depth + 1),
            b'-' | b'0'..=b'9' => self.parse_number(),
            _ => Err(format!(
                "unexpected character '{}' at byte {}",
                b as char, self.pos
            )),
        }
    }

    fn parse_array(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.next()?;
        let mut items = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.next()?;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value(depth)?);
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b']' => break,
                _ => return Err(format!("expected ',' or ']' at byte {}", self.pos)),
            }
        }
        Ok(JsonValue::Array(items))
    }

    fn parse_object(&mut self, depth: usize) -> Result<JsonValue, String> {
        self.next()?;
        let mut map = JsonObject::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.next()?;
            return Ok(JsonValue::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected string key at byte {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.next()? != b':' {
                return Err(format!("expected ':' at byte {}", self.pos));
            }
            let val = self.parse_value(depth)?;
            map.insert(key, val);
            self.skip_ws();
            match self.next()? {
                b',' => continue,
                b'}' => break,
                _ => return Err(format!("expected ',' or '}}' at byte {}", self.pos)),
            }
        }
        Ok(JsonValue::Object(map))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        if self.next()? != b'"' {
            return Err("expected string opening quote".into());
        }
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            // Fast O(N) scan across unescaped UTF-8 text runs: every delimiter (`"`, `\`, `< 0x20`)
            // is single-byte ASCII, so `run_start` and `self.pos` always sit on valid UTF-8 boundaries.
            let run_start = self.pos;
            while self.pos < self.bytes.len() {
                let b = self.bytes[self.pos];
                if b == b'"' || b == b'\\' || b < 0x20 {
                    break;
                }
                self.pos += 1;
            }
            if self.pos > run_start {
                out.push_str(&self.input[run_start..self.pos]);
            }
            if self.pos >= self.bytes.len() {
                break;
            }
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = self.next()?;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            self.expect(b"\\u")?;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid UTF-16 surrogate pair".into());
                            }
                            let combined =
                                0x10000 + (((code as u32 - 0xD800) << 10) | (low as u32 - 0xDC00));
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| "invalid unicode scalar".to_string())?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(code as u32)
                                .ok_or_else(|| "invalid unicode scalar".to_string())?;
                            out.push(ch);
                        }
                    }
                    _ => return Err("invalid escape sequence".into()),
                }
                continue;
            }
            return Err("unescaped control character in JSON string".into());
        }
        Err("unterminated JSON string".into())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut val = 0u16;
        for _ in 0..4 {
            let b = self.next()?;
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err("invalid hex digit in \\u escape".into()),
            };
            val = (val << 4) | (digit as u16);
        }
        Ok(val)
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        let mut is_float = false;
        let digit_start = self.pos;
        while let Some(b'0'..=b'9') = self.peek() {
            self.pos += 1;
        }
        if self.pos == digit_start {
            return Err("invalid JSON number".into());
        }
        if self.peek() == Some(b'.') {
            is_float = true;
            self.pos += 1;
            let frac_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == frac_start {
                return Err("invalid JSON fraction".into());
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            is_float = true;
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            let exp_start = self.pos;
            while let Some(b'0'..=b'9') = self.peek() {
                self.pos += 1;
            }
            if self.pos == exp_start {
                return Err("invalid JSON exponent".into());
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid UTF-8 in number".to_string())?;
        if is_float {
            let v: f64 = raw.parse().map_err(|_| "invalid float".to_string())?;
            return Ok(JsonValue::Number(JsonNumber::Float(v)));
        }
        if let Ok(i) = raw.parse::<i64>() {
            return Ok(JsonValue::Number(JsonNumber::Int(i)));
        }
        if let Ok(u) = raw.parse::<u64>() {
            return Ok(JsonValue::Number(JsonNumber::Uint(u)));
        }
        let v: f64 = raw.parse().map_err(|_| "invalid number".to_string())?;
        Ok(JsonValue::Number(JsonNumber::Float(v)))
    }
}

pub trait ToJson {
    fn to_json(&self) -> JsonValue;
}

pub trait FromJson: Sized {
    fn from_json(value: &JsonValue) -> Result<Self, String>;
}

impl ToJson for JsonValue {
    fn to_json(&self) -> JsonValue {
        self.clone()
    }
}

impl FromJson for JsonValue {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        Ok(value.clone())
    }
}

impl ToJson for String {
    fn to_json(&self) -> JsonValue {
        JsonValue::String(self.clone())
    }
}

impl FromJson for String {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        value
            .as_str()
            .map(ToString::to_string)
            .ok_or_else(|| "expected string".into())
    }
}

impl ToJson for bool {
    fn to_json(&self) -> JsonValue {
        JsonValue::Bool(*self)
    }
}

impl FromJson for bool {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        value.as_bool().ok_or_else(|| "expected boolean".into())
    }
}

impl ToJson for i32 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Number(JsonNumber::Int(*self as i64))
    }
}

impl FromJson for i32 {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let v = value
            .as_i64()
            .ok_or_else(|| "expected integer".to_string())?;
        i32::try_from(v).map_err(|_| "integer out of i32 range".to_string())
    }
}

impl ToJson for i64 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Number(JsonNumber::Int(*self))
    }
}

impl FromJson for i64 {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        value.as_i64().ok_or_else(|| "expected integer".to_string())
    }
}

impl ToJson for u32 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Number(JsonNumber::Uint(*self as u64))
    }
}

impl FromJson for u32 {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let v = value
            .as_u64()
            .ok_or_else(|| "expected non-negative integer".to_string())?;
        u32::try_from(v).map_err(|_| "integer out of u32 range".to_string())
    }
}

impl ToJson for u64 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Number(JsonNumber::Uint(*self))
    }
}

impl FromJson for u64 {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        value
            .as_u64()
            .ok_or_else(|| "expected non-negative integer".to_string())
    }
}

impl ToJson for f64 {
    fn to_json(&self) -> JsonValue {
        JsonValue::Number(JsonNumber::Float(*self))
    }
}

impl FromJson for f64 {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        value.as_f64().ok_or_else(|| "expected number".to_string())
    }
}

impl From<i64> for JsonValue {
    fn from(v: i64) -> Self {
        Self::Number(JsonNumber::Int(v))
    }
}

impl From<String> for JsonValue {
    fn from(v: String) -> Self {
        Self::String(v)
    }
}

impl From<&str> for JsonValue {
    fn from(v: &str) -> Self {
        Self::String(v.to_string())
    }
}

impl<T: ToJson> ToJson for Vec<T> {
    fn to_json(&self) -> JsonValue {
        JsonValue::Array(self.iter().map(ToJson::to_json).collect())
    }
}

impl<T: FromJson> FromJson for Vec<T> {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let arr = value
            .as_array()
            .ok_or_else(|| "expected array".to_string())?;
        arr.iter().map(FromJson::from_json).collect()
    }
}

impl<T: ToJson> ToJson for BTreeMap<String, T> {
    fn to_json(&self) -> JsonValue {
        let mut out = JsonObject::new();
        for (k, v) in self {
            out.insert(k.clone(), v.to_json());
        }
        JsonValue::Object(out)
    }
}

impl<T: FromJson> FromJson for BTreeMap<String, T> {
    fn from_json(value: &JsonValue) -> Result<Self, String> {
        let obj = value
            .as_object()
            .ok_or_else(|| "expected object".to_string())?;
        let mut out = BTreeMap::new();
        for (k, v) in obj {
            out.insert(k.clone(), FromJson::from_json(v)?);
        }
        Ok(out)
    }
}
