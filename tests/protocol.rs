use know_nfc::model::{ReadIssue, Region};
use know_nfc::protocol::{encode_command, parse_capture, Command, ProtocolErrorKind};
use std::io::{self, BufReader, Cursor, Read};

const PREFIX: &str = "BEGIN 7 1\nDATA 7 T2_PAGE 4 0001FEFF\n";

#[test]
fn encodes_newline_terminated_commands_with_unsigned_decimal_ids() {
    assert_eq!(encode_command(Command::Ping, 0), "PING 0\n");
    assert_eq!(encode_command(Command::Read, u32::MAX), "READ 4294967295\n");
}

#[test]
fn complete_capture_keeps_identity_and_bytes_across_fragmented_reads() {
    let input = b"BEGIN 7 1\nMETA 7 technology NFC_A\nMETA 7 uid 04A10000\nDATA 7 NDEF 0 00AF\nEND 7 complete 2\n";
    let reader = BufReader::with_capacity(2, Cursor::new(input));

    let capture = parse_capture(reader, 7).unwrap();
    assert!(capture.complete);
    assert_eq!(capture.version, 1);
    assert_eq!(capture.board_revision, "1.3");
    assert_eq!(capture.meta[0].key, "technology");
    assert_eq!(capture.meta[0].value, "NFC_A");
    assert_eq!(capture.meta[1].key, "uid");
    assert_eq!(capture.meta[1].value, "04A10000");
    assert_eq!(
        capture.regions,
        [Region {
            kind: String::from("NDEF"),
            offset: 0,
            bytes: vec![0, 0xAF],
        }]
    );
    assert!(capture.issues.is_empty());
    assert_eq!(capture.raw_events[0], "BEGIN 7 1");
    assert_eq!(capture.raw_events[4], "END 7 complete 2");
}

#[test]
fn accepts_crlf_and_preserves_carriage_returns_in_raw_frames() {
    let input = b"BEGIN 7 1\r\nDATA 7 NDEF 0 AB\r\nEND 7 complete 1\r\n";
    let capture = parse_capture(&input[..], 7).unwrap();

    assert!(capture.complete);
    assert_eq!(capture.regions[0].bytes, [0xAB]);
    assert_eq!(
        capture.raw_events,
        ["BEGIN 7 1\r", "DATA 7 NDEF 0 AB\r", "END 7 complete 1\r"]
    );

    let input = b"BEGIN 7 1\r\nDATA 7 NDEF 0 A\rB\r\n";
    let error = parse_capture(&input[..], 7).unwrap_err();
    assert!(matches!(error.kind, ProtocolErrorKind::InvalidAscii));
}

#[test]
fn partial_capture_keeps_bytes_read_before_tag_removal() {
    let input = format!("{PREFIX}ERROR 7 REMOVED T2_PAGE\nEND 7 partial 4\n");
    let capture = parse_capture(input.as_bytes(), 7).unwrap();

    assert!(!capture.complete);
    assert_eq!(capture.regions[0].offset, 4);
    assert_eq!(capture.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
    assert_eq!(
        capture.issues,
        [ReadIssue {
            code: String::from("REMOVED"),
            kind: String::from("T2_PAGE"),
        }]
    );
}

#[test]
fn rejects_complete_end_after_tag_removal() {
    let input = format!("{PREFIX}ERROR 7 REMOVED T2_PAGE\nEND 7 complete 4\n");
    let error = parse_capture(input.as_bytes(), 7).unwrap_err();

    assert!(matches!(error.kind, ProtocolErrorKind::CompleteAfterRemoval));
    assert!(!error.partial.complete);
    assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
    assert_eq!(error.partial.issues[0].code, "REMOVED");
    assert_eq!(error.partial.issues[0].kind, "T2_PAGE");
    assert_eq!(error.frame, b"END 7 complete 4\n");
}

#[test]
fn unknown_metadata_and_data_kind_keep_raw_frames_and_data_bytes() {
    let input = b"BEGIN 7 1\nMETA 7 vendor_field X-01\nDATA 7 VENDOR_BLOCK 12 AB\nEND 7 complete 1\n";
    let capture = parse_capture(&input[..], 7).unwrap();

    assert_eq!(
        capture.raw_events[1..3],
        ["META 7 vendor_field X-01", "DATA 7 VENDOR_BLOCK 12 AB"]
    );
    assert_eq!(capture.regions[0].kind, "VENDOR_BLOCK");
    assert_eq!(capture.regions[0].bytes, [0xAB]);
}

#[test]
fn invalid_hex_preserves_the_valid_prefix() {
    for frame in [
        "DATA 7 T2_PAGE 5 0G\n",
        "DATA 7 T2_PAGE 5 001\n",
        "DATA 7 T2_PAGE 5 00ff\n",
        "META 7 uid ABXZ\n",
    ] {
        let input = format!("{PREFIX}{frame}");
        let error = parse_capture(input.as_bytes(), 7).unwrap_err();

        assert!(matches!(error.kind, ProtocolErrorKind::InvalidHex));
        assert!(!error.partial.complete);
        assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
        assert_eq!(error.partial.raw_events, ["BEGIN 7 1", "DATA 7 T2_PAGE 4 0001FEFF"]);
        assert_eq!(error.frame, frame.as_bytes());
    }
}

#[test]
fn checks_every_frame_for_the_requested_unsigned_id() {
    for frame in [
        "META 8 uid 01\n",
        "DATA 8 T2_PAGE 5 AB\n",
        "ERROR 8 REMOVED T2_PAGE\n",
        "END 8 partial 4\n",
    ] {
        let input = format!("{PREFIX}{frame}");
        let error = parse_capture(input.as_bytes(), 7).unwrap_err();

        assert!(matches!(
            error.kind,
            ProtocolErrorKind::WrongRequestId {
                expected: 7,
                received: 8
            }
        ));
        assert_eq!(error.partial.regions.len(), 1);
    }
    let input = b"BEGIN 4294967296 1\n";
    let error = parse_capture(&input[..], 0).unwrap_err();
    assert!(matches!(error.kind, ProtocolErrorKind::MalformedFrame));
}

#[test]
fn limits_wire_lines_to_512_bytes_including_the_delimiter() {
    let frame = format!("META 7 vendor {}\n", "A".repeat(497));
    assert_eq!(frame.len(), 512);
    let accepted = format!("BEGIN 7 1\n{frame}END 7 complete 0\n");
    assert!(parse_capture(accepted.as_bytes(), 7).unwrap().complete);

    let input = format!("{PREFIX}META 7 vendor {}\nEND 7 complete 4\n", "A".repeat(1000));
    let mut reader = Cursor::new(input.as_bytes());
    let error = parse_capture(&mut reader, 7).unwrap_err();
    assert!(matches!(error.kind, ProtocolErrorKind::LineTooLong));
    assert_eq!(error.partial.regions.len(), 1);
    assert_eq!(error.frame.len(), 513);
    assert_eq!(reader.position(), (PREFIX.len() + 513) as u64);

    let input = format!("{PREFIX}META 7 vendor {}\r\n", "A".repeat(497));
    let error = parse_capture(input.as_bytes(), 7).unwrap_err();
    assert!(matches!(error.kind, ProtocolErrorKind::LineTooLong));
}

#[test]
fn enforces_the_data_byte_limit() {
    let max_data = "AB".repeat(128);
    let input = format!("BEGIN 7 1\nDATA 7 NDEF 0 {max_data}\nEND 7 complete 128\n");
    let capture = parse_capture(input.as_bytes(), 7).unwrap();
    assert_eq!(capture.regions[0].bytes, [0xAB; 128]);

    let input = format!("{PREFIX}DATA 7 T2_PAGE 5 {max_data}AB\n");
    let error = parse_capture(input.as_bytes(), 7).unwrap_err();
    assert!(matches!(error.kind, ProtocolErrorKind::DataTooLong));
    assert_eq!(error.partial.regions.len(), 1);
}

#[test]
fn rejects_body_frames_before_begin_and_a_second_begin() {
    for (input, valid_lines) in [
        ("DATA 7 NDEF 0 AA\n", 0),
        ("END 7 complete 0\n", 0),
        ("BEGIN 7 1\nBEGIN 7 1\n", 1),
    ] {
        let error = parse_capture(input.as_bytes(), 7).unwrap_err();
        assert!(matches!(error.kind, ProtocolErrorKind::UnexpectedFrame));
        assert_eq!(error.partial.raw_events.len(), valid_lines);
    }
}

#[test]
fn rejects_repeated_data_addresses() {
    let input = format!("{PREFIX}DATA 7 T2_PAGE 4 AA\nEND 7 complete 5\n");
    let error = parse_capture(input.as_bytes(), 7).unwrap_err();

    assert!(matches!(error.kind, ProtocolErrorKind::DuplicateFrame));
    assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
}

#[test]
fn validates_end_totals_before_marking_capture_complete() {
    let input = format!("{PREFIX}END 7 complete 3\n");
    let error = parse_capture(input.as_bytes(), 7).unwrap_err();

    assert!(matches!(
        error.kind,
        ProtocolErrorKind::TotalMismatch {
            declared: 3,
            received: 4
        }
    ));
    assert!(!error.partial.complete);
    assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
}

#[test]
fn preserves_prefix_on_noise_and_truncated_frames() {
    for (tail, expected) in [
        (&b"noise\xFF\n"[..], "noise"),
        (&b"END 7 complete 4"[..], "truncation"),
        (&b""[..], "truncation"),
    ] {
        let input = [PREFIX.as_bytes(), tail].concat();
        let error = parse_capture(input.as_slice(), 7).unwrap_err();

        match expected {
            "noise" => assert!(matches!(error.kind, ProtocolErrorKind::InvalidAscii)),
            _ => assert!(matches!(error.kind, ProtocolErrorKind::UnexpectedEof)),
        }
        assert_eq!(error.frame, tail);
        assert!(!error.partial.complete);
        assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
    }
}

#[test]
fn stops_after_end_without_consuming_the_next_request() {
    let mut input = &b"BEGIN 7 1\nEND 7 complete 0\nBEGIN 8 1\nEND 8 partial 0\n"[..];

    assert!(parse_capture(&mut input, 7).unwrap().complete);
    assert!(!parse_capture(&mut input, 8).unwrap().complete);
    assert!(input.is_empty());
}

#[test]
fn preserves_valid_frames_and_unfinished_bytes_on_transport_error() {
    struct Disconnect;

    impl Read for Disconnect {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    let tail = b"DATA 7 T2_PAGE";
    let input = [PREFIX.as_bytes(), tail].concat();
    let reader = BufReader::new(input.as_slice().chain(Disconnect));
    let error = parse_capture(reader, 7).unwrap_err();

    assert!(matches!(
        error.kind,
        ProtocolErrorKind::Io(ref cause) if cause.kind() == io::ErrorKind::BrokenPipe
    ));
    assert_eq!(error.partial.regions[0].bytes, [0, 1, 0xFE, 0xFF]);
    assert_eq!(error.frame, tail);
}

#[test]
fn rejects_unsupported_capture_versions() {
    let error = parse_capture(&b"BEGIN 7 2\n"[..], 7).unwrap_err();

    assert!(matches!(error.kind, ProtocolErrorKind::UnsupportedVersion(2)));
    assert!(!error.partial.complete);
    assert!(error.partial.raw_events.is_empty());
}

fn firmware_capture(name: &str, id: u32) -> know_nfc::model::Capture {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("firmware/know_nfc/fixtures")
        .join(name);
    let transcript = std::fs::read(&path)
        .unwrap_or_else(|error| panic!("could not load {}: {error}", path.display()));
    parse_capture(transcript.as_slice(), id).unwrap()
}

#[test]
fn firmware_type2_fixture_preserves_pages_and_public_ndef() {
    let capture = firmware_capture("type2.txt", 7);
    assert!(capture.complete);
    assert!(capture.issues.is_empty());
    assert!(capture.meta.iter().any(|m| m.key == "uid" && m.value == "04010203040506"));
    let pages: Vec<_> = capture.regions.iter().filter(|r| r.kind == "T2_PAGE").collect();
    assert_eq!(pages.len(), 16);
    for (index, page) in pages.iter().enumerate() {
        assert_eq!(page.offset as usize, index);
        assert_eq!(page.bytes.len(), 4);
    }
    assert_eq!(pages[3].bytes, [0xE1, 0x10, 0x06, 0x00]);
    assert_eq!(pages[4].bytes, [0x03, 0x05, 0xD1, 0x01]);
    let ndef: Vec<_> = capture.regions.iter().filter(|r| r.kind == "NDEF")
        .flat_map(|r| r.bytes.iter().copied()).collect();
    assert_eq!(ndef, [0xD1, 0x01, 0x01, 0x55, 0x00]);
}

#[test]
fn firmware_protected_fixture_keeps_public_file_prefix_and_denial() {
    let capture = firmware_capture("type4-denied.txt", 13);
    assert!(!capture.complete);
    assert_eq!(capture.regions.len(), 1);
    assert_eq!(capture.regions[0].kind, "T4_FILE");
    assert_eq!(capture.regions[0].offset, 0);
    assert_eq!(capture.regions[0].bytes, [0, 5]);
    assert!(capture.issues.iter().any(|i| i.code == "DENIED" && i.kind == "T4_FILE"));
}
