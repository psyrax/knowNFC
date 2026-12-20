use crate::model::Capture;
use std::fmt::Write;

/// One stored-value log entry, in signed card units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movement {
    pub number: u16,
    pub name: &'static str,
    pub amount: i32,
    pub balance: i32,
}

/// What the public files of a recognized transport card say, ready to present.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Report {
    pub title: &'static str,
    pub aid: String,
    /// Newest first.
    pub movements: Vec<Movement>,
    /// Readable name and byte count of each file read.
    pub files: Vec<(String, usize)>,
    pub issues: Vec<String>,
}

pub fn report(capture: &Capture) -> Option<Report> {
    let field = |key| capture.meta.iter().find(|m| m.key == key).map(|m| m.value.as_str());
    if field("cdmx_mi_sw") != Some("9000") {
        return None;
    }
    let aid = field("cdmx_mi_aid")?;
    let title = match aid {
        "304554502E494341D48401019201" | "315449432E494341D48401019301"
        | "334D54522E494341D48401019001" => "Movilidad Integrada · CDMX",
        "315449432E494341D48401019101" => "Transporte Calypso · red sin confirmar (AID compartido)",
        _ => return None,
    };
    let mut movements = Vec::new();
    let mut sizes = std::collections::BTreeMap::new();
    for region in &capture.regions {
        if !region.kind.starts_with("CDMX_MI_") {
            continue;
        }
        *sizes.entry(region.kind.as_str()).or_insert(0usize) += region.bytes.len();
        if aid == "304554502E494341D48401019201" && region.offset == 0 {
            if let Some(movement) = stored_value_record(&region.kind, &region.bytes) {
                movements.push(movement);
            }
        }
    }
    movements.sort_by_key(|m| std::cmp::Reverse(m.number));
    let issues = capture.issues.iter().filter(|issue| issue.kind.starts_with("CDMX_MI_")).map(|issue| {
        format!("{} · {}", issue.kind, match issue.code.as_str() {
            "DENIED" => "Acceso denegado",
            "UNSUPPORTED" => "Lectura sin soporte",
            code => code,
        })
    }).collect();
    Some(Report {
        title,
        aid: aid.to_owned(),
        movements,
        files: sizes.into_iter().map(|(kind, size)| (file_label(kind), size)).collect(),
        issues,
    })
}

/// Readable name of a `CDMX_MI_*` region kind.
pub fn file_label(kind: &str) -> String {
    match kind {
        "CDMX_MI_FCI" => "Ficha de aplicación".into(),
        "CDMX_MI_DIR" => "Directorio Calypso".into(),
        _ => match kind.strip_prefix("CDMX_MI_SFI_").and_then(|s| s.split_once("_R_")) {
            Some((sfi, record)) => format!("Registro {record} · archivo {sfi}"),
            None => kind.to_owned(),
        },
    }
}

pub fn summary(capture: &Capture) -> Option<String> {
    let report = report(capture)?;
    let mut text = format!("{}\nAID seleccionado  {}\n", report.title, report.aid);
    if !report.movements.is_empty() {
        text.push_str("\nMovimientos del monedero · unidades de la tarjeta\n");
        text.push_str("Operación  Movimiento   Importe  Saldo posterior\n");
        for Movement { number, name, amount, balance } in &report.movements {
            let _ = writeln!(text, "{number:>9}  {name:<10} {amount:>8}  {balance:>15}");
        }
        text.push_str("Equivalencia en pesos, fecha y estación sin verificar.\n");
    }
    text.push_str("\nArchivos leídos\n");
    for (label, size) in &report.files {
        let _ = writeln!(text, "{label:<24} {size} bytes");
    }
    for issue in &report.issues {
        let _ = writeln!(text, "{issue}");
    }
    Some(text)
}

// Standard Calypso Stored Value log formats, in signed card units.
fn stored_value_record(kind: &str, data: &[u8]) -> Option<Movement> {
    if data.len() != 29 || data.iter().all(|&byte| byte == 0) {
        return None;
    }
    let signed24 = |i: usize| {
        (i32::from(data[i] as i8) << 16) | (i32::from(data[i + 1]) << 8) | i32::from(data[i + 2])
    };
    let (name, amount, balance, seq) = match kind {
        "CDMX_MI_SFI_14_R_1" => ("Recarga", signed24(8), signed24(5), 20),
        "CDMX_MI_SFI_15_R_1" | "CDMX_MI_SFI_15_R_2" | "CDMX_MI_SFI_15_R_3" => {
            let amount = i16::from_be_bytes([data[0], data[1]]);
            (if amount > 0 { "Reverso" } else { "Cargo" }, i32::from(amount), signed24(14), 17)
        }
        _ => return None,
    };
    Some(Movement { number: u16::from_be_bytes([data[seq], data[seq + 1]]), name, amount, balance })
}
