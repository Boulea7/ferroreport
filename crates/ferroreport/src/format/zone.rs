//! The report's time zone (`REPORT_TIME_ZONE`): the offset and the names `z`, `zzzz`, `Z` and
//! `X` write, and the wall time of an instant (`new Date()`, milliseconds since 1970).
//!
//! A date in ferroreport is a date and time on the report's clock, as a JasperReports report
//! filled on a machine set to its time zone sees the dates of its rows. UTC, the default, is the
//! clock every report had before time zones: nothing about it changes.

use super::locale::Locale;
use super::zone_names as names;
use chrono::{Datelike, Duration, NaiveDateTime, Timelike};
use jiff::tz::AmbiguousOffset;
use std::cell::Cell;
use std::sync::Mutex;

/// A time zone as `java.util.TimeZone.getTimeZone` reads an ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeZone(Kind);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// `UTC`: what ferroreport has always written.
    Utc,
    /// A zone of the tz database (`America/Santo_Domingo`), with the index of the ID Java names
    /// it by in its table of names.
    Named { rules: Rules, names: Option<u16> },
    /// A fixed offset in seconds: Java's custom IDs (`GMT-04:00`) and `EST`, `MST`, `HST`. `names`
    /// as in `Named`; a custom ID has none.
    Fixed { seconds: i32, names: Option<u16> },
}

/// The rules of a tz database zone, from the database built into ferroreport (jiff's copy), so
/// that every machine and wasm write the same. Each zone is loaded once and kept.
#[derive(Clone, Copy)]
struct Rules(&'static jiff::tz::TimeZone);

impl Rules {
    /// The zone named exactly `id` (Java's IDs are case-sensitive).
    fn get(id: &str) -> Option<Rules> {
        static LOADED: Mutex<Vec<&'static jiff::tz::TimeZone>> = Mutex::new(Vec::new());
        let mut loaded = LOADED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(zone) = loaded.iter().find(|zone| zone.iana_name() == Some(id)) {
            return Some(Rules(zone));
        }
        let zone = jiff::tz::db().get(id).ok().filter(|zone| zone.iana_name() == Some(id))?;
        let zone: &'static jiff::tz::TimeZone = Box::leak(Box::new(zone));
        loaded.push(zone);
        Some(Rules(zone))
    }

    fn name(self) -> &'static str {
        self.0.iana_name().unwrap_or("")
    }

    /// The offset in seconds at the instant `utc`, and whether the database calls it daylight
    /// saving time.
    fn at(self, utc: NaiveDateTime) -> (i32, bool) {
        match jiff::Timestamp::from_second(utc.and_utc().timestamp()) {
            Ok(ts) => {
                let info = self.0.to_offset_info(ts);
                (info.offset().seconds(), info.dst().is_dst())
            }
            Err(_) => (0, false),
        }
    }
}

impl PartialEq for Rules {
    fn eq(&self, other: &Rules) -> bool {
        std::ptr::eq(self.0, other.0)
    }
}

impl Eq for Rules {}

impl std::fmt::Debug for Rules {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.name())
    }
}

/// The report property that names the time zone a report fills in when it is given no
/// `REPORT_TIME_ZONE` (JasperReports' `JRFiller.PROPERTY_DEFAULT_TIMEZONE`), read from the
/// template or from a `jasperreports.properties` among the resources. It wins over the zone of
/// [`crate::Renderer::time_zone`] (`--time-zone`), which stands for the machine's.
///
/// Since [`crate::model::Report`] has no place for it in 1.x, a parsed report keeps it as the
/// default of a hidden parameter of this name. Tools that list a report's parameters leave it
/// out, as they leave out [`crate::text::HYPHENATE`] and [`crate::text::PARAGRAPHS`].
pub const DEFAULT_TIME_ZONE: &str = "net.sf.jasperreports.default.timezone";

/// The time zone `report`'s template names ([`DEFAULT_TIME_ZONE`]), if it names one.
pub(crate) fn report_default(report: &crate::model::Report) -> Option<&str> {
    let p = report.parameters.iter().find(|p| p.name == DEFAULT_TIME_ZONE)?;
    match &p.default {
        Some(crate::expr::Expr::Lit(crate::value::Value::Str(id))) => Some(id),
        _ => None,
    }
}

thread_local! {
    static CURRENT: Cell<TimeZone> = const { Cell::new(TimeZone::UTC) };
}

/// The time zone of the report being filled on this thread (UTC outside a fill).
pub fn current() -> TimeZone {
    CURRENT.with(Cell::get)
}

/// Makes `zone` the report's time zone until the guard is dropped.
pub(crate) fn enter(zone: TimeZone) -> ZoneGuard {
    ZoneGuard(CURRENT.with(|c| c.replace(zone)))
}

/// Puts the time zone back as it was when dropped.
pub(crate) struct ZoneGuard(TimeZone);

impl Drop for ZoneGuard {
    fn drop(&mut self) {
        CURRENT.with(|c| c.set(self.0));
    }
}

impl TimeZone {
    /// UTC, the default.
    pub const UTC: TimeZone = TimeZone(Kind::Utc);

    /// Reads a time zone ID as `TimeZone.getTimeZone` does: a tz database name
    /// (`America/Santo_Domingo`, `Europe/Madrid`, `UTC`), one of Java's three-letter IDs (`PST`,
    /// `EST`) or a custom offset (`GMT-04:00`, `GMT+5:30`, `GMT+0530`). `None` for any other text,
    /// which Java would take as GMT without a word.
    pub fn parse(id: &str) -> Option<TimeZone> {
        if id == "UTC" {
            return Some(TimeZone::UTC);
        }
        let index = names::ZONES.binary_search(&id).ok().map(|i| i as u16);
        match names::ALIASES.iter().find(|(alias, _)| *alias == id) {
            // `EST`, `MST` and `HST` are fixed offsets (`-05:00`), the others zones.
            Some((_, rules)) => match custom_offset(rules) {
                Some(seconds) => return Some(TimeZone(Kind::Fixed { seconds, names: index })),
                None => return Rules::get(rules).map(|rules| TimeZone(Kind::Named { rules, names: index })),
            },
            None => {
                if let Some(rules) = Rules::get(id) {
                    return Some(TimeZone(Kind::Named { rules, names: index }));
                }
            }
        }
        custom_offset(id.strip_prefix("GMT")?).map(|seconds| TimeZone(Kind::Fixed { seconds, names: None }))
    }

    /// Java's getID preserves aliases and normalizes custom offsets, including the sign of zero.
    pub(crate) fn normalized_id(id: &str) -> Option<String> {
        let id = id.trim();
        Some(match Self::parse(id)?.0 {
            Kind::Fixed { seconds, names: None } => gmt_offset(seconds / 60, id.starts_with("GMT-")),
            // `GMT+0`/`GMT-0` resolve to named zones (jiff bundles them), so they skip the
            // `Fixed` normalization above. Java 21 normalizes them to `GMT+00:00`/`GMT-00:00`.
            Kind::Named { names: None, .. } if id == "GMT+0" || id == "GMT-0" => gmt_offset(0, id.starts_with("GMT-")),
            _ => id.to_string(),
        })
    }

    /// Like [`TimeZone::parse`], for the value of `REPORT_TIME_ZONE` or the report's
    /// `net.sf.jasperreports.default.timezone`, with the error a report gets for an ID it cannot
    /// read.
    pub(crate) fn from_param(id: &str) -> crate::Result<TimeZone> {
        TimeZone::parse(id.trim()).ok_or_else(|| {
            crate::Error::Data(format!(
                "unknown time zone `{id}` in REPORT_TIME_ZONE: expected a tz database name such as \
                 `America/Santo_Domingo`, or an offset such as `GMT-04:00`"
            ))
        })
    }

    /// The date and time on this zone's clock at the instant `utc`.
    pub fn local(self, utc: NaiveDateTime) -> NaiveDateTime {
        match self.0 {
            Kind::Utc => utc,
            Kind::Named { rules, .. } => utc + Duration::seconds(rules.at(utc).0 as i64),
            Kind::Fixed { seconds, .. } => utc + Duration::seconds(seconds as i64),
        }
    }

    /// The instant (in UTC) of a date and time on this zone's clock, as
    /// `java.util.GregorianCalendar` reads one: a time the clock repeats when it goes back is
    /// read as the later one (standard time), a time it skips as if the clock had not moved yet
    /// (`02:30` the day clocks go forward at 2:00 is `03:30` daylight time).
    pub fn utc(self, local: NaiveDateTime) -> NaiveDateTime {
        match self.0 {
            Kind::Utc => local,
            Kind::Named { rules, .. } => {
                let civil = jiff::civil::DateTime::new(
                    local.year().try_into().unwrap_or(i16::MAX),
                    local.month() as i8,
                    local.day() as i8,
                    local.hour() as i8,
                    local.minute() as i8,
                    local.second() as i8,
                    0,
                );
                let seconds = match civil.map(|civil| rules.0.to_ambiguous_timestamp(civil).offset()) {
                    Ok(AmbiguousOffset::Unambiguous { offset }) => offset.seconds(),
                    // The clock skips it: read with the offset from before it moved.
                    Ok(AmbiguousOffset::Gap { before, .. }) => before.seconds(),
                    // The clock repeats it: the later instant, the smaller offset.
                    Ok(AmbiguousOffset::Fold { before, after }) => before.seconds().min(after.seconds()),
                    Err(_) => 0,
                };
                local - Duration::seconds(seconds as i64)
            }
            Kind::Fixed { seconds, .. } => local - Duration::seconds(seconds as i64),
        }
    }

    /// The date and time `local` stands for: itself, unless the clock skips it, when it is the
    /// time Java writes for it (an hour later, or the length of the skip).
    pub(crate) fn normalize(self, local: NaiveDateTime) -> NaiveDateTime {
        match self.0 {
            Kind::Named { .. } => self.local(self.utc(local)),
            _ => local,
        }
    }

    /// The offset from UTC in seconds at a date and time on this zone's clock, and whether it
    /// is daylight saving time then.
    pub(crate) fn offset_at(self, local: NaiveDateTime) -> (i32, bool) {
        match self.0 {
            Kind::Utc => (0, false),
            Kind::Named { rules, .. } => {
                let utc = self.utc(local);
                let (offset, dst) = rules.at(utc);
                // Daylight time is the one ahead of the zone's other time of the year. A zone
                // whose standard time is its summer time, winter being "daylight" time an hour
                // back (Europe/Dublin in the tz database), is told as Java's data tells it:
                // summer is daylight time.
                let others = (1..12).map(|month| rules.at(utc + Duration::days(30 * month)));
                let daylight = if dst {
                    others.filter(|&(_, dst)| !dst).all(|(other, _)| offset > other)
                } else {
                    others.filter(|&(_, dst)| dst).any(|(other, _)| other < offset)
                };
                (offset, daylight)
            }
            Kind::Fixed { seconds, .. } => (seconds, false),
        }
    }

    /// The name SimpleDateFormat writes for `z` (`long` false) or `zzzz` (`long` true) at
    /// `local`, in `locale`'s language.
    pub(crate) fn name(self, local: NaiveDateTime, long: bool, locale: &Locale) -> String {
        let (seconds, daylight) = self.offset_at(local);
        let index = match self.0 {
            Kind::Utc => return (if long { locale.utc_long_name() } else { "UTC" }).to_string(),
            Kind::Named { names, .. } | Kind::Fixed { names, .. } => names,
        };
        match index {
            Some(zone) => names::text(lookup(locale.tag, zone, daylight as usize * 2 + long as usize)).to_string(),
            // A custom ID, or a zone Java does not know: Java writes the offset.
            None => {
                let minutes = seconds / 60;
                gmt_offset(minutes, minutes < 0)
            }
        }
    }
}

fn gmt_offset(minutes: i32, negative: bool) -> String {
    let minutes = minutes.abs();
    let sign = if negative { '-' } else { '+' };
    format!("GMT{sign}{:02}:{:02}", minutes / 60, minutes % 60)
}

/// The text of name `slot` (standard short, standard long, daylight short, daylight long) of
/// zone `zone` in the table of the locale with data tag `tag`.
fn lookup(tag: &str, zone: u16, slot: usize) -> u16 {
    let mut table = names::table(tag);
    loop {
        if let Some((_, base)) = names::BASES.iter().find(|(name, _)| *name == table) {
            return base[zone as usize][slot];
        }
        let Some((_, parent, diffs)) = names::OVERRIDES.iter().find(|(name, _, _)| *name == table) else {
            return names::BASES[0].1[zone as usize][slot];
        };
        if let Ok(i) = diffs.binary_search_by_key(&(zone, slot as u8), |&(z, s, _)| (z, s)) {
            return diffs[i].2;
        }
        table = parent;
    }
}

/// The seconds of an offset written after `GMT` in a custom ID (`+5`, `-04:00`, `+0530`), or
/// as Java writes a fixed zone's rules (`-05:00`).
fn custom_offset(text: &str) -> Option<i32> {
    let (sign, rest) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    if !rest.bytes().all(|b| b.is_ascii_digit() || b == b':') {
        return None;
    }
    let (hours, minutes) = match rest.split_once(':') {
        Some((h, m)) if (1..=2).contains(&h.len()) && m.len() == 2 => (h, m),
        None if (1..=2).contains(&rest.len()) => (rest, "0"),
        None if rest.len() == 4 => rest.split_at(2),
        _ => return None,
    };
    let (hours, minutes): (i32, i32) = (hours.parse().ok()?, minutes.parse().ok()?);
    (hours <= 23 && minutes <= 59).then_some(sign * (hours * 3600 + minutes * 60))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kind(id: &str) -> Option<Kind> {
        TimeZone::parse(id).map(|zone| zone.0)
    }

    #[test]
    fn reads_ids_as_java_does() {
        assert_eq!(TimeZone::parse("UTC"), Some(TimeZone::UTC));
        assert!(matches!(kind("America/Santo_Domingo"), Some(Kind::Named { names: Some(_), .. })));
        assert!(matches!(kind("PST"), Some(Kind::Named { rules, .. }) if rules.name() == "America/Los_Angeles"));
        assert!(matches!(kind("EST"), Some(Kind::Fixed { seconds: -18000, names: Some(_) })));
        assert_eq!(kind("GMT-04:00"), Some(Kind::Fixed { seconds: -14400, names: None }));
        assert_eq!(kind("GMT+5:30"), Some(Kind::Fixed { seconds: 19800, names: None }));
        assert_eq!(kind("GMT+0545"), Some(Kind::Fixed { seconds: 20700, names: None }));
        assert_eq!(kind("GMT+3"), Some(Kind::Fixed { seconds: 10800, names: None }));
        for bad in ["", "america/santo_domingo", "Mars/Olympus", "GMT+24", "GMT+5:3", "+05:00", "-05:00", "SystemV/AST4"] {
            assert_eq!(TimeZone::parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_zone_java_knows_has_rules() {
        for id in names::ZONES {
            assert!(TimeZone::parse(id).is_some(), "{id}");
        }
    }
}
