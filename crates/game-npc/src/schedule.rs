//! Daily routines. Times are game minutes since midnight (0–1439).

use game_protocol::PoiKind;
use rand::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Home → work in the morning, back in the evening, sometimes via a shop.
    Commuter,
    /// Home → school → home, some go out in the afternoon.
    Student,
    /// Opens a shop mid-morning, closes late.
    Shopkeeper,
    /// Walks to the mosque for several of the daily prayers.
    Worshipper,
    /// Errands, visits and trips out through the day.
    Wanderer,
}

impl Role {
    pub fn code(self) -> u32 {
        match self {
            Role::Commuter => 0,
            Role::Student => 1,
            Role::Shopkeeper => 2,
            Role::Worshipper => 3,
            Role::Wanderer => 4,
        }
    }
}

/// Leave for `to` (a place index) at minute `depart`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Trip {
    pub depart: f32,
    pub to: usize,
}

/// Prayer times (approximate, fixed through the year): Fajr, Dhuhr, Asr,
/// Maghrib, Isha.
const PRAYERS: [f32; 5] = [300.0, 795.0, 990.0, 1080.0, 1185.0];

/// Places by kind, for picking destinations.
pub struct Places<'a> {
    pub of: &'a dyn Fn(PoiKind) -> &'a [usize],
    /// Place of this kind nearest to `from`.
    pub nearest: &'a dyn Fn(PoiKind, usize) -> Option<usize>,
}

fn pick(rng: &mut impl Rng, list: &[usize]) -> Option<usize> {
    (!list.is_empty()).then(|| list[rng.gen_range(0..list.len())])
}

/// A day's trips for someone living at `home`, sorted by departure.
pub fn plan_day(role: Role, home: usize, places: &Places, rng: &mut impl Rng) -> Vec<Trip> {
    let mut t: Vec<Trip> = Vec::new();
    let mut go = |depart: f32, to: Option<usize>| {
        if let Some(to) = to {
            t.push(Trip { depart, to });
        }
    };
    let any_of = |rng: &mut dyn rand::RngCore, kinds: &[PoiKind]| {
        let all: Vec<usize> = kinds.iter().flat_map(|k| (places.of)(*k).iter().copied()).collect();
        (!all.is_empty()).then(|| all[rng.gen_range(0..all.len())])
    };
    match role {
        Role::Commuter => {
            let work = if rng.gen_bool(0.15) {
                pick(rng, (places.of)(PoiKind::Transit))
            } else {
                any_of(rng, &[PoiKind::Work, PoiKind::Shop, PoiKind::Hospital, PoiKind::School])
            };
            let leave = rng.gen_range(450.0..570.0);
            let back = rng.gen_range(1020.0..1170.0);
            go(leave, work);
            if rng.gen_bool(0.3) {
                go(back, pick(rng, (places.of)(PoiKind::Shop)));
                go(back + rng.gen_range(20.0..45.0), Some(home));
            } else {
                go(back, Some(home));
            }
        }
        Role::Student => {
            let school = (places.nearest)(PoiKind::School, home).or_else(|| pick(rng, (places.of)(PoiKind::School)));
            go(rng.gen_range(400.0..470.0), school);
            let out = rng.gen_range(780.0..900.0);
            go(out, Some(home));
            if rng.gen_bool(0.4) {
                let later = out + rng.gen_range(90.0..180.0);
                go(later, any_of(rng, &[PoiKind::Shop, PoiKind::Home]));
                go(later + rng.gen_range(30.0..90.0), Some(home));
            }
        }
        Role::Shopkeeper => {
            let shop = (places.nearest)(PoiKind::Shop, home).or_else(|| pick(rng, (places.of)(PoiKind::Work)));
            go(rng.gen_range(510.0..600.0), shop);
            go(rng.gen_range(1260.0..1350.0), Some(home));
        }
        Role::Worshipper => {
            let mosque = (places.nearest)(PoiKind::Worship, home);
            for (i, p) in PRAYERS.iter().enumerate() {
                // Maghrib always; the others with some probability.
                if i == 3 || rng.gen_bool(0.5) {
                    let leave = p - rng.gen_range(8.0..20.0);
                    go(leave, mosque);
                    go(p + rng.gen_range(15.0..30.0), Some(home));
                }
            }
        }
        Role::Wanderer => {
            let mut at = rng.gen_range(540.0..660.0);
            for _ in 0..rng.gen_range(2..=4) {
                if at > 1260.0 {
                    break;
                }
                let kind = match rng.gen_range(0..100) {
                    0..=39 => &[PoiKind::Shop][..],
                    40..=59 => &[PoiKind::Transit][..],
                    60..=84 => &[PoiKind::Home][..],
                    _ => &[PoiKind::Worship, PoiKind::Hospital][..],
                };
                go(at, any_of(rng, kind));
                at += rng.gen_range(20.0..60.0);
                go(at, Some(home));
                at += rng.gen_range(60.0..180.0);
            }
        }
    }
    t.sort_by(|a, b| a.depart.total_cmp(&b.depart));
    // Drop trips to where the person already is.
    let mut at = home;
    t.retain(|trip| {
        let keep = trip.to != at;
        at = trip.to;
        keep
    });
    t
}
