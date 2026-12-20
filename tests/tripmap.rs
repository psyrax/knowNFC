use know_nfc::stations::Stations;
use know_nfc::suica::{Date, Detail, Entry, Place, Report};
use know_nfc::tripmap::{build, project};

const TABLE: &str = "0\t1\t1\tc\tC\tl\tL\ta\tAlpha\t35.0\t139.0\n\
0\t1\t2\tc\tC\tl\tL\tb\tBeta\t35.0\t139.2\n\
0\t1\t3\tc\tC\tl\tL\tg\tGamma\t35.1\t139.1\n\
0\t1\t4\tc\tC\tl\tL\td\tDelta\t\t\n\
0\t2\t7\tc\tC\tm\tM\ta\tAlpha\t35.001\t139.001\n\
0\t2\t8\tc\tC\tm\tM\ta\tAlpha\t36.0\t139.0\n";

fn place(station: u8) -> Place {
    Place { area: 0, line: 1, station }
}

fn trip(day: u8, from: u8, to: u8, amount: Option<i32>) -> Entry {
    Entry {
        raw: [0; 16],
        terminal: 0x16,
        process: 1,
        date: Some(Date { year: 2019, month: 11, day }),
        balance: 0,
        amount,
        serial: 0,
        detail: Detail::Trip { entry: place(from), exit: place(to), entry_time: None, exit_time: None },
    }
}

fn map(history: Vec<Entry>) -> know_nfc::tripmap::TripMap {
    build(&Report { history, ..Report::default() }, &Stations::parse(TABLE))
}

#[test]
fn projection_keeps_shape_and_centers_the_short_side() {
    let points = project(&[(0.0, 0.0), (0.0, 2.0), (1.0, 1.0)]);
    let close = |a: f64, b: f64| (a - b).abs() < 1e-3;
    assert!(close(points[0].0, 0.0) && close(points[1].0, 1.0) && close(points[2].0, 0.5));
    // North is up, and the half-height drawing sits in the middle.
    assert!(close(points[2].1, 0.25) && close(points[0].1, 0.75) && close(points[1].1, 0.75));
    assert_eq!(project(&[(35.0, 139.0), (35.0, 139.0)]), [(0.5, 0.5), (0.5, 0.5)]);
    assert!(project(&[]).is_empty());
}

#[test]
fn trips_become_legs_grouped_by_day_oldest_first() {
    let map = map(vec![trip(6, 2, 3, Some(-200)), trip(5, 1, 2, Some(-168)), trip(5, 3, 1, None)]);
    assert!(map.is_drawable());
    assert_eq!(map.stops.iter().map(|stop| stop.label.as_str()).collect::<Vec<_>>(), ["Gamma", "Alpha", "Beta"]);
    assert_eq!(map.days.iter().map(|day| (day.date.day, day.trips, day.spent)).collect::<Vec<_>>(), [(5, 2, 168), (6, 1, 200)]);
    assert_eq!(map.legs.iter().map(|leg| (leg.from, leg.to, leg.day)).collect::<Vec<_>>(), [(0, 1, 0), (1, 2, 0), (2, 0, 1)]);
    assert_eq!(map.unplaced, 0);
}

#[test]
fn trip_to_a_station_without_position_is_counted_and_left_out() {
    let map = map(vec![trip(6, 1, 4, Some(-100)), trip(6, 1, 9, Some(-100)), trip(5, 1, 2, Some(-100))]);
    assert_eq!((map.legs.len(), map.unplaced), (1, 2));
    assert_eq!(map.stops.len(), 2);
}

#[test]
fn records_that_join_nothing_draw_nothing() {
    let mut shop = trip(6, 1, 2, Some(-100));
    shop.detail = Detail::Shop { time: None, terminal: 0 };
    let mut undated = trip(6, 1, 2, Some(-100));
    undated.date = None;
    let map = map(vec![shop, undated, trip(6, 1, 1, Some(-100))]);
    assert!(!map.is_drawable());
    assert!(map.legs.is_empty() && map.days.is_empty());
}

#[test]
fn one_station_on_two_lines_is_one_stop_but_a_namesake_far_away_is_not() {
    let other_line = |station: u8| Place { area: 0, line: 2, station };
    let mut second = trip(6, 2, 1, Some(-100));
    second.detail = Detail::Trip { entry: place(2), exit: other_line(7), entry_time: None, exit_time: None };
    let mut far = trip(6, 2, 1, Some(-100));
    far.detail = Detail::Trip { entry: place(2), exit: other_line(8), entry_time: None, exit_time: None };
    let map = map(vec![far, second, trip(5, 1, 2, Some(-100))]);
    assert_eq!(map.stops.iter().map(|stop| stop.label.as_str()).collect::<Vec<_>>(), ["Alpha", "Beta", "Alpha"]);
    assert_eq!(map.legs.iter().map(|leg| (leg.from, leg.to)).collect::<Vec<_>>(), [(0, 1), (1, 0), (1, 2)]);
}
