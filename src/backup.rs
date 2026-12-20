//! Versioned JSON backups for NFC captures.

mod json;

use self::json::{write_string, Json};
use crate::model::{Capture, Meta, ReadIssue, Region};
use crate::ndef::{capture_ndef_bytes, ndef_records, DisplayContent, DisplayRecord};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufWriter, Read, Write};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const SCHEMA_VERSION: u32 = 1;
const MAX_BACKUP_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug)]
pub enum BackupError {
    Io(io::Error),
    InvalidFormat(String),
    UnsupportedSchema(u32),
}

impl BackupError {
    fn format(message: impl Into<String>) -> Self {
        Self::InvalidFormat(message.into())
    }
}

impl fmt::Display for BackupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(formatter, "No se pudo leer el respaldo: {error}"),
            Self::InvalidFormat(message) => write!(formatter, "El archivo no es un respaldo válido: {message}"),
            Self::UnsupportedSchema(version) => {
                write!(formatter, "Esquema de respaldo {version} sin soporte")
            }
        }
    }
}

impl std::error::Error for BackupError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) => Some(error),
            _ => None,
        }
    }
}

pub fn default_directory() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".local/share")))
        .map(|p| p.join("knownfc/backups"))
}

/// A saved backup, described by its file name alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupEntry {
    pub path: PathBuf,
    /// Seconds since the Unix epoch at which the capture was saved.
    pub saved_at: u64,
    pub uid: Option<String>,
}

/// Describe a file named by [`save_capture`]: `capture-<seconds>[-<uid>]-<n>.json`.
pub fn entry_from_path(path: &Path) -> Option<BackupEntry> {
    let name = path.file_name()?.to_str()?.strip_prefix("capture-")?.strip_suffix(".json")?;
    let (name, suffix) = name.rsplit_once('-')?;
    suffix.parse::<u64>().ok()?;
    let (seconds, uid) = match name.split_once('-') {
        Some((seconds, uid)) => (seconds, Some(uid.to_owned())),
        None => (name, None),
    };
    Some(BackupEntry { path: path.to_owned(), saved_at: seconds.parse().ok()?, uid })
}

/// The backups saved in a directory, newest first. A missing directory has none.
pub fn list_backups(directory: &Path) -> Vec<BackupEntry> {
    let mut entries: Vec<_> = fs::read_dir(directory).into_iter().flatten().flatten()
        .filter_map(|entry| entry_from_path(&entry.path()))
        .collect();
    entries.sort_by(|a, b| b.saved_at.cmp(&a.saved_at).then_with(|| b.path.cmp(&a.path)));
    entries
}

/// Save a fully written backup in the selected directory outside the project checkout.
/// A final name is published atomically and any existing entry keeps its original contents.
pub fn save_capture(capture: &Capture, directory: &Path) -> io::Result<PathBuf> {
    let directory = prepare_directory(directory)?;
    let elapsed = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let timestamp: u64 = elapsed.as_millis().try_into().map_err(io::Error::other)?;
    let mut filename = format!("capture-{}", elapsed.as_secs());
    if let Some(uid) = capture.meta.iter().find(|entry| entry.key == "uid") {
        let sanitized: String = uid
            .value
            .chars()
            .take(64)
            .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
            .collect();
        if !sanitized.is_empty() {
            filename.push('-');
            filename.push_str(&sanitized);
        }
    }

    let (temporary, mut file) = TemporaryBackup::create(&directory, timestamp)?;
    {
        let mut writer = LimitedWriter {
            output: BufWriter::new(&mut file),
            remaining: MAX_BACKUP_BYTES,
        };
        write_capture(&mut writer, capture, timestamp)?;
        writer.flush()?;
    }
    file.sync_all()?;
    drop(file);

    // Linking a file in the same directory publishes it without replacing another save.
    for suffix in 0u64.. {
        let path = directory.join(format!("{filename}-{suffix}.json"));
        match fs::hard_link(&temporary.0, &path) {
            Ok(()) => return Ok(path),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!()
}

struct LimitedWriter<W> {
    output: W,
    remaining: u64,
}

impl<W: Write> Write for LimitedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.len() as u64 > self.remaining {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "backup exceeds 16 MiB",
            ));
        }
        let written = self.output.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.output.flush()
    }
}

/// Restore the original capture, including raw wire events and partial read status.
pub fn load_capture(path: &Path) -> Result<Capture, BackupError> {
    let mut bytes = Vec::new();
    File::open(path)
        .map_err(BackupError::Io)?
        .take(MAX_BACKUP_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(BackupError::Io)?;
    if bytes.len() as u64 > MAX_BACKUP_BYTES {
        return Err(BackupError::format("backup exceeds 16 MiB"));
    }
    let text = std::str::from_utf8(&bytes)
        .map_err(|_| BackupError::format("backup must use UTF-8"))?;
    let envelope = Json::parse(text)?;
    if envelope.field("schema_version").is_err() && envelope.field("systems").is_ok() {
        return read_felica_dump(&envelope);
    }
    let schema = envelope.field("schema_version")?.unsigned()?;
    if schema != SCHEMA_VERSION {
        return Err(BackupError::UnsupportedSchema(schema));
    }
    envelope.field("timestamp_unix_ms")?.unsigned::<u64>()?;
    for record in envelope.field("interpreted_ndef")?.array()? {
        validate_interpreted_record(record)?;
    }
    read_capture(envelope.field("capture")?)
}

/// Turn a FeliCa dump written by `nfcprobe` into a capture: one region per block read,
/// named after its system and service, with the block number as the offset.
fn read_felica_dump(dump: &Json) -> Result<Capture, BackupError> {
    let code = |node: &Json, key: &str| -> Result<u16, BackupError> {
        u16::from_str_radix(node.field(key)?.text()?, 16).map_err(|_| BackupError::format(format!("{key} must be a 16-bit hexadecimal code")))
    };
    let mut meta = vec![
        Meta { key: "technology".into(), value: "NFC_F".into() },
        Meta { key: "protocol".into(), value: "T3T".into() },
    ];
    if let Ok(idm) = dump.field("idm").and_then(Json::text) {
        hex_field(dump, "idm")?;
        meta.push(Meta { key: "uid".into(), value: idm.to_uppercase() });
    }
    let mut systems = Vec::new();
    let mut regions = Vec::new();
    for system in dump.field("systems")?.array()? {
        let system_code = code(system, "code")?;
        systems.push(format!("{system_code:04X}"));
        for node in system.field("nodes")?.array()? {
            let Ok(blocks) = node.field("blocks").and_then(Json::array) else { continue };
            let kind = crate::suica::region_kind(system_code, code(node, "code")?);
            for (number, block) in blocks.iter().enumerate() {
                let bytes = parse_hex(block.text().and_then(|text| {
                    if text.len() == 32 && text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                        Ok(text)
                    } else {
                        Err(BackupError::format("a FeliCa block must be 16 bytes of hexadecimal"))
                    }
                })?)?;
                regions.push(Region { kind: kind.clone(), offset: number as u32, bytes });
            }
        }
    }
    meta.push(Meta { key: "felica_systems".into(), value: systems.join(" ") });
    meta.push(Meta { key: "reader".into(), value: "nfcprobe".into() });
    Ok(Capture {
        version: crate::protocol::VERSION,
        board_revision: crate::protocol::BOARD_REVISION.to_owned(),
        meta,
        regions,
        issues: Vec::new(),
        complete: !dump.field("incomplete").and_then(Json::boolean).unwrap_or(false),
        raw_events: Vec::new(),
    })
}

fn validate_interpreted_record(record: &Json) -> Result<(), BackupError> {
    if record.field("tnf")?.unsigned::<u8>()? > 7 {
        return Err(BackupError::format("NDEF type name format is out of range"));
    }
    hex_field(record, "record_type")?;
    if hex_field(record, "raw")?.is_empty() {
        return Err(BackupError::format("NDEF record is missing its raw bytes"));
    }
    let content = record.field("content")?;
    match content.field("kind")?.text()? {
        "text" => {
            content.field("language")?.text()?;
            content.field("text")?.text()?;
        }
        "uri" => {
            content.field("uri")?.text()?;
        }
        "mime" => {
            content.field("media_type")?.text()?;
            hex_field(content, "payload")?;
        }
        "raw" => {}
        _ => return Err(BackupError::format("unknown NDEF content kind")),
    }
    Ok(())
}

fn hex_field<'a>(object: &'a Json, key: &str) -> Result<&'a str, BackupError> {
    let value = object.field(key)?.text()?;
    if value.len() % 2 != 0 || !value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(BackupError::format(format!(
            "{key} must contain pairs of hexadecimal digits"
        )));
    }
    Ok(value)
}

fn prepare_directory(directory: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(directory)?;
    let project = fs::canonicalize(env!("CARGO_MANIFEST_DIR")).ok();
    if let Some(project) = &project {
        let existing = path
            .ancestors()
            .find_map(|ancestor| fs::canonicalize(ancestor).ok());
        if existing.is_some_and(|ancestor| ancestor.starts_with(project)) {
            return Err(inside_checkout());
        }
    }
    fs::create_dir_all(&path)?;
    let canonical = fs::canonicalize(path)?;
    if project.is_some_and(|project| canonical.starts_with(project)) {
        return Err(inside_checkout());
    }
    Ok(canonical)
}

fn inside_checkout() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "backups must be outside the checkout",
    )
}

struct TemporaryBackup(PathBuf);

impl TemporaryBackup {
    fn create(directory: &Path, timestamp: u64) -> io::Result<(Self, File)> {
        static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);
        let mut options = OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        options.mode(0o600);
        loop {
            let sequence = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed);
            let path = directory.join(format!(
                ".capture-{}-{timestamp}-{sequence}.tmp",
                std::process::id()
            ));
            match options.open(&path) {
                Ok(file) => return Ok((Self(path), file)),
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for TemporaryBackup {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn write_capture(output: &mut impl Write, capture: &Capture, timestamp: u64) -> io::Result<()> {
    writeln!(output, "{{\n  \"schema_version\": {SCHEMA_VERSION},")?;
    writeln!(output, "  \"timestamp_unix_ms\": {timestamp},")?;
    writeln!(output, "  \"capture\": {{\n    \"version\": {},", capture.version)?;
    output.write_all(b"    \"board_revision\": ")?;
    write_string(output, &capture.board_revision)?;
    writeln!(output, ",\n    \"complete\": {},", capture.complete)?;

    output.write_all(b"    \"meta\": ")?;
    write_array(output, &capture.meta, 2, |output, entry| {
        output.write_all(b"{\"key\": ")?;
        write_string(output, &entry.key)?;
        output.write_all(b", \"value\": ")?;
        write_string(output, &entry.value)?;
        output.write_all(b"}")
    })?;
    output.write_all(b",\n    \"regions\": ")?;
    write_array(output, &capture.regions, 2, |output, region| {
        output.write_all(b"{\"kind\": ")?;
        write_string(output, &region.kind)?;
        write!(output, ", \"offset\": {}, \"bytes\": ", region.offset)?;
        write_hex(output, &region.bytes)?;
        output.write_all(b"}")
    })?;
    output.write_all(b",\n    \"issues\": ")?;
    write_array(output, &capture.issues, 2, |output, issue| {
        output.write_all(b"{\"code\": ")?;
        write_string(output, &issue.code)?;
        output.write_all(b", \"kind\": ")?;
        write_string(output, &issue.kind)?;
        output.write_all(b"}")
    })?;
    output.write_all(b",\n    \"raw_events\": ")?;
    write_array(output, &capture.raw_events, 2, |output, event| {
        write_string(output, event)
    })?;
    output.write_all(b"\n  },\n  \"interpreted_ndef\": ")?;

    // Assemble only after the raw capture fits the backup limit. Decode one record at a time.
    let ndef = capture_ndef_bytes(capture);
    write_array(output, ndef_records(&ndef), 1, write_interpreted_record)?;
    output.write_all(b"\n}\n")
}

fn write_array<W: Write, T>(
    output: &mut W,
    items: impl IntoIterator<Item = T>,
    depth: usize,
    write_item: impl Fn(&mut W, T) -> io::Result<()>,
) -> io::Result<()> {
    output.write_all(b"[")?;
    let mut empty = true;
    for item in items {
        output.write_all(if empty { b"\n" } else { b",\n" })?;
        empty = false;
        indent(output, depth + 1)?;
        write_item(output, item)?;
    }
    if !empty {
        output.write_all(b"\n")?;
        indent(output, depth)?;
    }
    output.write_all(b"]")
}

fn indent(output: &mut impl Write, depth: usize) -> io::Result<()> {
    for _ in 0..depth {
        output.write_all(b"  ")?;
    }
    Ok(())
}

fn read_capture(capture: &Json) -> Result<Capture, BackupError> {
    let meta = capture
        .field("meta")?
        .array()?
        .iter()
        .map(|entry| {
            Ok::<_, BackupError>(Meta {
                key: entry.field("key")?.text()?.to_owned(),
                value: entry.field("value")?.text()?.to_owned(),
            })
        })
        .collect::<Result<_, _>>()?;
    let regions = capture
        .field("regions")?
        .array()?
        .iter()
        .map(|entry| {
            Ok::<_, BackupError>(Region {
                kind: entry.field("kind")?.text()?.to_owned(),
                offset: entry.field("offset")?.unsigned()?,
                bytes: parse_hex(hex_field(entry, "bytes")?)?,
            })
        })
        .collect::<Result<_, _>>()?;
    let issues = capture
        .field("issues")?
        .array()?
        .iter()
        .map(|entry| {
            Ok::<_, BackupError>(ReadIssue {
                code: entry.field("code")?.text()?.to_owned(),
                kind: entry.field("kind")?.text()?.to_owned(),
            })
        })
        .collect::<Result<_, _>>()?;
    let raw_events = capture
        .field("raw_events")?
        .array()?
        .iter()
        .map(|event| event.text().map(str::to_owned))
        .collect::<Result<_, _>>()?;
    Ok(Capture {
        version: capture.field("version")?.unsigned()?,
        board_revision: capture.field("board_revision")?.text()?.to_owned(),
        meta,
        regions,
        issues,
        complete: capture.field("complete")?.boolean()?,
        raw_events,
    })
}

fn write_interpreted_record(output: &mut impl Write, record: DisplayRecord) -> io::Result<()> {
    write!(output, "{{\"tnf\": {}, \"record_type\": ", record.tnf)?;
    write_hex(output, &record.record_type)?;
    output.write_all(b", \"raw\": ")?;
    write_hex(output, &record.raw)?;
    output.write_all(b", \"content\": {")?;
    match record.content {
        DisplayContent::Text { language, text } => {
            output.write_all(b"\"kind\": \"text\", \"language\": ")?;
            write_string(output, &language)?;
            output.write_all(b", \"text\": ")?;
            write_string(output, &text)?;
        }
        DisplayContent::Uri(uri) => {
            output.write_all(b"\"kind\": \"uri\", \"uri\": ")?;
            write_string(output, &uri)?;
        }
        DisplayContent::Mime { media_type, payload } => {
            output.write_all(b"\"kind\": \"mime\", \"media_type\": ")?;
            write_string(output, &media_type)?;
            output.write_all(b", \"payload\": ")?;
            write_hex(output, &payload)?;
        }
        DisplayContent::Raw => output.write_all(b"\"kind\": \"raw\"")?,
    }
    output.write_all(b"}}")
}

fn write_hex(output: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    const DIGITS: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = [0; 4096];
    output.write_all(b"\"")?;
    for chunk in bytes.chunks(encoded.len() / 2) {
        for (&byte, pair) in chunk.iter().zip(encoded.chunks_exact_mut(2)) {
            pair[0] = DIGITS[usize::from(byte >> 4)];
            pair[1] = DIGITS[usize::from(byte & 0x0f)];
        }
        output.write_all(&encoded[..chunk.len() * 2])?;
    }
    output.write_all(b"\"")
}

fn parse_hex(bytes: &str) -> Result<Vec<u8>, BackupError> {
    (0..bytes.len())
        .step_by(2)
        .map(|index| {
            u8::from_str_radix(&bytes[index..index + 2], 16)
                .map_err(|_| BackupError::format("invalid hexadecimal region bytes"))
        })
        .collect()
}
