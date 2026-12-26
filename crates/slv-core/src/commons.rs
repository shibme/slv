//! File/dir helpers, base32, zlib compression, JSON/YAML serialization, HTTP helpers.
//!
//! Persisted formats and wire compatibility are kept stable across SLV
//! versions.

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::cmp::Ordering;
use std::fs;
use std::io::{Read, Write};
use std::path::Path;

pub const SLV_YAML_NOTICE: &str =
    "# This file is managed by SLV. Please avoid editing this file manually.\n";

const BASE32_ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

/// `os.Stat(path)`: exists and is not a directory.
pub fn file_exists(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).map(|m| !m.is_dir()).unwrap_or(false)
}

/// `os.Stat(path)`: exists and is a directory.
pub fn dir_exists(path: impl AsRef<Path>) -> bool {
    fs::metadata(path).map(|m| m.is_dir()).unwrap_or(false)
}

/// Base32 RFC4648 uppercase without padding (Go `base32.StdEncoding.WithPadding(NoPadding)`).
pub fn encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(5) * 8);
    let mut buffer: u32 = 0;
    let mut bits = 0u8;
    for &byte in data {
        buffer = (buffer << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((buffer >> bits) & 0x1f) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((buffer << (5 - bits)) & 0x1f) as usize] as char);
    }
    out
}

/// Decoding matching Go's uppercase no-padding base32 decoder.
///
/// Go processes input in 8-character quanta and ignores incomplete trailing
/// quanta of length 1, 3 or 6 instead of rejecting them, and it discards
/// non-zero trailing bits instead of reporting an error. Newlines are ignored.
pub fn decode(encoded: &str) -> Result<Vec<u8>, String> {
    let bytes: Vec<u8> = encoded
        .bytes()
        .filter(|&ch| ch != b'\r' && ch != b'\n')
        .collect();
    let mut out = Vec::with_capacity(bytes.len() * 5 / 8);
    let mut pos = 0usize;
    while pos < bytes.len() {
        let quantum_len = (bytes.len() - pos).min(8);
        let mut dbuf = [0u8; 8];
        for j in 0..quantum_len {
            let ch = bytes[pos + j];
            let value = match ch {
                b'A'..=b'Z' => ch - b'A',
                b'2'..=b'7' => ch - b'2' + 26,
                _ => return Err(format!("illegal base32 data at input byte {}", pos + j)),
            };
            dbuf[j] = value;
        }
        match quantum_len {
            8 => {
                out.push(dbuf[0] << 3 | dbuf[1] >> 2);
                out.push(dbuf[1] << 6 | dbuf[2] << 1 | dbuf[3] >> 4);
                out.push(dbuf[3] << 4 | dbuf[4] >> 1);
                out.push(dbuf[4] << 7 | dbuf[5] << 2 | dbuf[6] >> 3);
                out.push(dbuf[6] << 5 | dbuf[7]);
            }
            7 => {
                out.push(dbuf[0] << 3 | dbuf[1] >> 2);
                out.push(dbuf[1] << 6 | dbuf[2] << 1 | dbuf[3] >> 4);
                out.push(dbuf[3] << 4 | dbuf[4] >> 1);
                out.push(dbuf[4] << 7 | dbuf[5] << 2 | dbuf[6] >> 3);
            }
            5 => {
                out.push(dbuf[0] << 3 | dbuf[1] >> 2);
                out.push(dbuf[1] << 6 | dbuf[2] << 1 | dbuf[3] >> 4);
                out.push(dbuf[3] << 4 | dbuf[4] >> 1);
            }
            4 => {
                out.push(dbuf[0] << 3 | dbuf[1] >> 2);
                out.push(dbuf[1] << 6 | dbuf[2] << 1 | dbuf[3] >> 4);
            }
            2 => {
                out.push(dbuf[0] << 3 | dbuf[1] >> 2);
            }
            _ => {}
        }
        pos += quantum_len;
    }
    Ok(out)
}

fn z_compress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(data).map_err(|e| e.to_string())?;
    encoder.finish().map_err(|e| e.to_string())
}

fn z_decompress(data: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = ZlibDecoder::new(data);
    let mut out = Vec::new();
    decoder.read_to_end(&mut out).map_err(|e| e.to_string())?;
    Ok(out)
}

/// Prepend a marker byte: 0 = raw, 1 = zlib (only when smaller), matching Go `Compress`.
pub fn compress(data: &[u8]) -> Result<Vec<u8>, String> {
    let compressed = z_compress(data)?;
    if data.len() <= compressed.len() {
        let mut out = Vec::with_capacity(data.len() + 1);
        out.push(0);
        out.extend_from_slice(data);
        Ok(out)
    } else {
        let mut out = Vec::with_capacity(compressed.len() + 1);
        out.push(1);
        out.extend_from_slice(&compressed);
        Ok(out)
    }
}

/// Inverse of `compress`.
pub fn decompress(compressed: &[u8]) -> Result<Vec<u8>, String> {
    let (marker, payload) = compressed
        .split_first()
        .ok_or_else(|| "empty compressed data".to_string())?;
    if *marker == 1 {
        z_decompress(payload)
    } else {
        Ok(payload.to_vec())
    }
}

/// `json.Marshal` compatible output for wire formats (HTML escaping and U+2028/U+2029).
pub fn go_json_marshal_string<T: serde::Serialize>(value: &T) -> Result<String, String> {
    let json = serde_json::to_string(value).map_err(|e| e.to_string())?;
    Ok(go_escape_json_strings(&json))
}

pub fn go_json_marshal<T: serde::Serialize>(value: &T) -> Result<Vec<u8>, String> {
    Ok(go_json_marshal_string(value)?.into_bytes())
}

/// `json.MarshalIndent(value, "", "  ")` compatible output.
pub fn go_json_marshal_pretty<T: serde::Serialize>(value: &T) -> Result<String, String> {
    let json = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    Ok(go_escape_json_strings(&json))
}

fn go_escape_json_strings(json: &str) -> String {
    let mut out = String::with_capacity(json.len());
    let mut in_string = false;
    let mut escaped = false;
    for ch in json.chars() {
        if !in_string {
            if ch == '"' {
                in_string = true;
            }
            out.push(ch);
            continue;
        }
        if escaped {
            escaped = false;
            out.push(ch);
            continue;
        }
        match ch {
            '\\' => {
                escaped = true;
                out.push(ch);
            }
            '"' => {
                in_string = false;
                out.push(ch);
            }
            '<' => out.push_str("\\u003c"),
            '>' => out.push_str("\\u003e"),
            '&' => out.push_str("\\u0026"),
            '\u{2028}' => out.push_str("\\u2028"),
            '\u{2029}' => out.push_str("\\u2029"),
            other => out.push(other),
        }
    }
    out
}

/// JSON -> zlib -> base32, matching `commons.Serialize`.
pub fn serialize<T: serde::Serialize>(value: &T) -> Result<String, String> {
    let serialized = go_json_marshal(value)?;
    let compressed = compress(&serialized)?;
    Ok(encode(&compressed))
}

/// Inverse of `serialize`.
pub fn deserialize<T: DeserializeOwned>(serialized: &str) -> Result<T, String> {
    let decoded = decode(serialized)?;
    let decompressed = decompress(&decoded)?;
    serde_json::from_slice(&decompressed).map_err(|e| e.to_string())
}

/// HTTP GET returning body bytes; 200 and 404 are allowed (404 yields empty bytes).
pub fn get_url_contents(url: &str, headers: &[(String, String)]) -> Result<Vec<u8>, String> {
    let client = reqwest::blocking::Client::new();
    let mut request = client
        .get(url)
        .build()
        .map_err(|e| format!("failed to create request: {e}"))?;
    for (key, value) in headers {
        request.headers_mut().insert(
            reqwest::header::HeaderName::from_bytes(key.as_bytes())
                .map_err(|e| format!("failed to create request: {e}"))?,
            reqwest::header::HeaderValue::from_str(value)
                .map_err(|e| format!("failed to create request: {e}"))?,
        );
    }
    let response = client
        .execute(request)
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    if status != reqwest::StatusCode::OK && status != reqwest::StatusCode::NOT_FOUND {
        return Err(format!("unexpected status code: {}", status.as_u16()));
    }
    let bytes = response
        .bytes()
        .map_err(|e| format!("failed to read response body: {e}"))?;
    if status == reqwest::StatusCode::NOT_FOUND {
        return Ok(Vec::new());
    }
    Ok(bytes.to_vec())
}

/// Convert a YAML value to Go's JSON-like generic model (`string`, bool, number, map, slice, null).
pub fn parse_yaml_value(bytes: &[u8]) -> Result<Value, String> {
    let yaml: serde_yaml::Value = serde_yaml::from_slice(bytes).map_err(|e| e.to_string())?;
    yaml_to_json(yaml)
}

fn yaml_to_json(value: serde_yaml::Value) -> Result<Value, String> {
    Ok(match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(b),
        serde_yaml::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Value::Number(i.into())
            } else if let Some(u) = n.as_u64() {
                Value::Number(u.into())
            } else if let Some(f) = n.as_f64() {
                serde_json::Number::from_f64(f)
                    .map(Value::Number)
                    .ok_or_else(|| "invalid YAML number".to_string())?
            } else {
                return Err("invalid YAML number".to_string());
            }
        }
        serde_yaml::Value::String(s) => Value::String(s),
        serde_yaml::Value::Sequence(items) => Value::Array(
            items
                .into_iter()
                .map(yaml_to_json)
                .collect::<Result<Vec<_>, _>>()?,
        ),
        serde_yaml::Value::Mapping(map) => {
            let mut out = serde_json::Map::new();
            for (key, val) in map {
                let key_string = match key {
                    serde_yaml::Value::String(s) => s,
                    serde_yaml::Value::Number(n) => n.to_string(),
                    serde_yaml::Value::Bool(b) => b.to_string(),
                    other => format!("{other:?}"),
                };
                out.insert(key_string, yaml_to_json(val)?);
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(tagged.value)?,
    })
}

/// Read a YAML file into a generic JSON-like value.
pub fn read_yaml_value(path: impl AsRef<Path>) -> Result<Value, String> {
    let bytes = fs::read(path).map_err(|e| e.to_string())?;
    parse_yaml_value(&bytes)
}

/// Write a YAML file with the SLV managed-file notice, matching Go `WriteToYAML`.
pub fn write_to_yaml(path: impl AsRef<Path>, value: &Value) -> Result<(), String> {
    let mut bytes = Vec::with_capacity(256);
    bytes.extend_from_slice(SLV_YAML_NOTICE.as_bytes());
    bytes.extend_from_slice(marshal_yaml_value(value)?.as_bytes());
    fs::write(path, bytes).map_err(|e| e.to_string())
}

/// Read and deserialize a YAML file into `T` (via JSON-model conversion).
pub fn read_from_yaml<T: DeserializeOwned>(path: impl AsRef<Path>) -> Result<T, String> {
    let value = read_yaml_value(path)?;
    serde_json::from_value(value).map_err(|e| e.to_string())
}

/// Serialize a JSON-like value to YAML with formatting compatible with Go `yaml.v3`.
pub fn marshal_yaml_value(value: &Value) -> Result<String, String> {
    let mut out = String::new();
    emit_yaml_value(value, 0, &mut out)?;
    if !out.ends_with('\n') {
        out.push('\n');
    }
    Ok(out)
}

fn indent(out: &mut String, spaces: usize) {
    for _ in 0..spaces {
        out.push(' ');
    }
}

fn emit_yaml_value(value: &Value, indent_spaces: usize, out: &mut String) -> Result<(), String> {
    match value {
        Value::Object(map) => {
            if map.is_empty() {
                out.push_str("{}\n");
                return Ok(());
            }
            emit_yaml_map(map, indent_spaces, out)
        }
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]\n");
                return Ok(());
            }
            emit_yaml_seq(items, indent_spaces, out)
        }
        scalar => {
            out.push_str(&format_yaml_scalar(scalar));
            out.push('\n');
            Ok(())
        }
    }
}

/// Longest key, in bytes, that yaml.v3 writes as `key:`. Longer keys need the explicit
/// `? key` form, because YAML parsers reject `key:` when the key is over 1024 characters.
const MAX_SIMPLE_KEY_LEN: usize = 128;

/// Writes map entries at `indent_spaces`. The caller has already indented the first one.
fn emit_yaml_map(
    map: &serde_json::Map<String, Value>,
    indent_spaces: usize,
    out: &mut String,
) -> Result<(), String> {
    let nested_indent = (indent_spaces / 4 + 1) * 4;
    let mut keys: Vec<&String> = map.keys().collect();
    keys.sort_by(|a, b| natural_cmp(a, b));
    for (idx, key) in keys.into_iter().enumerate() {
        if idx > 0 {
            indent(out, indent_spaces);
        }
        let explicit = key.len() > MAX_SIMPLE_KEY_LEN || key.contains(['\n', '\r']);
        if explicit {
            out.push_str("? ");
        }
        out.push_str(&format_yaml_string(key));
        if explicit {
            out.push('\n');
            indent(out, indent_spaces);
        }
        out.push(':');
        let column = explicit.then_some(indent_spaces + 1);
        emit_yaml_nested(&map[key], nested_indent, column, out)?;
    }
    Ok(())
}

/// Writes list items at `indent_spaces`. The caller has already indented the first one.
fn emit_yaml_seq(items: &[Value], indent_spaces: usize, out: &mut String) -> Result<(), String> {
    for (idx, item) in items.iter().enumerate() {
        if idx > 0 {
            indent(out, indent_spaces);
        }
        out.push('-');
        emit_yaml_nested(item, indent_spaces + 2, Some(indent_spaces + 1), out)?;
    }
    Ok(())
}

/// Writes the value after a `:` or `-`. Maps and lists start at `indent_spaces`: on the same
/// line when `column` gives the current position (after `-` or an explicit key), else on the next.
fn emit_yaml_nested(
    value: &Value,
    indent_spaces: usize,
    column: Option<usize>,
    out: &mut String,
) -> Result<(), String> {
    let has_entries = match value {
        Value::Object(map) => !map.is_empty(),
        Value::Array(items) => !items.is_empty(),
        _ => false,
    };
    match column {
        _ if !has_entries => out.push(' '),
        Some(column) => indent(out, indent_spaces - column),
        None => {
            out.push('\n');
            indent(out, indent_spaces);
        }
    }
    emit_yaml_value(value, indent_spaces, out)
}

fn format_yaml_scalar(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => format_yaml_string(s),
        Value::Array(_) => "[]".to_string(),
        Value::Object(_) => "{}".to_string(),
    }
}

fn format_yaml_string(s: &str) -> String {
    if s.is_empty() {
        return "\"\"".to_string();
    }
    if s.contains('\n') || s.chars().any(|c| c.is_control() && c != '\t') {
        return double_quote(s);
    }
    if resolves_non_string(s) {
        return double_quote(s);
    }
    if plain_allowed(s) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "''"))
    }
}

fn double_quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn plain_allowed(s: &str) -> bool {
    let trimmed = s.trim();
    if trimmed.len() != s.len() || trimmed.is_empty() {
        return false;
    }
    if s == "---" || s == "..." {
        return false;
    }
    if s.chars().any(|c| c == '\t' || c.is_control()) {
        return false;
    }
    let first = s.chars().next().unwrap();
    if "-?:,[]{}#&*!|>'\"%@`".contains(first) {
        return false;
    }
    if s.contains(": ") || s.contains(" #") || s.ends_with(':') {
        return false;
    }
    true
}

/// Approximation of yaml.v3 `resolve("", s)` returning a non-string tag.
fn resolves_non_string(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    if matches!(
        lower.as_str(),
        "~" | "null"
            | "true"
            | "false"
            | "yes"
            | "no"
            | "on"
            | "off"
            | "y"
            | "n"
            | ".inf"
            | "-.inf"
            | "+.inf"
            | ".nan"
    ) {
        return true;
    }
    // ints (decimal, hex, octal, binary) and floats
    let num = s.strip_prefix(['+', '-']).unwrap_or(s);
    if !num.is_empty() {
        if num.chars().all(|c| c.is_ascii_digit() || c == '_') {
            return true;
        }
        if let Some(hex) = num.strip_prefix("0x")
            && !hex.is_empty()
            && hex.chars().all(|c| c.is_ascii_hexdigit() || c == '_')
        {
            return true;
        }
        if let Some(bin) = num.strip_prefix("0b")
            && !bin.is_empty()
            && bin.chars().all(|c| matches!(c, '0' | '1' | '_'))
        {
            return true;
        }
        if let Some(oct) = num.strip_prefix("0o")
            && !oct.is_empty()
            && oct.chars().all(|c| matches!(c, '0'..='7' | '_'))
        {
            return true;
        }
        // decimal float incl. exponent
        if num.matches('.').count() <= 1
            && num
                .chars()
                .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
            && num.chars().any(|c| c.is_ascii_digit())
        {
            return true;
        }
        if let Some((mantissa, exp)) = num.split_once(['e', 'E']) {
            let exp = exp.strip_prefix(['+', '-']).unwrap_or(exp);
            if !mantissa.is_empty()
                && !exp.is_empty()
                && exp.chars().all(|c| c.is_ascii_digit())
                && mantissa
                    .chars()
                    .all(|c| c.is_ascii_digit() || c == '.' || c == '_')
            {
                return true;
            }
        }
        // base60 float
        if num.contains(':')
            && num
                .split(':')
                .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_digit()))
        {
            return true;
        }
    }
    // RFC3339-ish timestamps (yaml.v3 resolves date/time strings to timestamp)
    let bytes = s.as_bytes();
    bytes.len() >= 10
        && bytes[..4].iter().all(u8::is_ascii_digit)
        && bytes[4] == b'-'
        && bytes[5..7].iter().all(u8::is_ascii_digit)
        && bytes[7] == b'-'
        && bytes[8..10].iter().all(u8::is_ascii_digit)
}

/// yaml.v3 `keyList.Less` natural ordering for string keys. It must never contradict itself:
/// Rust's sort may panic if it does.
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let ar: Vec<char> = a.chars().collect();
    let br: Vec<char> = b.chars().collect();
    let push_digit = |number: i64, digit: char| {
        let digit = i64::from(digit.to_digit(10).unwrap_or(0));
        number.saturating_mul(10).saturating_add(digit)
    };
    let mut digits = false;
    let mut i = 0;
    while i < ar.len() && i < br.len() {
        if ar[i] == br[i] {
            digits = ar[i].is_ascii_digit();
            i += 1;
            continue;
        }
        let al = ar[i].is_alphabetic();
        let bl = br[i].is_alphabetic();
        if al && bl {
            return ar[i].cmp(&br[i]);
        }
        if al || bl {
            // After digits a letter sorts first ("a1b" < "a12"), elsewhere last ("a_b" < "ab").
            return if digits { bl.cmp(&al) } else { al.cmp(&bl) };
        }
        let mut ai = i;
        let mut bi = i;
        let mut an: i64 = 0;
        let mut bn: i64 = 0;
        if ar[i] == '0' || br[i] == '0' {
            let mut j = i;
            while j > 0 && ar[j - 1].is_ascii_digit() {
                j -= 1;
                if ar[j] != '0' {
                    an = 1;
                    bn = 1;
                    break;
                }
            }
        }
        while ai < ar.len() && ar[ai].is_ascii_digit() {
            an = push_digit(an, ar[ai]);
            ai += 1;
        }
        while bi < br.len() && br[bi].is_ascii_digit() {
            bn = push_digit(bn, br[bi]);
            bi += 1;
        }
        if an != bn {
            return an.cmp(&bn);
        }
        if ai != bi {
            return ai.cmp(&bi);
        }
        return ar[i].cmp(&br[i]);
    }
    ar.len().cmp(&br.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base32_round_trip() {
        for data in [&b""[..], b"f", b"fo", b"foo", b"foob", b"fooba", b"foobar"] {
            let encoded = encode(data);
            assert_eq!(decode(&encoded).unwrap(), data);
        }
        assert_eq!(encode(b"foobar"), "MZXW6YTBOI");
        assert!(decode("mzxw6ytboi").is_err());
    }

    #[test]
    fn compression_round_trip() {
        let data = b"hello hello hello hello hello".repeat(10);
        assert_eq!(decompress(&compress(&data).unwrap()).unwrap(), data);
        let small = b"x";
        let compressed = compress(small).unwrap();
        assert_eq!(compressed[0], 0);
        assert_eq!(decompress(&compressed).unwrap(), small);
    }

    #[test]
    fn natural_sort_matches_yaml_v3_examples() {
        // The strings from yaml.v3's own TestSortedOutput, in order.
        let sorted = [
            "", ".1", ".2", ".a", "1", "2", "a!10", "a/0001", "a/002", "a/3", "a/10", "a/11",
            "a/0012", "a/100", "a~10", "ab/1", "b/1", "b/01", "b/2", "b/02", "b/3", "b/03", "b1",
            "b01", "b3", "c2.10", "c10.2", "d1", "d7", "d7abc", "d12", "d12a", "e2b", "e4b",
            "e21a",
        ];
        let mut keys: Vec<&str> = sorted.iter().rev().copied().collect();
        keys.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(keys, sorted);
    }

    #[test]
    fn natural_sort_never_contradicts_itself() {
        let mut seed = 0x9e3779b97f4a7c15u64;
        let mut random_key = |parts: &[&str]| -> String {
            (0..5)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 7;
                    seed ^= seed << 17;
                    parts[seed as usize % parts.len()]
                })
                .collect()
        };
        for parts in [
            &["A", "B", "_", "0", "1", "2"][..],
            &[
                "a",
                "-",
                "0",
                "7",
                "\u{2167}",
                "\u{bd}",
                "\u{663}",
                "9999999999",
            ][..],
        ] {
            let mut keys: Vec<String> = (0..400).map(|_| random_key(parts)).collect();
            keys.sort_by(|a, b| natural_cmp(a, b));
            for (idx, a) in keys.iter().enumerate() {
                for b in &keys[idx..] {
                    assert!(natural_cmp(a, b).is_le(), "{a} should not sort after {b}");
                    assert!(natural_cmp(b, a).is_ge(), "{b} should not sort before {a}");
                }
            }
        }
    }

    #[test]
    fn yaml_emitter_quotes_like_go_fixtures() {
        let value = serde_json::json!({
            "metadata": {
                "annotations": {"slv.sh/version": "v777.77.77"},
                "creationTimestamp": "2026-12-17T17:42:25Z",
                "name": "ecc-vault"
            },
            "app": {
                "name": "{{SLV.app.app__app__name}}",
                "nested": ["list-secret", 42]
            }
        });
        let yaml = marshal_yaml_value(&value).unwrap();
        assert!(yaml.contains("creationTimestamp: \"2026-12-17T17:42:25Z\"\n"));
        assert!(!yaml.contains("        - '{{SLV.app.app__app__name}}'\n"));
        assert!(yaml.contains("    name: '{{SLV.app.app__app__name}}'\n"));
    }

    /// The expected text is what Go `yaml.v3` writes for the same value. `SHORT` and `LONG`
    /// stand for keys of 128 and 129 bytes, either side of its limit for `key:` lines.
    #[test]
    fn yaml_emitter_lays_out_nested_values_like_go() {
        let expand = |text: &str| {
            text.replace("SHORT", &"s".repeat(128))
                .replace("LONG", &"l".repeat(129))
        };
        for (value, expected) in [
            (r#"{"SHORT": "v", "LONG": "v"}"#, "? LONG\n: v\nSHORT: v\n"),
            (r#"{"LONG": {}}"#, "? LONG\n: {}\n"),
            (r#"{"LONG": ["a", "b"]}"#, "? LONG\n:   - a\n    - b\n"),
            (
                r#"{"LONG": {"a": {"b": 1}, "c": [2]}}"#,
                "? LONG\n:   a:\n        b: 1\n    c:\n        - 2\n",
            ),
            (
                r#"{"LONG": {"LONG": {"a": 1}}}"#,
                "? LONG\n:   ? LONG\n    :   a: 1\n",
            ),
            (
                r#"{"LONG": [{"a": 1, "b": 2}, {"a": 3}]}"#,
                "? LONG\n:   - a: 1\n      b: 2\n    - a: 3\n",
            ),
            (
                r#"{"a": [{"LONG": 1, "z": 2}, {"LONG": {"b": 3}}, {"LONG": [4]}]}"#,
                "a:\n    - ? LONG\n      : 1\n      z: 2\n    - ? LONG\n      : b: 3\n    - ? LONG\n      : - 4\n",
            ),
            (r#"{"{{LONG}}": 1}"#, "? '{{LONG}}'\n: 1\n"),
            (
                r#"{"a": [{"b": 1, "c": [2], "d": {"e": {"f": 3}}}, {"g": 4}]}"#,
                "a:\n    - b: 1\n      c:\n        - 2\n      d:\n        e:\n            f: 3\n    - g: 4\n",
            ),
            (
                r#"{"a": [["b", "c"], ["d", ["e"]], [{"f": 1, "g": 2}]]}"#,
                "a:\n    - - b\n      - c\n    - - d\n      - - e\n    - - f: 1\n        g: 2\n",
            ),
            (
                r#"[{"a": 1, "b": {"c": 2}}, "d", ["e"], {}, [], null]"#,
                "- a: 1\n  b:\n    c: 2\n- d\n- - e\n- {}\n- []\n- null\n",
            ),
        ] {
            let value: Value = serde_json::from_str(&expand(value)).unwrap();
            assert_eq!(marshal_yaml_value(&value).unwrap(), expand(expected));
        }
    }

    /// YAML parsers reject `key:` when the key is over 1024 characters.
    #[test]
    fn yaml_with_long_or_multiline_keys_reads_back() {
        let long_keys = [128, 129, 1024, 1025, 2579].map(|len| "k".repeat(len));
        let multiline_key = "line one\nline two".to_string();
        for key in long_keys.into_iter().chain([multiline_key]) {
            for value in [
                serde_json::json!("v"),
                serde_json::json!(null),
                serde_json::json!(["a", ["b"]]),
                serde_json::json!({"a": {"b": 1}}),
                serde_json::json!([{"a": 1, "b": [2]}]),
            ] {
                let document = serde_json::json!({
                    "list": [{ key.as_str(): value }, { "a": 1, key.as_str(): value }],
                    "map": { "a": 1, key.as_str(): value, "z": 2 },
                });
                let yaml = marshal_yaml_value(&document).unwrap();
                let read_back = parse_yaml_value(yaml.as_bytes());
                assert_eq!(read_back.as_ref(), Ok(&document), "{yaml}");
            }
        }
    }

    #[test]
    fn http_get_handles_status_headers_and_not_found() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::thread;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let responses = [(200, "body-ok"), (404, "missing"), (500, "boom")];
            let mut requests = Vec::new();
            for (status, body) in responses {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap();
                requests.push(String::from_utf8_lossy(&buf[..n]).into_owned());
                let head = format!(
                    "HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                stream.write_all(head.as_bytes()).unwrap();
                stream.write_all(body.as_bytes()).unwrap();
            }
            requests
        });
        let base = format!("http://{addr}");
        let headers = vec![
            ("User-Agent".to_string(), "SLV-test".to_string()),
            ("X-Test".to_string(), "value".to_string()),
        ];
        assert_eq!(
            get_url_contents(&format!("{base}/ok"), &headers).unwrap(),
            b"body-ok"
        );
        assert!(
            get_url_contents(&format!("{base}/missing"), &headers)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            get_url_contents(&format!("{base}/error"), &headers).unwrap_err(),
            "unexpected status code: 500"
        );
        assert!(get_url_contents("not-a-url", &headers).is_err());
        assert!(
            get_url_contents(
                &format!("{base}/ok"),
                &[("bad header".to_string(), "v".to_string())]
            )
            .is_err()
        );
        let requests = handle.join().unwrap();
        let request = requests[0].to_ascii_lowercase();
        assert!(request.contains("user-agent: slv-test"), "{request}");
        assert!(request.contains("x-test: value"), "{request}");
        assert!(request.starts_with("get /ok http/1.1"), "{request}");
    }
    #[test]
    fn go_json_pretty_matches_html_escaping() {
        let value = serde_json::json!({"secret": "Go->Rust<&>"});
        let json = go_json_marshal_pretty(&value).unwrap();
        assert_eq!(
            json,
            "{\n  \"secret\": \"Go-\\u003eRust\\u003c\\u0026\\u003e\"\n}"
        );
        let compact = go_json_marshal_string(&value).unwrap();
        assert_eq!(
            compact,
            "{\"secret\":\"Go-\\u003eRust\\u003c\\u0026\\u003e\"}"
        );
    }
}
