use know_nfc::{backup::{entry_from_path, list_backups}, model::{ReadIssue, Region}, protocol::parse_capture, view::{issue_text, memory_groups, mifare_classic, spaced_hex}};
use std::path::Path;

fn region(kind: &str, offset: u32, bytes: &[u8]) -> Region {
    Region { kind: kind.into(), offset, bytes: bytes.to_vec() }
}

#[test]
fn consecutive_regions_of_one_kind_share_a_group_and_keep_their_addresses() {
    let groups = memory_groups(&[
        region("T2_PAGE", 4, &[0x03, 0x05, 0xD1, 0x01]),
        region("T2_PAGE", 5, b"U\0ab"),
        region("NDEF", 0, &[0xD1]),
    ]);
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0].label.as_str(), groups[0].bytes), ("Páginas Tipo 2", 8));
    assert_eq!(groups[0].rows[1].address, "5");
    assert_eq!(groups[0].rows[1].hex, "55 00 61 62");
    assert_eq!(groups[0].rows[1].text, "U·ab");
    assert_eq!(groups[1].label, "Mensaje NDEF");
}

#[test]
fn long_region_continues_on_relative_lines() {
    let rows = &memory_groups(&[region("T4_FILE", 32, &[0xAA; 20])])[0].rows;
    assert_eq!(rows.iter().map(|row| row.address.as_str()).collect::<Vec<_>>(), ["32", "+16"]);
    assert_eq!(rows[1].hex, "AA AA AA AA");
}

#[test]
fn empty_region_still_shows_its_address() {
    assert_eq!(memory_groups(&[region("T5_BLOCK", 3, &[])])[0].rows[0].address, "3");
}

#[test]
fn hex_is_spaced_only_when_it_is_whole_bytes() {
    assert_eq!(spaced_hex("04A1B2C3"), "04 A1 B2 C3");
    assert_eq!(spaced_hex("ABC"), "ABC");
    assert_eq!(spaced_hex("SELECT_NDEF"), "SELECT_NDEF");
}

#[test]
fn issue_names_the_protected_area_in_plain_words() {
    let text = issue_text(&ReadIssue { code: "DENIED".into(), kind: "T4_FILE".into() });
    assert_eq!(text, "La tarjeta protege «Archivo Tipo 4»; no se pudo leer.");
}

#[test]
fn backup_name_gives_time_and_uid() {
    let entry = entry_from_path(Path::new("/x/capture-1796364932-04A1B2C3-0.json")).unwrap();
    assert_eq!((entry.saved_at, entry.uid.as_deref()), (1796364932, Some("04A1B2C3")));
    let entry = entry_from_path(Path::new("capture-12-3.json")).unwrap();
    assert_eq!((entry.saved_at, entry.uid), (12, None));
    assert_eq!(entry_from_path(Path::new("notas.json")), None);
    assert_eq!(entry_from_path(Path::new("capture-1-AB-0.json.tmp")), None);
}

#[test]
fn backups_are_listed_newest_first_and_a_missing_folder_is_empty() {
    let folder = std::env::temp_dir().join(format!("knownfc-list-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    for name in ["capture-10-AA-0.json", "capture-30-BB-0.json", "capture-20-0.json", "otro.txt"] {
        std::fs::write(folder.join(name), "").unwrap();
    }
    let saved: Vec<_> = list_backups(&folder).iter().map(|entry| entry.saved_at).collect();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(saved, [30, 20, 10]);
    assert!(list_backups(&folder).is_empty());
}

fn selected(protocol: &str, sak: &str) -> know_nfc::model::Capture {
    let wire = format!("BEGIN 2 1\nMETA 2 protocol {protocol}\nMETA 2 sak {sak}\nERROR 2 UNSUPPORTED NDEF\nEND 2 partial 0\n");
    parse_capture(wire.as_bytes(), 2).unwrap()
}

#[test]
fn mifare_classic_size_follows_the_selection_answer() {
    let one_k = mifare_classic(&selected("MIFARE", "08")).unwrap();
    assert_eq!((one_k.name, one_k.sectors.len(), one_k.bytes()), ("MIFARE Classic 1K", 16, 1024));
    let four_k = mifare_classic(&selected("MIFARE", "18")).unwrap();
    assert_eq!((four_k.sectors.len(), four_k.bytes()), (40, 4096));
    let unknown = mifare_classic(&selected("MIFARE", "28")).unwrap();
    assert_eq!((unknown.name, unknown.bytes()), ("MIFARE Classic", 0));
}

#[test]
fn other_protocols_are_not_mifare_classic() {
    assert_eq!(mifare_classic(&selected("ISO_DEP", "08")), None);
}

#[test]
fn classic_blocks_are_grouped_by_sector_with_the_keys_that_opened_them() {
    let groups = memory_groups(&[
        region("MFC_KEY_A", 0, &[0xFF; 6]),
        region("MFC_BLOCK", 0, &[1; 16]),
        region("MFC_BLOCK", 3, &[2; 16]),
        region("MFC_KEY_B", 0, &[0xA0; 6]),
        region("MFC_KEY_A", 1, &[0xFF; 6]),
        region("MFC_BLOCK", 4, &[3; 16]),
    ]);
    assert_eq!(groups.len(), 2);
    assert_eq!((groups[0].label.as_str(), groups[0].note.as_str(), groups[0].bytes), ("Sector 0", "clave A FFFFFFFFFFFF, clave B A0A0A0A0A0A0", 32));
    assert_eq!(groups[0].rows[1].address, "3");
    assert_eq!((groups[1].label.as_str(), groups[1].note.as_str()), ("Sector 1", "clave A FFFFFFFFFFFF"));
}

#[test]
fn classic_card_knows_which_sectors_were_read_and_whether_it_is_blank() {
    let mut wire = String::from("BEGIN 2 1\nMETA 2 protocol MIFARE\nMETA 2 sak 09\n");
    for block in 0..20 {
        let bytes = match block { 0 => "AA".repeat(16), 7 => "FF".repeat(16), 9 => "01".repeat(16), _ => "00".repeat(16) };
        if block / 4 != 3 {
            wire += &format!("DATA 2 MFC_BLOCK {block} {bytes}\n");
        }
    }
    let partial = mifare_classic(&parse_capture(format!("{wire}ERROR 2 DENIED MFC_SECTOR_03\nEND 2 partial 256\n").as_bytes(), 2).unwrap()).unwrap();
    assert_eq!(partial.read, [true, true, true, false, true]);
    assert!(!partial.blank);

    let blank = "BEGIN 2 1\nMETA 2 protocol MIFARE\nMETA 2 sak 09\n".to_owned()
        + &(0..20).map(|block| format!("DATA 2 MFC_BLOCK {block} {}\n", if block == 0 || block % 4 == 3 { "FF".repeat(16) } else { "00".repeat(16) })).collect::<String>();
    assert!(mifare_classic(&parse_capture(format!("{blank}END 2 complete 320\n").as_bytes(), 2).unwrap()).unwrap().blank);
}

#[test]
fn write_summary_counts_each_outcome_and_names_refused_blocks() {
    use know_nfc::{view::write_summary, xixei::WriteReport};
    let report = WriteReport { written: vec![4], unchanged: vec![5, 6], refused: vec![8, 9] };
    assert_eq!(write_summary(&report), "Se escribieron y verificaron 1 bloque. 2 bloques ya tenían los mismos datos y quedaron sin cambios. \
No se pudo escribir en 2 bloques (8, 9): el sector no abrió con claves conocidas o la tarjeta rechazó el cambio.");
    assert_eq!(write_summary(&WriteReport::default()), "No había bloques que escribir.");
}

mod transit {
    use know_nfc::model::{Capture, Meta, Region};
    use know_nfc::stations::Stations;
    use know_nfc::suica::{self, region_kind};
    use know_nfc::view::{card_title, transit_rows};

    const TABLE: &str = "0\t1\t1\t会社\tCo\t線\tLine\tあ\tAlpha\t35.0\t139.0\n0\t1\t2\t会社\tCo\t線\tLine\tべ\tBeta\t35.0\t139.2\n";

    fn record(terminal: u8, process: u8, from: (u8, u8), to: (u8, u8), balance: u16) -> Vec<u8> {
        let mut block = vec![0u8; 16];
        block[0] = terminal;
        block[1] = process;
        block[4..6].copy_from_slice(&(19u16 << 9 | 11 << 5 | 6).to_be_bytes());
        block[6..8].copy_from_slice(&[from.0, from.1]);
        block[8..10].copy_from_slice(&[to.0, to.1]);
        block[10..12].copy_from_slice(&balance.to_le_bytes());
        block
    }

    fn capture(blocks: Vec<Vec<u8>>) -> Capture {
        Capture {
            meta: vec![Meta { key: "protocol".into(), value: "T3T".into() }],
            regions: blocks.into_iter().enumerate()
                .map(|(number, bytes)| Region { kind: region_kind(suica::SYSTEM, suica::HISTORY), offset: number as u32, bytes })
                .collect(),
            ..Capture::default()
        }
    }

    #[test]
    fn trip_load_and_unknown_station_are_worded_for_the_table() {
        let capture = capture(vec![
            record(0x16, 0x01, (1, 1), (1, 9), 1000),
            record(0x1F, 0x02, (1, 2), (0, 0), 1200),
            record(0x16, 0x01, (1, 1), (1, 2), 200),
        ]);
        let rows = transit_rows(&suica::report(&capture).unwrap(), &Stations::parse(TABLE));
        assert_eq!((rows[0].what.as_str(), rows[0].place.as_str(), rows[0].line.as_str()), ("Viaje", "Alpha (あ) → Estación 01/09", "Co · Line"));
        assert_eq!((rows[0].amount.as_str(), rows[0].balance.as_str(), rows[0].debit), ("-¥200", "¥1,000", true));
        assert_eq!((rows[1].what.as_str(), rows[1].place.as_str(), rows[1].debit), ("Recarga", "Máquina de recarga · Beta (べ)", false));
        assert_eq!(rows[1].amount, "+¥1,000");
        assert_eq!((rows[2].amount.as_str(), rows[2].date.as_str(), rows[2].time.as_str()), ("—", "2019-11-06", ""));
    }

    #[test]
    fn purchase_shows_its_time_and_an_undocumented_code_is_shown_as_is() {
        let mut shop = record(0xC7, 0x46, (0, 0), (0, 0), 870);
        shop[6] = 21 << 3;
        shop[7] = 3 << 5;
        let capture = capture(vec![shop, record(0x99, 0x55, (1, 1), (1, 2), 1000)]);
        let rows = transit_rows(&suica::report(&capture).unwrap(), &Stations::default());
        assert_eq!((rows[0].what.as_str(), rows[0].time.as_str(), rows[0].place.as_str()), ("Compra", "21:03", "Terminal de tienda"));
        assert_eq!((rows[1].what.as_str(), rows[1].place.as_str()), ("Operación 55", "Estación 01/01 → Estación 01/02"));
    }

    #[test]
    fn title_names_the_transit_card_and_falls_back_to_the_protocol() {
        assert_eq!(card_title(&capture(vec![record(0x16, 1, (1, 1), (1, 2), 5)])), "Suica · transporte de Japón");
        assert_eq!(card_title(&capture(Vec::new())), "NFC Forum Tipo 3");
        assert_eq!(card_title(&Capture::default()), "Tarjeta sin identificar");
    }
}
