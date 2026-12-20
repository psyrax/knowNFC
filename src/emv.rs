//! Contactless payment cards (EMV): what the card tells any terminal before a
//! payment starts. The card number is truncated as soon as it is read.

use crate::model::Capture;
use std::ops::Range;

/// What a payment card says about itself, ready to present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    /// The payment network, from the application identifier.
    pub network: &'static str,
    /// The product name the issuer stored, such as `Debit Mastercard`.
    pub label: Option<String>,
    pub aid: String,
    /// Truncated number in groups of four, such as `5579 07•• •••• 1234`.
    pub number: Option<String>,
    /// `MM/AA`.
    pub expires: Option<String>,
    pub holder: Option<String>,
    pub country: Option<String>,
    pub pin_tries: Option<u8>,
    /// Transactions the card has started in its life.
    pub transactions: Option<u16>,
    /// The card's own list of past transactions, newest first. Most cards keep none.
    pub log: Vec<Transaction>,
    /// Readable name and byte count of each file read.
    pub files: Vec<(String, usize)>,
}

/// One entry of the transaction log some cards keep. Fields the card does not
/// record stay empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Transaction {
    /// `DD/MM/AA`.
    pub date: Option<String>,
    /// `HH:MM`.
    pub time: Option<String>,
    /// Amount with its currency, such as `$1,250.00 MXN`.
    pub amount: Option<String>,
    pub kind: Option<String>,
    /// What the chip answered. The bank's decision is not recorded: a terminal
    /// can close the chip without approval after the bank has said yes.
    pub outcome: Option<&'static str>,
    pub country: Option<String>,
    pub merchant: Option<String>,
    /// The card's transaction counter when this happened.
    pub counter: Option<u16>,
}

pub(crate) fn is_log(kind: &str) -> bool {
    kind.starts_with("EMV_LOG_R_")
}

pub fn is_region(kind: &str) -> bool {
    kind.starts_with("EMV_")
}

pub fn report(capture: &Capture) -> Option<Report> {
    let aid = capture.meta.iter().find(|entry| entry.key == "emv_aid")?.value.clone();
    let files = files(capture);
    // Log records are bare values laid out by the log format, not objects.
    let value = |wanted: u32| files.iter().filter(|(kind, _)| !is_log(kind)).find_map(|(_, bytes)| {
        objects(bytes).into_iter().find(|(tag, _)| *tag == wanted).map(|(_, range)| &bytes[range])
    });
    let text = |wanted: u32| value(wanted)
        .map(|bytes| bytes.iter().map(|&byte| byte as char).filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>())
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    let digits = value(0x5A).map(|pan| pan_digits(&nibbles(pan)))
        .or_else(|| value(0x57).or_else(|| value(0x9F6B)).map(|track| pan_digits(&nibbles(track))))
        .filter(|digits| digits.len() >= 8);
    // Track 2: number, a `D` separator, then the expiry as YYMM.
    let expiry = value(0x5F24).map(|date| nibbles(date))
        .or_else(|| value(0x57).or_else(|| value(0x9F6B)).and_then(|track| {
            let all = nibbles(track);
            let separator = all.iter().position(|&nibble| nibble == 0xD)?;
            all.get(separator + 1..separator + 5).map(<[u8]>::to_vec)
        }))
        .filter(|date| date.len() >= 4 && date[..4].iter().all(|&nibble| nibble < 10))
        .map(|date| format!("{}{}/{}{}", date[2], date[3], date[0], date[1]));
    Some(Report {
        network: network(&aid),
        label: text(0x9F12).or_else(|| text(0x50)),
        number: digits.map(|digits| grouped(&digits)),
        expires: expiry,
        // Contactless chips usually answer with a blank or generic name.
        holder: text(0x5F20).map(|name| name.trim_matches('/').replace('/', " ").trim().to_owned()).filter(|name| !name.is_empty()),
        country: value(0x5F28).map(|code| country(&nibbles(code))),
        pin_tries: value(0x9F17).and_then(|tries| tries.first().copied()),
        transactions: value(0x9F36).filter(|counter| counter.len() == 2).map(|counter| u16::from_be_bytes([counter[0], counter[1]])),
        log: value(0x9F4F).map(|format| {
            let layout = log_layout(format);
            let mut records: Vec<(u32, &Vec<u8>)> = files.iter()
                .filter_map(|(kind, bytes)| Some((kind.strip_prefix("EMV_LOG_R_")?.parse().ok()?, bytes)))
                .collect();
            records.sort_by_key(|(number, _)| *number); // record 1 is the most recent
            records.into_iter().filter_map(|(_, bytes)| transaction(&layout, bytes)).collect()
        }).unwrap_or_default(),
        files: files.iter().map(|(kind, bytes)| (file_label(kind), bytes.len())).collect(),
        aid,
    })
}

/// Readable name of an `EMV_*` region kind.
pub fn file_label(kind: &str) -> String {
    match kind {
        "EMV_PPSE" => "Directorio de pagos".into(),
        "EMV_FCI" => "Ficha de aplicación".into(),
        "EMV_RECORDS" => "Registros de pago".into(),
        "EMV_DATA_9F17" => "Intentos de NIP restantes".into(),
        "EMV_DATA_9F36" => "Contador de transacciones".into(),
        "EMV_DATA_9F13" => "Contador en el último pago en línea".into(),
        "EMV_DATA_9F4F" => "Formato del historial".into(),
        "EMV_LOG" => "Historial de transacciones".into(),
        _ if is_log(kind) => format!("Transacción {}", &kind["EMV_LOG_R_".len()..]),
        _ => match kind.strip_prefix("EMV_SFI_").and_then(|s| s.split_once("_R_")) {
            Some((sfi, record)) => format!("Registro {record} · archivo {sfi}"),
            None => kind.replace('_', " "),
        },
    }
}

/// Truncate the card number wherever the card repeats it, keeping its first six
/// and last four digits, and blank the magnetic-stripe verification data. Returns
/// whether anything changed. A full number and expiry are enough to pay online,
/// so they never reach a backup, the screen or a log.
pub fn redact(capture: &mut Capture) -> bool {
    let mut changed = false;
    for (kind, mut bytes) in files(capture) {
        if is_log(&kind) {
            continue; // bare values: reading them as objects would damage them
        }
        let before = bytes.clone();
        if !well_formed(&before) {
            // A number could hide past the point where reading the objects stopped:
            // keep nothing of a file that cannot be checked to its last byte.
            bytes.fill(0);
        }
        for (tag, range) in objects(&before) {
            match tag {
                0x5A => mask_number(&mut bytes[range], false),
                0x57 | 0x9F6B => mask_number(&mut bytes[range], true),
                0x56 => mask_track1(&mut bytes[range]),
                // The verification data of each track, when stored on its own.
                0x9F1F | 0x9F20 => bytes[range].fill(0),
                _ => {}
            }
        }
        if bytes == before {
            continue;
        }
        changed = true;
        let mut at = 0;
        for region in ordered(capture, &kind) {
            let size = capture.regions[region].bytes.len();
            capture.regions[region].bytes.copy_from_slice(&bytes[at..at + size]);
            at += size;
        }
    }
    if changed {
        // The received frames are kept beside the regions; they must tell the same story.
        for event in &mut capture.raw_events {
            let fields: Vec<&str> = event.split(' ').collect();
            let &["DATA", id, kind, offset, _] = fields.as_slice() else { continue };
            let Some(region) = capture.regions.iter()
                .find(|region| region.kind == kind && is_region(kind) && offset.parse() == Ok(region.offset)) else { continue };
            let hex: String = region.bytes.iter().map(|byte| format!("{byte:02X}")).collect();
            *event = format!("DATA {id} {kind} {offset} {hex}");
        }
    }
    changed
}

/// Indices of the regions of one kind, in offset order.
fn ordered(capture: &Capture, kind: &str) -> Vec<usize> {
    let mut indices: Vec<usize> = (0..capture.regions.len()).filter(|&i| capture.regions[i].kind == kind).collect();
    indices.sort_by_key(|&i| capture.regions[i].offset);
    indices
}

/// Each payment file with its chunks joined, in arrival order.
fn files(capture: &Capture) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    for region in &capture.regions {
        if is_region(&region.kind) && !files.iter().any(|(kind, _)| *kind == region.kind) {
            let bytes = ordered(capture, &region.kind).into_iter()
                .flat_map(|i| capture.regions[i].bytes.iter().copied()).collect();
            files.push((region.kind.clone(), bytes));
        }
    }
    files
}

/// Every primitive BER-TLV object, with the position of its value. Parsing stops
/// quietly at the first malformed object.
pub fn objects(bytes: &[u8]) -> Vec<(u32, Range<usize>)> {
    tree(bytes).into_iter().filter(|object| !object.constructed).map(|object| (object.tag, object.value)).collect()
}

/// One BER-TLV object: a tag, how deep it is nested, and where its value is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Object {
    pub tag: u32,
    pub depth: u8,
    /// A template whose value is more objects; they follow it in the list.
    pub constructed: bool,
    pub value: Range<usize>,
}

/// Every object in reading order, templates included. Parsing stops quietly at
/// the first malformed object.
pub fn tree(bytes: &[u8]) -> Vec<Object> {
    let mut found = Vec::new();
    walk(bytes, 0..bytes.len(), 0, &mut found);
    found
}

/// Whether every byte belongs to a well-formed object.
fn well_formed(bytes: &[u8]) -> bool {
    walk(bytes, 0..bytes.len(), 0, &mut Vec::new())
}

/// Returns false when it had to stop before the end of the span.
fn walk(bytes: &[u8], span: Range<usize>, depth: u8, found: &mut Vec<Object>) -> bool {
    let (mut pos, end) = (span.start, span.end);
    while pos < end {
        if bytes[pos] == 0 || bytes[pos] == 0xFF {
            pos += 1; // padding between objects
            continue;
        }
        let constructed = bytes[pos] & 0x20 != 0 && depth < 8;
        let mut tag = u32::from(bytes[pos]);
        pos += 1;
        if tag & 0x1F == 0x1F {
            loop {
                let Some(&byte) = bytes[..end].get(pos) else { return false };
                if tag > 0xFFFF {
                    return false;
                }
                tag = (tag << 8) | u32::from(byte);
                pos += 1;
                if byte & 0x80 == 0 {
                    break;
                }
            }
        }
        let Some(&first) = bytes[..end].get(pos) else { return false };
        pos += 1;
        let length = match first {
            0..=0x7F => usize::from(first),
            0x81 | 0x82 => {
                let count = usize::from(first & 3);
                let Some(raw) = bytes[..end].get(pos..pos + count) else { return false };
                pos += count;
                raw.iter().fold(0, |sum, &byte| (sum << 8) | usize::from(byte))
            }
            _ => return false,
        };
        if length > end - pos {
            return false;
        }
        found.push(Object { tag, depth, constructed, value: pos..pos + length });
        if constructed && !walk(bytes, pos..pos + length, depth + 1, found) {
            return false;
        }
        pos += length;
    }
    true
}

pub(crate) fn nibbles(bytes: &[u8]) -> Vec<u8> {
    bytes.iter().flat_map(|byte| [byte >> 4, byte & 15]).collect()
}

/// The leading decimal digits: a number ends at its `F` padding or `D` separator.
pub(crate) fn pan_digits(nibbles: &[u8]) -> Vec<u8> {
    nibbles.iter().copied().take_while(|&nibble| nibble < 10).collect()
}

/// Which digits of a number of this length are removed.
fn hidden(length: usize) -> Range<usize> {
    if length >= 13 { 6..length - 4 } else { 0..length.saturating_sub(4) }
}

/// Zero the middle digits of a packed number and, on a track, the issuer's
/// verification data that follows the expiry and service code.
fn mask_number(bytes: &mut [u8], track: bool) {
    let mut all = nibbles(bytes);
    let length = pan_digits(&all).len();
    for digit in hidden(length) {
        all[digit] = 0;
    }
    if track && all.get(length) == Some(&0xD) {
        for nibble in all.iter_mut().skip(length + 8).filter(|nibble| **nibble < 10) {
            *nibble = 0;
        }
    }
    for (byte, pair) in bytes.iter_mut().zip(all.chunks(2)) {
        *byte = (pair[0] << 4) | pair[1];
    }
}

/// Track 1 is text: `B<number>^<name>^<YYMM><service code><verification data>`.
fn mask_track1(bytes: &mut [u8]) {
    let start = usize::from(bytes.first() == Some(&b'B'));
    let length = bytes[start..].iter().take_while(|byte| byte.is_ascii_digit()).count();
    for digit in hidden(length) {
        bytes[start + digit] = b'0';
    }
    let mut carets = bytes.iter().enumerate().filter(|(_, byte)| **byte == b'^').map(|(at, _)| at);
    if let Some(second) = carets.nth(1) {
        for byte in bytes.iter_mut().skip(second + 8).filter(|byte| byte.is_ascii_digit()) {
            *byte = b'0';
        }
    }
}

pub(crate) fn grouped(digits: &[u8]) -> String {
    let hidden = hidden(digits.len());
    let shown: Vec<char> = digits.iter().enumerate()
        .map(|(at, &digit)| if hidden.contains(&at) { '•' } else { char::from(b'0' + digit) })
        .collect();
    shown.chunks(4).map(|group| group.iter().collect::<String>()).collect::<Vec<_>>().join(" ")
}

/// The log format is a list of tags, each followed by the length of its value.
pub(crate) fn log_layout(format: &[u8]) -> Vec<(u32, usize)> {
    let mut layout = Vec::new();
    let mut pos = 0;
    while pos < format.len() {
        let mut tag = u32::from(format[pos]);
        pos += 1;
        if tag & 0x1F == 0x1F {
            let Some(&second) = format.get(pos) else { break };
            tag = (tag << 8) | u32::from(second);
            pos += 1;
        }
        let Some(&length) = format.get(pos) else { break };
        pos += 1;
        layout.push((tag, usize::from(length)));
    }
    layout
}

fn transaction(layout: &[(u32, usize)], record: &[u8]) -> Option<Transaction> {
    let size: usize = layout.iter().map(|(_, length)| length).sum();
    if size == 0 || record.len() < size || record.iter().all(|&byte| byte == 0 || byte == 0xFF) {
        return None; // an unused slot
    }
    let mut entry = Transaction::default();
    let mut currency = None;
    let mut amount = None;
    let mut at = 0;
    for &(tag, length) in layout {
        let value = &record[at..at + length];
        at += length;
        let digits = nibbles(value);
        let decimal = digits.iter().all(|&digit| digit < 10);
        match tag {
            0x9A if length == 3 && decimal => entry.date = Some(format!("{}{}/{}{}/{}{}", digits[4], digits[5], digits[2], digits[3], digits[0], digits[1])),
            0x9F21 if length == 3 && decimal => entry.time = Some(format!("{}{}:{}{}", digits[0], digits[1], digits[2], digits[3])),
            0x9F02 if decimal => amount = Some(digits.iter().fold(0u64, |sum, &digit| sum * 10 + u64::from(digit))),
            0x5F2A if decimal => currency = Some(digits.iter().fold(0u32, |sum, &digit| sum * 10 + u32::from(digit))),
            0x9F1A if decimal => entry.country = Some(country(&digits)),
            0x9C if length == 1 => entry.kind = Some(match value[0] {
                0x00 => "Compra".into(),
                0x01 => "Retiro de efectivo".into(),
                0x09 => "Compra con retiro".into(),
                0x20 => "Devolución".into(),
                0x30 => "Consulta de saldo".into(),
                other => format!("Tipo {other:02X}"),
            }),
            0x9F27 if length == 1 => entry.outcome = Some(match value[0] >> 6 {
                0 => "Sin aprobar en el chip",
                1 => "Aprobada por el chip",
                2 => "Enviada al banco",
                _ => "Sin clasificar",
            }),
            0x9F36 if length == 2 => entry.counter = Some(u16::from_be_bytes([value[0], value[1]])),
            0x9F4E => entry.merchant = Some(value.iter().map(|&byte| byte as char)
                .filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>().trim().to_owned()).filter(|name| !name.is_empty()),
            _ => {}
        }
    }
    entry.amount = amount.map(|cents| {
        let whole = (cents / 100).to_string();
        let mut grouped = String::new();
        for (index, digit) in whole.chars().enumerate() {
            if index > 0 && (whole.len() - index) % 3 == 0 {
                grouped.push(',');
            }
            grouped.push(digit);
        }
        let code = match currency {
            Some(484) => "MXN".to_owned(),
            Some(840) => "USD".to_owned(),
            Some(978) => "EUR".to_owned(),
            Some(124) => "CAD".to_owned(),
            Some(826) => "GBP".to_owned(),
            Some(other) => format!("moneda {other:03}"),
            None => String::new(),
        };
        format!("${grouped}.{:02} {code}", cents % 100).trim_end().to_owned()
    });
    Some(entry)
}

fn network(aid: &str) -> &'static str {
    const NETWORKS: [(&str, &str); 13] = [
        ("A0000000043060", "Maestro"),
        ("A000000004", "Mastercard"),
        ("A0000000032010", "Visa Electron"),
        ("A000000003", "Visa"),
        ("A000000025", "American Express"),
        ("A000000724", "Carnet"),
        ("A000000152", "Discover"),
        ("A000000324", "Discover"),
        ("A000000065", "JCB"),
        ("A000000333", "UnionPay"),
        ("A000000277", "Interac"),
        ("A000000658", "Mir"),
        ("A000000042", "Cartes Bancaires"),
    ];
    NETWORKS.iter().find(|(prefix, _)| aid.starts_with(prefix)).map_or("Tarjeta de pago", |(_, name)| name)
}

/// ISO 3166-1 numeric code of the issuer's country.
pub(crate) fn country(code: &[u8]) -> String {
    let number = code.iter().fold(0u32, |sum, &digit| sum * 10 + u32::from(digit));
    match number {
        484 => "México".into(),
        840 => "Estados Unidos".into(),
        124 => "Canadá".into(),
        724 => "España".into(),
        32 => "Argentina".into(),
        76 => "Brasil".into(),
        152 => "Chile".into(),
        170 => "Colombia".into(),
        604 => "Perú".into(),
        826 => "Reino Unido".into(),
        250 => "Francia".into(),
        276 => "Alemania".into(),
        other => format!("Código {other:03}"),
    }
}
