//! XIXEI X7 card reader/writer: a PN532 behind vendor-framed USB HID reports.
//!
//! Every report is 64 bytes: a direction byte (`01` to the reader, `02` from it),
//! the frame length, a little-endian counter, the payload, the inverted byte sum
//! of everything before it, and a closing `FE` (to the reader) or `FD` (from it).
//! Payloads are ACR122-style pseudo-APDUs; `FF 00 00 00 Lc D4 …` carries a PN532
//! command and the answer comes back as `D5 … 90 00`.

use crate::{model::Capture, protocol::parse_capture};
use std::{fmt::Write as _, fs::{self, File, OpenOptions}, io::{self, Read, Write}, os::fd::AsRawFd, path::Path, time::Duration};

const HID_ID: &str = "HID_ID=0003:00002518:00006022";
const REPORT_BYTES: usize = 64;
const MAX_PAYLOAD: usize = 48;
const ANSWER_TIMEOUT: Duration = Duration::from_secs(6);

/// Keys published by NXP and the NFC Forum: factory default, MAD, NDEF and blank.
pub const WELL_KNOWN_KEYS: [[u8; 6]; 5] = [
    [0xFF; 6],
    [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5],
    [0xD3, 0xF7, 0xD3, 0xF7, 0xD3, 0xF7],
    [0x00; 6],
    [0xB0, 0xB1, 0xB2, 0xB3, 0xB4, 0xB5],
];

/// One 64-byte exchange with the reader.
pub trait Port {
    fn send(&mut self, report: &[u8; REPORT_BYTES]) -> io::Result<()>;
    fn receive(&mut self, timeout: Duration) -> io::Result<[u8; REPORT_BYTES]>;
}

/// The reader's hidraw device nodes, when it is in reader mode.
pub fn devices() -> Vec<String> {
    let mut found: Vec<_> = fs::read_dir("/sys/class/hidraw").into_iter().flatten().flatten()
        .filter(|entry| fs::read_to_string(entry.path().join("device/uevent")).is_ok_and(|text| text.contains(HID_ID)))
        .map(|entry| Path::new("/dev").join(entry.file_name()).display().to_string())
        .collect();
    found.sort();
    found
}

/// True for a path that [`devices`] would list.
pub fn is_device(path: &Path) -> bool {
    path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with("hidraw"))
}

pub struct HidRaw(File);

impl HidRaw {
    pub fn open(path: &Path) -> io::Result<Self> {
        OpenOptions::new().read(true).write(true).open(path).map(Self).map_err(|error| {
            let hint = if error.kind() == io::ErrorKind::PermissionDenied { ". Ejecuta: sudo bash scripts/permisos-xixei.sh" } else { "" };
            io::Error::new(error.kind(), format!("No se pudo abrir {}: {error}{hint}", path.display()))
        })
    }

    fn readable(&self, timeout: Duration) -> io::Result<bool> {
        let mut poll = libc::pollfd { fd: self.0.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: `poll` points at one valid pollfd for the duration of the call.
        match unsafe { libc::poll(&mut poll, 1, timeout.as_millis().try_into().unwrap_or(i32::MAX)) } {
            -1 => Err(io::Error::last_os_error()),
            ready => Ok(ready > 0),
        }
    }
}

impl Port for HidRaw {
    fn send(&mut self, report: &[u8; REPORT_BYTES]) -> io::Result<()> {
        while self.readable(Duration::ZERO)? {
            self.0.read(&mut [0; REPORT_BYTES])?; // an answer nobody waited for
        }
        let mut numbered = [0u8; REPORT_BYTES + 1]; // report ID 0 goes first
        numbered[1..].copy_from_slice(report);
        self.0.write_all(&numbered)
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<[u8; REPORT_BYTES]> {
        if !self.readable(timeout)? {
            return Err(io::Error::new(io::ErrorKind::TimedOut, "El lector no respondió a tiempo"));
        }
        let mut report = [0u8; REPORT_BYTES];
        self.0.read(&mut report)?;
        Ok(report)
    }
}

fn checksum(bytes: &[u8]) -> u8 {
    !bytes.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte))
}

/// Frame a payload of at most 48 bytes for the reader.
pub fn encode_frame(counter: u16, payload: &[u8]) -> [u8; REPORT_BYTES] {
    assert!(payload.len() <= MAX_PAYLOAD, "payload fits one report");
    let mut report = [0u8; REPORT_BYTES];
    report[0] = 0x01;
    report[1] = payload.len() as u8 + 6;
    report[2..4].copy_from_slice(&counter.to_le_bytes());
    report[4..4 + payload.len()].copy_from_slice(payload);
    report[4 + payload.len()] = checksum(&report[..4 + payload.len()]);
    report[5 + payload.len()] = 0xFE;
    report
}

/// The payload of a frame sent in the given direction (`01` to the reader, `02` from it).
pub fn decode_frame(report: &[u8], direction: u8) -> io::Result<&[u8]> {
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "El lector envió un paquete que no se entiende");
    let length = usize::from(*report.get(1).ok_or_else(invalid)?);
    let closing = if direction == 0x01 { 0xFE } else { 0xFD };
    if report[0] != direction || !(6..=report.len()).contains(&length)
        || report[length - 1] != closing || report[length - 2] != checksum(&report[..length - 2])
    {
        return Err(invalid());
    }
    Ok(&report[4..length - 2])
}

/// A card the PN532 has selected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    /// SENS_RES as the PN532 reports it, most significant byte first.
    pub atqa: [u8; 2],
    pub sak: u8,
    pub uid: Vec<u8>,
}

pub struct Session<P> {
    port: P,
    counter: u16,
}

impl<P: Port> Session<P> {
    pub fn new(port: P) -> Self {
        Self { port, counter: 0 }
    }

    fn command(&mut self, payload: &[u8]) -> io::Result<Vec<u8>> {
        self.port.send(&encode_frame(self.counter, payload))?;
        let expected = self.counter.wrapping_add(1).to_le_bytes();
        self.counter = self.counter.wrapping_add(2);
        loop {
            let report = self.port.receive(ANSWER_TIMEOUT)?;
            // A late answer to an earlier command carries that command's counter.
            if report[2..4] == expected {
                return decode_frame(&report, 0x02).map(<[u8]>::to_vec);
            }
        }
    }

    /// Run one PN532 command and return its answer without the `D5 xx … 90 00` envelope.
    fn pn532(&mut self, command: &[u8]) -> io::Result<Vec<u8>> {
        let mut payload = vec![0xFF, 0x00, 0x00, 0x00, command.len() as u8 + 1, 0xD4];
        payload.extend_from_slice(command);
        let answer = self.command(&payload)?;
        match answer.as_slice() {
            [0xD5, code, body @ .., 0x90, 0x00] if *code == command[0] + 1 => Ok(body.to_vec()),
            // The reader's own "nothing happened", as when no card answers.
            [0xD5, _, 0x63, 0x00] | [0x63, 0x00] => Err(io::Error::new(io::ErrorKind::NotFound, "El lector no obtuvo respuesta de la tarjeta")),
            _ => Err(io::Error::new(io::ErrorKind::InvalidData, "El lector rechazó la orden")),
        }
    }

    /// The reader's model name, such as `XIXEI X7-B`.
    pub fn model(&mut self) -> io::Result<String> {
        self.text(0x68)
    }

    pub fn serial(&mut self) -> io::Result<String> {
        self.text(0x69)
    }

    fn text(&mut self, code: u8) -> io::Result<String> {
        let answer = self.command(&[0xFF, 0x00, code])?;
        let end = answer.iter().position(|byte| *byte == 0).unwrap_or(answer.len());
        Ok(String::from_utf8_lossy(&answer[..end]).into_owned())
    }

    /// Give up on an absent card after a few tries instead of waiting forever.
    fn limit_retries(&mut self) -> io::Result<()> {
        self.pn532(&[0x32, 0x05, 0xFF, 0x01, 0x02]).map(drop)
    }

    /// Select the ISO 14443-A card on the reader, if there is one.
    pub fn select(&mut self) -> io::Result<Option<Target>> {
        let answer = match self.pn532(&[0x4A, 0x01, 0x00]) {
            Err(error) if matches!(error.kind(), io::ErrorKind::TimedOut | io::ErrorKind::NotFound) => return Ok(None),
            other => other?,
        };
        Ok(match answer.as_slice() {
            [1, _, atqa_high, atqa_low, sak, length, rest @ ..] if rest.len() >= usize::from(*length) => Some(Target {
                atqa: [*atqa_high, *atqa_low],
                sak: *sak,
                uid: rest[..usize::from(*length)].to_vec(),
            }),
            _ => None,
        })
    }

    /// Send bytes to the selected card. `Ok(None)` means the card refused or left.
    fn exchange(&mut self, data: &[u8]) -> io::Result<Option<Vec<u8>>> {
        let mut command = vec![0x40, 0x01];
        command.extend_from_slice(data);
        let answer = match self.pn532(&command) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            other => other?,
        };
        Ok(match answer.split_first() {
            Some((status, body)) if status & 0x3F == 0 => Some(body.to_vec()),
            _ => None,
        })
    }

    /// Open a MIFARE Classic sector with one key. A refusal leaves the card
    /// halted, so it is selected again for the next attempt.
    fn authenticate(&mut self, target: &Target, block: u8, key_b: bool, key: &[u8; 6]) -> io::Result<bool> {
        let mut data = vec![if key_b { 0x61 } else { 0x60 }, block];
        data.extend_from_slice(key);
        data.extend_from_slice(&target.uid[target.uid.len().saturating_sub(4)..]);
        if self.exchange(&data)?.is_some() {
            return Ok(true);
        }
        self.select()?;
        Ok(false)
    }

    fn read_16(&mut self, block: u8) -> io::Result<Option<Vec<u8>>> {
        Ok(self.exchange(&[0x30, block])?.filter(|bytes| bytes.len() == 16))
    }

    fn write_16(&mut self, block: u8, bytes: &[u8; 16]) -> io::Result<bool> {
        let mut data = vec![0xA0, block];
        data.extend_from_slice(bytes);
        Ok(self.exchange(&data)?.is_some())
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02X}");
        text
    })
}

/// Blocks in each sector of a MIFARE Classic, by the SAK it answers with.
pub fn classic_sectors(sak: u8) -> Vec<u8> {
    match sak {
        0x09 => vec![4; 5],
        0x18 => [vec![4; 32], vec![16; 8]].concat(),
        _ => vec![4; 16],
    }
}

/// Wire frames of one read, in the grammar of [`crate::protocol`].
pub(crate) struct Frames {
    pub(crate) text: String,
    pub(crate) bytes: usize,
    pub(crate) issues: usize,
}

impl Frames {
    pub(crate) fn new() -> Self {
        Frames { text: "BEGIN 1 1\n".into(), bytes: 0, issues: 0 }
    }

    /// Close the read: complete when nothing was reported missing.
    pub(crate) fn finish(mut self) -> String {
        let status = if self.issues == 0 { "complete" } else { "partial" };
        let _ = writeln!(self.text, "END 1 {status} {}", self.bytes);
        self.text
    }

    /// One answer of any size, split into lines the protocol accepts.
    pub(crate) fn file(&mut self, kind: &str, bytes: &[u8]) {
        for (index, chunk) in bytes.chunks(128).enumerate() {
            self.data(kind, index * 128, chunk);
        }
    }

    pub(crate) fn meta(&mut self, key: &str, value: &str) {
        let _ = writeln!(self.text, "META 1 {key} {value}");
    }

    pub(crate) fn data(&mut self, kind: &str, offset: usize, bytes: &[u8]) {
        let _ = writeln!(self.text, "DATA 1 {kind} {offset} {}", hex(bytes));
        self.bytes += bytes.len();
    }

    pub(crate) fn issue(&mut self, code: &str, kind: &str) {
        let _ = writeln!(self.text, "ERROR 1 {code} {kind}");
        self.issues += 1;
    }
}

fn read_classic<P: Port>(session: &mut Session<P>, target: &Target, frames: &mut Frames) -> io::Result<()> {
    let mut keys = WELL_KNOWN_KEYS.to_vec();
    let mut first = 0usize;
    for (sector, &blocks) in classic_sectors(target.sak).iter().enumerate() {
        let mut read = vec![false; usize::from(blocks)];
        for key_b in [false, true] {
            let mut opened = None;
            for (index, key) in keys.iter().enumerate() {
                if session.authenticate(target, first as u8, key_b, key)? {
                    opened = Some(index);
                    break;
                }
            }
            let Some(index) = opened else { continue };
            let key = keys.remove(index);
            keys.insert(0, key); // cards tend to repeat their keys
            frames.data(if key_b { "MFC_KEY_B" } else { "MFC_KEY_A" }, sector, &key);
            for offset in 0..usize::from(blocks) {
                if read[offset] {
                    continue;
                }
                match session.read_16((first + offset) as u8)? {
                    Some(bytes) => {
                        frames.data("MFC_BLOCK", first + offset, &bytes);
                        read[offset] = true;
                    }
                    // A block this key may not read; reopen the sector for the rest.
                    None => {
                        session.select()?;
                        if !session.authenticate(target, first as u8, key_b, &key)? {
                            break;
                        }
                    }
                }
            }
        }
        if read.contains(&false) {
            frames.issue("DENIED", &format!("MFC_SECTOR_{sector:02}"));
        }
        first += usize::from(blocks);
    }
    Ok(())
}

/// Read a Type 2 tag with `read_16`, which returns the four pages starting at
/// the one asked for, or nothing when the tag refuses.
pub(crate) fn read_type2(mut read_16: impl FnMut(u8) -> io::Result<Option<Vec<u8>>>, frames: &mut Frames) -> io::Result<()> {
    let mut pages: Vec<[u8; 4]> = Vec::new();
    while pages.len() < 256 {
        let Some(chunk) = read_16(pages.len() as u8)? else { break };
        pages.extend(chunk.chunks_exact(4).map(|page| [page[0], page[1], page[2], page[3]]));
    }
    // A read near the end wraps around to page 0; drop the wrapped pages.
    for extra in 1..=3 {
        if pages.len() > 4 + extra && pages[pages.len() - extra..] == pages[..extra] {
            pages.truncate(pages.len() - extra);
            break;
        }
    }
    for (number, page) in pages.iter().enumerate() {
        frames.data("T2_PAGE", number, page);
    }
    let Some(capability) = pages.get(3) else {
        frames.issue("DENIED", "T2_PAGE");
        return Ok(());
    };
    if pages.len() < 4 + usize::from(capability[2]) * 2 {
        frames.issue("DENIED", "T2_PAGE"); // fewer pages than the card declares
    }
    let memory: Vec<u8> = pages[4..].concat();
    let mut at = 0;
    while at + 1 < memory.len() {
        let (tag, length) = (memory[at], usize::from(memory[at + 1]));
        match tag {
            0x00 => at += 1,
            0xFE => break,
            0x03 if capability[0] == 0xE1 => {
                let (start, length) = if length == 0xFF && at + 3 < memory.len() {
                    (at + 4, usize::from(u16::from_be_bytes([memory[at + 2], memory[at + 3]])))
                } else {
                    (at + 2, length)
                };
                let message = &memory[start.min(memory.len())..(start + length).min(memory.len())];
                for (index, chunk) in message.chunks(64).enumerate() {
                    frames.data("NDEF", index * 64, chunk);
                }
                break;
            }
            _ => at += 2 + length,
        }
    }
    Ok(())
}

/// Read the card on the reader into wire frames. Sectors of a MIFARE Classic
/// are opened only with [`WELL_KNOWN_KEYS`].
fn read_frames<P: Port>(session: &mut Session<P>) -> io::Result<String> {
    let model = session.model()?;
    let serial = session.serial()?;
    session.limit_retries()?;
    let mut frames = Frames { text: "BEGIN 1 1\n".into(), bytes: 0, issues: 0 };
    let Some(target) = session.select()? else {
        frames.issue("NO_TAG", "NDEF");
        return Ok(frames.text + "END 1 partial 0\n");
    };
    let token = |text: &str| text.split_whitespace().collect::<Vec<_>>().join("_");
    frames.meta("reader", &token(&model));
    if !serial.is_empty() {
        frames.meta("reader_serial", &token(&serial));
    }
    let protocol = match target.sak {
        sak if sak & 0x08 != 0 => "MIFARE",
        sak if sak & 0x20 != 0 => "ISO_DEP",
        0x00 => "T2T",
        _ => "UNKNOWN",
    };
    frames.meta("technology", "NFC_A");
    frames.meta("protocol", protocol);
    frames.meta("uid", &hex(&target.uid));
    frames.meta("atqa", &hex(&[target.atqa[1], target.atqa[0]])); // as the BomberCat reports it
    frames.meta("sak", &hex(&[target.sak]));
    match protocol {
        "MIFARE" => read_classic(session, &target, &mut frames)?,
        "T2T" => read_type2(|page| session.read_16(page), &mut frames)?,
        _ => frames.issue("UNSUPPORTED", "NDEF"),
    }
    let status = if frames.issues == 0 { "complete" } else { "partial" };
    let _ = writeln!(frames.text, "END 1 {status} {}", frames.bytes);
    Ok(frames.text)
}

pub fn read_card(path: &Path) -> io::Result<crate::device::Reading> {
    read_card_from(HidRaw::open(path)?)
}

pub fn read_card_from<P: Port>(port: P) -> io::Result<crate::device::Reading> {
    let mut session = Session::new(port);
    let model = session.model()?;
    let frames = read_frames(&mut session)?;
    let mut capture = parse_capture(frames.as_bytes(), 1).map_err(io::Error::other)?;
    capture.board_revision = model;
    Ok(crate::device::Reading { capture, interruption: None })
}

/// True for the last block of a MIFARE Classic sector, which holds its keys and access rules.
pub fn is_trailer(block: u8) -> bool {
    if block < 128 { block % 4 == 3 } else { block % 16 == 15 }
}

/// The blocks of a MIFARE Classic capture that can be copied to another card:
/// its data. Block 0 belongs to the chip maker and trailers hold keys and
/// access rules, where one wrong byte closes a sector for good.
pub fn classic_data_blocks(capture: &Capture) -> Vec<(u8, [u8; 16])> {
    let mut blocks: Vec<_> = capture.regions.iter()
        .filter(|region| region.kind == "MFC_BLOCK")
        .filter_map(|region| Some((u8::try_from(region.offset).ok()?, <[u8; 16]>::try_from(region.bytes.as_slice()).ok()?)))
        .filter(|(block, _)| *block != 0 && !is_trailer(*block))
        .collect();
    blocks.sort_by_key(|(block, _)| *block);
    blocks
}

/// What happened to each block of a write.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteReport {
    /// Written and read back equal.
    pub written: Vec<u8>,
    /// Already held the wanted bytes; left alone.
    pub unchanged: Vec<u8>,
    /// Not written: the sector did not open, or the card refused or kept other bytes.
    pub refused: Vec<u8>,
}

/// The card on the reader, without reading its contents.
pub fn identify(path: &Path) -> io::Result<Option<Target>> {
    identify_from(HidRaw::open(path)?)
}

pub fn identify_from<P: Port>(port: P) -> io::Result<Option<Target>> {
    let mut session = Session::new(port);
    session.model()?;
    session.limit_retries()?;
    session.select()
}

pub fn write_classic(path: &Path, blocks: &[(u8, [u8; 16])], expected_uid: &[u8]) -> io::Result<WriteReport> {
    write_classic_from(HidRaw::open(path)?, blocks, expected_uid)
}

/// Write data blocks to the MIFARE Classic on the reader, opening its sectors
/// with [`WELL_KNOWN_KEYS`] and reading every block back. Refuses block 0,
/// trailers, and any card other than the one with `expected_uid`.
pub fn write_classic_from<P: Port>(port: P, blocks: &[(u8, [u8; 16])], expected_uid: &[u8]) -> io::Result<WriteReport> {
    let refuse = |text: &str| io::Error::new(io::ErrorKind::InvalidInput, text.to_owned());
    if blocks.iter().any(|(block, _)| *block == 0 || is_trailer(*block)) {
        return Err(refuse("Solo se escriben bloques de datos, no el bloque 0 ni los de claves"));
    }
    let mut session = Session::new(port);
    session.model()?;
    session.limit_retries()?;
    let target = session.select()?.ok_or_else(|| refuse("No hay una tarjeta sobre el lector"))?;
    if target.uid != expected_uid {
        return Err(refuse("La tarjeta sobre el lector no es la que se confirmó"));
    }
    if target.sak & 0x08 == 0 {
        return Err(refuse("La tarjeta sobre el lector no es una MIFARE Classic"));
    }
    let size: usize = classic_sectors(target.sak).iter().map(|blocks| usize::from(*blocks)).sum();
    let sector_of = |block: u8| if block < 128 { block / 4 } else { 32 + (block - 128) / 16 };
    let mut report = WriteReport::default();
    let mut pending: Vec<(u8, [u8; 16])> = blocks.to_vec();
    pending.sort_by_key(|(block, _)| *block);
    while let Some(&(first, _)) = pending.first() {
        let sector = sector_of(first);
        let (mut mine, rest): (Vec<_>, Vec<_>) = pending.into_iter().partition(|(block, _)| sector_of(*block) == sector);
        pending = rest;
        if usize::from(first) >= size {
            report.refused.extend(mine.iter().map(|(block, _)| *block));
            continue;
        }
        // Key A first; whatever it may not write gets one try with key B.
        for key_b in [false, true] {
            let mut opened = false;
            for key in &WELL_KNOWN_KEYS {
                if session.authenticate(&target, first, key_b, key)? {
                    opened = true;
                    break;
                }
            }
            if !opened {
                continue;
            }
            let mut left = Vec::new();
            for (index, (block, wanted)) in mine.iter().enumerate() {
                if session.read_16(*block)?.is_some_and(|held| held == wanted) {
                    report.unchanged.push(*block);
                } else if session.write_16(*block, wanted)? && session.read_16(*block)?.is_some_and(|held| held == wanted) {
                    report.written.push(*block);
                } else {
                    // The card halted on the refusal; the other key gets the rest.
                    left.extend_from_slice(&mine[index..]);
                    session.select()?;
                    break;
                }
            }
            mine = left;
            if mine.is_empty() {
                break;
            }
        }
        report.refused.extend(mine.iter().map(|(block, _)| *block));
    }
    Ok(report)
}
