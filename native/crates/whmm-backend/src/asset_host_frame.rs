//! WH3AssetHost frame codec: a u32 little-endian payload length followed by that many UTF-8 JSON bytes.
//! Mirrors `src/wh3AssetHostProtocol.ts` (codes, messages and checks) so the Rust serve client fails exactly like the
//! TypeScript client does. Pure functions and a push decoder; no I/O.
//!
//! Payloads stay raw JSON strings: this module only validates that a payload is accepted by `JSON.parse`, and the
//! session core parses it again to route it.

use serde::de::IgnoredAny;

use crate::error::CommandError;

/// `WH3_ASSET_HOST_MAX_FRAME_BYTES`.
pub(crate) const MAX_FRAME_BYTES: usize = 8 * 1024 * 1024;
const HEADER_BYTES: usize = 4;
/// What `TextDecoder("utf-8", { fatal: true })` strips from the front of a payload (`ignoreBOM` is false).
const UTF8_BOM: &str = "\u{feff}";

/// `Wh3AssetHostProtocolErrorCode` minus the encode-only `InvalidJsonValue` (the caller already holds a JSON string).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FrameError {
    EmptyFrame,
    FrameTooLarge,
    TruncatedFrame,
    InvalidUtf8,
    MalformedJson,
}

impl FrameError {
    /// The TypeScript `Wh3AssetHostProtocolError.code`.
    pub(crate) fn code(self) -> &'static str {
        match self {
            Self::EmptyFrame => "EmptyFrame",
            Self::FrameTooLarge => "FrameTooLarge",
            Self::TruncatedFrame => "TruncatedFrame",
            Self::InvalidUtf8 => "InvalidUtf8",
            Self::MalformedJson => "MalformedJson",
        }
    }

    /// The exact TypeScript message.
    pub(crate) fn message(self) -> String {
        match self {
            Self::EmptyFrame => "A frame payload must contain at least one byte.".to_string(),
            Self::FrameTooLarge => format!("The frame payload exceeds the {MAX_FRAME_BYTES}-byte limit."),
            Self::TruncatedFrame => "The pipe ended before the current frame was complete.".to_string(),
            Self::InvalidUtf8 => "The frame payload was not valid UTF-8.".to_string(),
            Self::MalformedJson => "The frame payload was not valid JSON.".to_string(),
        }
    }

    /// The error as the backend command error. Not a `From` impl: a second `From<_> for CommandError` makes `?` inference
    /// ambiguous in unrelated code (`db_clone`).
    pub(crate) fn into_command_error(self) -> CommandError {
        CommandError::new(self.code(), self.message())
    }
}

/// `encodeWh3AssetHostFrame` for an already serialized JSON payload. Like TypeScript it checks only the byte length.
pub(crate) fn encode_frame(payload: &str) -> Result<Vec<u8>, FrameError> {
    let bytes = payload.as_bytes();
    if bytes.is_empty() {
        return Err(FrameError::EmptyFrame);
    }
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(FrameError::FrameTooLarge);
    }
    let mut frame = Vec::with_capacity(HEADER_BYTES + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
    frame.extend_from_slice(bytes);
    Ok(frame)
}

/// Decodes one payload: strict UTF-8, one leading BOM dropped (as `TextDecoder` does), then the `JSON.parse` grammar.
fn decode_payload(payload: &[u8]) -> Result<String, FrameError> {
    let text = std::str::from_utf8(payload).map_err(|_| FrameError::InvalidUtf8)?;
    let text = text.strip_prefix(UTF8_BOM).unwrap_or(text);
    // `IgnoredAny` skips string contents without validating surrogate escapes, like `JSON.parse` (which accepts a lone
    // `\ud800`); `Value` would reject them. It also accepts duplicate keys and numbers beyond f64, as `JSON.parse` does.
    serde_json::from_str::<IgnoredAny>(text).map_err(|_| FrameError::MalformedJson)?;
    Ok(text.to_owned())
}

/// Incremental decoder (`Wh3AssetHostFrameDecoder`). A push may hold a partial frame, one frame or several.
#[derive(Debug, Default)]
pub(crate) struct FrameDecoder {
    buffered: Vec<u8>,
}

impl FrameDecoder {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// `bufferedByteLength`.
    #[cfg(test)]
    pub(crate) fn buffered_len(&self) -> usize {
        self.buffered.len()
    }

    /// Returns the complete payloads in this chunk. On an error the buffer is left as it was (like TypeScript, which
    /// throws before trimming it) and payloads decoded earlier in the same push are lost; the session fails anyway.
    pub(crate) fn push(&mut self, chunk: &[u8]) -> Result<Vec<String>, FrameError> {
        if chunk.is_empty() {
            return Ok(Vec::new());
        }
        self.buffered.extend_from_slice(chunk);

        let mut messages = Vec::new();
        let mut offset = 0usize;
        while self.buffered.len() - offset >= HEADER_BYTES {
            let header = [
                self.buffered[offset],
                self.buffered[offset + 1],
                self.buffered[offset + 2],
                self.buffered[offset + 3],
            ];
            let payload_len = u32::from_le_bytes(header) as usize;
            if payload_len == 0 {
                return Err(FrameError::EmptyFrame);
            }
            if payload_len > MAX_FRAME_BYTES {
                return Err(FrameError::FrameTooLarge);
            }
            let frame_len = HEADER_BYTES + payload_len;
            if self.buffered.len() - offset < frame_len {
                break;
            }
            messages.push(decode_payload(&self.buffered[offset + HEADER_BYTES..offset + frame_len])?);
            offset += frame_len;
        }
        if offset > 0 {
            self.buffered.drain(..offset);
        }
        Ok(messages)
    }

    /// Call at EOF: buffered bytes mean the peer closed mid-frame.
    pub(crate) fn finish(&self) -> Result<(), FrameError> {
        if self.buffered.is_empty() {
            Ok(())
        } else {
            Err(FrameError::TruncatedFrame)
        }
    }

    #[allow(dead_code)] // `reset()` of the TypeScript decoder; the session drops its decoder instead
    pub(crate) fn reset(&mut self) {
        self.buffered.clear();
    }
}

#[cfg(test)]
#[path = "asset_host_frame_tests.rs"]
mod tests;
