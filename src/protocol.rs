use crate::model::{Capture, Meta, ReadIssue, Region};
use std::collections::HashSet;
use std::fmt;
use std::io::{self, BufRead, Read};

pub const VERSION: u8 = 1;
pub const BOARD_REVISION: &str = "1.3";
const MAX_LINE_BYTES: usize = 512;
const MAX_DATA_BYTES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Ping,
    Read,
}

pub fn encode_command(command: Command, id: u32) -> String {
    let name = match command {
        Command::Ping => "PING",
        Command::Read => "READ",
    };
    format!("{name} {id}\n")
}

#[derive(Debug)]
pub struct ProtocolError {
    pub kind: ProtocolErrorKind,
    pub partial: Box<Capture>,
    /// Bytes consumed from the rejected or unfinished frame, including LF if read.
    pub frame: Vec<u8>,
}

#[derive(Debug)]
pub enum ProtocolErrorKind {
    Io(io::Error),
    UnexpectedEof,
    LineTooLong,
    InvalidAscii,
    MalformedFrame,
    WrongRequestId { expected: u32, received: u32 },
    UnexpectedFrame,
    DuplicateFrame,
    UnsupportedVersion(u8),
    InvalidHex,
    DataTooLong,
    TotalMismatch { declared: usize, received: usize },
    CompleteAfterRemoval,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.kind {
            ProtocolErrorKind::Io(error) => write!(f, "failed to read capture: {error}"),
            ProtocolErrorKind::UnexpectedEof => f.write_str("capture ended before a valid END"),
            ProtocolErrorKind::LineTooLong => {
                write!(f, "frame exceeds {MAX_LINE_BYTES} wire bytes")
            }
            ProtocolErrorKind::InvalidAscii => f.write_str("frame contains invalid ASCII bytes"),
            ProtocolErrorKind::MalformedFrame => f.write_str("malformed frame"),
            ProtocolErrorKind::WrongRequestId { expected, received } => {
                write!(f, "expected request {expected}, received {received}")
            }
            ProtocolErrorKind::UnexpectedFrame => f.write_str("unexpected frame in READ response"),
            ProtocolErrorKind::DuplicateFrame => f.write_str("repeated frame in READ response"),
            ProtocolErrorKind::UnsupportedVersion(version) => {
                write!(f, "unsupported capture protocol {version}")
            }
            ProtocolErrorKind::InvalidHex => {
                f.write_str("expected complete bytes in uppercase hex")
            }
            ProtocolErrorKind::DataTooLong => {
                write!(f, "DATA frame exceeds {MAX_DATA_BYTES} payload bytes")
            }
            ProtocolErrorKind::TotalMismatch { declared, received } => {
                write!(f, "END declared {declared} bytes, received {received}")
            }
            ProtocolErrorKind::CompleteAfterRemoval => {
                f.write_str("END marked the capture complete after tag removal")
            }
        }
    }
}

impl std::error::Error for ProtocolError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match &self.kind {
            ProtocolErrorKind::Io(error) => Some(error),
            _ => None,
        }
    }
}

/// Reads one READ response from BEGIN through END.
///
/// The caller validates the board revision with PING before sending READ. Any
/// valid frames preceding a malformed frame or transport failure remain available
/// in the error's partial capture.
pub fn parse_capture<R: BufRead>(mut reader: R, id: u32) -> Result<Capture, ProtocolError> {
    let mut parser = CaptureParser::default();
    let mut frame = Vec::with_capacity(MAX_LINE_BYTES + 1);

    loop {
        frame.clear();
        // Read one byte beyond the limit to distinguish oversize from truncation.
        let result = (&mut reader)
            .take((MAX_LINE_BYTES + 1) as u64)
            .read_until(b'\n', &mut frame)
            .map_err(ProtocolErrorKind::Io)
            .and_then(|_| frame_text(&frame))
            .and_then(|line| parser.accept(line, id));

        match result {
            Ok(true) => return Ok(parser.capture),
            Ok(false) => {}
            Err(kind) => {
                return Err(ProtocolError {
                    kind,
                    partial: Box::new(parser.capture),
                    frame,
                });
            }
        }
    }
}

fn frame_text(frame: &[u8]) -> Result<&str, ProtocolErrorKind> {
    if frame.len() > MAX_LINE_BYTES {
        return Err(ProtocolErrorKind::LineTooLong);
    }
    let payload = frame
        .strip_suffix(b"\n")
        .ok_or(ProtocolErrorKind::UnexpectedEof)?;
    let text = payload.strip_suffix(b"\r").unwrap_or(payload);
    if !text
        .iter()
        .all(|byte| byte.is_ascii_graphic() || *byte == b' ')
    {
        return Err(ProtocolErrorKind::InvalidAscii);
    }
    std::str::from_utf8(payload).map_err(|_| ProtocolErrorKind::InvalidAscii)
}

#[derive(Default)]
struct CaptureParser {
    capture: Capture,
    total_bytes: usize,
    metadata_keys: HashSet<String>,
    region_addresses: HashSet<(String, u32)>,
    issue_keys: HashSet<(String, String)>,
}

impl CaptureParser {
    fn accept(&mut self, line: &str, expected_id: u32) -> Result<bool, ProtocolErrorKind> {
        use ProtocolErrorKind::*;

        let text = line.strip_suffix('\r').unwrap_or(line);
        let fields: Vec<_> = text.split(' ').collect();
        let [name, id, body @ ..] = fields.as_slice() else {
            return Err(MalformedFrame);
        };
        let received = decimal(id)?;
        if received != expected_id {
            return Err(WrongRequestId {
                expected: expected_id,
                received,
            });
        }

        let started = self.capture.version != 0;
        let ended = match (*name, body) {
            ("BEGIN", &[version]) if !started => {
                let version = decimal(version)?;
                if version != VERSION {
                    return Err(UnsupportedVersion(version));
                }
                self.capture.version = version;
                self.capture.board_revision = BOARD_REVISION.to_owned();
                false
            }
            ("META", &[key, value]) if started => {
                self.add_meta(key, value)?;
                false
            }
            ("DATA", &[kind, offset, hex]) if started => {
                self.add_region(kind, decimal(offset)?, hex)?;
                false
            }
            ("ERROR", &[code, kind]) if started => {
                self.add_issue(code, kind)?;
                false
            }
            ("END", &[status, total]) if started => {
                let complete = match status {
                    "complete" => true,
                    "partial" => false,
                    _ => return Err(MalformedFrame),
                };
                let declared = decimal(total)?;
                if declared != self.total_bytes {
                    return Err(TotalMismatch {
                        declared,
                        received: self.total_bytes,
                    });
                }
                if complete && self.capture.issues.iter().any(|issue| issue.code == "REMOVED") {
                    return Err(CompleteAfterRemoval);
                }
                self.capture.complete = complete;
                true
            }
            ("BEGIN", _) if started => return Err(UnexpectedFrame),
            ("META" | "DATA" | "ERROR" | "END", _) if !started => return Err(UnexpectedFrame),
            ("BEGIN" | "META" | "DATA" | "ERROR" | "END", _) => return Err(MalformedFrame),
            _ => return Err(UnexpectedFrame),
        };

        self.capture.raw_events.push(line.to_owned());
        Ok(ended)
    }

    fn add_meta(&mut self, key: &str, value: &str) -> Result<(), ProtocolErrorKind> {
        if key.is_empty() || value.is_empty() {
            return Err(ProtocolErrorKind::MalformedFrame);
        }
        match key {
            "technology" | "protocol" => validate_token(value)?,
            "uid" | "atqa" | "sak" | "ats" => {
                decode_hex(value)?;
            }
            _ => {}
        }
        if !self.metadata_keys.insert(key.to_owned()) {
            return Err(ProtocolErrorKind::DuplicateFrame);
        }
        self.capture.meta.push(Meta {
            key: key.to_owned(),
            value: value.to_owned(),
        });
        Ok(())
    }

    fn add_region(&mut self, kind: &str, offset: u32, hex: &str) -> Result<(), ProtocolErrorKind> {
        validate_token(kind)?;
        if hex.len() > MAX_DATA_BYTES * 2 {
            return Err(ProtocolErrorKind::DataTooLong);
        }
        let bytes = decode_hex(hex)?;
        if !self.region_addresses.insert((kind.to_owned(), offset)) {
            return Err(ProtocolErrorKind::DuplicateFrame);
        }
        self.total_bytes += bytes.len();
        self.capture.regions.push(Region {
            kind: kind.to_owned(),
            offset,
            bytes,
        });
        Ok(())
    }

    fn add_issue(&mut self, code: &str, kind: &str) -> Result<(), ProtocolErrorKind> {
        validate_token(code)?;
        validate_token(kind)?;
        if !self.issue_keys.insert((code.to_owned(), kind.to_owned())) {
            return Err(ProtocolErrorKind::DuplicateFrame);
        }
        self.capture.issues.push(ReadIssue {
            code: code.to_owned(),
            kind: kind.to_owned(),
        });
        Ok(())
    }
}

fn decimal<T: std::str::FromStr>(input: &str) -> Result<T, ProtocolErrorKind> {
    if !input.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(ProtocolErrorKind::MalformedFrame);
    }
    input.parse().map_err(|_| ProtocolErrorKind::MalformedFrame)
}

fn validate_token(token: &str) -> Result<(), ProtocolErrorKind> {
    if token.is_empty()
        || !token.bytes().all(|byte| {
            byte.is_ascii_uppercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
        })
    {
        return Err(ProtocolErrorKind::MalformedFrame);
    }
    Ok(())
}

fn decode_hex(input: &str) -> Result<Vec<u8>, ProtocolErrorKind> {
    let pairs = input.as_bytes().chunks_exact(2);
    if input.is_empty() || !pairs.remainder().is_empty() {
        return Err(ProtocolErrorKind::InvalidHex);
    }
    pairs
        .map(|pair| Ok(hex_nibble(pair[0])? << 4 | hex_nibble(pair[1])?))
        .collect()
}

fn hex_nibble(byte: u8) -> Result<u8, ProtocolErrorKind> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(ProtocolErrorKind::InvalidHex),
    }
}
