//! Public reads of an ISO-DEP card through any reader that can exchange APDUs:
//! an NDEF file, a Movilidad Integrada application or a payment application.
//! It asks for the same things, and names them the same way, as the BomberCat
//! firmware does.

use crate::{emv, xixei::Frames};
use std::io;

/// Sends one command APDU and returns the answer with its two status bytes,
/// or nothing when the card stays silent.
pub trait Card {
    fn apdu(&mut self, command: &[u8]) -> io::Result<Option<Vec<u8>>>;
}

/// An answer without its status word, and the status word (0 for silence).
struct Answer {
    data: Vec<u8>,
    status: u16,
}

impl Answer {
    fn ok(&self) -> bool {
        self.status == 0x9000
    }

    /// The issue code this answer amounts to.
    fn reason(&self) -> &'static str {
        match self.status {
            0x9000 => "",
            0 => "TIMEOUT",
            0x6300 | 0x6900..=0x69FF => "DENIED",
            _ => "UNSUPPORTED",
        }
    }
}

fn send(card: &mut impl Card, command: &[u8]) -> io::Result<Answer> {
    Ok(match card.apdu(command)? {
        Some(mut data) if data.len() >= 2 => {
            let status = u16::from_be_bytes([data[data.len() - 2], data[data.len() - 1]]);
            data.truncate(data.len() - 2);
            Answer { data, status }
        }
        _ => Answer { data: Vec::new(), status: 0 },
    })
}

fn status_hex(status: u16) -> String {
    format!("{status:04X}")
}

/// Read whatever the card offers without keys and report what was missing.
pub(crate) fn read(card: &mut impl Card, frames: &mut Frames) -> io::Result<()> {
    let (mut reason, absent) = ndef(card, frames)?;
    if (absent || reason.is_empty()) && (mobility(card, frames)? || payment(card, frames)?) && absent {
        reason = "";
    }
    if !reason.is_empty() {
        frames.issue(reason, "T4_FILE");
        frames.issue(reason, "NDEF");
    }
    Ok(())
}

/// The NFC Forum Type 4 file. Returns the reason it could not be read, and
/// whether the card simply has no NDEF application.
fn ndef(card: &mut impl Card, frames: &mut Frames) -> io::Result<(&'static str, bool)> {
    let mut application = vec![0x00, 0xA4, 0x04, 0x00, 0x07, 0xD2, 0x76, 0x00, 0x00, 0x85, 0x01, 0x01, 0x00];
    let mut select = [0x00, 0xA4, 0x00, 0x0C, 0x02, 0xE1, 0x03];
    let mut answer = send(card, &application)?;
    if answer.reason() == "UNSUPPORTED" {
        // Version 1 of the application, selected the way older tags expect.
        application[11] = 0x00;
        application.pop();
        select[3] = 0x00;
        answer = send(card, &application)?;
    }
    let failed = |frames: &mut Frames, stage: &str, answer: &Answer| {
        frames.meta("ndef_stage", stage);
        if answer.status != 0 {
            frames.meta("ndef_sw", &status_hex(answer.status));
        }
    };
    if !answer.ok() {
        failed(frames, "SELECT_NDEF", &answer);
        // Cards answer an unknown application in several ways: 6A82, 6700, 6D00...
        return Ok((answer.reason(), answer.reason() == "UNSUPPORTED"));
    }
    let answer = send(card, &select)?;
    if !answer.ok() {
        failed(frames, "SELECT_CC", &answer);
        return Ok((answer.reason(), false));
    }
    let container = send(card, &[0x00, 0xB0, 0x00, 0x00, 15])?;
    if !container.ok() || container.data.len() != 15 {
        failed(frames, "READ_CC", &container);
        return Ok((if container.ok() { "INTERNAL" } else { container.reason() }, false));
    }
    let cc = &container.data;
    let word = |at: usize| usize::from(u16::from_be_bytes([cc[at], cc[at + 1]]));
    let (largest_read, capacity) = (word(3), word(11));
    if word(0) < 15 || !(1..=3).contains(&(cc[2] >> 4)) || largest_read < 15 || cc[7] != 4 || cc[8] != 6 {
        return Ok(("UNSUPPORTED", false));
    }
    if cc[13] != 0 {
        return Ok(("DENIED", false));
    }
    (select[5], select[6]) = (cc[9], cc[10]);
    let answer = send(card, &select)?;
    if !answer.ok() {
        return Ok((answer.reason(), false));
    }
    let size = send(card, &[0x00, 0xB0, 0x00, 0x00, 2])?;
    if !size.ok() || size.data.len() != 2 {
        return Ok((if size.ok() { "INTERNAL" } else { size.reason() }, false));
    }
    frames.data("T4_FILE", 0, &size.data);
    let length = usize::from(u16::from_be_bytes([size.data[0], size.data[1]]));
    if length + 2 > capacity {
        return Ok(("INTERNAL", false));
    }
    let mut at = 0;
    while at < length {
        let count = (length - at).min(largest_read).min(128);
        let from = at + 2;
        let part = send(card, &[0x00, 0xB0, (from >> 8) as u8, from as u8, count as u8])?;
        if !part.ok() || part.data.len() != count {
            return Ok((if part.ok() { "INTERNAL" } else { part.reason() }, false));
        }
        frames.data("T4_FILE", from, &part.data);
        frames.data("NDEF", at, &part.data);
        at += count;
    }
    Ok(("", false))
}

/// The transport applications of Mexico City's Movilidad Integrada.
fn mobility(card: &mut impl Card, frames: &mut Frames) -> io::Result<bool> {
    const APPLICATIONS: [&[u8; 14]; 4] = [
        b"0ETP.ICA\xD4\x84\x01\x01\x92\x01",
        b"1TIC.ICA\xD4\x84\x01\x01\x93\x01",
        b"3MTR.ICA\xD4\x84\x01\x01\x90\x01",
        b"1TIC.ICA\xD4\x84\x01\x01\x91\x01", // also used outside Mexico
    ];
    let mut last = 0;
    for application in APPLICATIONS {
        let answer = send(card, &[&[0x00, 0xA4, 0x04, 0x00, 14][..], application, &[0x00]].concat())?;
        last = answer.status;
        if answer.status == 0x6A82 {
            continue;
        }
        if answer.status != 0 {
            frames.meta("cdmx_mi_sw", &status_hex(answer.status));
        }
        if !answer.ok() {
            frames.issue(answer.reason(), "CDMX_MI_SELECT");
            return Ok(false);
        }
        frames.meta("cdmx_mi_aid", &crate::xixei::hex(application));
        frames.file("CDMX_MI_FCI", &answer.data);
        mobility_records(card, frames)?;
        return Ok(true);
    }
    if last != 0 {
        frames.meta("cdmx_mi_sw", &status_hex(last));
    }
    Ok(false)
}

fn mobility_records(card: &mut impl Card, frames: &mut Frames) -> io::Result<()> {
    let list = send(card, &[0x00, 0xCA, 0x00, 0xC0, 0x00])?;
    if !list.ok() {
        frames.issue(list.reason(), "CDMX_MI_DIR");
        return Ok(());
    }
    frames.file("CDMX_MI_DIR", &list.data);
    // Calypso EF list: C0 holding C1 06 [identifier, SFI, type, record size, records].
    let bytes = &list.data;
    let header = if bytes.len() > 2 && bytes[1] == 0x81 { 3 } else { 2 };
    let sound = bytes.len() >= header && bytes[0] == 0xC0 && usize::from(bytes[header - 1]) == bytes.len() - header
        && (bytes.len() - header) % 8 == 0;
    if !sound {
        frames.issue("UNSUPPORTED", "CDMX_MI_DIR");
        return Ok(());
    }
    let mut seen = 0u32;
    for entry in bytes[header..].chunks_exact(8) {
        let (file, kind, length, count) = (entry[4], entry[5], entry[6], entry[7]);
        if entry[0] != 0xC1 || entry[1] != 6 || file == 0 || file > 30 || seen & (1 << file) != 0 {
            frames.issue("UNSUPPORTED", "CDMX_MI_DIR");
            return Ok(());
        }
        seen |= 1 << file;
        if kind != 2 && kind != 4 {
            frames.issue("UNSUPPORTED", &format!("CDMX_MI_SFI_{file:02X}")); // not a record file
            continue;
        }
        if length == 0 || count == 0 {
            frames.issue("LIMIT", &format!("CDMX_MI_SFI_{file:02X}"));
            continue;
        }
        for record in 1..=count {
            let name = format!("CDMX_MI_SFI_{file:02X}_R_{record}");
            let answer = send(card, &[0x00, 0xB2, record, (file << 3) | 4, length])?;
            if answer.ok() && answer.data.len() == usize::from(length) {
                frames.file(&name, &answer.data);
                continue;
            }
            let reason = if answer.ok() { "INTERNAL" } else { answer.reason() };
            frames.issue(reason, &name);
            if reason == "DENIED" || reason == "UNSUPPORTED" {
                break; // the file keeps its own access conditions
            }
            return Ok(());
        }
    }
    Ok(())
}

/// A contactless payment application: what the card hands to any terminal
/// before a payment starts. No GET PROCESSING OPTIONS, so no transaction is
/// opened and the card's transaction counter stays put.
fn payment(card: &mut impl Card, frames: &mut Frames) -> io::Result<bool> {
    let directory = send(card, &[&[0x00, 0xA4, 0x04, 0x00, 14][..], b"2PAY.SYS.DDF01", &[0x00]].concat())?;
    if !directory.ok() {
        if directory.status != 0 && directory.status != 0x6A82 {
            frames.meta("emv_sw", &status_hex(directory.status));
        }
        return Ok(false);
    }
    frames.file("EMV_PPSE", &directory.data);
    let find = |bytes: &[u8], wanted: u32| emv::tree(bytes).into_iter().find(|object| object.tag == wanted).map(|object| bytes[object.value].to_vec());
    let Some(application) = find(&directory.data, 0x4F).filter(|aid| (5..=16).contains(&aid.len())) else {
        frames.issue("UNSUPPORTED", "EMV_PPSE");
        return Ok(true);
    };
    frames.meta("emv_aid", &crate::xixei::hex(&application));
    let selected = send(card, &[&[0x00, 0xA4, 0x04, 0x00, application.len() as u8][..], &application, &[0x00]].concat())?;
    if !selected.ok() {
        frames.issue(selected.reason(), "EMV_FCI");
        return Ok(true);
    }
    frames.file("EMV_FCI", &selected.data);
    // Log Entry: the file with the card's own list of past transactions. Without
    // the announcement, try the customary place; a card without a log refuses.
    let (log_file, log_records) = match find(&selected.data, 0x9F4D).as_deref() {
        Some(&[file @ 1..=30, records]) => (file, records),
        _ => (11, 10),
    };
    let mut records = |frames: &mut Frames, file: u8, last: u8, name: &dyn Fn(u8) -> String, place: &str| -> io::Result<bool> {
        for record in 1..=last {
            let answer = send(card, &[0x00, 0xB2, record, (file << 3) | 4, 0x00])?;
            if answer.status == 0 {
                frames.issue("TIMEOUT", place);
                return Ok(false);
            }
            if !answer.ok() {
                break; // the file ends here, or the card keeps it to itself
            }
            frames.file(&name(record), &answer.data);
        }
        Ok(true)
    };
    for file in 1..=10u8 {
        if !records(frames, file, 16, &|record| format!("EMV_SFI_{file:02X}_R_{record}"), "EMV_RECORDS")? {
            return Ok(true);
        }
    }
    if !records(frames, log_file, log_records, &|record| format!("EMV_LOG_R_{record}"), "EMV_LOG")? {
        return Ok(true);
    }
    // PIN tries left, transaction counter, the counter at the last online payment,
    // and the layout of each log record. Every one is optional.
    for object in [0x17u8, 0x36, 0x13, 0x4F] {
        let answer = send(card, &[0x80, 0xCA, 0x9F, object, 0x00])?;
        if answer.ok() {
            frames.file(&format!("EMV_DATA_9F{object:02X}"), &answer.data);
        }
    }
    Ok(true)
}
