use know_nfc::model::{Capture, Region};
use know_nfc::suica::{self, gate, history_entry, region_kind, report, signed_yen, yen, Date, Detail, Direction, Place, Time};

/// A trip record: terminal, process, packed date, both stations, balance and the areas byte.
fn trip(date: (u16, u8, u8), entry: (u8, u8), exit: (u8, u8), balance: u16, areas: u8) -> [u8; 16] {
    let mut block = [0u8; 16];
    block[0] = 0x16;
    block[1] = 0x01;
    let packed = (date.0 - 2000) << 9 | u16::from(date.1) << 5 | u16::from(date.2);
    block[4..6].copy_from_slice(&packed.to_be_bytes());
    block[6..8].copy_from_slice(&[entry.0, entry.1]);
    block[8..10].copy_from_slice(&[exit.0, exit.1]);
    block[10..12].copy_from_slice(&balance.to_le_bytes());
    block[14] = 1;
    block[15] = areas;
    block
}

fn pass(kind: u8, station: (u8, u8), date: (u16, u8, u8), time: (u8, u8), fare: u16) -> [u8; 16] {
    let mut block = [0u8; 16];
    block[0] = kind;
    block[2..4].copy_from_slice(&[station.0, station.1]);
    let packed = (date.0 - 2000) << 9 | u16::from(date.1) << 5 | u16::from(date.2);
    block[6..8].copy_from_slice(&packed.to_be_bytes());
    block[8..10].copy_from_slice(&[time.0, time.1]);
    block[10..12].copy_from_slice(&fare.to_le_bytes());
    block
}

fn capture(services: &[(u16, Vec<[u8; 16]>)]) -> Capture {
    let mut capture = Capture::default();
    for (service, blocks) in services {
        for (number, block) in blocks.iter().enumerate() {
            capture.regions.push(Region { kind: region_kind(suica::SYSTEM, *service), offset: number as u32, bytes: block.to_vec() });
        }
    }
    capture
}

fn balance_block(balance: u16) -> [u8; 16] {
    let mut block = [0u8; 16];
    block[11..13].copy_from_slice(&balance.to_le_bytes());
    block
}

#[test]
fn trip_record_names_both_stations_with_their_areas() {
    let entry = history_entry(&trip((2019, 11, 6), (0x27, 0x66), (0xE4, 0x2C), 508, 0x60)).unwrap();
    assert_eq!(entry.date, Some(Date { year: 2019, month: 11, day: 6 }));
    assert_eq!((entry.terminal, entry.process, entry.balance, entry.serial), (0x16, 0x01, 508, 1));
    assert_eq!(entry.detail, Detail::Trip {
        entry: Place { area: 1, line: 0x27, station: 0x66 },
        exit: Place { area: 2, line: 0xE4, station: 0x2C },
        entry_time: None,
        exit_time: None,
    });
}

#[test]
fn unused_block_and_impossible_date_are_not_invented() {
    assert_eq!(history_entry(&[0; 16]), None);
    assert_eq!(gate(&[0; 16]), None);
    let mut block = trip((2019, 11, 6), (1, 2), (3, 4), 100, 0);
    block[4..6].copy_from_slice(&[0x27, 0xA0]); // month 13
    assert_eq!(history_entry(&block).unwrap().date, None);
}

#[test]
fn shop_purchase_carries_its_time_and_bus_its_stop() {
    let mut shop = trip((2019, 11, 1), (0, 0), (0x12, 0x34), 900, 0);
    shop[0] = 0xC7;
    shop[1] = 0x46;
    shop[6] = 14 << 3 | 37 >> 3;
    shop[7] = (37 & 0x07) << 5;
    assert_eq!(history_entry(&shop).unwrap().detail, Detail::Shop { time: Some(Time { hour: 14, minute: 37 }), terminal: 0x1234 });
    let mut bus = trip((2019, 11, 1), (0xAB, 0xCD), (0x00, 0x09), 700, 0);
    bus[1] = 0x0D;
    assert_eq!(history_entry(&bus).unwrap().detail, Detail::Bus { line: 0xABCD, stop: 9 });
}

#[test]
fn amounts_come_from_consecutive_balances_and_the_oldest_has_none() {
    let report = report(&capture(&[
        (suica::ATTRIBUTES, vec![balance_block(508)]),
        (suica::HISTORY, vec![
            trip((2019, 11, 6), (1, 1), (1, 2), 508, 0),
            trip((2019, 11, 5), (0, 0), (0, 0), 676, 0),
            trip((2019, 11, 5), (1, 3), (1, 1), 176, 0),
            [0; 16],
        ]),
    ])).unwrap();
    assert_eq!(report.balance, Some(508));
    assert_eq!(report.history.iter().map(|entry| entry.amount).collect::<Vec<_>>(), [Some(-168), Some(500), None]);
    assert!(report.warnings.is_empty());
}

#[test]
fn blocks_are_taken_in_block_order_whatever_the_region_order() {
    let mut capture = capture(&[(suica::HISTORY, vec![trip((2019, 11, 6), (1, 1), (1, 2), 300, 0), trip((2019, 11, 5), (1, 3), (1, 1), 500, 0)])]);
    capture.regions.reverse();
    let report = report(&capture).unwrap();
    assert_eq!(report.history[0].balance, 300);
    assert_eq!(report.history[0].amount, Some(-200));
}

#[test]
fn balance_disagreement_and_missing_balance_block_are_reported() {
    let history = vec![trip((2019, 11, 6), (1, 1), (1, 2), 508, 0)];
    let mismatch = report(&capture(&[(suica::ATTRIBUTES, vec![balance_block(9)]), (suica::HISTORY, history.clone())])).unwrap();
    assert_eq!(mismatch.balance, Some(9));
    assert!(mismatch.warnings[0].contains("no coincide"));
    let from_history = report(&capture(&[(suica::HISTORY, history)])).unwrap();
    assert_eq!(from_history.balance, Some(508));
    assert!(from_history.warnings[0].contains("historial"));
}

#[test]
fn capture_without_the_transit_services_is_not_a_suica() {
    assert_eq!(report(&Capture::default()), None);
    let other = Capture { regions: vec![Region { kind: region_kind(0xFE00, 0x090F), offset: 0, bytes: vec![1; 16] }], ..Capture::default() };
    assert_eq!(report(&other), None);
}

#[test]
fn gate_pass_reads_direction_station_and_bcd_time() {
    let read = gate(&pass(0x20, (0x27, 0x66), (2019, 11, 6), (0x21, 0x05), 168)).unwrap();
    assert_eq!((read.direction, read.line, read.station, read.fare), (Some(Direction::Exit), 0x27, 0x66, 168));
    assert_eq!(read.time, Some(Time { hour: 21, minute: 5 }));
    assert_eq!(gate(&pass(0x55, (1, 1), (2019, 11, 6), (0x2A, 0x05), 0)).unwrap().time, None);
    assert_eq!(gate(&pass(0x55, (1, 1), (2019, 11, 6), (0x24, 0x00), 0)).unwrap().direction, None);
}

#[test]
fn trip_takes_its_times_from_matching_gate_passes() {
    let report = report(&capture(&[
        (suica::HISTORY, vec![trip((2019, 11, 6), (1, 1), (1, 2), 332, 0), trip((2019, 11, 6), (1, 9), (1, 1), 500, 0)]),
        (suica::GATES, vec![
            pass(0x20, (1, 2), (2019, 11, 6), (0x18, 0x40), 168),
            pass(0xA0, (1, 1), (2019, 11, 6), (0x18, 0x12), 0),
            pass(0xA0, (1, 1), (2019, 11, 6), (0x09, 0x30), 0),
            pass(0xA0, (1, 1), (2019, 11, 6), (0x19, 0x00), 0),
            pass(0x20, (1, 2), (2019, 11, 5), (0x10, 0x00), 168),
        ]),
    ])).unwrap();
    let Detail::Trip { entry_time, exit_time, .. } = &report.history[0].detail else { panic!("not a trip") };
    assert_eq!(*exit_time, Some(Time { hour: 18, minute: 40 }));
    assert_eq!(*entry_time, Some(Time { hour: 18, minute: 12 }));
    // The oldest record has no amount to match a fare against.
    assert!(matches!(report.history[1].detail, Detail::Trip { exit_time: None, .. }));
}

#[test]
fn yen_groups_thousands_and_keeps_the_sign() {
    assert_eq!(yen(508), "¥508");
    assert_eq!(yen(2000), "¥2,000");
    assert_eq!(yen(-1234567), "-¥1,234,567");
    assert_eq!(signed_yen(2000), "+¥2,000");
    assert_eq!(signed_yen(0), "¥0");
}
