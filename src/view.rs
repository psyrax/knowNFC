//! Wording and table layouts shared by every presentation of a capture.

use crate::model::{Capture, ReadIssue, Region};

/// Readable name of a metadata key sent by the reader.
pub fn meta_label(key: &str) -> String {
    match key {
        "technology" => "Tecnología".into(),
        "protocol" => "Protocolo".into(),
        "uid" => "UID".into(),
        "atqa" => "ATQA".into(),
        "sak" => "SAK".into(),
        "ats" => "ATS".into(),
        "sensb" => "SENSB".into(),
        "attrib" => "ATTRIB".into(),
        "ndef_stage" => "Etapa NDEF".into(),
        "ndef_sw" => "Respuesta NDEF".into(),
        "cdmx_mi_sw" => "Respuesta de la aplicación".into(),
        "cdmx_mi_aid" => "AID".into(),
        "emv_sw" => "Respuesta del directorio de pagos".into(),
        "emv_aid" => "Aplicación de pago".into(),
        "felica_systems" => "Sistemas FeliCa".into(),
        "reader" => "Lector".into(),
        "reader_serial" => "Serie del lector".into(),
        "reader_firmware" => "Firmware del lector".into(),
        other => other.replace('_', " "),
    }
}

/// Readable form of a metadata value; unknown values pass through unchanged.
pub fn meta_value(key: &str, value: &str) -> String {
    let known = match (key, value) {
        ("technology", "NFC_A") => "NFC-A · ISO 14443-A",
        ("technology", "NFC_B") => "NFC-B · ISO 14443-B",
        ("technology", "NFC_F") => "NFC-F · FeliCa",
        ("technology", "NFC_V") => "NFC-V · ISO 15693",
        ("protocol", "T1T") => "NFC Forum Tipo 1",
        ("protocol", "T2T") => "NFC Forum Tipo 2",
        ("protocol", "T3T") => "NFC Forum Tipo 3",
        ("protocol", "ISO_DEP") => "ISO-DEP · ISO 14443-4",
        ("protocol", "ISO15693") => "ISO 15693 · Tipo 5",
        ("protocol", "NFC_DEP") => "NFC-DEP",
        ("protocol", "MIFARE") => "MIFARE Classic",
        ("protocol", "UNKNOWN") | ("technology", "UNKNOWN") => "Sin identificar",
        ("reader", _) => return value.replace('_', " "),
        _ => return value.to_owned(),
    };
    known.to_owned()
}

/// Hex bytes in pairs, as printed on most cards and readers.
pub fn spaced_hex(compact: &str) -> String {
    if compact.len() % 2 != 0 || !compact.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return compact.to_owned();
    }
    compact.as_bytes().chunks(2).map(|pair| String::from_utf8_lossy(pair).into_owned()).collect::<Vec<_>>().join(" ")
}

/// Readable name of a memory region kind.
pub fn region_label(kind: &str) -> String {
    match kind {
        "T2_PAGE" => "Páginas Tipo 2".into(),
        "T4_FILE" => "Archivo Tipo 4".into(),
        "T5_BLOCK" => "Bloques Tipo 5".into(),
        "NDEF" => "Mensaje NDEF".into(),
        "MFC_BLOCK" => "Bloques MIFARE Classic".into(),
        "MFC_KEY_A" => "Claves A".into(),
        "MFC_KEY_B" => "Claves B".into(),
        _ if kind.starts_with("MFC_SECTOR_") => match kind["MFC_SECTOR_".len()..].parse::<u32>() {
            Ok(sector) => format!("Sector {sector}"),
            Err(_) => kind.replace('_', " "),
        },
        _ if kind.starts_with("FELICA_") => match kind["FELICA_".len()..].split_once('_') {
            Some((system, service)) => format!("Servicio {service} · sistema {system}"),
            None => kind.replace('_', " "),
        },
        "CDMX_MI_SELECT" => "Selección de aplicación".into(),
        _ if kind.starts_with("CDMX_MI_") => crate::movilidad::file_label(kind),
        _ if crate::emv::is_region(kind) => crate::emv::file_label(kind),
        other => other.replace('_', " "),
    }
}

/// One sentence telling what went wrong and where.
pub fn issue_text(issue: &ReadIssue) -> String {
    let place = region_label(&issue.kind);
    match issue.code.as_str() {
        "NO_TAG" => "No se detectó una tarjeta. Acércala a la antena y vuelve a leer.".into(),
        "MULTIPLE_TAGS" => "Hay varias tarjetas sobre el lector. Deja solo una.".into(),
        "REMOVED" => format!("La tarjeta se retiró durante la lectura de «{place}»."),
        "DENIED" => format!("La tarjeta protege «{place}»; no se pudo leer."),
        "UNSUPPORTED" => format!("El lector no admite la lectura de «{place}»."),
        "TIMEOUT" => format!("La tarjeta no respondió a tiempo en «{place}»."),
        "LIMIT" => format!("«{place}» supera el límite de lectura; la captura está recortada."),
        "HOST_INTERRUPTED" => "La conexión con el lector se interrumpió; la captura quedó parcial.".into(),
        "INTERNAL" if issue.kind == "NDEF" => "El lector detectó algo que no pudo identificar. Pasa con tarjetas de bloqueo RFID o con varias tarjetas juntas; deja una sola sobre la antena.".into(),
        "INTERNAL" => format!("El lector falló al leer «{place}»."),
        code => format!("{code} en «{place}»."),
    }
}

/// True when the reader answered without finding anything to describe.
pub fn is_empty(capture: &Capture) -> bool {
    capture.meta.is_empty() && capture.regions.is_empty()
}

/// One line of a hex dump: where it starts, its bytes, and their printable text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HexRow {
    pub address: String,
    pub hex: String,
    pub text: String,
}

/// Consecutive regions of one kind, laid out as dump lines.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemoryGroup {
    pub label: String,
    /// What opened this part of the card, when something had to.
    pub note: String,
    pub bytes: usize,
    pub rows: Vec<HexRow>,
    /// One sentence telling what this part of the card is.
    pub about: String,
    /// What its fields mean.
    pub notes: Vec<crate::explain::Note>,
}

pub const BYTES_PER_ROW: usize = 16;

/// Lay out the regions in arrival order. A region's first line carries its own
/// address (a page, block or byte offset); longer regions continue on `+n` lines.
pub fn memory_groups(regions: &[Region]) -> Vec<MemoryGroup> {
    let key = |kind: &str, sector: u32| regions.iter()
        .find(|region| region.kind == kind && region.offset == sector)
        .map(|region| region.bytes.iter().map(|byte| format!("{byte:02X}")).collect::<String>());
    let mut groups: Vec<(String, MemoryGroup)> = Vec::new();
    for region in regions {
        if region.kind.starts_with("MFC_KEY_") {
            continue; // shown beside the sector each key opens
        }
        // MIFARE Classic blocks are told apart by sector; everything else by kind.
        let sector = (region.kind == "MFC_BLOCK").then(|| classic_sector(region.offset));
        let id = sector.map_or_else(|| region.kind.clone(), |sector| format!("MFC_SECTOR_{sector:02}"));
        if groups.last().is_none_or(|(last, _)| *last != id) {
            let note = sector.map_or_else(String::new, |sector| {
                [("clave A", key("MFC_KEY_A", sector)), ("clave B", key("MFC_KEY_B", sector))].into_iter()
                    .filter_map(|(name, key)| Some(format!("{name} {}", key?)))
                    .collect::<Vec<_>>().join(", ")
            });
            groups.push((id.clone(), MemoryGroup {
                label: region_label(&id), note, bytes: 0, rows: Vec::new(),
                about: crate::explain::about(&id), notes: crate::explain::notes(regions, &id),
            }));
        }
        let group = &mut groups.last_mut().expect("a group was just ensured").1;
        group.bytes += region.bytes.len();
        if region.bytes.is_empty() {
            group.rows.push(HexRow { address: region.offset.to_string(), hex: String::new(), text: String::new() });
        }
        for (index, chunk) in region.bytes.chunks(BYTES_PER_ROW).enumerate() {
            group.rows.push(HexRow {
                address: if index == 0 { region.offset.to_string() } else { format!("+{}", index * BYTES_PER_ROW) },
                hex: chunk.iter().map(|byte| format!("{byte:02X}")).collect::<Vec<_>>().join(" "),
                text: chunk.iter().map(|&byte| if byte.is_ascii_graphic() || byte == b' ' { byte as char } else { '·' }).collect(),
            });
        }
    }
    groups.into_iter().map(|(_, group)| group).collect()
}

/// The sector a MIFARE Classic block belongs to: 4 blocks each, then 16 on a 4K card.
pub fn classic_sector(block: u32) -> u32 {
    if block < 128 { block / 4 } else { 32 + (block - 128) / 16 }
}

/// A MIFARE Classic chip, recognized from what it answers during selection.
/// Its sectors open only with keys, so a public read captures none of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MifareClassic {
    pub name: &'static str,
    /// Blocks in each sector, in order; empty when the size is not known.
    pub sectors: Vec<u8>,
    /// Whether every block of each sector was read.
    pub read: Vec<bool>,
    /// True when all sectors were read and no data block holds anything.
    pub blank: bool,
}

impl MifareClassic {
    pub fn bytes(&self) -> usize {
        self.sectors.iter().map(|&blocks| usize::from(blocks) * 16).sum()
    }
}

pub fn mifare_classic(capture: &Capture) -> Option<MifareClassic> {
    let meta = |key: &str| capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str());
    if meta("protocol") != Some("MIFARE") {
        return None;
    }
    let (name, sectors) = match meta("sak") {
        Some("09") => ("MIFARE Classic Mini", vec![4; 5]),
        Some("08" | "88") => ("MIFARE Classic 1K", vec![4; 16]),
        Some("18") => ("MIFARE Classic 4K", [vec![4; 32], vec![16; 8]].concat()),
        _ => ("MIFARE Classic", Vec::new()),
    };
    let blocks = |sector: usize| capture.regions.iter()
        .filter(move |region| region.kind == "MFC_BLOCK" && classic_sector(region.offset) as usize == sector);
    let read: Vec<bool> = sectors.iter().enumerate()
        .map(|(sector, &size)| blocks(sector).count() == usize::from(size))
        .collect();
    // Block 0 holds the maker's data and the last block of a sector holds its keys.
    let blank = !read.is_empty() && read.iter().all(|read| *read) && sectors.iter().enumerate().all(|(sector, &size)| {
        let mut ordered: Vec<_> = blocks(sector).collect();
        ordered.sort_by_key(|region| region.offset);
        ordered.iter().take(usize::from(size) - 1)
            .all(|region| region.offset == 0 || region.bytes.iter().all(|byte| *byte == 0))
    });
    Some(MifareClassic { name, sectors, read, blank })
}

/// One line telling how a write went, block by block where it matters.
pub fn write_summary(report: &crate::xixei::WriteReport) -> String {
    let count = |blocks: &[u8], one: &str, many: &str| match blocks.len() {
        1 => format!("1 {one}"),
        total => format!("{total} {many}"),
    };
    let mut parts = Vec::new();
    if !report.written.is_empty() {
        parts.push(format!("Se escribieron y verificaron {}.", count(&report.written, "bloque", "bloques")));
    }
    if !report.unchanged.is_empty() {
        parts.push(format!("{} sin cambios.", count(&report.unchanged, "bloque ya tenía los mismos datos y quedó", "bloques ya tenían los mismos datos y quedaron")));
    }
    if !report.refused.is_empty() {
        let list = report.refused.iter().map(u8::to_string).collect::<Vec<_>>().join(", ");
        parts.push(format!("No se pudo escribir en {} ({list}): el sector no abrió con claves conocidas o la tarjeta rechazó el cambio.",
            count(&report.refused, "bloque", "bloques")));
    }
    if parts.is_empty() {
        return "No había bloques que escribir.".into();
    }
    parts.join(" ")
}

/// What to call the card in a capture: its network or product when known, else its protocol.
pub fn card_title(capture: &Capture) -> String {
    let meta = |key: &str| capture.meta.iter().find(|entry| entry.key == key).map(|entry| entry.value.as_str());
    crate::movilidad::report(capture).map(|report| report.title.to_owned())
        .or_else(|| crate::suica::report(capture).map(|_| "Suica · transporte de Japón".to_owned()))
        .or_else(|| mifare_classic(capture).map(|classic| classic.name.to_owned()))
        .or_else(|| crate::emv::report(capture).map(|payment| payment.label.unwrap_or_else(|| payment.network.to_owned())))
        .or_else(|| meta("protocol").map(|value| meta_value("protocol", value)))
        .unwrap_or_else(|| "Tarjeta sin identificar".to_owned())
}

/// One line of a transit card's history, worded for a table.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransitRow {
    pub date: String,
    /// Departure and arrival when both gates are known, otherwise the one time there is.
    pub time: String,
    pub what: String,
    /// Where it happened: the two stations of a trip, or the kind of machine.
    pub place: String,
    /// The line of the entry station, when the table knows it.
    pub line: String,
    pub amount: String,
    pub balance: String,
    /// True when money left the card.
    pub debit: bool,
}

/// The history of a Japanese transit card, newest first, with station names where the table has them.
pub fn transit_rows(report: &crate::suica::Report, stations: &crate::stations::Stations) -> Vec<TransitRow> {
    use crate::suica::{process_name, signed_yen, terminal_name, yen, Detail, Place};
    let name = |place: &Place| match stations.lookup(*place) {
        Some(station) => station.label(),
        None => format!("Estación {:02X}/{:02X}", place.line, place.station),
    };
    report.history.iter().map(|entry| {
        let mut what = process_name(entry.process).map_or_else(|| format!("Operación {:02X}", entry.process), str::to_owned);
        let machine = terminal_name(entry.terminal).map_or_else(|| format!("Terminal {:02X}", entry.terminal), str::to_owned);
        let (time, place, line) = match &entry.detail {
            Detail::Trip { entry: from, exit: to, entry_time, exit_time } => {
                let time = match (entry_time, exit_time) {
                    (Some(left), Some(arrived)) => format!("{} → {}", left.text(), arrived.text()),
                    (None, Some(arrived)) => format!("→ {}", arrived.text()),
                    _ => String::new(),
                };
                let line = stations.lookup(*from).map(|station| station.line_label()).unwrap_or_default();
                // A load or a ticket machine names the station it stands in and no destination.
                let place = if (to.line, to.station) == (0, 0) || from == to {
                    if (from.line, from.station) == (0, 0) { machine } else { format!("{machine} · {}", name(from)) }
                } else {
                    format!("{} → {}", name(from), name(to))
                };
                (time, place, line)
            }
            Detail::Shop { time, .. } => {
                what = "Compra".to_owned();
                (time.map(|time| time.text()).unwrap_or_default(), machine, String::new())
            }
            Detail::Bus { line, stop } => (String::new(), format!("Línea {line:04X} · parada {stop:04X}"), String::new()),
        };
        TransitRow {
            date: entry.date.map_or_else(|| "sin fecha".to_owned(), |date| date.text()),
            time,
            what,
            place,
            line,
            amount: entry.amount.map_or_else(|| "—".to_owned(), signed_yen),
            balance: yen(i32::from(entry.balance)),
            debit: entry.amount.is_some_and(|amount| amount < 0),
        }
    }).collect()
}
