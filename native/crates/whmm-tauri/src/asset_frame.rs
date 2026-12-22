//! The binary framing of the painter commands, the same in both directions (`src/assetHostJsValue.ts` is the other end):
//! `[u32 LE header length][header JSON][attachment bytes, concatenated]`. The header of a request is
//! `{"args":{...},"buffers":[length, ...]}`, of a response `{"result":{...},"buffers":[length, ...]}`; inside `args`
//! and `result` a `{"$buffer":i}` names the i-th attachment. A request is checked completely before anything is copied.
use serde::Deserialize;
use serde_json::{value::RawValue, Map, Value};

const MAX_HEADER_BYTES: usize = 64 * 1024 * 1024;
const MAX_BUFFERS: usize = 1_000_000;

#[derive(Deserialize)]
struct RequestHeader<'a> {
    #[serde(borrow)]
    args: &'a RawValue,
    buffers: Vec<u64>,
}

fn bad(reason: &str) -> String {
    format!("Invalid binary request: {reason}")
}

/// The arguments object and the attachments of a request frame.
pub type Request = (Map<String, Value>, Vec<Vec<u8>>);

pub fn split_request(bytes: &[u8]) -> Result<Request, String> {
    let (prefix, rest) = bytes.split_first_chunk::<4>().ok_or_else(|| bad("no header length"))?;
    let header_len = u32::from_le_bytes(*prefix) as usize;
    if header_len > MAX_HEADER_BYTES || header_len > rest.len() {
        return Err(bad("header length out of range"));
    }
    let (header, mut payload) = rest.split_at(header_len);
    let header: RequestHeader = serde_json::from_slice(header).map_err(|error| bad(&error.to_string()))?;
    if header.buffers.len() > MAX_BUFFERS {
        return Err(bad("too many attachments"));
    }
    let mut left = payload.len() as u64;
    for length in &header.buffers {
        left = left.checked_sub(*length).ok_or_else(|| bad("attachment length out of range"))?;
    }
    if left != 0 {
        return Err(bad("unclaimed bytes after the last attachment"));
    }
    let args: Value = serde_json::from_str(header.args.get()).map_err(|error| bad(&error.to_string()))?;
    let Value::Object(args) = args else { return Err(bad("args is not an object")) };
    let mut used = vec![false; header.buffers.len()];
    for value in args.values() {
        check_references(value, &mut used)?;
    }
    let buffers = header
        .buffers
        .iter()
        .map(|length| {
            // Checked above: every length fits in what is left of the payload.
            let (buffer, tail) = payload.split_at(*length as usize);
            payload = tail;
            buffer.to_vec()
        })
        .collect();
    Ok((args, buffers))
}

/// Every `{"$buffer":i}` names an attachment, each at most once (as the encoder writes them), so the sanitizers cannot
/// be made to copy one attachment many times. `{"$object":{...}}` escapes a plain object, as in `js.rs`.
fn check_references(value: &Value, used: &mut [bool]) -> Result<(), String> {
    match value {
        Value::Array(items) => items.iter().try_for_each(|item| check_references(item, used)),
        Value::Object(map) => {
            if map.len() == 1 {
                if let Some(index) = map.get("$buffer").and_then(Value::as_u64) {
                    let slot = usize::try_from(index).ok().and_then(|index| used.get_mut(index));
                    let slot = slot.ok_or_else(|| bad("reference to a missing attachment"))?;
                    if std::mem::replace(slot, true) {
                        return Err(bad("attachment referenced twice"));
                    }
                    return Ok(());
                }
                if let Some(Value::Object(inner)) = map.get("$object") {
                    return inner.values().try_for_each(|item| check_references(item, used));
                }
            }
            map.values().try_for_each(|item| check_references(item, used))
        }
        _ => Ok(()),
    }
}

/// A response frame. Each attachment is freed as soon as it is copied.
pub fn join_response(result_json: &str, buffers: Vec<Vec<u8>>) -> Result<Vec<u8>, String> {
    let lengths = buffers.iter().map(|buffer| buffer.len().to_string()).collect::<Vec<_>>().join(",");
    let header = format!("{{\"buffers\":[{lengths}],\"result\":{result_json}}}");
    let header_len = u32::try_from(header.len()).map_err(|_| "The result is too large".to_owned())?;
    let total = 4 + header.len() + buffers.iter().map(Vec::len).sum::<usize>();
    let mut frame = Vec::with_capacity(total);
    frame.extend_from_slice(&header_len.to_le_bytes());
    frame.extend_from_slice(header.as_bytes());
    for buffer in buffers {
        frame.extend_from_slice(&buffer);
    }
    Ok(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(header: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = (header.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn a_request_splits_into_arguments_and_attachments() {
        let header = r#"{"args":{"a":[{"$buffer":1},{"$buffer":0}],"o":{"$object":{"$buffer":9}},"e":{"$buffer":2}},"buffers":[2,3,0]}"#;
        let (args, buffers) = split_request(&frame(header, b"abcde")).unwrap();
        assert_eq!(buffers, [b"ab".to_vec(), b"cde".to_vec(), Vec::new()]);
        assert_eq!(args["o"], serde_json::json!({"$object": {"$buffer": 9}}));
    }

    #[test]
    fn a_malformed_frame_is_an_error() {
        let huge = u64::MAX;
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("header length", Vec::new()),
            ("header length", vec![1, 0, 0]),
            ("header length out of range", vec![255, 255, 255, 255, b'{']),
            ("header length out of range", vec![9, 0, 0, 0, b'{']),
            ("key must be", frame("{nope", b"")),
            ("missing field", frame(r#"{"args":{}}"#, b"")),
            ("not an object", frame(r#"{"args":[],"buffers":[]}"#, b"")),
            ("invalid", frame(r#"{"args":{},"buffers":[-1]}"#, b"")),
            ("attachment length", frame(r#"{"args":{},"buffers":[2]}"#, b"a")),
            ("attachment length", frame(&format!(r#"{{"args":{{}},"buffers":[{huge},{huge}]}}"#), b"ab")),
            ("unclaimed", frame(r#"{"args":{},"buffers":[1]}"#, b"ab")),
            ("missing attachment", frame(r#"{"args":{"a":{"$buffer":1}},"buffers":[1]}"#, b"a")),
            ("missing attachment", frame(&format!(r#"{{"args":{{"a":{{"$buffer":{huge}}}}},"buffers":[]}}"#), b"")),
            ("referenced twice", frame(r#"{"args":{"a":[{"$buffer":0},{"$buffer":0}]},"buffers":[1]}"#, b"a")),
        ];
        for (expected, bytes) in cases {
            let error = split_request(&bytes).expect_err(expected);
            assert!(error.contains(expected), "{expected}: {error}");
        }
    }

    #[test]
    fn a_response_carries_the_result_text_and_the_attachments() {
        let out = join_response(r#"{"success":true}"#, vec![b"ab".to_vec(), b"c".to_vec()]).unwrap();
        let length = u32::from_le_bytes(out[..4].try_into().unwrap()) as usize;
        assert_eq!(&out[4..4 + length], br#"{"buffers":[2,1],"result":{"success":true}}"#);
        assert_eq!(&out[4 + length..], b"abc");
    }
}
