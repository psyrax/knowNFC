//! Lossless interpretation of NFC Forum NDEF message bytes.

use crate::model::Capture;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DisplayRecord {
    /// The NDEF Type Name Format from the first record header.
    pub tnf: u8,
    /// The record's type bytes, including any partial type from a truncated record.
    pub record_type: Vec<u8>,
    /// The original encoded record, including framing and any continuation chunks.
    pub raw: Vec<u8>,
    pub content: DisplayContent,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DisplayContent {
    Text {
        language: String,
        text: String,
    },
    Uri(String),
    Mime {
        media_type: String,
        payload: Vec<u8>,
    },
    Raw,
}

const MESSAGE_BEGIN: u8 = 0x80;
const MESSAGE_END: u8 = 0x40;
const CHUNK: u8 = 0x20;
const SHORT: u8 = 0x10;
const HAS_ID: u8 = 0x08;
const TNF_MASK: u8 = 0x07;
const TNF_UNCHANGED: u8 = 0x06;

/// Decode the contiguous NDEF byte range starting at offset zero.
/// Bytes beyond any gap remain available in the original capture's regions.
pub fn decode_capture_ndef(capture: &Capture) -> Vec<DisplayRecord> {
    decode_ndef(&capture_ndef_bytes(capture))
}

pub(crate) fn capture_ndef_bytes(capture: &Capture) -> Vec<u8> {
    let mut regions: Vec<_> = capture
        .regions
        .iter()
        .filter(|region| region.kind == "NDEF")
        .collect();
    regions.sort_by_key(|region| region.offset);

    let mut bytes = Vec::new();
    for region in regions {
        if usize::try_from(region.offset).ok() != Some(bytes.len()) {
            break;
        }
        bytes.extend(&region.bytes);
    }
    bytes
}

/// Decode one NDEF message. Concatenating the returned `raw` fields recovers the input.
pub fn decode_ndef(bytes: &[u8]) -> Vec<DisplayRecord> {
    ndef_records(bytes).collect()
}

pub(crate) fn ndef_records(mut bytes: &[u8]) -> impl Iterator<Item = DisplayRecord> + '_ {
    let mut first = true;
    let mut ended = false;
    std::iter::from_fn(move || {
        let &header = bytes.first()?;
        let start = bytes;
        let tnf = header & TNF_MASK;
        let layout = Layout::read(bytes);
        let mut record = DisplayRecord {
            tnf,
            record_type: layout.map_or_else(Vec::new, |layout| layout.record_type.to_vec()),
            raw: Vec::new(),
            content: DisplayContent::Raw,
        };
        let Some(frame) = layout.and_then(Layout::frame) else {
            record.raw = bytes.to_vec();
            bytes = &[];
            return Some(record);
        };

        bytes = frame.rest;
        let mut last_header = header;
        let mut valid = !ended
            && (header & MESSAGE_BEGIN != 0) == first
            && tnf != TNF_UNCHANGED;
        first = false;
        let mut chunked_payload = Vec::new();
        if header & CHUNK != 0 {
            chunked_payload.extend(frame.payload);
            while last_header & CHUNK != 0 {
                if last_header & MESSAGE_END != 0 {
                    valid = false;
                    break;
                }
                let Some(chunk) = Layout::read(bytes).and_then(Layout::frame) else {
                    valid = false;
                    bytes = &[];
                    break;
                };
                if chunk.header & (MESSAGE_BEGIN | HAS_ID | TNF_MASK) != TNF_UNCHANGED
                    || !chunk.record_type.is_empty()
                {
                    valid = false;
                    break;
                }
                chunked_payload.extend(chunk.payload);
                last_header = chunk.header;
                bytes = chunk.rest;
            }
        }

        ended |= last_header & MESSAGE_END != 0;
        valid &= !bytes.is_empty() || ended;
        if valid {
            let payload = if header & CHUNK != 0 {
                &chunked_payload
            } else {
                frame.payload
            };
            record.content =
                interpret(tnf, &record.record_type, payload).unwrap_or(DisplayContent::Raw);
        }
        record.raw = start[..start.len() - bytes.len()].to_vec();
        Some(record)
    })
}

#[derive(Clone, Copy)]
struct Layout<'a> {
    header: u8,
    record_type: &'a [u8],
    complete_type: bool,
    id_len: usize,
    payload_len: usize,
    tail: &'a [u8],
}

struct Frame<'a> {
    header: u8,
    record_type: &'a [u8],
    payload: &'a [u8],
    rest: &'a [u8],
}

impl<'a> Layout<'a> {
    fn read(bytes: &'a [u8]) -> Option<Self> {
        let (&header, tail) = bytes.split_first()?;
        let (&type_len, mut tail) = tail.split_first()?;
        let payload_len = if header & SHORT != 0 {
            let (&length, next) = tail.split_first()?;
            tail = next;
            usize::from(length)
        } else {
            let length = u32::from_be_bytes(tail.get(..4)?.try_into().ok()?);
            tail = &tail[4..];
            usize::try_from(length).ok()?
        };
        let id_len = if header & HAS_ID != 0 {
            let (&length, next) = tail.split_first()?;
            tail = next;
            usize::from(length)
        } else {
            0
        };
        let available_type_len = usize::from(type_len).min(tail.len());
        let (record_type, tail) = tail.split_at(available_type_len);
        Some(Self {
            header,
            record_type,
            complete_type: available_type_len == usize::from(type_len),
            id_len,
            payload_len,
            tail,
        })
    }

    fn frame(self) -> Option<Frame<'a>> {
        if !self.complete_type {
            return None;
        }
        let tail = self.tail.get(self.id_len..)?;
        let payload = tail.get(..self.payload_len)?;
        Some(Frame {
            header: self.header,
            record_type: self.record_type,
            payload,
            rest: &tail[self.payload_len..],
        })
    }
}

fn interpret(tnf: u8, record_type: &[u8], payload: &[u8]) -> Option<DisplayContent> {
    match (tnf, record_type) {
        (1, b"T") => decode_text(payload),
        (1, b"U") => {
            let (&code, suffix) = payload.split_first()?;
            let prefix = URI_PREFIXES.get(usize::from(code))?;
            let uri = format!("{prefix}{}", std::str::from_utf8(suffix).ok()?);
            uri_value(uri)
        }
        (2, _) => {
            let media_type = std::str::from_utf8(record_type).ok()?;
            let (kind, subtype) = media_type.split_once('/')?;
            if !mime_token(kind) || !mime_token(subtype) {
                return None;
            }
            Some(DisplayContent::Mime {
                media_type: media_type.to_owned(),
                payload: payload.to_vec(),
            })
        }
        (3, _) => {
            let uri = std::str::from_utf8(record_type).ok()?;
            if !is_absolute_uri(uri) {
                return None;
            }
            Some(DisplayContent::Uri(uri.to_owned()))
        }
        _ => None,
    }
}

fn mime_token(value: &str) -> bool {
    !value.is_empty()
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte))
}

fn uri_value(uri: String) -> Option<DisplayContent> {
    if uri.is_empty() || uri.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return None;
    }
    Some(DisplayContent::Uri(uri))
}

// RFC 3986 absolute-URI syntax, without scheme-specific requirements.
fn is_absolute_uri(uri: &str) -> bool {
    let Some((scheme, remainder)) = uri.split_once(':') else {
        return false;
    };
    let mut scheme = scheme.bytes();
    if !scheme.next().is_some_and(|byte| byte.is_ascii_alphabetic())
        || !scheme.all(|byte| byte.is_ascii_alphanumeric() || b"+-.".contains(&byte))
    {
        return false;
    }

    let (hierarchy, query) = remainder.split_once('?').unwrap_or((remainder, ""));
    let path = if let Some(authority_and_path) = hierarchy.strip_prefix("//") {
        let end = authority_and_path.find('/').unwrap_or(authority_and_path.len());
        let (authority, path) = authority_and_path.split_at(end);
        if !valid_uri_authority(authority) {
            return false;
        }
        path
    } else {
        hierarchy
    };
    valid_uri_component(path, b":@/") && valid_uri_component(query, b":@/?")
}

fn valid_uri_authority(authority: &str) -> bool {
    let host_and_port = if let Some((userinfo, host_and_port)) = authority.split_once('@') {
        if !valid_uri_component(userinfo, b":") {
            return false;
        }
        host_and_port
    } else {
        authority
    };

    if let Some(literal_and_port) = host_and_port.strip_prefix('[') {
        let Some((literal, port)) = literal_and_port.split_once(']') else {
            return false;
        };
        let valid_port = port.is_empty()
            || port
                .strip_prefix(':')
                .is_some_and(|port| port.bytes().all(|byte| byte.is_ascii_digit()));
        valid_port && (literal.parse::<std::net::Ipv6Addr>().is_ok() || valid_ip_future(literal))
    } else {
        let (host, port) = host_and_port.split_once(':').unwrap_or((host_and_port, ""));
        valid_uri_component(host, b"") && port.bytes().all(|byte| byte.is_ascii_digit())
    }
}

fn valid_ip_future(literal: &str) -> bool {
    let Some((version, address)) = literal.strip_prefix(['v', 'V']).and_then(|body| body.split_once('.')) else {
        return false;
    };
    !version.is_empty()
        && version.bytes().all(|byte| byte.is_ascii_hexdigit())
        && !address.is_empty()
        && address.bytes().all(|byte| is_uri_base_byte(byte) || byte == b':')
}

fn valid_uri_component(component: &str, extra: &[u8]) -> bool {
    let mut bytes = component.bytes();
    while let Some(byte) = bytes.next() {
        if byte == b'%' {
            if !(0..2).all(|_| bytes.next().is_some_and(|digit| digit.is_ascii_hexdigit())) {
                return false;
            }
        } else if !is_uri_base_byte(byte) && !extra.contains(&byte) {
            return false;
        }
    }
    true
}

fn is_uri_base_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=".contains(&byte)
}

fn decode_text(payload: &[u8]) -> Option<DisplayContent> {
    let (&status, bytes) = payload.split_first()?;
    if status & 0x40 != 0 {
        return None;
    }
    let language_len = usize::from(status & 0x3f);
    let language = bytes.get(..language_len)?;
    if !language
        .iter()
        .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    {
        return None;
    }
    let text = &bytes[language_len..];
    let text = if status & 0x80 == 0 {
        std::str::from_utf8(text).ok()?.to_owned()
    } else {
        let (little_endian, text) = match text {
            [0xff, 0xfe, rest @ ..] => (true, rest),
            [0xfe, 0xff, rest @ ..] => (false, rest),
            _ => (false, text),
        };
        let pairs = text.chunks_exact(2);
        if !pairs.remainder().is_empty() {
            return None;
        }
        char::decode_utf16(pairs.map(|pair| {
            let unit = [pair[0], pair[1]];
            if little_endian {
                u16::from_le_bytes(unit)
            } else {
                u16::from_be_bytes(unit)
            }
        }))
        .collect::<Result<String, _>>()
        .ok()?
    };
    Some(DisplayContent::Text {
        language: std::str::from_utf8(language).ok()?.to_owned(),
        text,
    })
}

const URI_PREFIXES: &[&str] = &[
    "",
    "http://www.",
    "https://www.",
    "http://",
    "https://",
    "tel:",
    "mailto:",
    "ftp://anonymous:anonymous@",
    "ftp://ftp.",
    "ftps://",
    "sftp://",
    "smb://",
    "nfs://",
    "ftp://",
    "dav://",
    "news:",
    "telnet://",
    "imap:",
    "rtsp://",
    "urn:",
    "pop:",
    "sip:",
    "sips:",
    "tftp:",
    "btspp://",
    "btl2cap://",
    "btgoep://",
    "tcpobex://",
    "irdaobex://",
    "file://",
    "urn:epc:id:",
    "urn:epc:tag:",
    "urn:epc:pat:",
    "urn:epc:raw:",
    "urn:epc:",
    "urn:nfc:",
];
