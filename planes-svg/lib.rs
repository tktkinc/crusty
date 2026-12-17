#![no_std]
#![forbid(unsafe_code)]
extern crate alloc;
use alloc::{
    boxed::Box,
    collections::{BTreeMap, VecDeque},
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};
use core::{f64::consts::PI, future::Future, pin::Pin};

pub type Time = i64;
pub const HOME: Geo = Geo {
    lat: 36.1984,
    lon: -95.8881,
};
const HOUR: Time = 3_600_000;
const HOLD: Time = 300_000;
const TAP_RADIUS: f64 = 28.0;

// The host supplies the floating-point functions missing from core.
#[derive(Clone, Copy)]
pub struct Math {
    pub sin: fn(f64) -> f64,
    pub cos: fn(f64) -> f64,
    pub log: fn(f64) -> f64,
    pub exp: fn(f64) -> f64,
    pub sqrt: fn(f64) -> f64,
    pub atan2: fn(f64, f64) -> f64,
    pub pow: fn(f64, f64) -> f64,
}
#[derive(Clone, Copy, PartialEq, Default)]
pub struct Geo {
    pub lat: f64,
    pub lon: f64,
}
#[derive(Clone, Copy, Default)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

impl Geo {
    pub fn parse(text: &str) -> Option<Self> {
        let mut clean = String::new();
        for c in text.chars() {
            match c.to_ascii_uppercase() {
                '°' | ' ' | '\t' => {
                    if !clean.ends_with(' ') {
                        clean.push(' ')
                    }
                }
                ',' | ';' => clean.push(' '),
                h @ ('N' | 'S' | 'E' | 'W') => {
                    if clean.ends_with(' ') {
                        clean.pop();
                    }
                    clean.push(h);
                }
                _ => clean.push(c),
            }
        }
        fn value(s: &str, positive: char, negative: char) -> Option<f64> {
            let n = s
                .trim_end_matches([positive, negative])
                .parse::<f64>()
                .ok()?;
            Some(if s.ends_with(negative) { -n.abs() } else { n })
        }
        let mut parts = clean.split_whitespace();
        let lat = value(parts.next()?, 'N', 'S')?;
        let lon = value(parts.next()?, 'E', 'W')?;
        (parts.next().is_none() && lat.abs() <= 85. && lon.abs() <= 180.)
            .then_some(Self { lat, lon })
    }
    fn world(self, m: Math) -> Point {
        let s = (m.sin)(self.lat.to_radians());
        Point {
            x: (self.lon + 180.) / 360. * 524288.,
            y: (0.5 - (m.log)((1. + s) / (1. - s)) / (4. * PI)) * 524288.,
        }
    }
    fn distance(self, to: Geo, m: Math) -> f64 {
        let a = (m.sin)((self.lat - to.lat).to_radians() / 2.);
        let b = (m.sin)((self.lon - to.lon).to_radians() / 2.);
        let h = (a * a + (m.cos)(self.lat.to_radians()) * (m.cos)(to.lat.to_radians()) * b * b)
            .clamp(0., 1.);
        6880.13 * (m.atan2)((m.sqrt)(h), (m.sqrt)(1. - h))
    }
    fn advance(&mut self, nm: f64, heading: f64, m: Math) {
        self.lat += nm * (m.cos)(heading.to_radians()) / 60.;
        self.lon += nm * (m.sin)(heading.to_radians()) / (60. * (m.cos)(self.lat.to_radians()));
    }
}
#[derive(Clone, Copy)]
struct View {
    home: Geo,
    center: Point,
    factor: f64,
    size: Point,
    math: Math,
}
impl View {
    fn new(home: Geo, size: Point, math: Math) -> Self {
        let factor = (math.cos)(36.03_f64.to_radians()) / (math.cos)(home.lat.to_radians());
        Self {
            home,
            center: home.world(math),
            factor,
            size,
            math,
        }
    }
    fn offset(self, p: Geo) -> Point {
        let q = p.world(self.math);
        Point {
            x: (q.x - self.center.x) / self.factor,
            y: (q.y - self.center.y) / self.factor,
        }
    }
    fn contains(self, p: Geo, docked: bool) -> bool {
        let q = self.offset(p);
        if docked {
            q.x.abs() <= 911.3 && q.y.abs() <= 512.6
        } else {
            (-2712.961..=2034.461).contains(&q.x) && (-1156.659..=1350.559).contains(&q.y)
        }
    }
    fn project(self, p: Geo) -> Point {
        let q = self.offset(p);
        let scale = (3722.6 / self.size.x).max(2094. / self.size.y);
        Point {
            x: self.size.x / 2. + q.x / scale,
            y: self.size.y / 2. + q.y / scale,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Kind {
    Helicopter,
    Airliner,
    Jet,
    Light,
}
#[derive(Clone, Default)]
pub struct Report {
    pub hex: String,
    pub registration: String,
    pub callsign: String,
    pub code: String,
    pub description: String,
    pub category: String,
    pub squawk: String,
    pub position: Option<Geo>,
    pub ground: bool,
    pub pressure_ft: Option<i32>,
    pub geometric_ft: Option<i32>,
    pub speed: Option<f64>,
    pub heading: Option<f64>,
    pub vertical_rate: Option<i32>,
    pub seen_ms: Time,
    pub wind: Option<(f64, f64)>,
}
#[derive(Clone)]
pub struct Plane {
    pub report: Report,
    pub at: Geo,
    pub fix: Time,
    wind_at: Time,
}
impl Plane {
    fn parse(mut r: Report, now: Time) -> Option<Self> {
        let at = r.position?;
        if r.seen_ms > HOLD || r.hex.is_empty() || !at.lat.is_finite() || !at.lon.is_finite() {
            return None;
        }
        r.callsign = r.callsign.trim().to_string();
        r.code = r.code.trim().to_ascii_uppercase();
        r.registration = r.registration.trim().to_string();
        r.speed = r.speed.filter(|x| x.is_finite());
        r.heading = r.heading.filter(|x| x.is_finite());
        Some(Self {
            fix: now - r.seen_ms.max(0),
            report: r,
            at,
            wind_at: now,
        })
    }
    pub fn ident(&self) -> &str {
        let r = &self.report;
        if !r.callsign.is_empty() {
            &r.callsign
        } else if !r.registration.is_empty() {
            &r.registration
        } else {
            &r.hex
        }
    }
    pub fn kind(&self) -> Kind {
        let r = &self.report;
        let code = r.code.as_str();
        if HELI_TYPES.contains(&code) {
            return Kind::Helicopter;
        }
        if AIRLINER_TYPES.contains(&code)
            || ((code.starts_with("B7") || code.starts_with("A3"))
                && code.as_bytes().get(2).is_some_and(u8::is_ascii_digit))
        {
            return Kind::Airliner;
        }
        if JET_TYPES.contains(&code) {
            return Kind::Jet;
        }
        let desc = r.description.to_ascii_lowercase();
        if r.category == "A7"
            || ["copter", "bell ", "robinson", "sikorsky", "agusta"]
                .iter()
                .any(|w| desc.contains(w))
        {
            Kind::Helicopter
        } else {
            Kind::Light
        }
    }
    fn type_name(&self) -> String {
        let r = &self.report;
        if !r.description.is_empty() {
            let mut words = Vec::<String>::new();
            for word in r.description.split_whitespace() {
                if word.starts_with('(') {
                    break;
                }
                if words.last().is_some_and(|w| w.eq_ignore_ascii_case(word)) {
                    continue;
                }
                let mut name = word.to_ascii_uppercase();
                if !word.bytes().any(|c| c.is_ascii_digit()) {
                    if let Some(rest) = name.get_mut(1..) {
                        rest.make_ascii_lowercase()
                    }
                }
                words.push(name);
            }
            let name = words.join(" ");
            if name.len() > 26 {
                return words[..words.len().min(3)].join(" ");
            }
            if !name.is_empty() {
                return name;
            }
        }
        type_lookup(&r.code)
            .unwrap_or(if r.code.is_empty() {
                "Unknown type"
            } else {
                &r.code
            })
            .into()
    }
    fn wind(&self, m: Math) -> Option<i32> {
        let (from, kt) = self.report.wind?;
        let k = kt * (m.cos)((from + 180. - self.report.heading?).to_radians());
        let n = (k + 0.5 * k.signum()) as i32;
        (n.abs() >= 3).then_some(n)
    }
}
// Aircraft catalog from tonic/apps/planes/src/flights.ts at ba41ef41.
const HELI_TYPES: &[&str] = &[
    "R22", "R44", "R66", "R33", "B06", "B06T", "B407", "B427", "B429", "B412", "B212", "B205",
    "B222", "AS50", "AS55", "AS65", "AS32", "AS350", "EC20", "EC25", "EC30", "EC35", "EC45",
    "EC55", "EC75", "H500", "H269", "H60", "EN28", "EN48", "A109", "A119", "A139", "A169", "A189",
    "S76", "S92", "S61", "S64", "B505", "B47G", "EXEC", "GAZL", "HUCO", "H47", "H64", "UH1",
    "B204",
];
const JET_TYPES: &[&str] = &[
    "C25A", "C25B", "C25C", "C500", "C510", "C525", "C550", "C560", "C56X", "C650", "C680", "C68A",
    "C700", "C750", "LJ31", "LJ35", "LJ40", "LJ45", "LJ55", "LJ60", "LJ70", "LJ75", "CL30", "CL35",
    "CL60", "GLF2", "GLF3", "GLF4", "GLF5", "GLF6", "G150", "G280", "GALX", "F2TH", "F900", "FA50",
    "FA7X", "FA8X", "E50P", "E55P", "E545", "E550", "H25B", "H25C", "HDJT", "PRM1", "BE40", "PC24",
    "SF50", "GL5T", "GL7T", "GLEX", "G650", "C25M", "BD100", "BD700", "EA50",
];
const AIRLINER_TYPES: &[&str] = &[
    "B38M", "B39M", "B3XM", "A19N", "A20N", "A21N", "BCS1", "BCS3", "A338", "A339", "A359", "A35K",
    "E170", "E75L", "E75S", "E190", "E195", "E290", "E295", "CRJ1", "CRJ2", "CRJ7", "CRJ9", "CRJX",
    "E135", "E145", "AT43", "AT45", "AT72", "AT73", "AT75", "AT76", "DH8A", "DH8B", "DH8C", "DH8D",
    "SF34", "J328", "B190", "MD82", "MD83", "MD88", "MD90", "MD11", "B462", "B463", "RJ85", "RJ1H",
];
fn type_lookup(code: &str) -> Option<&'static str> {
    Some(match code {
        "C150" => "Cessna 150",
        "C152" => "Cessna 152",
        "C162" => "Cessna Skycatcher",
        "C170" => "Cessna 170",
        "C172" => "Cessna 172",
        "C177" => "Cessna Cardinal",
        "C180" => "Cessna 180",
        "C182" => "Cessna 182",
        "C185" => "Cessna 185",
        "C206" => "Cessna 206",
        "C207" => "Cessna 207",
        "C208" => "Cessna Caravan",
        "C210" => "Cessna 210",
        "P210" => "Cessna P210",
        "C310" => "Cessna 310",
        "C340" => "Cessna 340",
        "C414" => "Cessna 414",
        "C421" => "Cessna 421",
        "C510" => "Citation Mustang",
        "C525" => "CitationJet",
        "C25A" => "CitationJet CJ2",
        "C25B" => "CitationJet CJ3",
        "C25C" => "CitationJet CJ4",
        "C560" => "Citation V",
        "C56X" => "Citation Excel",
        "C680" => "Citation Sovereign",
        "C68A" => "Citation Latitude",
        "C700" => "Citation Longitude",
        "P28A" => "Piper Cherokee",
        "P28B" => "Piper Cherokee 235",
        "P28R" => "Piper Arrow",
        "P28T" => "Piper Arrow IV",
        "PA32" => "Piper Saratoga",
        "P32R" => "Piper Lance",
        "PA34" => "Piper Seneca",
        "PA44" => "Piper Seminole",
        "PA46" => "Piper Malibu",
        "P46T" => "Piper Meridian",
        "PA24" => "Piper Comanche",
        "PA18" => "Piper Super Cub",
        "PA22" => "Piper Tri-Pacer",
        "PA23" => "Piper Aztec",
        "PA31" => "Piper Navajo",
        "PA30" => "Piper Twin Comanche",
        "PA38" => "Piper Tomahawk",
        "SR20" => "Cirrus SR20",
        "SR22" => "Cirrus SR22",
        "S22T" => "Cirrus SR22T",
        "SF50" => "Cirrus Vision Jet",
        "BE33" => "Beech Debonair",
        "BE35" => "Beech Bonanza",
        "BE36" => "Beech Bonanza",
        "BE55" => "Beech Baron",
        "BE58" => "Beech Baron",
        "BE76" => "Beech Duchess",
        "BE23" => "Beech Musketeer",
        "BE24" => "Beech Sierra",
        "BE9L" => "King Air 90",
        "BE20" => "King Air 200",
        "B350" => "King Air 350",
        "M20P" => "Mooney M20",
        "M20T" => "Mooney M20 Turbo",
        "DA20" => "Diamond DA20",
        "DV20" => "Diamond Katana",
        "DA40" => "Diamond DA40",
        "DA42" => "Diamond Twin Star",
        "DA62" => "Diamond DA62",
        "TBM7" => "Daher TBM 700",
        "TBM8" => "Daher TBM 850",
        "TBM9" => "Daher TBM 900",
        "PC12" => "Pilatus PC-12",
        "PC24" => "Pilatus PC-24",
        "E50P" => "Embraer Phenom 100",
        "E55P" => "Embraer Phenom 300",
        "LJ35" => "Learjet 35",
        "LJ45" => "Learjet 45",
        "LJ60" => "Learjet 60",
        "LJ75" => "Learjet 75",
        "CL30" => "Challenger 300",
        "CL35" => "Challenger 350",
        "GLF4" => "Gulfstream IV",
        "GLF5" => "Gulfstream V",
        "GLF6" => "Gulfstream G650",
        "H25B" => "Hawker 800",
        "HDJT" => "HondaJet",
        "AA1" => "Grumman Yankee",
        "AA5" => "Grumman Tiger",
        "GA7" => "Grumman Cougar",
        "R22" => "Robinson R22",
        "R44" => "Robinson R44",
        "R66" => "Robinson R66",
        "EC30" => "Airbus H130",
        "EC35" => "Airbus H135",
        "AS50" => "Airbus AStar",
        "B06" => "Bell 206",
        "B407" => "Bell 407",
        "RV6" => "Van's RV-6",
        "RV7" => "Van's RV-7",
        "RV8" => "Van's RV-8",
        "RV9" => "Van's RV-9",
        "RV10" => "Van's RV-10",
        "RV12" => "Van's RV-12",
        "ERCO" => "Ercoupe",
        "J3" => "Piper Cub",
        "CH7A" => "Citabria",
        "BL8" => "Bellanca Decathlon",
        "AT3T" => "Air Tractor",
        "T6" => "T-6 Texan",
        "P51" => "P-51 Mustang",
        "B737" => "Boeing 737-700",
        "B738" => "Boeing 737-800",
        "B739" => "Boeing 737-900",
        "B38M" => "Boeing 737 MAX 8",
        "B39M" => "Boeing 737 MAX 9",
        "B752" => "Boeing 757",
        "B763" => "Boeing 767",
        "B772" => "Boeing 777",
        "B77W" => "Boeing 777-300ER",
        "B788" => "Boeing 787-8",
        "B789" => "Boeing 787-9",
        "B744" => "Boeing 747-400",
        "B748" => "Boeing 747-8",
        "MD11" => "MD-11",
        "A306" => "Airbus A300",
        "A319" => "Airbus A319",
        "A320" => "Airbus A320",
        "A321" => "Airbus A321",
        "A20N" => "Airbus A320neo",
        "A21N" => "Airbus A321neo",
        "A332" => "Airbus A330",
        "A359" => "Airbus A350",
        "BCS1" => "Airbus A220-100",
        "BCS3" => "Airbus A220-300",
        "CRJ2" => "Bombardier CRJ200",
        "CRJ7" => "Bombardier CRJ700",
        "CRJ9" => "Bombardier CRJ900",
        "E135" => "Embraer ERJ-135",
        "E145" => "Embraer ERJ-145",
        "E170" => "Embraer 170",
        "E75L" => "Embraer 175",
        "E75S" => "Embraer 175",
        "E190" => "Embraer 190",
        "C17" => "C-17 Globemaster",
        "C130" => "C-130 Hercules",
        "K35R" => "KC-135",
        "T38" => "T-38 Talon",
        "AT76" => "ATR 72",
        "COL3" => "Columbia 350",
        "COL4" => "Columbia 400",
        "C72R" => "Cessna Cutlass RG",
        "C77R" => "Cessna Cardinal RG",
        "C82R" => "Cessna Skylane RG",
        "PA28" => "Piper Cherokee",
        "P180" => "Piaggio Avanti",
        "PRM1" => "Beechcraft Premier",
        "C750" => "Citation X",
        "FA50" => "Falcon 50",
        "F900" => "Falcon 900",
        "F2TH" => "Falcon 2000",
        "GLEX" => "Global Express",
        "G280" => "Gulfstream G280",
        "E545" => "Embraer Legacy 450",
        "E550" => "Embraer Praetor 600",
        "BE40" => "Beechjet 400",
        "B190" => "Beech 1900",
        "SW4" => "Metroliner",
        _ => return None,
    })
}

pub struct Weather {
    pub station: String,
    pub pressure: f64,
    pub temp: Option<f64>,
    pub station_ft: f64,
    pub updated: Time,
}
#[derive(Default)]
pub struct Terrain {
    pub tiles: BTreeMap<(i32, i32), Vec<i16>>,
}
impl Terrain {
    fn ground(&self, p: Geo, m: Math) -> Option<f64> {
        let q = p.world(m);
        let (tx, ty) = ((q.x / 512.) as i32, (q.y / 512.) as i32);
        let tile = self.tiles.get(&(tx, ty))?;
        let x = (q.x / 2. - 0.5 - 256. * tx as f64).clamp(0., 255.);
        let y = (q.y / 2. - 0.5 - 256. * ty as f64).clamp(0., 255.);
        let i = (x as usize).min(254);
        let j = (y as usize).min(254);
        let f = x - i as f64;
        let g = y - j as f64;
        let row = |k: usize| -> Option<f64> {
            let n = k * 256 + i;
            Some(*tile.get(n)? as f64 * (1. - f) + *tile.get(n + 1)? as f64 * f)
        };
        Some(row(j)? * (1. - g) + row(j + 1)? * g)
    }
}
#[derive(Default)]
pub struct Environment {
    pub weather: Option<Weather>,
    pub terrain: Terrain,
}
impl Environment {
    fn msl(&self, p: &Plane, v: View, now: Time) -> Option<f64> {
        if let Some(g) = p.report.geometric_ft {
            if v.home.distance(HOME, v.math) < 20. {
                return Some(g as f64 + 28.9 * 3.28084);
            }
        }
        let pa = p.report.pressure_ft? as f64;
        let Some(w) = self.weather.as_ref().filter(|w| now - w.updated < 3 * HOUR) else {
            return Some(pa);
        };
        let indicated = pa - 145366.45 * (1. - (v.math.pow)(w.pressure / 1013.25, 0.190284));
        let h = w.station_ft;
        Some(w.temp.map_or(indicated, |t| {
            h + (indicated - h) * (273.15 + t) / (288.15 - 0.0019812 * h)
        }))
    }
    fn agl(&self, p: &Plane, v: View, now: Time) -> Option<f64> {
        let altitude = self.msl(p, v, now)?;
        if altitude > 8000. {
            return None;
        }
        Some(altitude - self.terrain.ground(p.at, v.math)?)
    }
}
#[derive(Default, Clone, Copy)]
pub struct Prediction {
    pub at: Geo,
    pub speed: f64,
    pub heading: f64,
}
struct Track {
    plane: Plane,
    turn: f64,
    accel: f64,
    blend_start: Time,
    residual: Prediction,
    exit: Option<Time>,
    seen: bool,
}
fn wrap(deg: f64) -> f64 {
    (deg + 540.) % 360. - 180.
}
impl Track {
    fn new(plane: Plane) -> Self {
        Self {
            plane,
            turn: 0.,
            accel: 0.,
            blend_start: 0,
            residual: Prediction::default(),
            exit: None,
            seen: false,
        }
    }
    fn predict(&self, now: Time, m: Math) -> Prediction {
        let p = &self.plane;
        let mut at = p.at;
        let mut heading = p.report.heading.unwrap_or(0.);
        let mut speed = p.report.speed.unwrap_or(0.);
        if p.report.heading.is_some() && p.report.speed.is_some() {
            let total = (now - p.fix).clamp(0, 75000);
            let steps = ((total + 499) / 500).max(1);
            let h = total as f64 / 1000. / steps as f64;
            let ramp = |t: f64| 8. * (1. - (m.exp)(-t / 8.));
            for i in 0..steps {
                let a = ramp((i as f64 + 0.5) * h);
                at.advance(
                    (speed + self.accel * a).max(0.) * h / 3600.,
                    heading + self.turn * a,
                    m,
                );
            }
            let a = ramp(total as f64 / 1000.);
            heading += self.turn * a;
            speed = (speed + self.accel * a).max(0.);
        }
        Prediction { at, speed, heading }
    }
    fn current(&self, now: Time, m: Math) -> Prediction {
        let mut p = self.predict(now, m);
        let u = (now - self.blend_start).clamp(0, 5000) as f64 / 5000.;
        let w = 1. - u * u * (3. - 2. * u);
        p.at.lat += self.residual.at.lat * w;
        p.at.lon += self.residual.at.lon * w;
        p.speed += self.residual.speed * w;
        p.heading += self.residual.heading * w;
        p
    }
    fn update(&mut self, mut p: Plane, now: Time, m: Math) {
        let old = &self.plane;
        if p.report.wind.is_none() && now - old.wind_at < HOLD {
            p.report.wind = old.report.wind;
            p.wind_at = old.wind_at;
        }
        if p.at == old.at {
            p.fix = old.fix;
            self.plane = p;
            return;
        }
        let before = self.current(now, m);
        let dt = (p.fix - old.fix) as f64 / 1000.;
        let speeds = p
            .report
            .speed
            .zip(old.report.speed)
            .filter(|_| (2.0..=60.).contains(&dt));
        self.accel = speeds.map_or(0., |(a, b)| {
            0.5 * (self.accel + ((a - b) / dt).clamp(-3., 3.))
        });
        self.turn = p
            .report
            .heading
            .zip(old.report.heading)
            .filter(|_| speeds.is_some_and(|(a, b)| a > 30. && b > 30.))
            .map_or(0., |(a, b)| {
                0.5 * (self.turn + (wrap(a - b) / dt).clamp(-6., 6.))
            });
        self.plane = p;
        let after = self.predict(now, m);
        self.residual = if before.at.distance(after.at, m) > 3. {
            Prediction::default()
        } else {
            Prediction {
                at: Geo {
                    lat: before.at.lat - after.at.lat,
                    lon: before.at.lon - after.at.lon,
                },
                speed: before.speed - after.speed,
                heading: wrap(before.heading - after.heading),
            }
        };
        self.blend_start = now;
    }
}

pub struct Sample {
    pub time: Time,
    pub at: Geo,
    pub speed: Option<f64>,
    pub altitude: Option<i32>,
}
pub struct Record {
    pub plane: Plane,
    pub home: Geo,
    pub time: Time,
    pub speed: f64,
}
pub struct Tracker {
    tracks: BTreeMap<String, Track>,
    pub history: BTreeMap<String, VecDeque<Sample>>,
    pub record: Option<Record>,
    pub failed: bool,
    pub visible: bool,
    pub version: u64,
    pub next_poll: Time,
    backoff: Time,
}
impl Tracker {
    fn new() -> Self {
        Self {
            tracks: BTreeMap::new(),
            history: BTreeMap::new(),
            record: None,
            failed: false,
            visible: true,
            version: 0,
            next_poll: 0,
            backoff: 12000,
        }
    }
    fn ingest(&mut self, rows: Vec<Report>, v: View, env: &Environment, now: Time, wait: Time) {
        for r in rows {
            let Some(p) = Plane::parse(r, now) else {
                continue;
            };
            let id = p.report.hex.clone();
            if p.report.ground || !v.contains(p.at, false) {
                self.tracks.remove(&id);
                continue;
            }
            let tr = match self.tracks.entry(id.clone()) {
                alloc::collections::btree_map::Entry::Occupied(e) => {
                    let tr = e.into_mut();
                    tr.update(p, now, v.math);
                    tr
                }
                alloc::collections::btree_map::Entry::Vacant(e) => e.insert(Track::new(p)),
            };
            let p = &tr.plane;
            let path = self.history.entry(id).or_default();
            let last = path.back();
            if let Some((speed, prev)) = p.report.speed.zip(last.and_then(|s| s.speed)) {
                if speed <= 750.
                    && (speed - prev).abs() <= 60.
                    && v.contains(p.at, true)
                    && speed > self.record.as_ref().map_or(0., |r| r.speed)
                {
                    self.record = Some(Record {
                        plane: p.clone(),
                        home: v.home,
                        time: now,
                        speed,
                    });
                }
            }
            if last.is_none_or(|s| s.at != p.at && now - s.time >= 10000) {
                path.push_back(Sample {
                    time: now,
                    at: p.at,
                    speed: p.report.speed,
                    altitude: p.report.pressure_ft,
                });
                if path.len() > 1200 {
                    path.pop_front();
                }
            }
        }
        self.tracks.retain(|_, track| {
            let p = &track.plane;
            let age = now - p.fix;
            if age <= 20000 + wait {
                return true;
            }
            let low = env.agl(p, v, now).map_or_else(
                || p.report.pressure_ft.is_some_and(|x| x < 2500),
                |h| h < 1000.,
            );
            if age > HOLD
                || low
                    && (p.report.vertical_rate.unwrap_or(0) <= 0
                        || p.report.speed.unwrap_or(0.) < 100.)
            {
                return false;
            }
            let mut pos = p.at;
            if let Some((gs, hdg)) = p.report.speed.zip(p.report.heading) {
                pos.advance(gs * age as f64 / HOUR as f64, hdg, v.math);
            }
            v.contains(pos, false)
        });
        self.history.retain(|_, path| {
            while path.front().is_some_and(|s| now - s.time > 3 * HOUR) {
                path.pop_front();
            }
            !path.is_empty()
        });
    }
}

#[derive(Clone, Copy)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}
impl Rect {
    fn contains(self, p: Point) -> bool {
        p.x >= self.x && p.x < self.x + self.w && p.y >= self.y && p.y < self.y + self.h
    }
    fn pad(self, d: f64) -> Self {
        Self {
            x: self.x - d,
            y: self.y - d,
            w: self.w + 2. * d,
            h: self.h + 2. * d,
        }
    }
    fn overlaps(self, b: Self) -> bool {
        self.x < b.x + b.w && b.x < self.x + self.w && self.y < b.y + b.h && b.y < self.y + self.h
    }
}
pub struct Card {
    pub ident: String,
    pub watched: bool,
    pub aircraft: String,
    pub altitude: Option<String>,
    pub speed: Option<f64>,
    pub wind: Option<i32>,
}
impl Card {
    fn size(&self) -> Point {
        let left = (self.ident.chars().count() as f64 * 6.5).max(65.);
        Point {
            x: left + 15. + self.aircraft.chars().count() as f64 * 4.6,
            y: if self.wind.is_some() { 42.5 } else { 32. },
        }
    }
}
fn alt_short(ft: i32) -> String {
    match ft {
        ..1000 => format!("{ft} ft"),
        1000..10000 => format!("{:.1}k ft", ft as f64 / 1000.),
        _ => format!("{}k ft", (ft + 500) / 1000),
    }
}
fn speed_color(speed: f64) -> [u8; 3] {
    let slow = [52., 211., 153.];
    let mid = [56., 189., 248.];
    let fast = [244., 114., 182.];
    let (a, b, f) = if speed < 250. {
        (slow, mid, ((speed - 80.) / 170.).max(0.))
    } else {
        (mid, fast, ((speed - 250.) / 200.).min(1.))
    };
    core::array::from_fn(|i| (a[i] + (b[i] - a[i]) * f + 0.5) as u8)
}

pub struct Marker {
    pub id: String,
    pub point: Point,
    pub kind: Kind,
    pub heading: f64,
    pub color: [u8; 3],
    pub opacity: f64,
    pub trail: Vec<Point>,
    pub exiting: bool,
}
pub struct Label {
    pub id: String,
    pub bounds: Rect,
    pub card: Card,
    pub alpha: f64,
}
pub struct Frame {
    pub markers: Vec<Marker>,
    pub cards: Vec<Label>,
    pub record: Option<Label>,
    pub size: Point,
}

const DIRS: [(f64, f64); 8] = [
    (0., 1.),
    (0., -1.),
    (1., 0.),
    (-1., 0.),
    (0.7, 0.7),
    (-0.7, 0.7),
    (0.7, -0.7),
    (-0.7, -0.7),
];
struct Layout {
    size: Point,
    blocked: Vec<Rect>,
    trails: Vec<Point>,
}
impl Layout {
    fn place(&mut self, p: Point, s: Point, prev: Option<usize>) -> Option<(Rect, Option<usize>)> {
        if self.size.x < s.x + 4. || self.size.y < s.y + 4. {
            return None;
        }
        let candidate = |x: f64, y: f64| Rect {
            x: x.clamp(2., self.size.x - 2. - s.x),
            y: y.clamp(2., self.size.y - 2. - s.y),
            w: s.x,
            h: s.y,
        };
        let free = |r: Rect| !self.blocked.iter().any(|b| b.overlaps(r));
        let mut best = None;
        let mut score = usize::MAX;
        for i in prev.into_iter().chain(0..DIRS.len()) {
            let (dx, dy) = DIRS[i];
            let r = candidate(
                p.x + dx * (24. + s.x / 2.) - s.x / 2.,
                p.y + dy * (24. + s.y / 2.) - s.y / 2.,
            );
            if !free(r) {
                continue;
            }
            let cost = self
                .trails
                .iter()
                .filter(|q| r.pad(3.).contains(**q))
                .count();
            if cost < score {
                best = Some((r, Some(i)));
                score = cost
            }
            if cost == 0 {
                break;
            }
        }
        if best.is_none() {
            // Try unoccupied positions along the nearest screen edges.
            let mut edges = [
                (p.x, 0),
                (self.size.x - p.x, 1),
                (p.y, 2),
                (self.size.y - p.y, 3),
            ];
            edges.sort_by(|a, b| a.0.total_cmp(&b.0));
            'sides: for (_, side) in edges {
                let mut distance = f64::INFINITY;
                for anchor in core::iter::once(p).chain(self.blocked.iter().flat_map(|r| {
                    [
                        Point {
                            x: r.x + r.w + s.x / 2.,
                            y: r.y + r.h + s.y / 2.,
                        },
                        Point {
                            x: r.x - s.x / 2.,
                            y: r.y - s.y / 2.,
                        },
                    ]
                })) {
                    let r = match side {
                        0 => candidate(2., anchor.y - s.y / 2.),
                        1 => candidate(self.size.x, anchor.y - s.y / 2.),
                        2 => candidate(anchor.x - s.x / 2., 2.),
                        _ => candidate(anchor.x - s.x / 2., self.size.y),
                    };
                    let d = (p.x - r.x - r.w / 2.).abs() + (p.y - r.y - r.h / 2.).abs();
                    if free(r) && d < distance {
                        best = Some((r, None));
                        distance = d;
                    }
                }
                if best.is_some() {
                    break 'sides;
                }
            }
        }
        if let Some((r, _)) = best {
            self.blocked.push(r.pad(6.))
        }
        best
    }
}

pub struct Fact {
    pub name: &'static str,
    pub value: String,
}
pub struct Place {
    pub name: String,
    pub at: Geo,
}
pub enum Node {
    Window {
        title: &'static str,
        status: String,
        children: Vec<Node>,
    },
    PlaceControl {
        choices: Vec<String>,
        active: usize,
    },
    FlightMap {
        frame: Frame,
        selected: Option<String>,
        children: Vec<Node>,
    },
    Loading {
        done: usize,
        total: usize,
    },
    FlightDetails {
        title: String,
        model: String,
        facts: Vec<Fact>,
    },
}
pub enum Event {
    Visible(bool),
    Resize(Point),
    Tap(Point),
    Dismiss,
    Choose(usize),
    Add(String),
    Progress(usize, usize),
}
struct Placement {
    size: Point,
    // None also caches a failed placement. Edge labels have no moving anchor.
    placed: Option<(Rect, Option<Point>)>,
}

pub struct App {
    view: View,
    pub tracker: Tracker,
    pub environment: Environment,
    pub watched: BTreeMap<String, String>,
    places: Vec<Place>,
    active: usize,
    selected: Option<String>,
    directions: BTreeMap<String, usize>,
    placements: BTreeMap<String, Placement>,
    record_width: Option<f64>,
    loading: Option<(usize, usize)>,
}
pub enum FeedError {
    Unavailable,
    Invalid,
}
pub type Batch = Result<Vec<Report>, FeedError>;
pub trait Feed {
    fn request(&self, url: String) -> Pin<Box<dyn Future<Output = Batch> + '_>>;
}

impl App {
    pub fn new(math: Math) -> Self {
        Self {
            view: View::new(HOME, Point { x: 1024., y: 768. }, math),
            tracker: Tracker::new(),
            environment: Environment::default(),
            watched: BTreeMap::new(),
            places: vec![Place {
                name: "Tulsa".into(),
                at: HOME,
            }],
            active: 0,
            selected: None,
            directions: BTreeMap::new(),
            placements: BTreeMap::new(),
            record_width: None,
            loading: Some((0, 0)),
        }
    }
    pub async fn poll(&mut self, feed: &dyn Feed, now: Time) {
        let Geo { lat, lon } = self.view.home;
        let url = format!("https://opendata.adsb.fi/api/v3/lat/{lat:.5}/lon/{lon:.5}/dist/100.0");
        let mut batch = feed.request(url).await;
        if batch.is_err() {
            batch = feed
                .request(format!(
                    "https://api.adsb.lol/v2/point/{lat:.5}/{lon:.5}/100.0"
                ))
                .await;
        }
        self.receive(batch, now);
    }
    pub fn receive(&mut self, batch: Batch, now: Time) {
        let t = &mut self.tracker;
        let interval = if t.visible { 12000 } else { 60000 };
        t.failed = batch.is_err();
        if let Ok(rows) = batch {
            t.backoff = interval;
            t.ingest(rows, self.view, &self.environment, now, interval);
            self.directions.retain(|id, _| t.tracks.contains_key(id));
        } else {
            t.backoff = (t.backoff.max(interval) * 2).min(HOLD)
        }
        t.next_poll = now + t.backoff;
        t.version += 1;
        self.placements.clear();
    }
    pub fn dispatch(&mut self, e: Event, frame: &Frame) {
        match e {
            Event::Visible(on) => {
                if on && !self.tracker.visible {
                    self.tracker.next_poll = 0
                }
                self.tracker.visible = on
            }
            Event::Resize(s) => {
                if s.x >= 1. && s.y >= 1. {
                    self.view.size = s;
                    self.placements.clear();
                    for t in self.tracker.tracks.values_mut() {
                        t.exit = None;
                        t.seen = false
                    }
                }
            }
            Event::Dismiss => self.selected = None,
            Event::Tap(pt) => {
                let id = frame
                    .cards
                    .iter()
                    .find(|c| c.bounds.contains(pt))
                    .map(|c| &c.id)
                    .or_else(|| {
                        frame
                            .markers
                            .iter()
                            .filter(|m| !m.exiting)
                            .map(|m| {
                                let dx = m.point.x - pt.x;
                                let dy = m.point.y - pt.y;
                                (&m.id, dx * dx + dy * dy)
                            })
                            .filter(|(_, d)| *d < TAP_RADIUS * TAP_RADIUS)
                            .min_by(|a, b| a.1.total_cmp(&b.1))
                            .map(|(id, _)| id)
                    });
                self.selected = id.filter(|id| Some(*id) != self.selected.as_ref()).cloned();
            }
            Event::Add(text) => {
                if let Some(at) = Geo::parse(&text) {
                    self.places.push(Place {
                        at,
                        name: format!("{:.4}, {:.4}", at.lat, at.lon),
                    });
                    self.dispatch(Event::Choose(self.places.len() - 1), frame);
                }
            }
            Event::Choose(i) => {
                if let Some(place) = self.places.get(i) {
                    self.active = i;
                    self.view = View::new(place.at, self.view.size, self.view.math);
                    self.selected = None;
                    self.tracker.tracks.clear();
                    self.directions.clear();
                    self.placements.clear();
                    self.environment.weather = None;
                    if self
                        .tracker
                        .record
                        .as_ref()
                        .is_some_and(|r| r.home.distance(place.at, self.view.math) > 25.)
                    {
                        self.tracker.record = None
                    }
                    self.tracker.next_poll = 0;
                    self.loading = Some((0, 0));
                }
            }
            Event::Progress(done, total) => {
                self.loading = (total == 0 || done < total).then_some((done, total))
            }
        }
    }
    fn card(&self, p: &Plane, now: Time, record: bool) -> Card {
        let r = &p.report;
        let watched = self.watched.get(&r.callsign.to_ascii_uppercase());
        let agl = self
            .environment
            .agl(p, self.view, now)
            .filter(|&h| !record && h < 5000.);
        let altitude = match agl {
            Some(h) if h < 100. => Some("<100 ft".into()),
            Some(h) => Some(format!("{} ft", ((h + 25.) / 50.) as i32 * 50)),
            None => r.pressure_ft.map(alt_short),
        };
        Card {
            ident: watched.cloned().unwrap_or_else(|| p.ident().into()),
            watched: watched.is_some(),
            aircraft: p.type_name(),
            altitude,
            speed: r.speed.filter(|s| *s >= 1.),
            wind: p.wind(self.view.math),
        }
    }
    fn facts(&self, p: &Plane, now: Time) -> Vec<Fact> {
        let r = &p.report;
        let mut facts = vec![];
        let mut push = |name, value: String| {
            if !value.is_empty() {
                facts.push(Fact { name, value })
            }
        };
        push("Kind", format!("{:?}", p.kind()));
        push("Registration", r.registration.clone());
        push("Callsign", r.callsign.clone());
        push("ICAO hex", r.hex.to_ascii_uppercase());
        if let Some(h) = r.pressure_ft {
            push("Altitude", format!("{h} ft (pressure)"))
        }
        if let Some(h) = r.geometric_ft {
            push("GNSS altitude", format!("{h} ft (ellipsoid)"))
        }
        if let Some(h) = self.environment.msl(p, self.view, now) {
            push("Above sea level", format!("{h:.0} ft"))
        }
        if let Some(h) = self.environment.agl(p, self.view, now) {
            push("Above ground", format!("{h:.0} ft"))
        }
        if let Some(gs) = r.speed {
            push("Ground speed", format!("{gs:.0} kt"))
        }
        if let Some(deg) = r.heading {
            push("Track", format!("{deg:.0}°"))
        }
        if let Some(rate) = r.vertical_rate {
            push("Vertical rate", format!("{rate:+} ft/min"))
        }
        if let Some((from, kt)) = r.wind {
            push("Wind", format!("{from:.0}° at {kt:.0} kt"))
        }
        push("Squawk", r.squawk.clone());
        push(
            "From home",
            format!("{:.1} nm", p.at.distance(self.view.home, self.view.math)),
        );
        push(
            "Last heard",
            format!("{} s ago", (now - p.fix).max(0) / 1000),
        );
        facts
    }
    pub fn frame(&mut self, now: Time) -> Frame {
        let v = self.view;
        let size = v.size;
        let mut layout = Layout {
            size,
            blocked: vec![],
            trails: vec![],
        };
        let record = self.tracker.record.as_ref().map(|r| {
            let card = self.card(&r.plane, now, true);
            let s = card.size();
            let bounds = Rect {
                x: size.x - s.x - 36.,
                y: 6.,
                w: s.x + 30.,
                h: s.y + 10.5,
            };
            layout.blocked.push(bounds.pad(6.));
            Label {
                id: r.plane.report.hex.clone(),
                card,
                bounds,
                alpha: 1.,
            }
        });
        let mut markers = vec![];
        for (id, t) in &mut self.tracker.tracks {
            let pred = t.current(now, v.math);
            let point = v.project(pred.at);
            let Point { x, y } = point;
            let inside = (0.0..=size.x).contains(&x) && (0.0..=size.y).contains(&y);
            if inside {
                t.exit = None;
                t.seen = true
            } else if t.seen {
                t.exit.get_or_insert(now);
            } else {
                continue;
            }
            let opacity = if let Some(start) = t.exit {
                0.55 * (1. - (now - start) as f64 / 6000.)
            } else if now - t.plane.fix > 60000 {
                0.45
            } else {
                1.
            };
            if opacity <= 0. {
                continue;
            }
            let trail: Vec<_> = self
                .tracker
                .history
                .get(id)
                .into_iter()
                .flatten()
                .map(|s| v.project(s.at))
                .collect();
            layout.trails.extend(trail.iter().step_by(2).copied());
            layout.blocked.push(Rect {
                x: x - 18.,
                y: y - 18.,
                w: 36.,
                h: 36.,
            });
            markers.push(Marker {
                id: id.clone(),
                point,
                kind: t.plane.kind(),
                heading: pred.heading,
                color: speed_color(pred.speed),
                opacity,
                trail,
                exiting: t.exit.is_some(),
            });
        }
        markers.sort_by(|a, b| a.point.y.total_cmp(&b.point.y));
        let texts: Vec<_> = markers.iter().map(|m| {
            let card = self.card(&self.tracker.tracks[&m.id].plane, now, false);
            let dims = card.size();
            (card, dims)
        }).collect();
        let record_width = record.as_ref().map(|r| r.bounds.w);
        // Match Planes: solve once per poll, then translate from the original
        // anchor. Re-solve if the visible set or card dimensions change.
        if self.record_width != record_width || self.placements.len() != markers.len()
            || markers.iter().zip(&texts).any(|(m, (_, dims))| {
                self.placements.get(&m.id).is_none_or(|p| {
                    p.size.x != dims.x || p.size.y != dims.y
                })
            })
        {
            self.record_width = record_width;
            self.placements.clear();
            for (m, (_, dims)) in markers.iter().zip(&texts) {
                let placed = layout.place(m.point, *dims, self.directions.get(&m.id).copied())
                    .map(|(bounds, dir)| {
                        if let Some(i) = dir {
                            self.directions.insert(m.id.clone(), i);
                        }
                        (bounds, dir.map(|_| m.point))
                    });
                self.placements.insert(m.id.clone(), Placement { size: *dims, placed });
            }
        }
        let mut cards = vec![];
        for (m, (card, _)) in markers.iter().zip(texts) {
            if let Some((mut bounds, anchor)) = self.placements[&m.id].placed {
                if let Some(p) = anchor {
                    bounds.x = (bounds.x + (m.point.x - p.x)).clamp(2., size.x - bounds.w - 2.);
                    bounds.y = (bounds.y + (m.point.y - p.y)).clamp(2., size.y - bounds.h - 2.);
                }
                cards.push(Label {
                    id: m.id.clone(),
                    bounds,
                    card,
                    alpha: m.opacity,
                });
            }
        }
        Frame {
            markers,
            cards,
            record,
            size,
        }
    }
}

// A tiny JSX dialect. Named fields are checked by Rust, including the child list.
macro_rules! jsx {
    (<Window $($prop:ident = {$value:expr})* > $({$child:expr})* </Window>) => {
        Node::Window { $($prop: $value,)* children: vec![$($child),*] }
    };
    (<FlightMap $($prop:ident = {$value:expr})* > {$children:expr} </FlightMap>) => {
        Node::FlightMap { $($prop: $value,)* children: $children }
    };
    (<$tag:ident $($prop:ident = {$value:expr})* />) => {
        Node::$tag { $($prop: $value),* }
    };
}

impl App {
    fn controls(&self) -> Node {
        jsx!(
            <PlaceControl
                choices={self.places.iter().map(|p| p.name.clone()).collect()}
                active={self.active}
            />
        )
    }

    fn flight_map(&self, frame: Frame, now: Time) -> Node {
        let mut children = vec![];
        if let Some((done, total)) = self.loading {
            children.push(jsx!(<Loading done={done} total={total} />));
        }
        if let Some(t) = self
            .selected
            .as_ref()
            .and_then(|k| self.tracker.tracks.get(k))
        {
            let p = &t.plane;
            children.push(jsx!(
                <FlightDetails
                    title={p.ident().into()}
                    model={p.type_name()}
                    facts={self.facts(p, now)}
                />
            ));
        }
        jsx!(
            <FlightMap frame={frame} selected={self.selected.clone()}>
                {children}
            </FlightMap>
        )
    }

    pub fn window(&mut self, now: Time) -> Node {
        let frame = self.frame(now);
        let suffix = if self.tracker.failed {
            " · retrying"
        } else {
            ""
        };
        let status = format!("{} aircraft{suffix}", frame.markers.len());
        jsx!(
            <Window title={"Planes"} status={status}>
                {self.controls()}
                {self.flight_map(frame, now)}
            </Window>
        )
    }
}
