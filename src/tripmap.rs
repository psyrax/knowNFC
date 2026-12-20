//! The trips of a transit card laid out for drawing: where each station falls and which
//! stations each day joins. Drawing itself is left to the window.

use crate::{stations::Stations, suica::{Date, Detail, Place, Report}};

/// A station placed in the unit square, with north up.
#[derive(Clone, Debug, PartialEq)]
pub struct Stop {
    pub place: Place,
    pub label: String,
    pub x: f64,
    pub y: f64,
}

/// One trip between two placed stations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leg {
    pub from: usize,
    pub to: usize,
    /// Index into [`TripMap::days`].
    pub day: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Day {
    pub date: Date,
    pub trips: usize,
    /// Yen spent on trips that day, as a positive number.
    pub spent: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TripMap {
    pub stops: Vec<Stop>,
    /// Oldest first, so later trips are drawn over earlier ones.
    pub legs: Vec<Leg>,
    /// Oldest first.
    pub days: Vec<Day>,
    /// Trips left out because one of their stations has no known position.
    pub unplaced: usize,
}

impl TripMap {
    /// A map is worth drawing once it joins at least two stations.
    pub fn is_drawable(&self) -> bool {
        self.stops.len() >= 2 && !self.legs.is_empty()
    }
}

/// Degrees within which two entries of one name are the same station: about a kilometre.
const SAME_PLACE: f64 = 0.01;

pub fn build(report: &Report, stations: &Stations) -> TripMap {
    let mut map = TripMap::default();
    let mut positions: Vec<(f64, f64)> = Vec::new();
    let mut stop = |place: Place, map: &mut TripMap| -> Option<usize> {
        if let Some(index) = map.stops.iter().position(|stop| stop.place == place) {
            return Some(index);
        }
        let station = stations.lookup(place)?;
        let position = station.position?;
        // One station reached by two lines has two codes; on the map it is one place.
        let same = |(index, stop): (usize, &Stop)| {
            let (latitude, longitude) = positions[index];
            stop.label == station.short() && (latitude - position.0).abs() < SAME_PLACE && (longitude - position.1).abs() < SAME_PLACE
        };
        if let Some(index) = map.stops.iter().enumerate().position(same) {
            return Some(index);
        }
        positions.push(position);
        map.stops.push(Stop { place, label: station.short().to_owned(), x: 0.0, y: 0.0 });
        Some(map.stops.len() - 1)
    };
    for entry in report.history.iter().rev() {
        let (Detail::Trip { entry: from, exit: to, .. }, Some(date)) = (&entry.detail, entry.date) else { continue };
        // A record that only notes a gate, with no second station, joins nothing.
        if from == to || (to.line, to.station) == (0, 0) || (from.line, from.station) == (0, 0) {
            continue;
        }
        let (Some(from), Some(to)) = (stop(*from, &mut map), stop(*to, &mut map)) else {
            map.unplaced += 1;
            continue;
        };
        let day = match map.days.iter().position(|day| day.date == date) {
            Some(day) => day,
            None => {
                map.days.push(Day { date, trips: 0, spent: 0 });
                map.days.len() - 1
            }
        };
        map.days[day].trips += 1;
        map.days[day].spent += entry.amount.map_or(0, |amount| -amount.min(0));
        map.legs.push(Leg { from, to, day });
    }
    for (stop, (x, y)) in map.stops.iter_mut().zip(project(&positions)) {
        (stop.x, stop.y) = (x, y);
    }
    map
}

/// Fit latitude and longitude pairs in the unit square, keeping their shape and centering the
/// shorter side. Over a city the earth is flat enough for a plain scale by the cosine of the latitude.
pub fn project(positions: &[(f64, f64)]) -> Vec<(f64, f64)> {
    let Some(&(first_latitude, _)) = positions.first() else { return Vec::new() };
    let (south, north) = positions.iter().fold((first_latitude, first_latitude), |(low, high), (latitude, _)| (low.min(*latitude), high.max(*latitude)));
    let shrink = ((south + north) / 2.0).to_radians().cos();
    let east_of = |longitude: f64| longitude * shrink;
    let (west, east) = positions.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), (_, longitude)| (low.min(east_of(*longitude)), high.max(east_of(*longitude))));
    let span = (east - west).max(north - south);
    if span <= 0.0 {
        return positions.iter().map(|_| (0.5, 0.5)).collect();
    }
    let (left, top) = ((1.0 - (east - west) / span) / 2.0, (1.0 - (north - south) / span) / 2.0);
    positions.iter()
        .map(|(latitude, longitude)| (left + (east_of(*longitude) - west) / span, top + (north - latitude) / span))
        .collect()
}
