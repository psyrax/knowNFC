use know_nfc::{emv, model::Capture, proxmark::{encode_frame, read_card_from}};
use std::{collections::VecDeque, io::{self, Read, Write}};

/// What is on the emulated Proxmark's antenna.
enum Card {
    Nothing,
    /// Every sector opens with this key A; block contents are their own number.
    Classic([u8; 6]),
    Type2(Vec<[u8; 4]>),
    /// ISO-DEP over ISO 14443-A or -B, answering APDUs with this function.
    DepA(fn(&[u8]) -> Vec<u8>),
    DepB(fn(&[u8]) -> Vec<u8>),
}

/// A Proxmark3 seen from its serial port.
struct Bench {
    card: Card,
    written: Vec<u8>,
    answers: VecDeque<u8>,
    /// Commands received, in order.
    seen: Vec<u16>,
    /// Log lines the device volunteers before each answer.
    chatty: bool,
    mute: bool,
}

fn bench(card: Card) -> Bench {
    Bench { card, written: Vec::new(), answers: VecDeque::new(), seen: Vec::new(), chatty: false, mute: false }
}

fn reply(command: u16, status: i8, data: &[u8]) -> Vec<u8> {
    let mut frame = b"PM3b".to_vec();
    frame.extend_from_slice(&(data.len() as u16 | 0x8000).to_le_bytes());
    frame.extend_from_slice(&[status as u8, 0xFF]);
    frame.extend_from_slice(&command.to_le_bytes());
    frame.extend_from_slice(data);
    frame.extend_from_slice(b"b3");
    frame
}

/// The answer to an ISO 14443-A reader command: length, a control byte, data.
fn answer_a(control: u8, data: &[u8]) -> Vec<u8> {
    reply(0x0385, 0, &[&(data.len() as u16).to_le_bytes()[..], &[control, 0], data].concat())
}

fn selection(uid: &[u8], atqa: [u8; 2], sak: u8, ats: &[u8]) -> Vec<u8> {
    let mut card = vec![0u8; 271];
    card[..uid.len()].copy_from_slice(uid);
    card[10] = uid.len() as u8;
    card[11..13].copy_from_slice(&atqa);
    card[13] = sak;
    card[14] = ats.len() as u8 + 2;
    card[15..15 + ats.len()].copy_from_slice(ats);
    card
}

impl Bench {
    fn handle(&mut self, command: u16, payload: &[u8]) {
        self.seen.push(command);
        if self.mute {
            return;
        }
        if self.chatty {
            self.answers.extend(reply(0x0100, 0, b"#db# reading"));
        }
        let crc = [0xAA, 0xBB];
        let answer = match command {
            0x0109 => reply(command, 0, payload),
            0x0107 => reply(command, 0, &[&[0u8; 12][..], b" [ ARM ]\n  Bootrom.... Iceman/master/v4.1 2026\n  OS......... Iceman/master/v4.1 2026\n"].concat()),
            0x0385 => {
                let flags = u32::from_le_bytes(payload[..4].try_into().unwrap());
                let data = &payload[16..];
                if flags & 1 != 0 {
                    match &self.card {
                        Card::Classic(_) => answer_a(2, &selection(&[0x04, 0xA1, 0xB2, 0xC3], [0x04, 0x00], 0x08, &[])),
                        Card::Type2(_) => answer_a(2, &selection(&[0x04, 0xA1, 0xB2, 0xC3, 0xD4, 0xE5, 0xF6], [0x44, 0x00], 0x00, &[])),
                        Card::DepA(_) => answer_a(1, &selection(&[0x08, 0x01, 0x02, 0x03], [0x04, 0x00], 0x20, &[0x05, 0x78, 0x80, 0x70, 0x02])),
                        _ => answer_a(0, &selection(&[], [0, 0], 0, &[])),
                    }
                } else if flags & 4 != 0 {
                    let Card::DepA(card) = &self.card else { panic!("APDU without an ISO-DEP card") };
                    answer_a(0x02, &[card(data), crc.to_vec()].concat())
                } else {
                    let Card::Type2(pages) = &self.card else { panic!("raw frame without a Type 2 tag") };
                    assert_eq!(data[0], 0x30);
                    match pages.len().checked_sub(usize::from(data[1])) {
                        Some(left) if left > 0 => {
                            // A read past the end wraps around to page 0.
                            let four: Vec<u8> = (0..4).flat_map(|at| pages[(usize::from(data[1]) + at) % pages.len()]).collect();
                            answer_a(0, &[four, crc.to_vec()].concat())
                        }
                        _ => answer_a(0, &[0x00]), // NAK
                    }
                }
            }
            0x0305 => {
                let flags = u16::from_le_bytes([payload[0], payload[1]]);
                let data = &payload[8..];
                match &self.card {
                    _ if flags == 2 => return, // disconnect has no answer
                    Card::DepB(_) if flags & 1 != 0 => {
                        let mut card = vec![0u8; 20];
                        card[..4].copy_from_slice(&[0x7C, 0x00, 0x11, 0x22]);
                        card[10] = 4;
                        card[11..18].copy_from_slice(&[0x11, 0x00, 0x00, 0x11, 0x33, 0x71, 0x73]);
                        reply(command, 0, &card)
                    }
                    Card::DepB(card) => {
                        let answer = [card(data), crc.to_vec()].concat();
                        reply(command, 0, &[&[0x02][..], &(answer.len() as u16).to_le_bytes(), &answer].concat())
                    }
                    _ => reply(command, -10, &[0u8; 20]),
                }
            }
            0x0620 => match &self.card {
                Card::Classic(key) if payload[1] == 0 && payload[2..8] == key[..] => reply(command, 0, &[payload[0]; 16]),
                _ => reply(command, -10, &[0u8; 16]),
            },
            0x0430 => return,
            other => panic!("unexpected command {other:04X}"),
        };
        self.answers.extend(answer);
    }
}

impl Write for &mut Bench {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.written.extend_from_slice(bytes);
        while self.written.len() >= 10 {
            assert_eq!(&self.written[..4], b"PM3a");
            let length = usize::from(u16::from_le_bytes([self.written[4], self.written[5]]) & 0x7FFF);
            if self.written.len() < 10 + length {
                break;
            }
            let frame: Vec<u8> = self.written.drain(..10 + length).collect();
            assert_eq!(&frame[8 + length..], b"a3");
            self.handle(u16::from_le_bytes([frame[6], frame[7]]), &frame[8..8 + length]);
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for &mut Bench {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        if self.mute {
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "unplugged"));
        }
        // Hand over a few bytes at a time, as a serial port does.
        let count = bytes.len().min(7).min(self.answers.len());
        for byte in bytes.iter_mut().take(count) {
            *byte = self.answers.pop_front().unwrap();
        }
        Ok(count)
    }
}

fn read(bench: &mut Bench) -> Capture {
    read_card_from(bench).unwrap().capture
}

fn meta<'a>(capture: &'a Capture, key: &str) -> Option<&'a str> {
    capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str())
}

fn tlv(tag: &[u8], value: &[u8]) -> Vec<u8> {
    [tag, &[value.len() as u8], value].concat()
}

fn ok(data: &[u8]) -> Vec<u8> {
    [data, &[0x90, 0x00]].concat()
}

#[test]
fn a_frame_carries_its_length_command_and_closing_mark() {
    assert_eq!(encode_frame(0x0109, &[1, 2]), [b'P', b'M', b'3', b'a', 0x02, 0x80, 0x09, 0x01, 1, 2, b'a', b'3']);
}

#[test]
fn an_empty_antenna_is_reported_and_the_field_is_turned_off() {
    let mut bench = bench(Card::Nothing);
    let capture = read(&mut bench);
    assert!(capture.meta.is_empty() && capture.regions.is_empty());
    assert_eq!((capture.issues[0].code.as_str(), capture.complete), ("NO_TAG", false));
    // Both technologies were tried before giving up; dropping the field comes last.
    assert_eq!(bench.seen, [0x0109, 0x0107, 0x0385, 0x0305, 0x0305, 0x0430]);
}

#[test]
fn a_classic_card_with_a_known_key_is_read_sector_by_sector() {
    let mut bench = bench(Card::Classic([0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]));
    let capture = read(&mut bench);
    assert_eq!((meta(&capture, "reader"), meta(&capture, "protocol"), meta(&capture, "uid"), meta(&capture, "atqa"), meta(&capture, "sak")),
        (Some("Proxmark3"), Some("MIFARE"), Some("04A1B2C3"), Some("0400"), Some("08")));
    assert_eq!(meta(&capture, "reader_firmware"), Some("Iceman/master/v4.1"));
    let blocks: Vec<_> = capture.regions.iter().filter(|region| region.kind == "MFC_BLOCK").collect();
    assert_eq!(blocks.len(), 64);
    assert!(blocks.iter().all(|block| block.bytes == [block.offset as u8; 16]));
    let keys: Vec<_> = capture.regions.iter().filter(|region| region.kind == "MFC_KEY_A").collect();
    assert_eq!(keys.len(), 16);
    assert!(keys.iter().all(|key| key.bytes == [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]));
    assert!(capture.complete && capture.issues.is_empty());
    assert_eq!(capture.board_revision, "Proxmark3");
}

#[test]
fn a_classic_card_with_its_own_keys_keeps_every_sector_closed() {
    let mut bench = bench(Card::Classic([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]));
    let capture = read(&mut bench);
    assert!(capture.regions.is_empty());
    assert_eq!(capture.issues.len(), 16);
    assert!(capture.issues.iter().all(|issue| issue.code == "DENIED" && issue.kind.starts_with("MFC_SECTOR_")));
}

#[test]
fn a_type_two_tag_gives_its_pages_and_message() {
    let mut pages = vec![[0x04, 0xA1, 0xB2, 0x9F], [0xC3, 0xD4, 0xE5, 0xF6], [0x44, 0x48, 0, 0], [0xE1, 0x10, 0x02, 0x00]];
    pages.extend([[0x03, 0x05, 0xD1, 0x01], [0x01, 0x55, 0x00, 0xFE], [0, 0, 0, 0], [0, 0, 0, 0]]);
    let mut bench = bench(Card::Type2(pages));
    let capture = read(&mut bench);
    assert_eq!((meta(&capture, "protocol"), meta(&capture, "uid")), (Some("T2T"), Some("04A1B2C3D4E5F6")));
    assert_eq!(capture.regions.iter().filter(|region| region.kind == "T2_PAGE").count(), 8);
    let message = capture.regions.iter().find(|region| region.kind == "NDEF").unwrap();
    assert_eq!(message.bytes, [0xD1, 0x01, 0x01, 0x55, 0x00]);
    assert!(capture.complete);
}

fn payment_card(command: &[u8]) -> Vec<u8> {
    let aid = [0xA0, 0x00, 0x00, 0x00, 0x04, 0x10, 0x10];
    match command {
        [0x00, 0xA4, 0x04, 0x00, 14, name @ .., 0x00] if name == b"2PAY.SYS.DDF01" =>
            ok(&tlv(&[0x6F], &tlv(&[0xA5], &tlv(&[0xBF, 0x0C], &tlv(&[0x61], &tlv(&[0x4F], &aid)))))),
        [0x00, 0xA4, 0x04, 0x00, 7, name @ .., 0x00] if name == aid =>
            ok(&tlv(&[0x6F], &[tlv(&[0x50], b"Mastercard"), tlv(&[0xBF, 0x0C], &tlv(&[0x9F, 0x4D], &[0x0B, 0x02]))].concat())),
        // File 1 record 1: a made-up test number and its expiry.
        [0x00, 0xB2, 1, 0x0C, 0x00] => ok(&tlv(&[0x70], &[tlv(&[0x5A], &[0x54, 0x13, 0x33, 0x00, 0x89, 0x02, 0x00, 0x11]), tlv(&[0x5F, 0x24], &[0x28, 0x12, 0x31])].concat())),
        // File 11 is the log: two transactions.
        [0x00, 0xB2, 1, 0x5C, 0x00] => ok(&[0x00, 0x00, 0x00, 0x12, 0x50, 0x00, 0x26, 0x12, 0x03]),
        [0x00, 0xB2, 2, 0x5C, 0x00] => ok(&[0x00, 0x00, 0x00, 0x00, 0x94, 0x00, 0x26, 0x12, 0x01]),
        [0x80, 0xCA, 0x9F, 0x4F, 0x00] => ok(&tlv(&[0x9F, 0x4F], &[0x9F, 0x02, 6, 0x9A, 3])),
        [0x80, 0xCA, 0x9F, 0x17, 0x00] => ok(&tlv(&[0x9F, 0x17], &[3])),
        [0x00, 0xA4, ..] => vec![0x6A, 0x82],
        [0x00, 0xB2, ..] => vec![0x6A, 0x83],
        _ => vec![0x6D, 0x00],
    }
}

#[test]
fn a_payment_card_is_read_without_opening_a_transaction_and_its_number_is_truncated() {
    let mut bench = bench(Card::DepA(payment_card));
    let capture = read(&mut bench);
    assert_eq!((meta(&capture, "protocol"), meta(&capture, "ats"), meta(&capture, "emv_aid")), (Some("ISO_DEP"), Some("0578807002"), Some("A0000000041010")));
    assert!(capture.complete, "{:?}", capture.issues);
    let report = emv::report(&capture).unwrap();
    assert_eq!((report.network, report.number.as_deref(), report.expires.as_deref()), ("Mastercard", Some("5413 33•• •••• 0011"), Some("12/28")));
    assert_eq!(report.pin_tries, Some(3));
    assert_eq!(report.log.iter().map(|entry| entry.amount.clone().unwrap()).collect::<Vec<_>>(), ["$1,250.00", "$94.00"]);
    assert!(capture.raw_events.iter().all(|event| !event.contains("5413330089020011")));
}

fn transport_card(command: &[u8]) -> Vec<u8> {
    match command {
        [0x00, 0xA4, 0x04, 0x00, 14, name @ .., 0x00] if name.starts_with(b"0ETP.ICA") => ok(&tlv(&[0x6F], &tlv(&[0x84], &name[..8]))),
        [0x00, 0xCA, 0x00, 0xC0, 0x00] => ok(&[0xC0, 0x08, 0xC1, 0x06, 0x10, 0x15, 0x15, 0x04, 0x1D, 0x02]),
        [0x00, 0xB2, record @ 1..=2, 0xAC, 0x1D] => ok(&[*record; 29]),
        _ => vec![0x6A, 0x82],
    }
}

#[test]
fn a_transport_card_is_found_on_the_second_technology() {
    let mut bench = bench(Card::DepB(transport_card));
    let capture = read(&mut bench);
    assert_eq!((meta(&capture, "technology"), meta(&capture, "protocol"), meta(&capture, "uid")), (Some("NFC_B"), Some("ISO_DEP"), Some("7C001122")));
    assert_eq!(meta(&capture, "sensb"), Some("7C00112211000011337173"));
    assert_eq!((meta(&capture, "cdmx_mi_sw"), meta(&capture, "cdmx_mi_aid")), (Some("9000"), Some("304554502E494341D48401019201")));
    let records: Vec<_> = capture.regions.iter().filter(|region| region.kind.starts_with("CDMX_MI_SFI_15_R_")).collect();
    assert_eq!(records.len(), 2);
    assert_eq!(records[1].bytes, [2; 29]);
    assert!(know_nfc::movilidad::report(&capture).is_some());
    assert!(capture.complete, "{:?}", capture.issues);
}

fn ndef_card(command: &[u8]) -> Vec<u8> {
    const FILE: [u8; 7] = [0x00, 0x05, 0xD1, 0x01, 0x01, 0x55, 0x00];
    match command {
        [0x00, 0xA4, 0x04, 0x00, 7, 0xD2, 0x76, 0x00, 0x00, 0x85, 0x01, 0x01, 0x00] => ok(&[]),
        [0x00, 0xA4, 0x00, 0x0C, 2, 0xE1, 0x03 | 0x04] => ok(&[]),
        // Capability container: version 2.0, reads up to 59 bytes, file E104 of 255 bytes, free access.
        [0x00, 0xB0, 0x00, 0x00, 15] => ok(&[0x00, 0x0F, 0x20, 0x00, 0x3B, 0x00, 0x34, 0x04, 0x06, 0xE1, 0x04, 0x00, 0xFF, 0x00, 0x00]),
        [0x00, 0xB0, 0x00, at, count] => ok(&FILE[usize::from(*at)..usize::from(*at) + usize::from(*count)]),
        _ => vec![0x6A, 0x82],
    }
}

#[test]
fn a_type_four_tag_gives_its_message() {
    let mut bench = bench(Card::DepA(ndef_card));
    let capture = read(&mut bench);
    let message = capture.regions.iter().find(|region| region.kind == "NDEF").unwrap();
    assert_eq!(message.bytes, [0xD1, 0x01, 0x01, 0x55, 0x00]);
    assert!(capture.complete, "{:?}", capture.issues);
}

#[test]
fn log_lines_from_the_device_are_skipped() {
    let mut bench = bench(Card::Classic([0xFF; 6]));
    bench.chatty = true;
    assert_eq!(read(&mut bench).regions.iter().filter(|region| region.kind == "MFC_BLOCK").count(), 64);
}

#[test]
fn a_device_that_stops_answering_is_an_error_not_an_empty_card() {
    let mut bench = bench(Card::Nothing);
    bench.mute = true;
    assert!(read_card_from(&mut bench).is_err());
}
