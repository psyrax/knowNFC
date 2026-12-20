use know_nfc::xixei::{classic_data_blocks, decode_frame, encode_frame, read_card_from, write_classic_from, Port, WriteReport};
use std::{io, time::Duration};

/// A reader with one emulated card on it, answering like the real device.
struct Bench {
    card: Card,
    answer: Option<[u8; 64]>,
    counter: u16,
    /// Sector opened by the last successful authentication.
    open: Option<usize>,
}

enum Card {
    None,
    /// 1K card: `keys[sector]` opens it as key A and key B alike; `None` never opens.
    /// Block `n` starts out holding sixteen bytes of `n`; `read_only` blocks refuse writes.
    Classic { keys: [Option<[u8; 6]>; 16], memory: Vec<[u8; 16]>, read_only: Vec<u8> },
    /// Pages of a Type 2 tag.
    Type2(Vec<[u8; 4]>),
}

const UID: [u8; 4] = [0x04, 0xA1, 0xB2, 0xC3];

impl Bench {
    fn new(card: Card) -> Self {
        Self { card, answer: None, counter: 1, open: None }
    }

    fn pn532(&mut self, command: &[u8]) -> Option<Vec<u8>> {
        Some(match (command, &self.card) {
            ([0x32, ..], _) => vec![],
            ([0x4A, 0x01, 0x00], Card::None) => return None, // the reader answers 63 00
            ([0x4A, 0x01, 0x00], Card::Classic { .. }) => {
                self.open = None;
                [&[1, 1, 0x00, 0x04, 0x08, 4][..], &UID].concat()
            }
            ([0x4A, 0x01, 0x00], Card::Type2(_)) => vec![1, 1, 0x00, 0x44, 0x00, 7, 4, 1, 2, 3, 4, 5, 6],
            ([0x40, 0x01, 0x60 | 0x61, block, rest @ ..], Card::Classic { keys, .. }) => {
                let sector = usize::from(*block) / 4;
                let opens = rest.len() == 10 && rest[6..] == UID && keys[sector].is_some_and(|key| key == rest[..6]);
                self.open = opens.then_some(sector);
                vec![if opens { 0x00 } else { 0x14 }]
            }
            ([0x40, 0x01, 0x30, block], Card::Classic { memory, .. }) if self.open == Some(usize::from(*block) / 4) => {
                [&[0x00][..], &memory[usize::from(*block)]].concat()
            }
            ([0x40, 0x01, 0xA0, block, bytes @ ..], Card::Classic { read_only, .. })
                if self.open == Some(usize::from(*block) / 4) && bytes.len() == 16 && !read_only.contains(block) =>
            {
                let (block, bytes) = (usize::from(*block), <[u8; 16]>::try_from(bytes).unwrap());
                if let Card::Classic { memory, .. } = &mut self.card {
                    memory[block] = bytes;
                }
                vec![0x00]
            }
            ([0x40, 0x01, 0x30, page], Card::Type2(pages)) if usize::from(*page) < pages.len() => {
                let wrapped = (0..4).flat_map(|index| pages[(usize::from(*page) + index) % pages.len()]);
                std::iter::once(0x00).chain(wrapped).collect()
            }
            ([0x40, ..], _) => {
                self.open = None; // a refusal halts the card
                vec![0x01]
            }
            _ => return None,
        })
    }
}

impl Port for Bench {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        let payload = decode_frame(report, 0x01)?.to_vec();
        let data = match payload.as_slice() {
            [0xFF, 0x00, 0x68] => b"XIXEI X7-B\0\0".to_vec(),
            [0xFF, 0x00, 0x69] => b"A00000000001".to_vec(),
            [0xFF, 0x00, 0x00, 0x00, length, 0xD4, command @ ..] if usize::from(*length) == command.len() + 1 => {
                match self.pn532(command) {
                    Some(body) => [&[0xD5, command[0] + 1][..], &body, &[0x90, 0x00]].concat(),
                    None => vec![0xD5, command[0] + 1, 0x63, 0x00],
                }
            }
            _ => vec![0x63, 0x00],
        };
        let mut answer = encode_frame(self.counter, &data);
        answer[0] = 0x02;
        let end = usize::from(answer[1]);
        answer[end - 2] = !answer[..end - 2].iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        answer[end - 1] = 0xFD;
        self.answer = Some(answer);
        self.counter += 2;
        Ok(())
    }

    fn receive(&mut self, _: Duration) -> io::Result<[u8; 64]> {
        self.answer.take().ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "no answer"))
    }
}

fn classic(keys: [Option<[u8; 6]>; 16]) -> Card {
    Card::Classic { keys, memory: (0..64).map(|block| [block; 16]).collect(), read_only: Vec::new() }
}

/// A port that lends the bench, so the card can be inspected after the call.
struct Lent<'a>(&'a mut Bench);

impl Port for Lent<'_> {
    fn send(&mut self, report: &[u8; 64]) -> io::Result<()> {
        self.0.send(report)
    }

    fn receive(&mut self, timeout: Duration) -> io::Result<[u8; 64]> {
        self.0.receive(timeout)
    }
}

fn memory(bench: &Bench) -> &Vec<[u8; 16]> {
    match &bench.card {
        Card::Classic { memory, .. } => memory,
        _ => panic!("not a classic card"),
    }
}

#[test]
fn frame_matches_the_bytes_the_reader_accepted() {
    let report = encode_frame(0, &[0xFF, 0x00, 0x68]);
    assert_eq!(report[..9], [0x01, 0x09, 0x00, 0x00, 0xFF, 0x00, 0x68, 0x8E, 0xFE]);
    assert!(report[9..].iter().all(|byte| *byte == 0));
    assert_eq!(decode_frame(&report, 0x01).unwrap(), [0xFF, 0x00, 0x68]);
}

#[test]
fn answer_recorded_from_the_reader_decodes_and_a_damaged_one_is_rejected() {
    let mut report = [0u8; 64];
    let recorded = [0x02, 0x0E, 0x05, 0x00, 0xD5, 0x03, 0x32, 0x01, 0x06, 0x07, 0x90, 0x00, 0x42, 0xFD];
    report[..recorded.len()].copy_from_slice(&recorded);
    assert_eq!(decode_frame(&report, 0x02).unwrap(), [0xD5, 0x03, 0x32, 0x01, 0x06, 0x07, 0x90, 0x00]);
    report[6] ^= 1;
    assert!(decode_frame(&report, 0x02).is_err());
}

#[test]
fn classic_card_with_factory_keys_is_read_whole() {
    let capture = read_card_from(Bench::new(classic([Some([0xFF; 6]); 16]))).unwrap().capture;
    assert!(capture.complete);
    assert_eq!(capture.board_revision, "XIXEI X7-B");
    let meta = |key: &str| capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str());
    assert_eq!((meta("reader"), meta("protocol"), meta("uid"), meta("atqa"), meta("sak")),
        (Some("XIXEI_X7-B"), Some("MIFARE"), Some("04A1B2C3"), Some("0400"), Some("08")));
    let blocks: Vec<_> = capture.regions.iter().filter(|region| region.kind == "MFC_BLOCK").collect();
    assert_eq!(blocks.len(), 64);
    assert_eq!((blocks[63].offset, &blocks[63].bytes), (63, &vec![63u8; 16]));
    assert_eq!(capture.regions.iter().filter(|region| region.kind == "MFC_KEY_A").count(), 16);
}

#[test]
fn sector_with_an_unknown_key_is_reported_and_the_rest_is_kept() {
    let mut keys = [Some([0xFF; 6]); 16];
    keys[5] = Some([0x12, 0x34, 0x56, 0x78, 0x9A, 0xBC]);
    keys[9] = Some([0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
    let capture = read_card_from(Bench::new(classic(keys))).unwrap().capture;
    assert!(!capture.complete);
    let issues: Vec<_> = capture.issues.iter().map(|issue| (issue.code.as_str(), issue.kind.as_str())).collect();
    assert_eq!(issues, [("DENIED", "MFC_SECTOR_05")]);
    assert_eq!(capture.regions.iter().filter(|region| region.kind == "MFC_BLOCK").count(), 60);
    let key = capture.regions.iter().find(|region| region.kind == "MFC_KEY_A" && region.offset == 9).unwrap();
    assert_eq!(key.bytes, [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5]);
}

#[test]
fn type2_tag_gives_its_pages_and_ndef_message_without_wrapped_pages() {
    let mut pages = vec![[4, 1, 2, 0x8F], [3, 4, 5, 6], [0, 0x48, 0, 0], [0xE1, 0x10, 0x01, 0x00]];
    // TLV 03 with a five-byte URI record, then the terminator; 9 pages in all.
    pages.extend([[0x03, 0x05, 0xD1, 0x01], [0x01, 0x55, 0x00, 0xFE], [0; 4], [0; 4], [0; 4]]);
    let capture = read_card_from(Bench::new(Card::Type2(pages))).unwrap().capture;
    assert!(capture.complete);
    assert_eq!(capture.regions.iter().filter(|region| region.kind == "T2_PAGE").count(), 9);
    let ndef = capture.regions.iter().find(|region| region.kind == "NDEF").unwrap();
    assert_eq!(ndef.bytes, [0xD1, 0x01, 0x01, 0x55, 0x00]);
}

#[test]
fn empty_reader_reports_no_tag_and_nothing_to_save() {
    let capture = read_card_from(Bench::new(Card::None)).unwrap().capture;
    assert!(capture.meta.is_empty() && capture.regions.is_empty());
    assert_eq!(capture.issues[0].code, "NO_TAG");
}

#[test]
fn only_data_blocks_of_a_capture_are_offered_for_writing() {
    let capture = read_card_from(Bench::new(classic([Some([0xFF; 6]); 16]))).unwrap().capture;
    let blocks: Vec<u8> = classic_data_blocks(&capture).iter().map(|(block, _)| *block).collect();
    assert_eq!(blocks.len(), 47);
    assert_eq!(blocks[..5], [1, 2, 4, 5, 6]);
    assert!(!blocks.contains(&0) && !blocks.contains(&3) && !blocks.contains(&63));
}

#[test]
fn write_changes_what_differs_and_reports_each_block() {
    let mut bench = Bench::new(classic([Some([0xFF; 6]); 16]));
    let blocks = [(4, [0xAB; 16]), (5, [5; 16]), (9, [0xCD; 16])];
    let report = write_classic_from(Lent(&mut bench), &blocks, &UID).unwrap();
    assert_eq!(report, WriteReport { written: vec![4, 9], unchanged: vec![5], refused: vec![] });
    assert_eq!((memory(&bench)[4], memory(&bench)[9], memory(&bench)[8]), ([0xAB; 16], [0xCD; 16], [8; 16]));
}

#[test]
fn sector_that_does_not_open_and_block_that_refuses_are_left_and_reported() {
    let mut keys = [Some([0xFF; 6]); 16];
    keys[2] = None;
    let mut bench = Bench::new(Card::Classic { keys, memory: (0..64).map(|block| [block; 16]).collect(), read_only: vec![5] });
    let blocks = [(4, [0xAA; 16]), (5, [0xBB; 16]), (6, [0xCC; 16]), (8, [0xDD; 16]), (12, [0xEE; 16])];
    let report = write_classic_from(Lent(&mut bench), &blocks, &UID).unwrap();
    assert_eq!(report, WriteReport { written: vec![4, 12], unchanged: vec![], refused: vec![5, 6, 8] });
    assert_eq!((memory(&bench)[5], memory(&bench)[8]), ([5; 16], [8; 16]));
}

#[test]
fn write_refuses_another_card_and_blocks_that_are_not_data() {
    let mut bench = Bench::new(classic([Some([0xFF; 6]); 16]));
    assert!(write_classic_from(Lent(&mut bench), &[(4, [1; 16])], &[1, 2, 3, 4]).is_err());
    assert!(write_classic_from(Lent(&mut bench), &[(0, [1; 16])], &UID).is_err());
    assert!(write_classic_from(Lent(&mut bench), &[(7, [1; 16])], &UID).is_err());
    assert_eq!((memory(&bench)[0], memory(&bench)[4], memory(&bench)[7]), ([0; 16], [4; 16], [7; 16]));
}
