//! Calendar and duration lexical spaces. Keep timezone absence distinct from UTC.
use super::{Cast, SchemaValue};
use crate::atomic::CastError::{FODT0001, FODT0002, FORG0001, XPTY0004};
mod ietf;
mod operations;
use chrono::{Datelike, NaiveDate};
pub(crate) use operations::{
    Calendar, TemporalArg, TemporalContext, add_months, arithmetic, compare, component,
    month_total, zone_name,
};

const ZONE_SUFFIX_LEN: usize = 6;
const MAX_TIMEZONE_HOURS: u32 = 14;
const MAX_MINUTE_OR_SECOND: u32 = 59;
const MIN_YEAR_DIGITS: usize = 4;
const GREGORIAN_EPOCH_YEAR: i32 = 2000;
const GREGORIAN_CYCLE_YEARS: i32 = 400;
const HOURS_PER_DAY_U32: u32 = 24;
const DURATION_PART_COUNT: usize = 6;
const DURATION_HOUR_IDX: usize = 3;
const DURATION_MINUTE_IDX: usize = 4;
const DURATION_SECOND_IDX: usize = 5;
const MONTHS_PER_YEAR_U64: u64 = 12;
const HOURS_PER_DAY_U64: u64 = 24;
const MINUTES_PER_HOUR_U64: u64 = 60;
const SECONDS_PER_MINUTE_U64: u64 = 60;
const SECONDS_PER_HOUR_U64: u64 = 3600;
const SECONDS_PER_DAY_U64: u64 = 86_400;

fn digits(s: &str) -> Cast<u32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FORG0001);
    }
    s.parse().map_err(|_| FORG0001)
}
fn pair(s: &str) -> Cast<u32> {
    if s.len() != 2 {
        return Err(FORG0001);
    }
    digits(s)
}
pub(crate) fn has_timezone(value: &SchemaValue) -> bool {
    matches!(
        value.name.as_str(),
        "dateTime"
            | "dateTimeStamp"
            | "date"
            | "time"
            | "gYear"
            | "gMonth"
            | "gDay"
            | "gYearMonth"
            | "gMonthDay"
    ) && zone(&value.lexical).is_ok_and(|(_, z)| !z.is_empty())
}

fn zone(s: &str) -> Cast<(&str, &str)> {
    if let Some(v) = s.strip_suffix('Z') {
        return Ok((v, "Z"));
    }
    if s.len() >= ZONE_SUFFIX_LEN {
        let (body, z) = s.split_at(s.len() - ZONE_SUFFIX_LEN);
        if z.starts_with(['+', '-']) && z.as_bytes()[3] == b':' {
            let h = pair(&z[1..3])?;
            let m = pair(&z[4..])?;
            if h > MAX_TIMEZONE_HOURS
                || m > MAX_MINUTE_OR_SECOND
                || h == MAX_TIMEZONE_HOURS && m != 0
            {
                return Err(FORG0001);
            }
            return Ok((body, if h == 0 && m == 0 { "Z" } else { z }));
        }
    }
    Ok((s, ""))
}
fn year(s: &str) -> Cast<i32> {
    let raw = s.strip_prefix('-').unwrap_or(s);
    if raw.len() < MIN_YEAR_DIGITS
        || raw.len() > MIN_YEAR_DIGITS && raw.starts_with('0')
        || s == "-0000"
    {
        return Err(FORG0001);
    }
    if !raw.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FORG0001);
    }
    s.parse().map_err(|_| FODT0001)
}
fn date(s: &str) -> Cast<NaiveDate> {
    let (year, day) = gregorian(s)?;
    if day.year() != year {
        return Err(FODT0001);
    }
    Ok(day)
}
// Weekdays and leap days repeat every 400 years. Keep the original year
// for rendering, and reject out-of-range years for chrono arithmetic.
fn gregorian(s: &str) -> Cast<(i32, NaiveDate)> {
    let (ym, d) = s.rsplit_once('-').ok_or(FORG0001)?;
    let (y, m) = ym.rsplit_once('-').ok_or(FORG0001)?;
    let (m, d) = (pair(m)?, pair(d)?);
    let y = year(y)?;
    let cycle = if (NaiveDate::MIN.year()..=NaiveDate::MAX.year()).contains(&y) {
        y
    } else {
        GREGORIAN_EPOCH_YEAR + y.rem_euclid(GREGORIAN_CYCLE_YEARS)
    };
    Ok((y, NaiveDate::from_ymd_opt(cycle, m, d).ok_or(FORG0001)?))
}
fn fraction(s: &str) -> Cast<(&str, &str)> {
    if let Some((whole, frac)) = s.split_once('.') {
        if frac.is_empty() || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return Err(FORG0001);
        }
        Ok((whole, frac.trim_end_matches('0')))
    } else {
        Ok((s, ""))
    }
}
fn time(s: &str) -> Cast<(String, bool)> {
    let (hm, seconds) = s.rsplit_once(':').ok_or(FORG0001)?;
    let (hours, minutes) = hm.split_once(':').ok_or(FORG0001)?;
    let (whole, frac) = fraction(seconds)?;
    let (h, m, sec) = (pair(hours)?, pair(minutes)?, pair(whole)?);
    if h > HOURS_PER_DAY_U32
        || m > MAX_MINUTE_OR_SECOND
        || sec > MAX_MINUTE_OR_SECOND
        || h == HOURS_PER_DAY_U32 && (m != 0 || sec != 0 || !frac.is_empty())
    {
        return Err(FORG0001);
    }
    let mut t = format!("{:02}:{m:02}:{sec:02}", h % HOURS_PER_DAY_U32);
    if !frac.is_empty() {
        t.push('.');
        t.push_str(frac)
    }
    Ok((t, h == HOURS_PER_DAY_U32))
}
fn calendar(target: &str, s: &str) -> Cast<String> {
    match target {
        "date" => {
            gregorian(s)?;
        }
        "time" => return Ok(time(s)?.0),
        "dateTime" | "dateTimeStamp" => {
            let (day, clock) = s.split_once('T').ok_or(FORG0001)?;
            let d = date(day)?;
            let (t, next) = time(clock)?;
            if next {
                let d = d.succ_opt().ok_or(FORG0001)?;
                return Ok(format!("{}T{t}", d.to_string().trim_start_matches('+')));
            }
            return Ok(format!("{day}T{t}"));
        }
        "gYear" => {
            year(s)?;
        }
        "gYearMonth" => {
            date(&format!("{s}-01"))?;
        }
        "gMonthDay" => {
            date(&format!("2000-{}", s.strip_prefix("--").ok_or(FORG0001)?))?;
        }
        "gMonth" => {
            date(&format!(
                "2000-{}-01",
                s.strip_prefix("--").ok_or(FORG0001)?
            ))?;
        }
        "gDay" => {
            date(&format!(
                "2000-01-{}",
                s.strip_prefix("---").ok_or(FORG0001)?
            ))?;
        }
        _ => return Err(XPTY0004),
    }
    Ok(s.into())
}
// Keep duration values representable in the signed month accumulator.
fn check_months(negative: bool, months: u64) -> Cast<()> {
    if months > i64::MAX as u64 + u64::from(negative) {
        return Err(FODT0002);
    }
    Ok(())
}

fn components<'a>(target: &str, source: &str, s: &'a str) -> Cast<(bool, u64, u64, &'a str)> {
    let negative = s.starts_with('-');
    let mut rest = s
        .strip_prefix('-')
        .unwrap_or(s)
        .strip_prefix('P')
        .ok_or(FORG0001)?;
    let mut parts = [0u64; DURATION_PART_COUNT];
    let mut frac = "";
    let mut found = false;
    let mut clock = false;
    let mut idx = 0;
    while !rest.is_empty() {
        if rest.starts_with('T') && !clock {
            clock = true;
            rest = &rest[1..];
            idx = DURATION_HOUR_IDX;
            if rest.is_empty() {
                return Err(FORG0001);
            }
        }
        let end = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .ok_or(FORG0001)?;
        let mut number = &rest[..end];
        let unit = rest.as_bytes()[end];
        rest = &rest[end + 1..];
        let i = match (clock, unit) {
            (false, b'Y') => 0,
            (false, b'M') => 1,
            (false, b'D') => 2,
            (true, b'H') => DURATION_HOUR_IDX,
            (true, b'M') => DURATION_MINUTE_IDX,
            (true, b'S') => DURATION_SECOND_IDX,
            _ => return Err(FORG0001),
        };
        if i < idx
            || source == "dayTimeDuration" && i < 2
            || source == "yearMonthDuration" && i >= 2
        {
            return Err(FORG0001);
        }
        if i == DURATION_SECOND_IDX {
            (number, frac) = fraction(number)?
        }
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) {
            return Err(FORG0001);
        }
        parts[i] = number.parse::<u64>().map_err(|_| FODT0002)?;
        idx = i + 1;
        found = true;
    }
    if !found {
        return Err(FORG0001);
    }
    let months = if target == "dayTimeDuration" {
        0
    } else {
        parts[0]
            .checked_mul(MONTHS_PER_YEAR_U64)
            .and_then(|y| y.checked_add(parts[1]))
            .ok_or(FODT0002)?
    };
    check_months(negative, months)?;
    let mut secs = parts[2];
    for (scale, component) in [
        (HOURS_PER_DAY_U64, parts[DURATION_HOUR_IDX]),
        (MINUTES_PER_HOUR_U64, parts[DURATION_MINUTE_IDX]),
        (SECONDS_PER_MINUTE_U64, parts[DURATION_SECOND_IDX]),
    ] {
        secs = secs
            .checked_mul(scale)
            .and_then(|n| n.checked_add(component))
            .ok_or(FODT0002)?;
    }
    if target == "yearMonthDuration" {
        secs = 0;
        frac = ""
    }
    Ok((negative, months, secs, frac))
}

fn duration(target: &str, source: &str, s: &str) -> Cast<String> {
    let (negative, months, secs, frac) = components(target, source, s)?;
    Ok(format_duration(target, negative, months, secs, frac))
}

fn format_duration(target: &str, negative: bool, months: u64, secs: u64, frac: &str) -> String {
    let mut out = String::from(
        if negative && (months != 0 || secs != 0 || !frac.is_empty()) {
            "-P"
        } else {
            "P"
        },
    );
    for (v, u) in [
        (months / MONTHS_PER_YEAR_U64, 'Y'),
        (months % MONTHS_PER_YEAR_U64, 'M'),
        (secs / SECONDS_PER_DAY_U64, 'D'),
    ] {
        if v != 0 {
            out.push_str(&format!("{v}{u}"))
        }
    }
    if !secs.is_multiple_of(SECONDS_PER_DAY_U64) || !frac.is_empty() {
        out.push('T');
        for (v, u) in [
            (secs / SECONDS_PER_HOUR_U64 % HOURS_PER_DAY_U64, 'H'),
            (secs / SECONDS_PER_MINUTE_U64 % MINUTES_PER_HOUR_U64, 'M'),
        ] {
            if v != 0 {
                out.push_str(&format!("{v}{u}"))
            }
        }
        if !frac.is_empty() {
            out.push_str(&format!("{}.{frac}S", secs % SECONDS_PER_MINUTE_U64))
        } else if !secs.is_multiple_of(SECONDS_PER_MINUTE_U64) {
            out.push_str(&format!("{}S", secs % SECONDS_PER_MINUTE_U64))
        }
    }
    if out == "P" {
        out.push_str(if target == "yearMonthDuration" {
            "0M"
        } else {
            "T0S"
        })
    }
    out
}

pub(super) fn cast(target: &str, source: &str, s: &str, lexical: bool) -> Cast<String> {
    if !s.is_ascii() {
        return Err(FORG0001);
    }
    let dur = |t: &str| matches!(t, "duration" | "yearMonthDuration" | "dayTimeDuration");
    if dur(target) {
        if !lexical && !dur(source) {
            return Err(XPTY0004);
        }
        return duration(target, if lexical { target } else { source }, s);
    }
    let (body, z) = zone(s)?;
    if target == "dateTimeStamp" && z.is_empty() {
        return Err(FORG0001);
    }
    let value = if lexical || target == source {
        calendar(target, body)?
    } else if matches!(source, "date" | "dateTime" | "dateTimeStamp") {
        let (day, t) = body.split_once('T').unwrap_or((body, "00:00:00"));
        let d = date(day)?;
        match target {
            "dateTime" | "dateTimeStamp" => format!("{day}T{t}"),
            "time" if source != "date" => t.into(),
            "date" => day.into(),
            "gYear" => day[..day.len() - 6].into(),
            "gYearMonth" => day[..day.len() - 3].into(),
            "gMonth" => format!("--{:02}", d.month()),
            "gDay" => format!("---{:02}", d.day()),
            "gMonthDay" => format!("--{:02}-{:02}", d.month(), d.day()),
            _ => return Err(XPTY0004),
        }
    } else {
        return Err(XPTY0004);
    };
    Ok(value + z)
}
