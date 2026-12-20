use know_nfc::{emv, model::Capture, protocol::parse_capture};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02X}")).collect()
}

fn tlv(tag: &[u8], value: &[u8]) -> Vec<u8> {
    let mut out = tag.to_vec();
    if value.len() > 127 {
        out.push(0x81);
    }
    out.push(value.len() as u8);
    out.extend_from_slice(value);
    out
}

// A made-up test number, not a real card.
const PAN: [u8; 8] = [0x54, 0x13, 0x33, 0x00, 0x89, 0x02, 0x00, 0x11];
const TRACK2: [u8; 19] = [0x54, 0x13, 0x33, 0x00, 0x89, 0x02, 0x00, 0x11, 0xD2, 0x81, 0x22, 0x01, 0x12, 0x34, 0x56, 0x78, 0x90, 0x12, 0x3F];

fn card() -> Capture {
    let fci = tlv(&[0x6F], &[tlv(&[0x84], &[0xA0, 0, 0, 0, 4, 0x10, 0x10]), tlv(&[0xA5], &tlv(&[0x50], b"Debit Mastercard"))].concat());
    let record = tlv(&[0x70], &[
        tlv(&[0x57], &TRACK2), tlv(&[0x5A], &PAN), tlv(&[0x5F, 0x24], &[0x28, 0x12, 0x31]),
        tlv(&[0x5F, 0x20], b"PRUEBA/TITULAR"), tlv(&[0x5F, 0x28], &[0x04, 0x84]),
        tlv(&[0x56], b"B5413330089020011^PRUEBA/TITULAR^28122011234567890"),
    ].concat());
    let wire = format!(
        "BEGIN 2 1\nMETA 2 protocol ISO_DEP\nMETA 2 emv_aid A0000000041010\nDATA 2 EMV_FCI 0 {}\nDATA 2 EMV_SFI_01_R_1 0 {}\nDATA 2 EMV_DATA_9F17 0 9F170103\nDATA 2 EMV_DATA_9F36 0 9F3602012C\nEND 2 complete {}\n",
        hex(&fci), hex(&record), fci.len() + record.len() + 9);
    parse_capture(wire.as_bytes(), 2).unwrap()
}

#[test]
fn redaction_keeps_only_the_first_six_and_last_four_digits_everywhere() {
    let mut capture = card();
    assert!(emv::redact(&mut capture));
    let record = &capture.regions.iter().find(|region| region.kind == "EMV_SFI_01_R_1").unwrap().bytes;
    let text = hex(record);
    assert!(!text.contains("5413330089020011"));
    assert!(text.contains("5413330000000011FFFF") || text.contains("5413330000000011"));
    // Track 2 keeps expiry and service code and loses the verification data.
    assert!(text.contains("5413330000000011D28122010000000000000F"));
    let ascii = String::from_utf8_lossy(record);
    assert!(ascii.contains("B5413330000000011^PRUEBA/TITULAR^28122010000000000"));
    assert!(!emv::redact(&mut capture), "a second pass finds nothing left to remove");
}

#[test]
fn received_frames_are_rewritten_with_the_truncated_number() {
    let mut capture = card();
    emv::redact(&mut capture);
    assert!(capture.raw_events.iter().all(|event| !event.contains("5413330089020011")));
    let again = parse_capture((capture.raw_events.join("\n") + "\n").as_bytes(), 2).unwrap();
    assert_eq!(again.regions, capture.regions);
}

#[test]
fn a_number_split_across_two_chunks_is_still_truncated() {
    let filler = tlv(&[0x9F, 0x46], &[0xAB; 118]);
    let record = tlv(&[0x70], &[filler, tlv(&[0x5A], &PAN)].concat());
    assert!(record.len() > 128);
    let wire = format!("BEGIN 2 1\nMETA 2 emv_aid A0000000031010\nDATA 2 EMV_SFI_02_R_1 0 {}\nDATA 2 EMV_SFI_02_R_1 128 {}\nEND 2 complete {}\n",
        hex(&record[..128]), hex(&record[128..]), record.len());
    let mut capture = parse_capture(wire.as_bytes(), 2).unwrap();
    assert!(emv::redact(&mut capture));
    let joined: Vec<u8> = capture.regions.iter().flat_map(|region| region.bytes.clone()).collect();
    assert!(hex(&joined).ends_with("5A085413330000000011"));
    assert_eq!(emv::report(&capture).unwrap().number.as_deref(), Some("5413 33•• •••• 0011"));
}

#[test]
fn report_names_the_network_and_shows_a_truncated_number() {
    let mut capture = card();
    emv::redact(&mut capture);
    let report = emv::report(&capture).unwrap();
    assert_eq!(report.network, "Mastercard");
    assert_eq!(report.label.as_deref(), Some("Debit Mastercard"));
    assert_eq!(report.number.as_deref(), Some("5413 33•• •••• 0011"));
    assert_eq!(report.expires.as_deref(), Some("12/28"));
    assert_eq!(report.holder.as_deref(), Some("PRUEBA TITULAR"));
    assert_eq!(report.country.as_deref(), Some("México"));
    assert_eq!(report.pin_tries, Some(3));
    assert_eq!(report.transactions, Some(300));
    assert_eq!(report.files[1], ("Registro 1 · archivo 01".to_owned(), capture.regions[1].bytes.len()));
}

#[test]
fn the_number_is_hidden_on_screen_even_in_a_capture_that_was_never_redacted() {
    assert_eq!(emv::report(&card()).unwrap().number.as_deref(), Some("5413 33•• •••• 0011"));
}

#[test]
fn the_card_log_is_decoded_with_its_own_format_newest_first_and_left_intact() {
    // Amount, currency, date, type, country, counter, time.
    let format = [0x9F, 0x27, 1, 0x9F, 0x02, 6, 0x5F, 0x2A, 2, 0x9A, 3, 0x9C, 1, 0x9F, 0x1A, 2, 0x9F, 0x36, 2, 0x9F, 0x21, 3];
    let newest = "80".to_owned() + "000000125000" + "0484" + "261203" + "00" + "0484" + "012C" + "184530";
    // Its amount starts with 5A 08: read as objects it would look like a card number.
    let older = "40".to_owned() + "5A0854133300" + "0840" + "261130" + "01" + "0840" + "012B" + "090500";
    let wire = format!("BEGIN 2 1\nMETA 2 emv_aid A0000000041010\nDATA 2 EMV_LOG_R_2 0 {older}\nDATA 2 EMV_LOG_R_1 0 {newest}\nDATA 2 EMV_LOG_R_3 0 {}\nDATA 2 EMV_DATA_9F4F 0 {}\nEND 2 complete 85\n",
        "00".repeat(20), hex(&tlv(&[0x9F, 0x4F], &format)));
    let mut capture = parse_capture(wire.as_bytes(), 2).unwrap();
    assert!(!emv::redact(&mut capture));
    let report = emv::report(&capture).unwrap();
    assert_eq!(report.number, None);
    assert_eq!(report.log.len(), 2, "the empty slot is not a transaction");
    let first = &report.log[0];
    assert_eq!(first.amount.as_deref(), Some("$1,250.00 MXN"));
    assert_eq!((first.date.as_deref(), first.time.as_deref()), (Some("03/12/26"), Some("18:45")));
    assert_eq!((first.kind.as_deref(), first.country.as_deref(), first.counter), (Some("Compra"), Some("México"), Some(300)));
    assert_eq!((first.outcome, report.log[1].outcome), (Some("Enviada al banco"), Some("Aprobada por el chip")));
    assert_eq!(report.log[1].kind.as_deref(), Some("Retiro de efectivo"));
    assert_eq!(report.log[1].country.as_deref(), Some("Estados Unidos"));
    assert_eq!(know_nfc::view::region_label("EMV_LOG_R_2"), "Transacción 2");
}

#[test]
fn a_card_without_a_log_reports_no_transactions() {
    assert!(emv::report(&card()).unwrap().log.is_empty());
}

#[test]
fn expiry_comes_from_track_two_when_the_card_has_no_expiry_object() {
    let record = tlv(&[0x70], &tlv(&[0x57], &TRACK2));
    let wire = format!("BEGIN 2 1\nMETA 2 emv_aid A0000000031010\nDATA 2 EMV_SFI_01_R_1 0 {}\nEND 2 complete {}\n", hex(&record), record.len());
    let report = emv::report(&parse_capture(wire.as_bytes(), 2).unwrap()).unwrap();
    assert_eq!((report.network, report.expires.as_deref()), ("Visa", Some("12/28")));
    assert_eq!(report.number.as_deref(), Some("5413 33•• •••• 0011"));
}

#[test]
fn a_card_without_a_payment_application_has_no_report_and_malformed_data_is_ignored() {
    let capture = parse_capture(&b"BEGIN 2 1\nMETA 2 protocol ISO_DEP\nEND 2 complete 0\n"[..], 2).unwrap();
    assert_eq!(emv::report(&capture), None);
    assert!(emv::objects(&[0x70, 0x05, 0x5A, 0x08, 0x12]).is_empty());
    assert!(emv::objects(&[0x9F]).is_empty());
}

#[test]
fn reading_through_the_serial_link_never_returns_the_full_number() {
    use std::io::{Cursor, Read, Write};
    struct Board(Cursor<Vec<u8>>);
    impl Read for Board {
        fn read(&mut self, bytes: &mut [u8]) -> std::io::Result<usize> { self.0.read(bytes) }
    }
    impl Write for Board {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> { Ok(bytes.len()) }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }
    let wire = format!("PONG 1 1 1.3\n{}\n", card().raw_events.join("\n"));
    let reading = know_nfc::device::read_card_from(Board(Cursor::new(wire.into_bytes()))).unwrap();
    assert!(reading.capture.raw_events.iter().all(|event| !event.contains("5413330089020011")));
    assert!(reading.capture.regions.iter().all(|region| !hex(&region.bytes).contains("5413330089020011")));
}

#[test]
fn a_file_that_cannot_be_read_to_its_last_byte_is_kept_empty() {
    // A well-formed object, then one whose length runs past the end, then a number.
    let broken = [tlv(&[0x9F, 0x36], &[0, 1]), vec![0x9F, 0x46, 0x7F], tlv(&[0x5A], &PAN)].concat();
    let wire = format!("BEGIN 2 1\nMETA 2 emv_aid A0000000041010\nDATA 2 EMV_SFI_01_R_1 0 {}\nEND 2 complete {}\n", hex(&broken), broken.len());
    let mut capture = parse_capture(wire.as_bytes(), 2).unwrap();
    assert!(emv::redact(&mut capture));
    assert!(capture.regions[0].bytes.iter().all(|&byte| byte == 0));
    assert!(capture.raw_events.iter().all(|event| !event.contains("5413330089020011")));
}

#[test]
fn track_verification_data_stored_on_its_own_is_blanked() {
    let record = tlv(&[0x70], &[tlv(&[0x9F, 0x1F], b"123456"), tlv(&[0x9F, 0x20], &[0x12, 0x34])].concat());
    let wire = format!("BEGIN 2 1\nMETA 2 emv_aid A0000000041010\nDATA 2 EMV_SFI_01_R_1 0 {}\nEND 2 complete {}\n", hex(&record), record.len());
    let mut capture = parse_capture(wire.as_bytes(), 2).unwrap();
    assert!(emv::redact(&mut capture));
    assert_eq!(hex(&capture.regions[0].bytes), "700E9F1F060000000000009F20020000");
}

#[test]
fn a_trace_leaves_out_what_a_payment_card_answers() {
    let lines = ["BEGIN 3 1", "NCI 3 RX 6105AABB", "NCI 3 TX 00001400A404000E325041592E5359532E444446303100",
        "NCI 3 RX 00000A5A0854133300890200119000", "DATA 3 EMV_SFI_01_R_1 0 5A085413330089020011", "END 3 complete 10"];
    let shown = know_nfc::device::hide_payment_answers(lines.iter().map(|line| line.to_string()).collect());
    assert_eq!(shown[1], "NCI 3 RX 6105AABB");
    assert_eq!(shown[3], "NCI 3 RX (oculto: 15 bytes de una tarjeta de pago)");
    assert_eq!(shown[4], "DATA 3 EMV_SFI_01_R_1 0 (oculto: 10 bytes)");
    assert!(shown.iter().all(|line| !line.contains("5413330089020011")));
}
