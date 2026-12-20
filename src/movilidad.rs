use crate::model::Capture;
use std::fmt::Write;

/// One stored-value log entry. Amounts are signed and in centavos.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Movement {
    pub number: u16,
    pub name: &'static str,
    pub amount: i32,
    pub balance: i32,
    /// Calendar day the terminal recorded, when the record carries one.
    pub date: Option<Date>,
    /// Minutes after midnight on the terminal's clock. The card does not say which time zone.
    pub minutes: Option<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

/// Calypso stored-value logs count days from 1 January 1997; zero means no date.
pub fn date_from_days(days: u16) -> Option<Date> {
    if days == 0 {
        return None;
    }
    // Days from 1970-01-01 to 1997-01-01, then the standard civil-from-days conversion.
    let z = i64::from(days) + 9862 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = (if mp < 10 { mp + 3 } else { mp - 9 }) as u8;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    Some(Date { year, month, day })
}

/// An amount in centavos as pesos, such as `$7.00` or `-$7.00`.
pub fn pesos(centavos: i32) -> String {
    let sign = if centavos < 0 { "-" } else { "" };
    let value = centavos.unsigned_abs();
    format!("{sign}${}.{:02}", value / 100, value % 100)
}

/// Like [`pesos`], with an explicit plus sign for credits.
pub fn signed_pesos(centavos: i32) -> String {
    if centavos > 0 {
        format!("+{}", pesos(centavos))
    } else {
        pesos(centavos)
    }
}

impl Movement {
    /// The day as `2026-08-23`, or `sin fecha`.
    pub fn date_text(&self) -> String {
        match self.date {
            Some(Date { year, month, day }) => format!("{year:04}-{month:02}-{day:02}"),
            None => "sin fecha".to_owned(),
        }
    }

    /// The time as `07:46`, or `--:--`.
    pub fn time_text(&self) -> String {
        match self.minutes {
            Some(minutes) => format!("{:02}:{:02}", minutes / 60, minutes % 60),
            None => "--:--".to_owned(),
        }
    }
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
        text.push_str("\nMovimientos del monedero\n");
        text.push_str("Operación  Fecha       Hora   Movimiento   Importe  Saldo posterior\n");
        for movement in &report.movements {
            let _ = writeln!(
                text,
                "{:>9}  {:<10}  {:<5}  {:<10} {:>8}  {:>15}",
                movement.number,
                movement.date_text(),
                movement.time_text(),
                movement.name,
                signed_pesos(movement.amount),
                pesos(movement.balance)
            );
        }
        text.push_str("Importes en pesos, tomando la unidad de la tarjeta como centavos. La hora es la del validador; la tarjeta no indica zona horaria ni estación.\n");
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

// Standard Calypso Stored Value log formats. A debit record is amount(2) date(2) time(2) KVC(1)
// SAM(4) SAM counter(3) balance(3) number(2); a load record is date(2) free(2) KVC(1) balance(3)
// amount(3) time(2) SAM(4) SAM counter(3) number(2).
fn stored_value_record(kind: &str, data: &[u8]) -> Option<Movement> {
    if data.len() != 29 || data.iter().all(|&byte| byte == 0) {
        return None;
    }
    let signed24 = |i: usize| {
        (i32::from(data[i] as i8) << 16) | (i32::from(data[i + 1]) << 8) | i32::from(data[i + 2])
    };
    let (name, amount, balance, seq, date, time) = match kind {
        "CDMX_MI_SFI_14_R_1" => ("Recarga", signed24(8), signed24(5), 20, 0, 11),
        "CDMX_MI_SFI_15_R_1" | "CDMX_MI_SFI_15_R_2" | "CDMX_MI_SFI_15_R_3" => {
            let amount = i16::from_be_bytes([data[0], data[1]]);
            (if amount > 0 { "Reverso" } else { "Cargo" }, i32::from(amount), signed24(14), 17, 2, 4)
        }
        _ => return None,
    };
    let word = |i: usize| u16::from_be_bytes([data[i], data[i + 1]]);
    let date = date_from_days(word(date));
    // Without a date the time field is not trusted either: an erased record reads as midnight.
    let minutes = Some(word(time)).filter(|&minutes| date.is_some() && minutes < 1440);
    Some(Movement { number: word(seq), name, amount, balance, date, minutes })
}
