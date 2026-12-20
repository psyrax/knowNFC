//! What a Suica, PASMO or other Japanese transit card of the same system hands over without a key:
//! the balance, the last operations and the last gate passes.
//!
//! The issuer does not publish the format; it comes from community documentation. Every record
//! therefore keeps its raw bytes, and the balance is checked along two paths.

use crate::model::Capture;

pub const SYSTEM: u16 = 0x0003;
pub const ATTRIBUTES: u16 = 0x008B;
pub const HISTORY: u16 = 0x090F;
pub const GATES: u16 = 0x108F;

/// The region kind that holds the blocks of one FeliCa service; the region offset is the block number.
pub fn region_kind(system: u16, service: u16) -> String {
    format!("FELICA_{system:04X}_{service:04X}")
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    // Seven bits of year since 2000, four of month, five of day.
    fn unpack(raw: u16) -> Option<Self> {
        let date = Self { year: 2000 + (raw >> 9), month: (raw >> 5 & 0x0F) as u8, day: (raw & 0x1F) as u8 };
        ((1..=12).contains(&date.month) && (1..=31).contains(&date.day)).then_some(date)
    }

    pub fn text(&self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Time {
    pub hour: u8,
    pub minute: u8,
}

impl Time {
    fn new(hour: u8, minute: u8) -> Option<Self> {
        (hour < 24 && minute < 60).then_some(Self { hour, minute })
    }

    pub fn text(&self) -> String {
        format!("{:02}:{:02}", self.hour, self.minute)
    }
}

/// A station as the card names it. The area tells apart lines that share a code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Place {
    pub area: u8,
    pub line: u8,
    pub station: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Detail {
    Trip { entry: Place, exit: Place, entry_time: Option<Time>, exit_time: Option<Time> },
    Shop { time: Option<Time>, terminal: u16 },
    Bus { line: u16, stop: u16 },
}

/// One line of the card's history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub raw: [u8; 16],
    pub terminal: u8,
    pub process: u8,
    pub date: Option<Date>,
    /// Balance after the operation, in yen.
    pub balance: u16,
    /// What the operation added or took. Unknown for the oldest record, which has nothing before it.
    pub amount: Option<i32>,
    pub serial: u32,
    pub detail: Detail,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Entry,
    Exit,
}

/// One pass through a ticket gate, which unlike the history carries the time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Gate {
    pub raw: [u8; 16],
    pub direction: Option<Direction>,
    pub line: u8,
    pub station: u8,
    pub date: Option<Date>,
    pub time: Option<Time>,
    pub fare: u16,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub balance: Option<u16>,
    /// Newest first, as the card stores it.
    pub history: Vec<Entry>,
    pub gates: Vec<Gate>,
    pub warnings: Vec<String>,
}

const SHOP_PROCESSES: [u8; 6] = [0x46, 0x49, 0x4A, 0x4B, 0xC6, 0xCB];
const BUS_PROCESSES: [u8; 4] = [0x0D, 0x0F, 0x1F, 0x23];
const SHOP_TERMINALS: [u8; 2] = [0xC7, 0xC8];

/// A history record; `None` for an unused block.
pub fn history_entry(block: &[u8; 16]) -> Option<Entry> {
    if block.iter().all(|&byte| byte == 0) {
        return None;
    }
    let word = |i: usize| u16::from_be_bytes([block[i], block[i + 1]]);
    let terminal = block[0];
    let process = block[1] & 0x7F;
    let detail = if SHOP_PROCESSES.contains(&process) || SHOP_TERMINALS.contains(&terminal) {
        let time = Time::new(block[6] >> 3, (block[6] & 0x07) << 3 | block[7] >> 5);
        Detail::Shop { time, terminal: word(8) }
    } else if BUS_PROCESSES.contains(&process) {
        Detail::Bus { line: word(6), stop: word(8) }
    } else {
        // The last byte carries the area of each end: bits 7-6 for the entry, 5-4 for the exit.
        Detail::Trip {
            entry: Place { area: block[15] >> 6, line: block[6], station: block[7] },
            exit: Place { area: block[15] >> 4 & 0x03, line: block[8], station: block[9] },
            entry_time: None,
            exit_time: None,
        }
    };
    Some(Entry {
        raw: *block,
        terminal,
        process,
        date: Date::unpack(word(4)),
        balance: u16::from_le_bytes([block[10], block[11]]),
        amount: None,
        serial: u32::from_be_bytes([0, block[12], block[13], block[14]]),
        detail,
    })
}

fn bcd(value: u8) -> Option<u8> {
    (value >> 4 <= 9 && value & 0x0F <= 9).then_some((value >> 4) * 10 + (value & 0x0F))
}

/// A gate pass; `None` for an unused block.
pub fn gate(block: &[u8; 16]) -> Option<Gate> {
    if block.iter().all(|&byte| byte == 0) {
        return None;
    }
    Some(Gate {
        raw: *block,
        direction: match block[0] {
            0xA0 => Some(Direction::Entry),
            0x20 => Some(Direction::Exit),
            _ => None,
        },
        line: block[2],
        station: block[3],
        date: Date::unpack(u16::from_be_bytes([block[6], block[7]])),
        time: bcd(block[8]).zip(bcd(block[9])).and_then(|(hour, minute)| Time::new(hour, minute)),
        fare: u16::from_le_bytes([block[10], block[11]]),
    })
}

fn blocks(capture: &Capture, service: u16) -> Vec<[u8; 16]> {
    let kind = region_kind(SYSTEM, service);
    let mut found: Vec<_> = capture.regions.iter()
        .filter(|region| region.kind == kind)
        .filter_map(|region| Some((region.offset, <[u8; 16]>::try_from(region.bytes.as_slice()).ok()?)))
        .collect();
    found.sort_by_key(|(offset, _)| *offset);
    found.into_iter().map(|(_, block)| block).collect()
}

/// Give a time to the trips that match a gate pass.
fn attach_gate_times(history: &mut [Entry], gates: &[Gate]) {
    for record in history {
        let (Some(amount), Some(date)) = (record.amount, record.date) else { continue };
        let Detail::Trip { entry, exit, entry_time, exit_time } = &mut record.detail else { continue };
        let on_day = |gate: &&Gate| gate.date == Some(date) && gate.time.is_some();
        *exit_time = gates.iter().filter(on_day)
            .filter(|gate| gate.direction == Some(Direction::Exit))
            .filter(|gate| (gate.line, gate.station) == (exit.line, exit.station) && i32::from(gate.fare) == -amount)
            .filter_map(|gate| gate.time)
            .last();
        let Some(left) = *exit_time else { continue };
        // The entry is the latest pass into the entry station before that exit.
        *entry_time = gates.iter().filter(on_day)
            .filter(|gate| gate.direction == Some(Direction::Entry))
            .filter(|gate| (gate.line, gate.station) == (entry.line, entry.station))
            .filter_map(|gate| gate.time)
            .filter(|time| *time <= left)
            .max();
    }
}

/// Balance and history, when the capture holds the transit system of a Japanese IC card.
pub fn report(capture: &Capture) -> Option<Report> {
    let attributes = blocks(capture, ATTRIBUTES);
    let history_blocks = blocks(capture, HISTORY);
    if attributes.is_empty() && history_blocks.is_empty() {
        return None;
    }
    let mut report = Report {
        balance: attributes.first().map(|block| u16::from_le_bytes([block[11], block[12]])),
        history: history_blocks.iter().filter_map(history_entry).collect(),
        gates: blocks(capture, GATES).iter().filter_map(gate).collect(),
        warnings: Vec::new(),
    };
    // The newest record comes first: each amount is the difference against the record before it in time.
    for index in 1..report.history.len() {
        let older = i32::from(report.history[index].balance);
        report.history[index - 1].amount = Some(i32::from(report.history[index - 1].balance) - older);
    }
    attach_gate_times(&mut report.history, &report.gates);
    match (report.balance, report.history.first().map(|entry| entry.balance)) {
        (Some(balance), Some(latest)) if balance != latest => report.warnings.push(format!(
            "El saldo de la tarjeta (¥{balance}) no coincide con el del último movimiento (¥{latest}): alguna de las dos lecturas no aplica a esta tarjeta."
        )),
        (None, Some(latest)) => {
            report.balance = Some(latest);
            report.warnings.push("Saldo tomado del historial: la tarjeta no entregó su bloque de saldo.".to_owned());
        }
        _ => {}
    }
    Some(report)
}

/// What kind of machine recorded an operation, when its code is a well documented one.
pub fn terminal_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x03 => "Máquina de ajuste de tarifa",
        0x05 => "Terminal a bordo",
        0x07 | 0x08 | 0x12 => "Máquina de boletos",
        0x16 => "Torniquete",
        0x17 => "Torniquete simple",
        0x1D => "Torniquete de transbordo",
        0x1F => "Máquina de recarga",
        0xC7 => "Terminal de tienda",
        0xC8 => "Máquina vendedora",
        _ => return None,
    })
}

/// What an operation was, when its code is a well documented one.
pub fn process_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x01 => "Viaje",
        0x02 => "Recarga",
        0x03 => "Compra de boleto",
        0x04 => "Ajuste de tarifa",
        0x07 => "Tarjeta nueva",
        0x0D | 0x0F => "Autobús",
        0x14 => "Recarga automática",
        0x46 => "Compra en tienda",
        _ => return None,
    })
}

/// Yen with thousands separators, such as `¥2,000` or `-¥168`.
pub fn yen(amount: i32) -> String {
    let digits = amount.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(digit);
    }
    format!("{}¥{grouped}", if amount < 0 { "-" } else { "" })
}

/// Like [`yen`], with an explicit plus sign for money added.
pub fn signed_yen(amount: i32) -> String {
    if amount > 0 { format!("+{}", yen(amount)) } else { yen(amount) }
}
