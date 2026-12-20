//! Station names and positions for Japanese transit cards.
//!
//! The table is not part of this repository: `scripts/estaciones.py` converts Metrodroid's station
//! database (GPL-3.0) to a tab-separated file in the user's data folder. Its English names are
//! automatic romanizations and sometimes fail, so the Japanese name is always shown as well.

use crate::suica::Place;
use std::{collections::HashMap, fs, io, path::{Path, PathBuf}};

#[derive(Clone, Debug, PartialEq)]
pub struct Station {
    pub company: String,
    pub company_en: String,
    pub line: String,
    pub line_en: String,
    pub name: String,
    pub name_en: String,
    /// Latitude and longitude in degrees.
    pub position: Option<(f64, f64)>,
}

impl Station {
    /// `Minami-Senju (南千住)`, or whichever name there is.
    pub fn label(&self) -> String {
        match (self.name_en.is_empty(), self.name.is_empty()) {
            (false, false) => format!("{} ({})", self.name_en, self.name),
            (false, true) => self.name_en.clone(),
            _ => self.name.clone(),
        }
    }

    /// The name that fits on a map.
    pub fn short(&self) -> &str {
        if self.name_en.is_empty() { &self.name } else { &self.name_en }
    }

    pub fn line_label(&self) -> String {
        let company = if self.company_en.is_empty() { &self.company } else { &self.company_en };
        let line = if self.line_en.is_empty() { &self.line } else { &self.line_en };
        match (company.is_empty(), line.is_empty()) {
            (false, false) => format!("{company} · {line}"),
            (false, true) => company.clone(),
            _ => line.clone(),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Stations(HashMap<Place, Station>);

fn station(names: [&str; 6], position: Option<(f64, f64)>) -> Station {
    let [company, company_en, line, line_en, name, name_en] = names.map(str::to_owned);
    Station { company, company_en, line, line_en, name, name_en, position }
}

impl Stations {
    /// Read `area line station company company_en line line_en name name_en latitude longitude`,
    /// one station per line, codes in decimal. Lines that do not fit are skipped.
    pub fn parse(table: &str) -> Self {
        let mut found = HashMap::new();
        for line in table.lines() {
            let fields: Vec<&str> = line.split('\t').collect();
            let &[area, line_code, code, company, company_en, line_name, line_en, name, name_en, latitude, longitude] = fields.as_slice() else {
                continue;
            };
            let (Ok(area), Ok(line_code), Ok(code)) = (area.parse(), line_code.parse(), code.parse()) else { continue };
            let position = latitude.parse::<f64>().ok().zip(longitude.parse::<f64>().ok())
                .filter(|(latitude, longitude)| latitude.abs() <= 90.0 && longitude.abs() <= 180.0 && (*latitude, *longitude) != (0.0, 0.0));
            // The table romanizes 常磐 as "Tokiwa"; the line is the Jōban.
            let line_en = if line_name == "常磐" { "Jōban" } else { line_en };
            found.insert(
                Place { area, line: line_code, station: code },
                station([company, company_en, line_name, line_en, name, name_en], position),
            );
        }
        Self(found)
    }

    pub fn load(path: &Path) -> io::Result<Self> {
        Ok(Self::parse(&fs::read_to_string(path)?))
    }

    /// Where the table is looked for: `stations.tsv` in the application's data folder.
    pub fn default_path() -> Option<PathBuf> {
        crate::backup::default_directory()?.parent().map(|folder| folder.join("stations.tsv"))
    }

    /// How many stations the table holds, not counting the built-in corrections.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn lookup(&self, place: Place) -> Option<Station> {
        correction(place).or_else(|| {
            let mut station = self.0.get(&place)?.clone();
            // 青海 on the Yurikamome is read Aomi; the table says "Oumi".
            if (place.area, place.line, place.station) == (0, 0x82, 0x4C) {
                station.name_en = "Aomi".to_owned();
            }
            Some(station)
        })
    }
}

/// Verified corrections that win over the table. JR East renumbered the Musashino line (0x29) and
/// the table carries the old codes: there 0x20 is Minami-Koshigaya and 0x1F does not exist. Source
/// of the current codes: github.com/furugori/ekicode (2023). A card with trips from before the
/// renumbering would use the old ones; the date does not tell them apart.
fn correction(place: Place) -> Option<Station> {
    let musashino = |name, name_en, position| {
        station(["東日本旅客鉄道", "JR East", "武蔵野", "Musashino", name, name_en], Some(position))
    };
    match (place.area, place.line, place.station) {
        (0, 0x29, 0x1F) => Some(musashino("南越谷", "Minami-Koshigaya", (35.876106, 139.790471))),
        (0, 0x29, 0x20) => Some(musashino("越谷レイクタウン", "Koshigaya-Laketown", (35.876353, 139.822177))),
        _ => None,
    }
}
