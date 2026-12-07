use super::*;

/// `rawFrame`: header plus arbitrary bytes.
fn raw_frame(payload: &[u8]) -> Vec<u8> {
    let mut frame = (payload.len() as u32).to_le_bytes().to_vec();
    frame.extend_from_slice(payload);
    frame
}

fn frame(json: &str) -> Vec<u8> {
    encode_frame(json).unwrap()
}

// "encodes the payload length as a four-byte little-endian header"
#[test]
fn encodes_the_payload_length_as_a_four_byte_little_endian_header() {
    let message = r#"{"protocolVersion":1,"requestId":"abc","command":"hello"}"#;
    let encoded = frame(message);
    assert_eq!(u32::from_le_bytes(encoded[..4].try_into().unwrap()) as usize, message.len());
    assert_eq!(&encoded[4..], message.as_bytes());
}

// "buffers a split header until all four bytes arrive"
#[test]
fn buffers_a_split_header_until_all_four_bytes_arrive() {
    let mut decoder = FrameDecoder::new();
    let encoded = frame(r#"{"requestId":"1"}"#);
    assert_eq!(decoder.push(&encoded[..2]).unwrap(), Vec::<String>::new());
    assert_eq!(decoder.buffered_len(), 2);
    assert_eq!(decoder.push(&encoded[2..]).unwrap(), vec![r#"{"requestId":"1"}"#]);
    assert_eq!(decoder.buffered_len(), 0);
}

// "buffers a split payload until the entire frame arrives"
#[test]
fn buffers_a_split_payload_until_the_entire_frame_arrives() {
    let mut decoder = FrameDecoder::new();
    let json = r#"{"result":{"hostVersion":"1.2.3"}}"#;
    let encoded = frame(json);
    let split_at = encoded.len() - 3;
    assert!(decoder.push(&encoded[..split_at]).unwrap().is_empty());
    assert_eq!(decoder.buffered_len(), split_at);
    assert_eq!(decoder.push(&encoded[split_at..]).unwrap(), vec![json]);
}

// "decodes several complete frames from one pipe chunk"
#[test]
fn decodes_several_complete_frames_from_one_pipe_chunk() {
    let mut decoder = FrameDecoder::new();
    let jsons = [r#"{"requestId":"1","success":true}"#, r#"{"requestId":"2","success":false}"#, r#"{"requestId":"3","result":null}"#];
    let chunk: Vec<u8> = jsons.iter().flat_map(|json| frame(json)).collect();
    assert_eq!(decoder.push(&chunk).unwrap(), jsons);
    assert_eq!(decoder.buffered_len(), 0);
}

// "returns complete frames while retaining a trailing partial frame"
#[test]
fn returns_complete_frames_while_retaining_a_trailing_partial_frame() {
    let mut decoder = FrameDecoder::new();
    let first = frame(r#"{"requestId":"1"}"#);
    let second = frame(r#"{"requestId":"2"}"#);
    let prefix = 7;
    let chunk = [first.as_slice(), &second[..prefix]].concat();
    assert_eq!(decoder.push(&chunk).unwrap(), vec![r#"{"requestId":"1"}"#]);
    assert_eq!(decoder.buffered_len(), prefix);
    assert_eq!(decoder.push(&second[prefix..]).unwrap(), vec![r#"{"requestId":"2"}"#]);
}

// "accepts Uint8Array chunks as produced by generic stream wrappers": the Rust push takes any byte slice.
#[test]
fn accepts_plain_byte_slice_chunks() {
    let mut decoder = FrameDecoder::new();
    let boxed: Box<[u8]> = frame(r#"{"command":"hello"}"#).into_boxed_slice();
    assert_eq!(decoder.push(&boxed).unwrap(), vec![r#"{"command":"hello"}"#]);
}

// "rejects zero-length frames"
#[test]
fn rejects_zero_length_frames() {
    let mut decoder = FrameDecoder::new();
    assert_eq!(decoder.push(&[0, 0, 0, 0]), Err(FrameError::EmptyFrame));
}

// "rejects a declared payload above the configured protocol limit before buffering it"
#[test]
fn rejects_a_declared_payload_above_the_limit_before_buffering_it() {
    let mut decoder = FrameDecoder::new();
    let header = ((MAX_FRAME_BYTES + 1) as u32).to_le_bytes();
    assert_eq!(decoder.push(&header), Err(FrameError::FrameTooLarge));
    // Nothing of the payload was awaited: the header alone is enough, and the exact limit is still accepted.
    let mut decoder = FrameDecoder::new();
    assert!(decoder.push(&(MAX_FRAME_BYTES as u32).to_le_bytes()).unwrap().is_empty());
}

// "rejects values whose JSON representation exceeds the protocol limit"
#[test]
fn rejects_values_whose_json_representation_exceeds_the_protocol_limit() {
    let value = format!("\"{}\"", "x".repeat(MAX_FRAME_BYTES - 1));
    assert_eq!(value.len(), MAX_FRAME_BYTES + 1);
    assert_eq!(encode_frame(&value), Err(FrameError::FrameTooLarge));
    assert_eq!(encode_frame(&value[1..]).map(|f| f.len()), Ok(HEADER_BYTES + MAX_FRAME_BYTES));
}

// "rejects values that JSON.stringify cannot serialize into a payload": the encoder takes a serialized string, so the
// remaining encode failure is an empty payload (InvalidJsonValue is not representable).
#[test]
fn rejects_an_empty_payload() {
    assert_eq!(encode_frame(""), Err(FrameError::EmptyFrame));
}

// "rejects invalid UTF-8 instead of accepting replacement characters"
#[test]
fn rejects_invalid_utf8_instead_of_accepting_replacement_characters() {
    let mut decoder = FrameDecoder::new();
    assert_eq!(decoder.push(&raw_frame(&[0xc3, 0x28])), Err(FrameError::InvalidUtf8));
}

// "rejects malformed JSON payloads"
#[test]
fn rejects_malformed_json_payloads() {
    let mut decoder = FrameDecoder::new();
    assert_eq!(decoder.push(&raw_frame(b"{")), Err(FrameError::MalformedJson));
}

// "reports a truncated header when the pipe ends"
#[test]
fn reports_a_truncated_header_when_the_pipe_ends() {
    let mut decoder = FrameDecoder::new();
    decoder.push(&[1, 2, 3]).unwrap();
    assert_eq!(decoder.finish(), Err(FrameError::TruncatedFrame));
}

// "reports a truncated payload when the pipe ends"
#[test]
fn reports_a_truncated_payload_when_the_pipe_ends() {
    let mut decoder = FrameDecoder::new();
    let encoded = frame(r#"{"requestId":"partial"}"#);
    decoder.push(&encoded[..encoded.len() - 1]).unwrap();
    assert_eq!(decoder.finish(), Err(FrameError::TruncatedFrame));
}

// "finishes cleanly when no bytes remain buffered"
#[test]
fn finishes_cleanly_when_no_bytes_remain_buffered() {
    let mut decoder = FrameDecoder::new();
    decoder.push(&frame(r#"{"requestId":"complete"}"#)).unwrap();
    assert_eq!(decoder.finish(), Ok(()));
}

// "can be reset after abandoning a partial frame"
#[test]
fn can_be_reset_after_abandoning_a_partial_frame() {
    let mut decoder = FrameDecoder::new();
    decoder.push(&[1, 2]).unwrap();
    decoder.reset();
    assert_eq!(decoder.buffered_len(), 0);
    assert_eq!(decoder.push(&frame(r#"{"requestId":"next"}"#)).unwrap(), vec![r#"{"requestId":"next"}"#]);
}

#[test]
fn error_codes_and_messages_match_typescript() {
    let all = [
        (FrameError::EmptyFrame, "EmptyFrame", "A frame payload must contain at least one byte."),
        (FrameError::FrameTooLarge, "FrameTooLarge", "The frame payload exceeds the 8388608-byte limit."),
        (FrameError::TruncatedFrame, "TruncatedFrame", "The pipe ended before the current frame was complete."),
        (FrameError::InvalidUtf8, "InvalidUtf8", "The frame payload was not valid UTF-8."),
        (FrameError::MalformedJson, "MalformedJson", "The frame payload was not valid JSON."),
    ];
    for (error, code, message) in all {
        let command_error = error.into_command_error();
        assert_eq!((command_error.code.as_str(), command_error.message.as_str()), (code, message));
    }
}

#[test]
fn an_error_leaves_the_buffer_untouched_like_typescript() {
    let mut decoder = FrameDecoder::new();
    let mut chunk = frame(r#"{"a":1}"#);
    let good_len = chunk.len();
    chunk.extend_from_slice(&raw_frame(b"{"));
    assert_eq!(decoder.push(&chunk), Err(FrameError::MalformedJson));
    assert_eq!(decoder.buffered_len(), chunk.len());
    assert!(good_len < chunk.len());
}

/// What `new TextDecoder("utf-8", {fatal: true}).decode` then `JSON.parse` do on the bytes, captured from Node 24
/// (`Ok` = accepted, the payload then has any single leading BOM removed). One row per `serde_json` / `JSON.parse`
/// disagreement candidate.
#[test]
fn json_parity_with_json_parse() {
    use FrameError::{InvalidUtf8, MalformedJson};
    let cases: Vec<(&str, Vec<u8>, Result<&str, FrameError>)> = vec![
        // lone surrogate escapes: accepted by JSON.parse; serde_json `Value` rejects, `IgnoredAny` accepts.
        ("lone leading surrogate", br#""\ud800""#.to_vec(), Ok(r#""\ud800""#)),
        ("lone trailing surrogate", br#""\udc00""#.to_vec(), Ok(r#""\udc00""#)),
        ("reversed surrogate pair", br#""\udc00\ud800""#.to_vec(), Ok(r#""\udc00\ud800""#)),
        ("valid surrogate pair", br#""\ud83d\ude00""#.to_vec(), Ok(r#""\ud83d\ude00""#)),
        // duplicate keys: both accept (last wins on parse).
        ("duplicate keys", br#"{"a":1,"a":2}"#.to_vec(), Ok(r#"{"a":1,"a":2}"#)),
        // numbers out of range: JSON.parse gives +-Infinity / a rounded double.
        ("1e999", b"1e999".to_vec(), Ok("1e999")),
        ("-1e999", b"-1e999".to_vec(), Ok("-1e999")),
        ("huge integer", b"123456789012345678901234567890".to_vec(), Ok("123456789012345678901234567890")),
        ("negative zero", b"-0".to_vec(), Ok("-0")),
        ("exponent", b"1E+2".to_vec(), Ok("1E+2")),
        // BOM: TextDecoder strips ONE leading BOM; JSON.parse itself rejects U+FEFF.
        ("one leading BOM", [&[0xef, 0xbb, 0xbf][..], b"{}"].concat(), Ok("{}")),
        ("two leading BOMs", [&[0xef, 0xbb, 0xbf, 0xef, 0xbb, 0xbf][..], b"{}"].concat(), Err(MalformedJson)),
        ("BOM only", vec![0xef, 0xbb, 0xbf], Err(MalformedJson)),
        // whitespace: only space, tab, CR, LF; surrounding whitespace is kept in the payload string.
        ("surrounding JSON whitespace", b" \t\r\n{}\n ".to_vec(), Ok(" \t\r\n{}\n ")),
        ("leading no-break space", "\u{a0}{}".as_bytes().to_vec(), Err(MalformedJson)),
        ("leading form feed", b"\x0c{}".to_vec(), Err(MalformedJson)),
        ("whitespace only", b"  ".to_vec(), Err(MalformedJson)),
        // scalars at the top level and string content.
        ("number", b"1".to_vec(), Ok("1")),
        ("string", br#""x""#.to_vec(), Ok(r#""x""#)),
        ("null", b"null".to_vec(), Ok("null")),
        ("escaped NUL in key", br#"{"a\u0000":1}"#.to_vec(), Ok(r#"{"a\u0000":1}"#)),
        ("U+2028 in string", "\"\u{2028}\"".as_bytes().to_vec(), Ok("\"\u{2028}\"")),
        ("__proto__ key", br#"{"__proto__":1}"#.to_vec(), Ok(r#"{"__proto__":1}"#)),
        // rejected by both.
        ("trailing garbage", b"{} x".to_vec(), Err(MalformedJson)),
        ("raw control char in string", b"\"a\x01\"".to_vec(), Err(MalformedJson)),
        ("raw newline in string", b"\"a\nb\"".to_vec(), Err(MalformedJson)),
        ("leading zero", b"01".to_vec(), Err(MalformedJson)),
        ("leading plus", b"+1".to_vec(), Err(MalformedJson)),
        ("trailing dot", b"1.".to_vec(), Err(MalformedJson)),
        ("NaN", b"NaN".to_vec(), Err(MalformedJson)),
        ("hex number", b"0x1".to_vec(), Err(MalformedJson)),
        ("single quotes", b"{'a':1}".to_vec(), Err(MalformedJson)),
        ("trailing comma", b"[1,]".to_vec(), Err(MalformedJson)),
        ("bad escape", br#""\x""#.to_vec(), Err(MalformedJson)),
        ("short unicode escape", br#""\u12""#.to_vec(), Err(MalformedJson)),
        // strict UTF-8 (TextDecoder fatal).
        ("overlong encoding", vec![0xc0, 0x80], Err(InvalidUtf8)),
        ("encoded surrogate (CESU)", vec![0x22, 0xed, 0xa0, 0x80, 0x22], Err(InvalidUtf8)),
        ("bad continuation", vec![0xc3, 0x28], Err(InvalidUtf8)),
    ];
    for (name, bytes, expected) in cases {
        let mut decoder = FrameDecoder::new();
        let actual = decoder.push(&raw_frame(&bytes)).map(|mut messages| messages.remove(0));
        assert_eq!(actual.as_deref().map_err(|e| *e), expected, "{name}");
    }
}

/// `JSON.parse` has no practical nesting limit (Node 24 accepts 4,194,304 levels). `IgnoredAny` is iterative, so the
/// codec accepts deep documents too and cannot overflow the stack. (`serde_json::Value` would stop at 128 levels.)
#[test]
fn json_nesting_depth_is_unlimited_like_json_parse() {
    for depth in [200usize, 100_000, 1_000_000] {
        let nested = format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        let mut decoder = FrameDecoder::new();
        assert_eq!(decoder.push(&frame(&nested)).map(|messages| messages.len()), Ok(1), "depth {depth}");
    }
}
