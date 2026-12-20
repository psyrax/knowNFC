use know_nfc::{
    movilidad::{date_from_days, pesos, report as card_report, signed_pesos, summary, Date},
    protocol::parse_capture,
};

fn report(meta: &str) -> Option<String> {
    let frames = format!("BEGIN 2 1\nMETA 2 protocol ISO_DEP\n{meta}DATA 2 CDMX_MI_SFI_08_R_1 0 0000\nEND 2 complete 2\n");
    summary(&parse_capture(frames.as_bytes(), 2).unwrap())
}

#[test]
fn recognized_application_displays_public_record_without_claiming_a_trip() {
    let text = report("META 2 cdmx_mi_sw 9000\nMETA 2 cdmx_mi_aid 304554502E494341D48401019201\n").unwrap();
    assert!(text.contains("Movilidad Integrada · CDMX"));
    assert!(text.contains("Registro 1"));
    assert!(text.contains("2 bytes"));
}

#[test]
fn old_generic_selection_and_unsuccessful_selection_do_not_identify_cdmx() {
    assert_eq!(report("META 2 application CDMX_MOVILIDAD_INTEGRADA\nMETA 2 cdmx_mi_sw 9000\n"), None);
    assert_eq!(report("META 2 cdmx_mi_sw 6A82\nMETA 2 cdmx_mi_aid 304554502E494341D48401019201\n"), None);
}

#[test]
fn shared_identifier_discloses_ambiguity() {
    assert!(report("META 2 cdmx_mi_sw 9000\nMETA 2 cdmx_mi_aid 315449432E494341D48401019101\n").unwrap().contains("red sin confirmar"));
}

#[test]
fn debit_shows_signed_pesos_and_post_transaction_balance() {
    let mut record = [0u8; 29];
    record[..2].copy_from_slice(&(-600_i16).to_be_bytes());
    record[16] = 99;
    record[18] = 7;
    let hex: String = record.iter().map(|b| format!("{b:02X}")).collect();
    let wire = format!("BEGIN 2 1\nMETA 2 cdmx_mi_sw 9000\nMETA 2 cdmx_mi_aid 304554502E494341D48401019201\nDATA 2 CDMX_MI_SFI_15_R_1 0 {hex}\nEND 2 complete 29\n");
    let text = summary(&parse_capture(wire.as_bytes(), 2).unwrap()).unwrap();
    assert!(text.lines().any(|line| line.split_whitespace().collect::<Vec<_>>() == ["7", "sin", "fecha", "--:--", "Cargo", "-$6.00", "$0.99"]));
}

fn wallet(records: &[(&str, [u8; 29])]) -> know_nfc::movilidad::Report {
    let mut wire = "BEGIN 2 1\nMETA 2 cdmx_mi_sw 9000\nMETA 2 cdmx_mi_aid 304554502E494341D48401019201\n".to_owned();
    for (kind, record) in records {
        let hex: String = record.iter().map(|b| format!("{b:02X}")).collect();
        wire.push_str(&format!("DATA 2 {kind} 0 {hex}\n"));
    }
    wire.push_str(&format!("END 2 complete {}\n", records.len() * 29));
    card_report(&parse_capture(wire.as_bytes(), 2).unwrap()).unwrap()
}

fn put(record: &mut [u8; 29], at: usize, bytes: &[u8]) {
    record[at..at + bytes.len()].copy_from_slice(bytes);
}

#[test]
fn day_count_starts_in_1997_and_follows_leap_years() {
    assert_eq!(date_from_days(0), None);
    assert_eq!(date_from_days(1), Some(Date { year: 1997, month: 1, day: 2 }));
    assert_eq!(date_from_days(1154), Some(Date { year: 2000, month: 2, day: 29 }));
    assert_eq!(date_from_days(10_826), Some(Date { year: 2026, month: 8, day: 23 }));
    assert_eq!(date_from_days(u16::MAX), Some(Date { year: 2176, month: 6, day: 6 }));
}

#[test]
fn pesos_keep_two_decimals_and_sign() {
    assert_eq!(pesos(0), "$0.00");
    assert_eq!(pesos(2405), "$24.05");
    assert_eq!(pesos(-700), "-$7.00");
    assert_eq!(signed_pesos(2000), "+$20.00");
    assert_eq!(signed_pesos(-5), "-$0.05");
}

#[test]
fn debit_record_carries_its_date_and_time() {
    let mut record = [0u8; 29];
    put(&mut record, 0, &(-700_i16).to_be_bytes());
    put(&mut record, 2, &10_826_u16.to_be_bytes());
    put(&mut record, 4, &466_u16.to_be_bytes());
    put(&mut record, 14, &[0, 0x04, 0xB0]);
    put(&mut record, 17, &[0, 141]);
    let report = wallet(&[("CDMX_MI_SFI_15_R_1", record)]);
    let movement = &report.movements[0];
    assert_eq!((movement.number, movement.amount, movement.balance), (141, -700, 1200));
    assert_eq!((movement.date_text(), movement.time_text()), ("2026-08-23".to_owned(), "07:46".to_owned()));
}

#[test]
fn load_record_keeps_its_own_field_order() {
    let mut record = [0u8; 29];
    put(&mut record, 0, &10_821_u16.to_be_bytes());
    put(&mut record, 5, &[0, 0x09, 0x60]);
    put(&mut record, 8, &[0, 0x07, 0xD0]);
    put(&mut record, 11, &679_u16.to_be_bytes());
    put(&mut record, 20, &[0, 139]);
    let report = wallet(&[("CDMX_MI_SFI_14_R_1", record)]);
    let movement = &report.movements[0];
    assert_eq!((movement.name, movement.number, movement.amount, movement.balance), ("Recarga", 139, 2000, 2400));
    assert_eq!((movement.date_text(), movement.time_text()), ("2026-08-18".to_owned(), "11:19".to_owned()));
}

#[test]
fn impossible_time_and_undated_record_show_no_time() {
    let mut late = [0u8; 29];
    put(&mut late, 0, &(-500_i16).to_be_bytes());
    put(&mut late, 2, &10_821_u16.to_be_bytes());
    put(&mut late, 4, &1440_u16.to_be_bytes());
    put(&mut late, 17, &[0, 2]);
    let mut undated = [0u8; 29];
    put(&mut undated, 0, &(-500_i16).to_be_bytes());
    put(&mut undated, 4, &30_u16.to_be_bytes());
    put(&mut undated, 17, &[0, 1]);
    let report = wallet(&[("CDMX_MI_SFI_15_R_1", late), ("CDMX_MI_SFI_15_R_2", undated)]);
    assert_eq!(report.movements[0].date_text(), "2026-08-18");
    assert_eq!(report.movements[0].minutes, None);
    assert_eq!((report.movements[1].date, report.movements[1].minutes), (None, None));
}
