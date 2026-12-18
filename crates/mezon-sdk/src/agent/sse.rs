//! Incremental, spec-compliant Server-Sent Events parser.
//!
//! Implements the WHATWG HTML "event stream interpretation" algorithm: lines end in CRLF, LF or
//! a lone CR (also when the CR and LF arrive in different chunks); a leading UTF-8 BOM is
//! dropped; `:` lines are comments (keep-alives); one space after the field colon is removed;
//! `data` lines are joined with `\n`; `id` values containing NUL are ignored; `retry` accepts
//! ASCII digits only; an event is dispatched on an empty line and only when its data is non-empty.
//!
//! The parser is a pure state machine (bytes in, events out) with no I/O, so it can be fuzzed and
//! property-tested directly. Lines are split on bytes and decoded only once complete, so a chunk
//! boundary may fall anywhere, including inside a multi-byte UTF-8 sequence. Invalid UTF-8 is
//! replaced with U+FFFD, as the spec requires.
//!
//! ```
//! use mezon_sdk::agent::sse::SseParser;
//!
//! let mut parser = SseParser::new();
//! let mut events = Vec::new();
//! parser.feed(b": keep-alive\r\ndata: {\"a\":", &mut events)?;
//! parser.feed(b"1}\r\n\r\n", &mut events)?;
//! assert_eq!(events.len(), 1);
//! assert_eq!(events[0].event, "message");
//! assert_eq!(events[0].data, r#"{"a":1}"#);
//! # Ok::<(), mezon_sdk::agent::sse::SseError>(())
//! ```

use std::time::Duration;

/// Default cap on one line (field name + value), in bytes.
pub const DEFAULT_MAX_LINE: usize = 1 << 20;
/// Default cap on the accumulated `data` of one event, in bytes.
pub const DEFAULT_MAX_EVENT: usize = 8 << 20;

const BOM: &[u8] = b"\xEF\xBB\xBF";

/// One dispatched event.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct SseEvent {
    /// Event type; `"message"` when the stream did not set an `event:` field.
    pub event: String,
    /// The `data:` lines joined with `\n` (without a trailing newline).
    pub data: String,
    /// The last event id seen on the stream (empty when none), as `MessageEvent.lastEventId`.
    pub id: String,
}

impl SseEvent {
    /// Whether this is a default (unnamed or `message`) event, the only kind
    /// `EventSource.onmessage` delivers.
    ///
    /// ```
    /// # use mezon_sdk::agent::sse::SseParser;
    /// let mut events = Vec::new();
    /// SseParser::new().feed(b"event: disconnect\ndata: x\n\ndata: y\n\n", &mut events)?;
    /// assert!(!events[0].is_message());
    /// assert!(events[1].is_message());
    /// # Ok::<(), mezon_sdk::agent::sse::SseError>(())
    /// ```
    #[must_use]
    pub fn is_message(&self) -> bool {
        self.event == "message"
    }
}

/// A size cap was exceeded. The parser has been reset; the connection should be dropped.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum SseError {
    /// A single line exceeded the line cap.
    #[error("sse line longer than {limit} bytes")]
    LineTooLong {
        /// The configured cap.
        limit: usize,
    },
    /// The accumulated data of one event exceeded the event cap.
    #[error("sse event data larger than {limit} bytes")]
    EventTooLarge {
        /// The configured cap.
        limit: usize,
    },
}

impl From<SseError> for crate::Error {
    fn from(e: SseError) -> Self {
        Self::Protocol(e.to_string())
    }
}

/// Incremental SSE parser. Feed it byte chunks as they arrive.
#[derive(Debug, Clone)]
pub struct SseParser {
    line: Vec<u8>,
    data: String,
    event: String,
    last_id: String,
    retry: Option<Duration>,
    after_cr: bool,
    at_stream_start: bool,
    max_line: usize,
    max_event: usize,
}

impl Default for SseParser {
    fn default() -> Self {
        Self::new()
    }
}

impl SseParser {
    /// A parser with the default caps ([`DEFAULT_MAX_LINE`], [`DEFAULT_MAX_EVENT`]).
    ///
    /// ```
    /// let parser = mezon_sdk::agent::sse::SseParser::new();
    /// assert_eq!(parser.retry(), None);
    /// ```
    #[must_use]
    pub fn new() -> Self {
        Self::with_limits(DEFAULT_MAX_LINE, DEFAULT_MAX_EVENT)
    }

    /// A parser with explicit caps, in bytes.
    ///
    /// ```
    /// use mezon_sdk::agent::sse::{SseError, SseParser};
    ///
    /// let mut parser = SseParser::with_limits(8, 1024);
    /// let err = parser.feed(b"data: far too long\n", &mut Vec::new()).unwrap_err();
    /// assert_eq!(err, SseError::LineTooLong { limit: 8 });
    /// ```
    #[must_use]
    pub fn with_limits(max_line: usize, max_event: usize) -> Self {
        Self {
            line: Vec::new(),
            data: String::new(),
            event: String::new(),
            last_id: String::new(),
            retry: None,
            after_cr: false,
            at_stream_start: true,
            max_line,
            max_event,
        }
    }

    /// The reconnection time announced by the last valid `retry:` field, if any.
    ///
    /// ```
    /// # use std::time::Duration;
    /// let mut parser = mezon_sdk::agent::sse::SseParser::new();
    /// parser.feed(b"retry: 2500\n", &mut Vec::new())?;
    /// assert_eq!(parser.retry(), Some(Duration::from_millis(2500)));
    /// # Ok::<(), mezon_sdk::agent::sse::SseError>(())
    /// ```
    #[must_use]
    pub fn retry(&self) -> Option<Duration> {
        self.retry
    }

    /// The last event id buffer (persists across events).
    #[must_use]
    pub fn last_event_id(&self) -> &str {
        &self.last_id
    }

    /// Forget all state, as for a brand-new stream.
    pub fn reset(&mut self) {
        *self = Self::with_limits(self.max_line, self.max_event);
    }

    /// Parse `chunk`, appending every completed event to `out`.
    ///
    /// On error the parser is reset (events completed before the offending line are still in
    /// `out`) and the stream should be abandoned.
    ///
    /// ```
    /// let mut parser = mezon_sdk::agent::sse::SseParser::new();
    /// let mut events = Vec::new();
    /// for chunk in [&b"data: a\r"[..], b"\ndata: b\r", b"\r"] {
    ///     parser.feed(chunk, &mut events)?;
    /// }
    /// assert_eq!(events[0].data, "a\nb");
    /// # Ok::<(), mezon_sdk::agent::sse::SseError>(())
    /// ```
    pub fn feed(&mut self, chunk: &[u8], out: &mut Vec<SseEvent>) -> Result<(), SseError> {
        let result = self.feed_inner(chunk, out);
        if result.is_err() {
            self.reset();
        }
        result
    }

    fn feed_inner(&mut self, chunk: &[u8], out: &mut Vec<SseEvent>) -> Result<(), SseError> {
        let mut rest = chunk;
        if self.after_cr && !rest.is_empty() {
            self.after_cr = false;
            if let Some((b'\n', tail)) = rest.split_first() {
                rest = tail;
            }
        }
        while let Some(pos) = rest.iter().position(|b| *b == b'\n' || *b == b'\r') {
            let (head, tail) = rest.split_at(pos);
            self.push_bytes(head)?;
            let Some((term, tail)) = tail.split_first() else {
                break;
            };
            rest = tail;
            if *term == b'\r' {
                match rest.split_first() {
                    Some((b'\n', tail)) => rest = tail,
                    None => self.after_cr = true,
                    Some(_) => {}
                }
            }
            let line = std::mem::take(&mut self.line);
            self.process_line(&line, out)?;
            self.line = line;
            self.line.clear();
        }
        self.push_bytes(rest)
    }

    fn push_bytes(&mut self, bytes: &[u8]) -> Result<(), SseError> {
        if self.line.len().saturating_add(bytes.len()) > self.max_line {
            return Err(SseError::LineTooLong {
                limit: self.max_line,
            });
        }
        self.line.extend_from_slice(bytes);
        Ok(())
    }

    fn process_line(&mut self, line: &[u8], out: &mut Vec<SseEvent>) -> Result<(), SseError> {
        let line = if std::mem::replace(&mut self.at_stream_start, false) {
            line.strip_prefix(BOM).unwrap_or(line)
        } else {
            line
        };
        if line.is_empty() {
            self.dispatch(out);
            return Ok(());
        }
        if line.first() == Some(&b':') {
            return Ok(());
        }
        let (field, value) = match line.iter().position(|b| *b == b':') {
            Some(i) => {
                let (f, v) = line.split_at(i);
                let v = v.get(1..).unwrap_or_default();
                (f, v.strip_prefix(b" ").unwrap_or(v))
            }
            None => (line, &b""[..]),
        };
        match field {
            b"event" => self.event = String::from_utf8_lossy(value).into_owned(),
            b"data" => {
                let value = String::from_utf8_lossy(value);
                if self.data.len() + value.len() + 1 > self.max_event {
                    return Err(SseError::EventTooLarge {
                        limit: self.max_event,
                    });
                }
                self.data.push_str(&value);
                self.data.push('\n');
            }
            b"id" if !value.contains(&0) => {
                self.last_id = String::from_utf8_lossy(value).into_owned();
            }
            b"retry" if !value.is_empty() && value.iter().all(u8::is_ascii_digit) => {
                if let Some(ms) = std::str::from_utf8(value)
                    .ok()
                    .and_then(|s| s.parse::<u64>().ok())
                {
                    self.retry = Some(Duration::from_millis(ms));
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn dispatch(&mut self, out: &mut Vec<SseEvent>) {
        let event = std::mem::take(&mut self.event);
        if self.data.is_empty() {
            return;
        }
        let mut data = std::mem::take(&mut self.data);
        if data.ends_with('\n') {
            data.pop();
        }
        out.push(SseEvent {
            event: if event.is_empty() {
                String::from("message")
            } else {
                event
            },
            data,
            id: self.last_id.clone(),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(input: &[u8]) -> Vec<SseEvent> {
        let mut out = Vec::new();
        SseParser::new().feed(input, &mut out).unwrap();
        out
    }

    fn ev(event: &str, data: &str, id: &str) -> SseEvent {
        SseEvent {
            event: event.into(),
            data: data.into(),
            id: id.into(),
        }
    }

    #[test]
    fn spec_examples() {
        // WHATWG examples.
        assert_eq!(
            parse(b"data: YHOO\ndata: +2\ndata: 10\n\n"),
            vec![ev("message", "YHOO\n+2\n10", "")]
        );
        assert_eq!(
            parse(b": test stream\n\ndata: first event\nid: 1\n\ndata:second event\nid\n\ndata:  third event\n\n"),
            vec![
                ev("message", "first event", "1"),
                ev("message", "second event", ""),
                ev("message", " third event", ""),
            ]
        );
        assert_eq!(
            parse(b"data\n\ndata\ndata\n\ndata:"),
            vec![ev("message", "", ""), ev("message", "\n", "")]
        );
        assert_eq!(
            parse(b"data:test\n\ndata: test\n\n"),
            vec![ev("message", "test", ""), ev("message", "test", "")]
        );
    }

    #[test]
    fn line_endings_cr_lf_crlf_and_split_crlf() {
        let expected = vec![ev("message", "a\nb", ""), ev("message", "c", "")];
        assert_eq!(parse(b"data: a\rdata: b\r\rdata: c\r\r"), expected);
        assert_eq!(parse(b"data: a\r\ndata: b\r\n\r\ndata: c\n\n"), expected);
        let mut p = SseParser::new();
        let mut out = Vec::new();
        for c in [
            &b"data: a\r"[..],
            b"\n",
            b"data: b\r",
            b"",
            b"\n\r",
            b"\ndata: c\n\n",
        ] {
            p.feed(c, &mut out).unwrap();
        }
        assert_eq!(out, expected);
    }

    #[test]
    fn named_events_comments_and_bom() {
        let out = parse(b"\xEF\xBB\xBFevent: disconnect\ndata: {\"message\":\"dup\"}\n\n: ok\n\nevent: connected\ndata: {}\n\n");
        assert_eq!(out[0], ev("disconnect", r#"{"message":"dup"}"#, ""));
        assert_eq!(out[1].event, "connected");
        // Only the first BOM is removed.
        assert_eq!(
            parse(b"\xEF\xBB\xBF\xEF\xBB\xBFdata: x\n\n"),
            Vec::<SseEvent>::new()
        );
    }

    #[test]
    fn event_type_resets_after_dispatch_and_empty_data_does_not_dispatch() {
        let out = parse(b"event: foo\n\ndata: x\n\n");
        assert_eq!(out, vec![ev("message", "x", "")]);
    }

    #[test]
    fn id_with_nul_is_ignored_and_id_persists() {
        let out = parse(b"id: 7\ndata: a\n\nid: x\0y\ndata: b\n\n");
        assert_eq!(out, vec![ev("message", "a", "7"), ev("message", "b", "7")]);
    }

    #[test]
    fn retry_only_digits() {
        let mut p = SseParser::new();
        p.feed(b"retry: 10x\nretry: -1\nretry:\n", &mut Vec::new())
            .unwrap();
        assert_eq!(p.retry(), None);
        p.feed(b"retry:42\n", &mut Vec::new()).unwrap();
        assert_eq!(p.retry(), Some(Duration::from_millis(42)));
    }

    #[test]
    fn utf8_split_across_chunks_and_invalid_bytes_replaced() {
        let s = "data: xin chào 👋\n\n".as_bytes();
        let mut p = SseParser::new();
        let mut out = Vec::new();
        for b in s {
            p.feed(std::slice::from_ref(b), &mut out).unwrap();
        }
        assert_eq!(out[0].data, "xin chào 👋");
        assert_eq!(parse(b"data: \xFF\n\n")[0].data, "\u{FFFD}");
    }

    #[test]
    fn caps_reset_the_parser() {
        let mut p = SseParser::with_limits(1024, 4);
        let mut out = Vec::new();
        assert_eq!(
            p.feed(b"data: ab\ndata: cd\n", &mut out),
            Err(SseError::EventTooLarge { limit: 4 })
        );
        p.feed(b"data: z\n\n", &mut out).unwrap();
        assert_eq!(out, vec![ev("message", "z", "")]);
        let mut p = SseParser::with_limits(4, 1024);
        assert!(p.feed(b"abc", &mut out).is_ok());
        assert_eq!(
            p.feed(b"de", &mut out),
            Err(SseError::LineTooLong { limit: 4 })
        );
    }

    #[test]
    fn incomplete_event_is_not_dispatched() {
        assert_eq!(parse(b"data: never terminated\n"), Vec::<SseEvent>::new());
    }
}
