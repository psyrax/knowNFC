//! What the bytes of each part of a card mean: where a field is, what it is
//! called and what its value says.

use crate::{emv, model::Region, view::classic_sector};

/// One explained field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// Where it is: a block and byte range, a page, or an object's tag.
    pub place: String,
    pub name: String,
    /// What the value says, in words.
    pub meaning: String,
    /// Nesting inside the field above it.
    pub depth: u8,
}

fn note(place: impl Into<String>, name: impl Into<String>, meaning: impl Into<String>) -> Note {
    Note { place: place.into(), name: name.into(), meaning: meaning.into(), depth: 0 }
}

fn hex(bytes: &[u8]) -> String {
    let shown: Vec<String> = bytes.iter().take(16).map(|byte| format!("{byte:02X}")).collect();
    if bytes.len() > 16 { format!("{}… ({} bytes)", shown.join(" "), bytes.len()) } else { shown.join(" ") }
}

fn text(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| byte as char).filter(|c| c.is_ascii_graphic() || *c == ' ').collect::<String>().trim().to_owned()
}

/// The chunks of one kind joined in offset order.
fn joined(regions: &[Region], kind: &str) -> Vec<u8> {
    let mut parts: Vec<&Region> = regions.iter().filter(|region| region.kind == kind).collect();
    parts.sort_by_key(|region| region.offset);
    parts.into_iter().flat_map(|region| region.bytes.iter().copied()).collect()
}

/// One sentence telling what a memory group is. `id` is a region kind, or
/// `MFC_SECTOR_nn` for a MIFARE Classic sector.
pub fn about(id: &str) -> String {
    let fixed = match id {
        "T2_PAGE" => "La memoria de una etiqueta Tipo 2 va en páginas de 4 bytes. Las cuatro primeras son de la etiqueta; el resto es para datos.",
        "T4_FILE" => "El archivo NDEF de una etiqueta Tipo 4: dos bytes con el tamaño del mensaje y luego el mensaje.",
        "T5_BLOCK" => "La memoria de una etiqueta Tipo 5 va en bloques. El primero describe la etiqueta; el resto es para datos.",
        "NDEF" => "El mensaje NDEF ya reunido, sin los bytes de control de la etiqueta. Su lectura está arriba, en «Contenido».",
        "CDMX_MI_FCI" => "Lo que la aplicación de transporte contesta al seleccionarla: quién es y cómo es su chip.",
        "CDMX_MI_DIR" => "El índice de archivos de la aplicación: cuáles hay, de qué tipo y de qué tamaño.",
        "EMV_PPSE" => "El directorio de pagos: la lista de aplicaciones de pago que ofrece la tarjeta.",
        "EMV_FCI" => "Lo que la aplicación de pago contesta al seleccionarla: su nombre, idiomas y qué pide a la terminal.",
        "EMV_DATA_9F17" => "Contador que la tarjeta entrega a quien lo pida.",
        "EMV_DATA_9F36" => "Contador que la tarjeta entrega a quien lo pida.",
        "EMV_DATA_9F13" => "Contador que la tarjeta entrega a quien lo pida.",
        "EMV_DATA_9F4F" => "La plantilla del historial: qué campos tiene cada transacción guardada y cuántos bytes ocupa cada uno.",
        _ => "",
    };
    if !fixed.is_empty() {
        return fixed.to_owned();
    }
    if id.starts_with("MFC_SECTOR_") {
        "Un sector MIFARE Classic: bloques de 16 bytes. El último guarda las dos claves del sector y los permisos de cada bloque.".into()
    } else if emv::is_log(id) {
        "Una transacción guardada por la tarjeta. Sus campos van pegados uno tras otro, en el orden que marca el formato del historial.".into()
    } else if id.starts_with("EMV_SFI_") {
        "Un registro de la aplicación de pago: una lista de objetos, cada uno con etiqueta, tamaño y valor.".into()
    } else if id.starts_with("CDMX_MI_SFI_") {
        "Un registro de un archivo de la aplicación de transporte.".into()
    } else {
        String::new()
    }
}

/// The fields of one memory group, in reading order.
pub fn notes(regions: &[Region], id: &str) -> Vec<Note> {
    if let Some(sector) = id.strip_prefix("MFC_SECTOR_").and_then(|sector| sector.parse::<u32>().ok()) {
        return classic(regions, sector);
    }
    let bytes = joined(regions, id);
    match id {
        "T2_PAGE" => type2(regions),
        "T4_FILE" if bytes.len() >= 2 && regions.iter().any(|region| region.kind == id && region.offset == 0) => vec![
            note("bytes 0–1", "Tamaño del mensaje", format!("{} bytes de mensaje NDEF", u16::from_be_bytes([bytes[0], bytes[1]]))),
            note("desde el byte 2", "Mensaje NDEF", "Los registros que se muestran en «Contenido»"),
        ],
        "T5_BLOCK" => type5(regions),
        "CDMX_MI_DIR" => directory(&bytes),
        "CDMX_MI_FCI" => objects(&bytes, calypso_object),
        _ if emv::is_log(id) => log_record(&joined(regions, "EMV_DATA_9F4F"), &bytes),
        _ if emv::is_region(id) => objects(&bytes, payment_object),
        _ if id.starts_with("CDMX_MI_SFI_") => transport_record(id, &bytes),
        _ => Vec::new(),
    }
}

// ---------------------------------------------------------------- MIFARE Classic

fn classic(regions: &[Region], sector: u32) -> Vec<Note> {
    let mut blocks: Vec<&Region> = regions.iter()
        .filter(|region| region.kind == "MFC_BLOCK" && classic_sector(region.offset) == sector && region.bytes.len() == 16)
        .collect();
    blocks.sort_by_key(|region| region.offset);
    let trailer = |block: u32| if block < 128 { block % 4 == 3 } else { (block - 128) % 16 == 15 };
    let mut notes = Vec::new();
    let mut empty: Vec<u32> = Vec::new();
    let flush = |empty: &mut Vec<u32>, notes: &mut Vec<Note>| {
        match empty.as_slice() {
            [] => {}
            [one] => notes.push(note(format!("Bloque {one}"), "Datos", "Vacío: los 16 bytes están en cero")),
            [first, .., last] => notes.push(note(format!("Bloques {first}–{last}"), "Datos", "Vacíos: todos sus bytes están en cero")),
        }
        empty.clear();
    };
    for region in blocks {
        let (block, b) = (region.offset, region.bytes.as_slice());
        if !trailer(block) && block != 0 && b.iter().all(|&byte| byte == 0) {
            if empty.last().is_some_and(|last| last + 1 != block) {
                flush(&mut empty, &mut notes);
            }
            empty.push(block);
            continue;
        }
        flush(&mut empty, &mut notes);
        let at = |range: &str| format!("Bloque {block} · {range}");
        if block == 0 {
            // Written at the factory and locked: this is what makes the card unique.
            if b[0] ^ b[1] ^ b[2] ^ b[3] == b[4] {
                notes.push(note(at("bytes 0–3"), "UID", format!("{} · el número de serie que la tarjeta anuncia al acercarla", hex(&b[..4]))));
                notes.push(note(at("byte 4"), "Verificación del UID", format!("{:02X} · XOR de los cuatro bytes del UID; coincide", b[4])));
                notes.push(note(at("byte 5"), "SAK de fábrica", format!("{:02X} · el tipo de chip según el fabricante{}", b[5], match b[5] {
                    0x08 | 0x88 => " (Classic 1K)",
                    0x18 | 0x98 => " (Classic 4K)",
                    0x09 | 0x89 => " (Classic Mini)",
                    _ => "",
                })));
                notes.push(note(at("bytes 6–7"), "ATQA de fábrica", format!("{} · cómo responde el chip a la primera llamada del lector", hex(&b[6..8]))));
                notes.push(note(at("bytes 8–15"), "Datos del fabricante", format!("{} · lote y fecha de producción, en formato propio del fabricante", hex(&b[8..]))));
            } else {
                notes.push(note(at("bytes 0–6"), "UID", format!("{} · número de serie de 7 bytes", hex(&b[..7]))));
                notes.push(note(at("bytes 7–15"), "Datos del fabricante", hex(&b[7..])));
            }
            notes.push(note("Bloque 0", "Solo lectura", "Se graba en la fábrica y no se puede cambiar en una tarjeta original"));
        } else if trailer(block) {
            notes.push(note(at("bytes 0–5"), "Clave A", if b[..6].iter().all(|&byte| byte == 0) {
                "00 00 00 00 00 00 · la tarjeta nunca entrega la clave A: se lee en ceros. La que abrió el sector está en su encabezado".to_owned()
            } else {
                hex(&b[..6])
            }));
            notes.push(note(at("bytes 6–8"), "Permisos", format!("{} · quién puede leer y escribir cada bloque del sector", hex(&b[6..9]))));
            notes.extend(permissions(block, [b[6], b[7], b[8]]));
            notes.push(note(at("byte 9"), "Byte libre", format!("{:02X} · sin función fija; algunas aplicaciones guardan aquí un dato propio", b[9])));
            notes.push(note(at("bytes 10–15"), "Clave B", format!("{} · {}", hex(&b[10..]), if b[10..].iter().all(|&byte| byte == 0) {
                "en ceros: la tarjeta no la entrega con estos permisos, o no se usa"
            } else {
                "la segunda clave del sector"
            })));
        } else if let Some(value) = value_block(b) {
            notes.push(note(format!("Bloque {block}"), "Bloque de valor", format!("{value} · un contador con signo guardado tres veces (dos normales y una invertida) para detectar errores; es como se guardan saldos")));
        } else {
            let words = text(b);
            notes.push(note(format!("Bloque {block}"), "Datos", if words.len() >= 4 {
                format!("Datos de la aplicación; como texto: «{words}»")
            } else {
                "Datos de la aplicación que usa la tarjeta; su formato lo define quien la emitió".to_owned()
            }));
        }
    }
    flush(&mut empty, &mut notes);
    notes
}

/// A value block repeats a 32-bit number as value, inverse, value, then an
/// address byte as address, inverse, address, inverse.
fn value_block(b: &[u8]) -> Option<i32> {
    let same = b[..4] == b[8..12] && b[..4].iter().zip(&b[4..8]).all(|(value, inverse)| *value == !*inverse);
    let address = b[12] == b[14] && b[13] == b[15] && b[12] == !b[13];
    (same && address).then(|| i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

/// The access conditions of a sector, decoded from its three permission bytes.
fn permissions(trailer: u32, bytes: [u8; 3]) -> Vec<Note> {
    let [inverted, mixed, plain] = bytes;
    // Every bit is stored twice, once inverted, so a damaged byte is noticed.
    let valid = (inverted & 15) == (!mixed >> 4) & 15 && (inverted >> 4) == !plain & 15 && (mixed & 15) == (!plain >> 4) & 15;
    if !valid {
        return vec![Note { depth: 1, ..note("", "Permisos dañados", "Los bits no coinciden con su copia invertida: la tarjeta bloquea el sector entero") }];
    }
    let bits = |index: u8| ((mixed >> (4 + index)) & 1, (plain >> index) & 1, (plain >> (4 + index)) & 1);
    let data = |bits: (u8, u8, u8)| match bits {
        (0, 0, 0) => "Leer y escribir con la clave A o la B (configuración de fábrica)",
        (0, 1, 0) => "Solo leer, con la clave A o la B; nadie puede escribir",
        (1, 0, 0) => "Leer con la clave A o la B; escribir solo con la B",
        (1, 1, 0) => "Bloque de valor: leer y descontar con A o B; escribir y recargar solo con B",
        (0, 0, 1) => "Bloque de valor: leer y descontar con A o B; nadie puede escribir ni recargar",
        (0, 1, 1) => "Leer y escribir solo con la clave B",
        (1, 0, 1) => "Solo leer, y solo con la clave B",
        _ => "Bloqueado: nadie puede leer ni escribir",
    };
    let first = if trailer < 128 { trailer - 3 } else { trailer - 15 };
    let small = trailer < 128;
    let place = |index: u32| if small {
        format!("Bloque {}", first + index)
    } else {
        format!("Bloques {}–{}", first + index * 5, first + index * 5 + 4)
    };
    let mut notes = Vec::new();
    if bits(0) == bits(1) && bits(1) == bits(2) {
        notes.push(note(format!("Bloques {first}–{}", trailer - 1), "Bloques de datos", data(bits(0))));
    } else {
        for index in 0..3 {
            notes.push(note(place(index), "Bloque de datos", data(bits(index as u8))));
        }
    }
    notes.push(note(format!("Bloque {trailer}"), "Claves y permisos", match bits(3) {
        (0, 0, 0) => "La clave A cambia ambas claves; los permisos no se pueden cambiar; la clave B se puede leer con la A",
        (0, 1, 0) => "Nada se puede cambiar; la clave B se puede leer con la A",
        (1, 0, 0) => "Solo la clave B cambia las claves; los permisos no se pueden cambiar",
        (1, 1, 0) => "Nada se puede cambiar: claves y permisos quedaron fijos",
        (0, 0, 1) => "La clave A cambia todo: claves y permisos; la clave B se puede leer con la A (configuración de fábrica)",
        (0, 1, 1) => "Solo la clave B cambia las claves y los permisos",
        (1, 0, 1) => "Solo la clave B cambia los permisos; las claves quedaron fijas",
        _ => "Nada se puede cambiar: claves y permisos quedaron fijos",
    }));
    for entry in &mut notes {
        entry.depth = 1;
    }
    notes
}

// ---------------------------------------------------------------- NFC Forum tags

fn type2(regions: &[Region]) -> Vec<Note> {
    let page = |number: u32| regions.iter()
        .find(|region| region.kind == "T2_PAGE" && region.offset == number && region.bytes.len() == 4)
        .map(|region| region.bytes.as_slice());
    let mut notes = Vec::new();
    if let (Some(first), Some(second)) = (page(0), page(1)) {
        let uid = [&first[..3], second].concat();
        notes.push(note("Páginas 0–1", "UID", format!("{} · número de serie de 7 bytes; el primero identifica al fabricante{}", hex(&uid), match uid[0] {
            0x04 => " (04 = NXP)",
            0x02 => " (02 = STMicroelectronics)",
            0x05 => " (05 = Infineon)",
            _ => "",
        })));
        notes.push(note("Página 0 · byte 3", "Verificación", format!("{:02X} · comprueba los tres primeros bytes del UID", first[3])));
    }
    if let Some(third) = page(2) {
        notes.push(note("Página 2 · byte 0", "Verificación", format!("{:02X} · comprueba los cuatro bytes restantes del UID", third[0])));
        notes.push(note("Página 2 · bytes 2–3", "Candados", format!("{} · {}", hex(&third[2..]), if third[2] == 0 && third[3] == 0 {
            "ninguna página está bloqueada: se puede reescribir"
        } else {
            "cada bit en 1 deja una página en solo lectura para siempre"
        })));
    }
    if let Some(cc) = page(3) {
        notes.push(note("Página 3 · byte 0", "Marca NDEF", if cc[0] == 0xE1 { "E1 · la etiqueta está preparada para mensajes NDEF".to_owned() } else { format!("{:02X} · sin la marca E1: no está preparada para NDEF", cc[0]) }));
        notes.push(note("Página 3 · byte 1", "Versión", format!("{}.{} de la norma de etiquetas Tipo 2", cc[1] >> 4, cc[1] & 15)));
        notes.push(note("Página 3 · byte 2", "Capacidad", format!("{:02X} · {} bytes para datos", cc[2], usize::from(cc[2]) * 8)));
        notes.push(note("Página 3 · byte 3", "Acceso", match cc[3] {
            0x00 => "00 · se puede leer y escribir".to_owned(),
            0x0F => "0F · solo lectura".to_owned(),
            other => format!("{other:02X} · acceso restringido"),
        }));
    }
    let last = regions.iter().filter(|region| region.kind == "T2_PAGE").map(|region| region.offset).max().unwrap_or(0);
    if last >= 4 {
        notes.push(note(format!("Páginas 4–{last}"), "Datos", "Memoria de usuario. El mensaje NDEF empieza con 03 y su tamaño, y termina con FE"));
    }
    notes
}

fn type5(regions: &[Region]) -> Vec<Note> {
    let Some(first) = regions.iter().find(|region| region.kind == "T5_BLOCK" && region.offset == 0 && region.bytes.len() >= 4) else {
        return Vec::new();
    };
    let cc = &first.bytes;
    vec![
        note("Bloque 0 · byte 0", "Marca NDEF", match cc[0] {
            0xE1 | 0xE2 => format!("{:02X} · la etiqueta está preparada para mensajes NDEF", cc[0]),
            other => format!("{other:02X} · sin la marca E1 o E2: no está preparada para NDEF"),
        }),
        note("Bloque 0 · byte 1", "Versión y acceso", format!("{:02X} · versión {}.{}; {}", cc[1], cc[1] >> 6, (cc[1] >> 4) & 3,
            if cc[1] & 12 == 0 { "lectura libre" } else { "lectura restringida" })),
        note("Bloque 0 · byte 2", "Capacidad", if cc[2] == 0 { "00 · el tamaño va en los bytes 6–7".to_owned() } else { format!("{:02X} · {} bytes para datos", cc[2], usize::from(cc[2]) * 8) }),
        note("Bloque 0 · byte 3", "Funciones", format!("{:02X} · órdenes adicionales que admite el chip", cc[3])),
        note("Después", "Datos", "El mensaje NDEF empieza con 03 y su tamaño, y termina con FE"),
    ]
}

// ---------------------------------------------------------------- Objects (BER-TLV)

/// Explain a list of nested objects. `describe` names a tag and reads its value.
fn objects(bytes: &[u8], describe: fn(u32, &[u8]) -> (&'static str, String)) -> Vec<Note> {
    emv::tree(bytes).into_iter().map(|object| {
        let value = &bytes[object.value.clone()];
        let (name, meaning) = describe(object.tag, value);
        Note {
            place: format!("{:02X}", object.tag),
            name: name.to_owned(),
            meaning: if object.constructed && meaning.is_empty() { format!("Grupo de {} bytes; contiene lo que sigue", value.len()) } else { meaning },
            depth: object.depth,
        }
    }).collect()
}

fn calypso_object(tag: u32, value: &[u8]) -> (&'static str, String) {
    match tag {
        0x6F => ("Ficha de la aplicación", String::new()),
        0x84 => ("Nombre de la aplicación", format!("{} · el identificador (AID) con el que se selecciona; como texto: «{}»", hex(value), text(value))),
        0xA5 => ("Datos propios", String::new()),
        0xBF0C => ("Datos del emisor", String::new()),
        0xC7 => ("Número de serie", format!("{} · único para cada tarjeta", hex(value))),
        0x53 if value.len() == 7 => ("Datos de arranque", format!(
            "{} · chip tipo {:02X}, aplicación tipo {:02X} subtipo {:02X}, fabricante del software {:02X}, versión {:02X}.{:02X}; el primer byte ({:02X}) indica cuánto puede modificarse en una sesión",
            hex(value), value[1], value[2], value[3], value[4], value[5], value[6], value[0])),
        _ => ("Dato sin nombre público", hex(value)),
    }
}

fn directory(bytes: &[u8]) -> Vec<Note> {
    let header = if bytes.len() > 2 && bytes[1] == 0x81 { 3 } else { 2 };
    let Some(entries) = bytes.get(header..) else { return Vec::new() };
    entries.chunks_exact(8).filter(|entry| entry[0] == 0xC1 && entry[1] == 6).map(|entry| note(
        format!("Archivo {:02X}", entry[4]),
        match entry[5] {
            2 => "Lista de registros",
            4 => "Registros cíclicos",
            8 => "Contadores",
            9 => "Contador simulado",
            1 => "Archivo binario",
            _ => "Archivo de otro tipo",
        },
        format!("{} · identificador {:02X}{:02X}, {} registro(s) de {} bytes{}", hex(entry), entry[2], entry[3], entry[7], entry[6],
            if entry[5] == 4 { "; al llenarse, el más nuevo reemplaza al más viejo" } else { "" }),
    )).collect()
}

fn transport_record(id: &str, b: &[u8]) -> Vec<Note> {
    if b.iter().all(|&byte| byte == 0) {
        return vec![note("Todo", "Vacío", "El registro existe pero no tiene datos")];
    }
    let signed24 = |at: usize| (i32::from(b[at] as i8) << 16) | (i32::from(b[at + 1]) << 8) | i32::from(b[at + 2]);
    let file = id.strip_prefix("CDMX_MI_SFI_").and_then(|rest| rest.split_once("_R_")).map(|(file, _)| file);
    match file {
        Some("14") if b.len() == 29 => vec![
            note("bytes 5–7", "Saldo posterior", format!("{} · {} unidades tras la recarga", hex(&b[5..8]), signed24(5))),
            note("bytes 8–10", "Importe", format!("{} · {} unidades recargadas", hex(&b[8..11]), signed24(8))),
            note("bytes 20–21", "Número de operación", format!("{} · {}", hex(&b[20..22]), u16::from_be_bytes([b[20], b[21]]))),
            note("resto", "Sin interpretar", "Fecha, equipo que hizo la recarga y firma, en formato del operador"),
        ],
        Some("15") if b.len() == 29 => vec![
            note("bytes 0–1", "Importe", format!("{} · {} unidades (negativo es un cargo)", hex(&b[..2]), i16::from_be_bytes([b[0], b[1]]))),
            note("bytes 14–16", "Saldo posterior", format!("{} · {} unidades tras el movimiento", hex(&b[14..17]), signed24(14))),
            note("bytes 17–18", "Número de operación", format!("{} · {}", hex(&b[17..19]), u16::from_be_bytes([b[17], b[18]]))),
            note("resto", "Sin interpretar", "Fecha, equipo que cobró y firma, en formato del operador"),
        ],
        _ => vec![note("Todo", "Sin interpretar", "Datos en un formato propio del operador de transporte; no hay documentación pública")],
    }
}

// ---------------------------------------------------------------- Payment cards

fn log_record(format: &[u8], record: &[u8]) -> Vec<Note> {
    let layout = emv::objects(format).into_iter().find(|(tag, _)| *tag == 0x9F4F)
        .map(|(_, range)| emv::log_layout(&format[range])).unwrap_or_default();
    if layout.is_empty() || record.len() < layout.iter().map(|(_, length)| length).sum() {
        return vec![note("Todo", "Sin interpretar", "La tarjeta no entregó el formato de su historial")];
    }
    let mut at = 0;
    layout.into_iter().map(|(tag, length)| {
        let value = &record[at..at + length];
        let place = if length == 1 { format!("byte {at}") } else { format!("bytes {at}–{}", at + length - 1) };
        at += length;
        let (name, meaning) = payment_object(tag, value);
        note(place, name, meaning)
    }).collect()
}

fn number(digits: &[u8]) -> u64 {
    digits.iter().fold(0, |sum, &digit| sum * 10 + u64::from(digit))
}

fn date(value: &[u8]) -> String {
    let d = emv::nibbles(value);
    if d.len() == 6 && d.iter().all(|&digit| digit < 10) {
        format!("{} · {}{}/{}{}/20{}{}", hex(value), d[4], d[5], d[2], d[3], d[0], d[1])
    } else {
        hex(value)
    }
}

/// The tags a list of requested data names, with the size of each.
fn request_list(value: &[u8]) -> String {
    let parts: Vec<String> = emv::log_layout(value).into_iter()
        .map(|(tag, length)| format!("{} ({length})", payment_object(tag, &[]).0.to_lowercase()))
        .collect();
    format!("{} · en orden y con su tamaño en bytes: {}", hex(value), parts.join(", "))
}

fn currency(value: &[u8]) -> String {
    match number(&emv::nibbles(value)) {
        484 => "peso mexicano".into(),
        840 => "dólar estadounidense".into(),
        978 => "euro".into(),
        other => format!("moneda {other:03}"),
    }
}

fn verification_methods(value: &[u8]) -> String {
    if value.len() < 10 {
        return hex(value);
    }
    let rules: Vec<String> = value[8..].chunks_exact(2).map(|rule| {
        let method = match rule[0] & 0x3F {
            0x00 => "rechazar",
            0x01 => "NIP verificado por el chip",
            0x02 => "NIP cifrado enviado al banco",
            0x03 => "NIP verificado por el chip y firma",
            0x04 => "NIP cifrado verificado por el chip",
            0x05 => "NIP cifrado verificado por el chip y firma",
            0x1E => "firma",
            0x1F => "sin verificación",
            _ => "método propio",
        };
        let when = match rule[1] {
            0x00 => "siempre",
            0x01 => "en retiro de efectivo en cajero",
            0x02 => "si no es efectivo",
            0x03 => "si la terminal lo admite",
            0x04 => "en efectivo en ventanilla",
            0x05 => "en compra con retiro",
            0x06 | 0x08 => "si el importe es menor al límite",
            0x07 | 0x09 => "si el importe es mayor al límite",
            _ => "en una condición propia",
        };
        format!("{method} {when}{}", if rule[0] & 0x40 != 0 { "" } else { " (si falla, se rechaza)" })
    }).collect();
    format!("{} · cómo se comprueba al titular, en orden de preferencia: {}", hex(value), rules.join("; "))
}

fn usage(value: &[u8]) -> String {
    if value.len() != 2 {
        return hex(value);
    }
    let names = [(0x80, "efectivo nacional"), (0x40, "efectivo internacional"), (0x20, "compras nacionales"), (0x10, "compras internacionales"),
        (0x08, "servicios nacionales"), (0x04, "servicios internacionales"), (0x02, "cajeros"), (0x01, "terminales que no son cajeros")];
    let mut allowed: Vec<&str> = names.iter().filter(|(bit, _)| value[0] & bit != 0).map(|(_, name)| *name).collect();
    if value[1] & 0x80 != 0 { allowed.push("retiro en compra nacional"); }
    if value[1] & 0x40 != 0 { allowed.push("retiro en compra internacional"); }
    format!("{} · permitido: {}", hex(value), if allowed.is_empty() { "nada".to_owned() } else { allowed.join(", ") })
}

/// Name and reading of one payment (EMV) object.
fn payment_object(tag: u32, v: &[u8]) -> (&'static str, String) {
    let plain = || hex(v);
    let words = || format!("{} · «{}»", hex(v), text(v));
    let signature = |what: &str| format!("{} · {what}; sirve para que la terminal compruebe que la tarjeta es auténtica", hex(v));
    let action = |when: &str| format!("{} · condiciones (un bit cada una) con las que el emisor pide {when}", hex(v));
    match tag {
        0x6F => ("Ficha de la aplicación", String::new()),
        0x70 => ("Registro", String::new()),
        0xA5 => ("Datos propios", String::new()),
        0xBF0C => ("Datos del emisor", String::new()),
        0x61 => ("Aplicación disponible", String::new()),
        0x84 => ("Nombre seleccionado", if v.first() == Some(&b'2') { words() } else { format!("{} · el identificador (AID) de la aplicación", hex(v)) }),
        0x4F => ("Identificador de aplicación", format!("{} · AID: los cinco primeros bytes son la red de pago, el resto el producto", hex(v))),
        0x50 => ("Etiqueta", words()),
        0x9F12 => ("Nombre preferido", words()),
        0x87 => ("Prioridad", format!("{} · orden de preferencia entre las aplicaciones de la tarjeta (1 es la primera)", hex(v))),
        0x9F11 => ("Tabla de caracteres", format!("{} · alfabeto ISO 8859-{} para el nombre preferido", hex(v), v.first().copied().unwrap_or(0))),
        0x5F2D => ("Idiomas", format!("{} · «{}»: idiomas preferidos, dos letras cada uno", hex(v), text(v))),
        0x9F38 => ("Datos que pide al iniciar un pago", request_list(v)),
        0x8C => ("Datos que pide para autorizar", request_list(v)),
        0x8D => ("Datos que pide para cerrar", request_list(v)),
        0x9F49 => ("Datos que pide para autenticarse", request_list(v)),
        0x9F4F => ("Formato del historial", request_list(v)),
        0x9F4D if v.len() == 2 => ("Ubicación del historial", format!("{} · archivo {}, hasta {} transacciones", hex(v), v[0], v[1])),
        0x9F4D => ("Ubicación del historial", plain()),
        0x5A => ("Número de tarjeta", format!("{} · recortado al leerlo: se conservan los primeros seis y los últimos cuatro dígitos", emv::grouped(&emv::pan_digits(&emv::nibbles(v))))),
        0x57 | 0x9F6B => ("Equivalente a la banda magnética", {
            let all = emv::nibbles(v);
            let digits = emv::pan_digits(&all);
            let rest = all.get(digits.len() + 1..digits.len() + 8).filter(|rest| rest.iter().all(|&digit| digit < 10));
            match rest {
                Some(r) => format!("Número {} (recortado), separador D, vence {}{}/{}{}, código de servicio {}{}{}; los datos de verificación que siguen se borraron al leer",
                    emv::grouped(&digits), r[2], r[3], r[0], r[1], r[4], r[5], r[6]),
                None => "Pista 2 con el número recortado".to_owned(),
            }
        }),
        0x56 => ("Pista 1 de la banda magnética", "Texto con número (recortado), nombre y vencimiento; los datos de verificación se borraron al leer".to_owned()),
        0x5F20 => ("Nombre del titular", words()),
        0x5F24 => ("Vencimiento", format!("{} (año, mes, día)", date(v))),
        0x5F25 => ("Inicio de vigencia", format!("{} (año, mes, día)", date(v))),
        0x5F34 => ("Número de plástico", format!("{} · distingue tarjetas emitidas con el mismo número, como una reposición", hex(v))),
        0x5F28 => ("País emisor", format!("{} · {}", hex(v), emv::country(&emv::nibbles(v)))),
        0x9F1A => ("País de la terminal", format!("{} · {}", hex(v), emv::country(&emv::nibbles(v)))),
        0x9F42 => ("Moneda de la tarjeta", format!("{} · {}", hex(v), currency(v))),
        0x5F2A => ("Moneda", format!("{} · {}", hex(v), currency(v))),
        0x5F30 => ("Código de servicio", plain()),
        0x9F07 => ("Usos permitidos", usage(v)),
        0x9F08 | 0x9F09 => ("Versión de la aplicación", plain()),
        0x8E => ("Verificación del titular", verification_methods(v)),
        0x9F0D => ("Acción del emisor: por defecto", action("rechazar si no hay conexión con el banco")),
        0x9F0E => ("Acción del emisor: rechazo", action("rechazar sin consultar")),
        0x9F0F => ("Acción del emisor: en línea", action("consultar al banco")),
        0x9F4A => ("Datos firmados", format!("{} · objetos adicionales que cubre la firma de la tarjeta", hex(v))),
        0x8F => ("Índice de la llave de la red", format!("{} · cuál de las llaves públicas de la red de pago firma a este emisor", hex(v))),
        0x90 => ("Certificado del emisor", signature("la llave pública del banco, firmada por la red de pago")),
        0x92 => ("Resto de la llave del emisor", signature("la parte de la llave del banco que no cupo en su certificado")),
        0x9F32 => ("Exponente de la llave del emisor", plain()),
        0x9F46 => ("Certificado de la tarjeta", signature("la llave pública de esta tarjeta, firmada por el banco")),
        0x9F48 => ("Resto de la llave de la tarjeta", signature("la parte de la llave de la tarjeta que no cupo en su certificado")),
        0x9F47 => ("Exponente de la llave de la tarjeta", plain()),
        0x93 => ("Datos firmados por el emisor", signature("firma fija del banco sobre los datos de la tarjeta")),
        0x9F17 => ("Intentos de NIP restantes", format!("{} · {} intento(s) antes de que el chip bloquee el NIP", hex(v), v.first().copied().unwrap_or(0))),
        0x9F36 => ("Contador de transacciones", format!("{} · {} transacciones iniciadas en la vida de la tarjeta", hex(v), v.iter().fold(0u32, |sum, &byte| (sum << 8) | u32::from(byte)))),
        0x9F13 => ("Contador en el último pago en línea", format!("{} · valor del contador la última vez que el banco respondió: {}", hex(v), v.iter().fold(0u32, |sum, &byte| (sum << 8) | u32::from(byte)))),
        0x9F27 => ("Respuesta del chip", format!("{} · {}", hex(v), match v.first().map(|byte| byte >> 6) {
            Some(0) => "sin aprobar en el chip (AAC)",
            Some(1) => "aprobada por el chip (TC)",
            Some(2) => "enviada al banco (ARQC)",
            _ => "sin clasificar",
        })),
        0x9F02 => ("Importe", {
            let cents = number(&emv::nibbles(v));
            format!("{} · {}.{:02}; son dígitos decimales, los dos últimos son centavos", hex(v), cents / 100, cents % 100)
        }),
        0x9F03 => ("Importe adicional", plain()),
        0x9A => ("Fecha", format!("{} (año, mes, día)", date(v))),
        0x9F21 => ("Hora", {
            let d = emv::nibbles(v);
            if d.len() == 6 { format!("{} · {}{}:{}{}:{}{}", hex(v), d[0], d[1], d[2], d[3], d[4], d[5]) } else { hex(v) }
        }),
        0x9C => ("Tipo de transacción", format!("{} · 00 compra, 01 retiro, 20 devolución", hex(v))),
        0x9F4E => ("Comercio", words()),
        0x95 => ("Resultado de la terminal", plain()),
        0x91 => ("Respuesta firmada del banco", plain()),
        0x8A => ("Código de respuesta del banco", plain()),
        0x9F4C => ("Número aleatorio de la tarjeta", plain()),
        0x9F34 => ("Resultado de la verificación del titular", plain()),
        0x9F33 => ("Capacidades de la terminal", plain()),
        0x9F35 => ("Tipo de terminal", plain()),
        0x9F45 => ("Código de autenticación de datos", plain()),
        0x9F7E => ("Datos del dispositivo móvil", plain()),
        0x9F37 => ("Número aleatorio de la terminal", plain()),
        0x9F66 => ("Capacidades de la terminal", plain()),
        0x9F52 => ("Decisiones del chip", format!("{} · banderas internas con las que el chip decidió la transacción", hex(v))),
        0x9F7C => ("Datos del comercio", if v.iter().all(|&byte| byte == 0) { "En ceros: la terminal no envió nada".to_owned() } else { hex(v) }),
        0x9F6E => ("Tipo de dispositivo", format!("{} · datos de la red sobre el formato de la tarjeta (plástico, teléfono, reloj)", hex(v))),
        0x9F5A => ("Programa de la aplicación", plain()),
        0x9F2A => ("Núcleo de pago", format!("{} · qué reglas sin contacto usa la terminal para esta aplicación", hex(v))),
        0x42 => ("Identificador del emisor", format!("{} · los primeros dígitos del número de tarjeta, que identifican al banco", hex(v))),
        0x9F24 => ("Referencia de la cuenta", format!("{} · «{}»: identifica la cuenta sin revelar el número de tarjeta", hex(v), text(v))),
        0x9F19 => ("Identificador del token", plain()),
        0x9F69 => ("Datos de autenticación", plain()),
        0x82 => ("Funciones de la aplicación", plain()),
        0x94 => ("Índice de registros", plain()),
        0x9F0A => ("Datos de registro de la aplicación", plain()),
        0x5F50 => ("Dirección web del emisor", words()),
        0x9F62..=0x9F67 | 0x9F1F | 0x9F20 => ("Datos de banda magnética", plain()),
        _ if tag >> 8 == 0xDF || tag >> 16 == 0xDF => ("Dato propio del emisor", plain()),
        _ => ("Dato sin nombre conocido", plain()),
    }
}
