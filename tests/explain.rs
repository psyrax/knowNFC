use know_nfc::{explain::{about, notes, Note}, model::Region};

fn region(kind: &str, offset: u32, bytes: &[u8]) -> Region {
    Region { kind: kind.into(), offset, bytes: bytes.to_vec() }
}

fn find<'a>(notes: &'a [Note], name: &str) -> &'a Note {
    notes.iter().find(|note| note.name == name).unwrap_or_else(|| panic!("no «{name}» in {notes:#?}"))
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len()).step_by(2).map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap()).collect()
}

#[test]
fn classic_block_zero_is_split_into_uid_check_and_maker_data() {
    let notes = notes(&[region("MFC_BLOCK", 0, &unhex("04A1B2C3D48804 000102030405060708".replace(' ', "").as_str()))], "MFC_SECTOR_00");
    assert_eq!(find(&notes, "UID").place, "Bloque 0 · bytes 0–3");
    assert!(find(&notes, "UID").meaning.starts_with("04 A1 B2 C3"));
    assert!(find(&notes, "Verificación del UID").meaning.contains("coincide"));
    assert!(find(&notes, "SAK de fábrica").meaning.contains("Classic 1K"));
}

#[test]
fn classic_trailer_explains_keys_and_factory_permissions() {
    let notes = notes(&[
        region("MFC_BLOCK", 4, &[0; 16]), region("MFC_BLOCK", 5, &[0; 16]), region("MFC_BLOCK", 6, &[0; 16]),
        region("MFC_BLOCK", 7, &unhex("000000000000FF078069FFFFFFFFFFFF")),
    ], "MFC_SECTOR_01");
    assert_eq!((notes[0].place.as_str(), notes[0].name.as_str()), ("Bloques 4–6", "Datos"));
    assert!(find(&notes, "Clave A").meaning.contains("nunca entrega"));
    let data = find(&notes, "Bloques de datos");
    assert_eq!((data.place.as_str(), data.depth), ("Bloques 4–6", 1));
    assert!(data.meaning.contains("clave A o la B"));
    assert!(find(&notes, "Claves y permisos").meaning.contains("La clave A cambia todo"));
    assert!(find(&notes, "Clave B").meaning.starts_with("FF FF FF FF FF FF"));
}

#[test]
fn classic_permissions_are_decoded_per_block_and_damage_is_reported() {
    // Block 0 read-only (0 1 0), blocks 1 and 2 key B only (0 1 1), trailer fixed (1 1 0).
    let trailer = |access: &str| region("MFC_BLOCK", 3, &unhex(&format!("000000000000{access}00000000000000")));
    let decoded = notes(&[trailer("07896F")], "MFC_SECTOR_00");
    let blocks: Vec<&Note> = decoded.iter().filter(|note| note.name == "Bloque de datos").collect();
    assert_eq!(blocks.len(), 3);
    assert!(blocks[0].meaning.starts_with("Solo leer, con la clave A o la B"));
    assert!(blocks[1].meaning.starts_with("Leer y escribir solo con la clave B"));
    assert!(find(&decoded, "Claves y permisos").meaning.starts_with("Nada se puede cambiar"));
    let damaged = notes(&[trailer("FF0781")], "MFC_SECTOR_00");
    assert!(find(&damaged, "Permisos dañados").meaning.contains("bloquea el sector"));
}

#[test]
fn a_value_block_shows_its_number() {
    let block = unhex("E803000017FCFFFFE803000005FA05FA");
    let notes = notes(&[region("MFC_BLOCK", 5, &block)], "MFC_SECTOR_01");
    assert!(find(&notes, "Bloque de valor").meaning.starts_with("1000 "));
}

#[test]
fn type_two_header_pages_are_named() {
    let notes = notes(&[
        region("T2_PAGE", 0, &[0x04, 0xA1, 0xB2, 0x9F]), region("T2_PAGE", 1, &[0xC3, 0xD4, 0xE5, 0xF6]),
        region("T2_PAGE", 2, &[0x44, 0x48, 0, 0]), region("T2_PAGE", 3, &[0xE1, 0x10, 0x12, 0]),
        region("T2_PAGE", 4, &[3, 0, 0xFE, 0]),
    ], "T2_PAGE");
    assert!(find(&notes, "UID").meaning.contains("04 A1 B2 C3 D4 E5 F6") && find(&notes, "UID").meaning.contains("NXP"));
    assert!(find(&notes, "Candados").meaning.contains("se puede reescribir"));
    assert!(find(&notes, "Capacidad").meaning.contains("144 bytes"));
    assert!(find(&notes, "Acceso").meaning.contains("leer y escribir"));
    assert_eq!(find(&notes, "Datos").place, "Páginas 4–4");
}

#[test]
fn payment_objects_are_named_nested_and_read() {
    // 70 { 5F24 expiry, 5F28 country, 8E cardholder verification, DF01 issuer data }
    let record = unhex("701B5F24032812315F280204848E0A00000000000000001F00DF010155");
    let notes = notes(&[region("EMV_SFI_01_R_1", 0, &record)], "EMV_SFI_01_R_1");
    assert_eq!((notes[0].place.as_str(), notes[0].name.as_str(), notes[0].depth), ("70", "Registro", 0));
    let expiry = find(&notes, "Vencimiento");
    assert_eq!((expiry.place.as_str(), expiry.depth), ("5F24", 1));
    assert!(expiry.meaning.contains("31/12/2028"));
    assert!(find(&notes, "País emisor").meaning.contains("México"));
    assert!(find(&notes, "Verificación del titular").meaning.contains("sin verificación siempre"));
    assert_eq!(find(&notes, "Dato propio del emisor").meaning, "55");
}

#[test]
fn a_logged_transaction_is_cut_by_the_log_format() {
    let regions = [
        region("EMV_DATA_9F4F", 0, &unhex("9F4F0B9F27019F02069A039F2103")),
        region("EMV_LOG_R_1", 0, &unhex("80000000125000261203184530")),
    ];
    let notes = notes(&regions, "EMV_LOG_R_1");
    assert_eq!(notes.iter().map(|note| note.place.as_str()).collect::<Vec<_>>(), ["byte 0", "bytes 1–6", "bytes 7–9", "bytes 10–12"]);
    assert!(find(&notes, "Respuesta del chip").meaning.contains("enviada al banco"));
    assert!(find(&notes, "Importe").meaning.contains("1250.00"));
    assert!(find(&notes, "Fecha").meaning.contains("03/12/2026"));
    assert!(find(&notes, "Hora").meaning.contains("18:45:30"));
    assert!(about("EMV_LOG_R_1").contains("transacción"));
}

#[test]
fn transport_files_and_wallet_records_are_explained() {
    let directory = unhex("C010C106101414041D01C106101515041D03");
    let files = notes(&[region("CDMX_MI_DIR", 0, &directory)], "CDMX_MI_DIR");
    assert_eq!(files.len(), 2);
    assert!(files[1].meaning.contains("3 registro(s) de 29 bytes"));
    let mut debit = [0u8; 29];
    debit[..2].copy_from_slice(&(-600_i16).to_be_bytes());
    debit[15] = 0x0D;
    debit[16] = 0x48;
    debit[18] = 7;
    let notes = notes(&[region("CDMX_MI_SFI_15_R_1", 0, &debit)], "CDMX_MI_SFI_15_R_1");
    assert!(find(&notes, "Importe").meaning.contains("-600 unidades"));
    assert!(find(&notes, "Saldo posterior").meaning.contains("3400 unidades"));
}

#[test]
fn unknown_parts_get_no_explanation_and_broken_data_does_not_panic() {
    assert!(notes(&[region("OTRA_COSA", 0, &[1, 2, 3])], "OTRA_COSA").is_empty());
    assert!(notes(&[region("T2_PAGE", 0, &[4])], "T2_PAGE").is_empty());
    assert!(notes(&[region("EMV_FCI", 0, &[0x6F, 0x40, 0x84])], "EMV_FCI").is_empty());
    assert_eq!(notes(&[region("EMV_LOG_R_1", 0, &[1, 2])], "EMV_LOG_R_1")[0].name, "Sin interpretar");
    assert!(notes(&[region("MFC_BLOCK", 3, &[0; 4])], "MFC_SECTOR_00").is_empty());
}
