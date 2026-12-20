use know_nfc::stations::Stations;
use know_nfc::suica::Place;

const TABLE: &str = "0\t3\t5\t東日本旅客鉄道\tJR East\t常磐\tTokiwa\t南千住\tMinami-Senju\t35.7340\t139.7990\n\
0\t130\t76\tゆりかもめ\tYurikamome\t東京臨海新交通臨海\tRinkai\t青海\tOumi\t35.6247\t139.7812\n\
1\t9\t9\t会社\t\t線\t\t駅\t\t\t\n\
0\t41\t32\t東日本旅客鉄道\tJR East\t武蔵野\tMusashino\t南越谷\tMinami-Koshigaya\t35.87\t139.79\n\
not\ta\tstation\n\
0\t300\t1\tx\tx\tx\tx\tx\tx\t1\t1\n";

fn place(area: u8, line: u8, station: u8) -> Place {
    Place { area, line, station }
}

#[test]
fn table_rows_become_stations_and_broken_rows_are_skipped() {
    let stations = Stations::parse(TABLE);
    assert_eq!(stations.len(), 4);
    let station = stations.lookup(place(0, 3, 5)).unwrap();
    assert_eq!(station.label(), "Minami-Senju (南千住)");
    assert_eq!(station.position, Some((35.734, 139.799)));
    assert_eq!(stations.lookup(place(0, 3, 6)), None);
}

#[test]
fn known_romanization_slips_are_corrected() {
    let stations = Stations::parse(TABLE);
    assert_eq!(stations.lookup(place(0, 3, 5)).unwrap().line_label(), "JR East · Jōban");
    assert_eq!(stations.lookup(place(0, 130, 76)).unwrap().name_en, "Aomi");
}

#[test]
fn station_without_english_name_or_position_keeps_what_it_has() {
    let station = Stations::parse(TABLE).lookup(place(1, 9, 9)).unwrap();
    assert_eq!((station.label(), station.short(), station.line_label()), ("駅".to_owned(), "駅", "会社 · 線".to_owned()));
    assert_eq!(station.position, None);
}

#[test]
fn renumbered_musashino_codes_win_over_the_table_even_when_it_is_empty() {
    for stations in [Stations::parse(TABLE), Stations::default()] {
        assert_eq!(stations.lookup(place(0, 0x29, 0x1F)).unwrap().name_en, "Minami-Koshigaya");
        assert_eq!(stations.lookup(place(0, 0x29, 0x20)).unwrap().name_en, "Koshigaya-Laketown");
    }
    assert!(Stations::default().is_empty());
}
