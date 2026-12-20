use know_nfc::{movilidad::summary, protocol::parse_capture};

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
fn debit_preserves_signed_units_and_post_transaction_balance() {
    let mut record = [0u8; 29];
    record[..2].copy_from_slice(&(-600_i16).to_be_bytes());
    record[16] = 99;
    record[18] = 7;
    let hex: String = record.iter().map(|b| format!("{b:02X}")).collect();
    let wire = format!("BEGIN 2 1\nMETA 2 cdmx_mi_sw 9000\nMETA 2 cdmx_mi_aid 304554502E494341D48401019201\nDATA 2 CDMX_MI_SFI_15_R_1 0 {hex}\nEND 2 complete 29\n");
    let text = summary(&parse_capture(wire.as_bytes(), 2).unwrap()).unwrap();
    assert!(text.lines().any(|line| line.split_whitespace().collect::<Vec<_>>() == ["7","Cargo","-600","99"]));
}
