//! Date, time, and dateTime picture formatting (`fn:format-date*`, `fn:format-time`).
use super::number::{ASCII_ZERO, DECIMAL_BASE_I64, DECIMAL_RADIX, digits, integer_picture};
use super::{Atomic, BAD_DATE, OTHER, Result, TYPE, icu, schema, zero};
use crate::query::ErrorCode::FOFD1350;
const MAX_PICTURE_WIDTH: usize = 1_000_000;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3600;
const SECONDS_PER_HALF_DAY: i64 = 43_200;
const SECONDS_PER_DAY: i64 = 86_400;
const MILLIS_PER_SECOND: i64 = 1000;
const ISO_THURSDAY_INDEX: i64 = 4;
const DAYS_PER_WEEK: u32 = 7;
const HOURS_PER_HALF_DAY: i64 = 12;
const TWELVE_HOUR_OFFSET: i64 = 11;
const MILITARY_ZONE_LIMIT: i32 = 12;
const COMPACT_ZONE_DIGITS: usize = 3;
const ABBREV_WEEKDAY_LEN: usize = 3;
const ABBREV_WEEKDAY_MAX: usize = 5;
const MAX_TRUNCATED_YEAR_DIGITS: usize = 10;

fn width(s: &str) -> Result<Option<usize>> {
    if s == "*" {
        return Ok(None);
    }
    s.parse()
        .ok()
        .filter(|n| (1..=MAX_PICTURE_WIDTH).contains(n))
        .map(Some)
        .ok_or(BAD_DATE)
}
pub(super) fn calendar(kind: &str, value: &Atomic, p: &str, lang: &str, place: &str) -> Result<String> {
    use chrono::Datelike;
    use rust_decimal::prelude::ToPrimitive;
    let Atomic::Schema(v) = value else {
        return Err(TYPE);
    };
    let (mut year, cal) = schema::temporal::Calendar::for_picture(v).map_err(|_| BAD_DATE)?;
    let mut day = cal.day;
    let mut time = cal.seconds.to_i64().ok_or(TYPE)?;
    let mut zone = std::borrow::Cow::Borrowed(cal.zone);
    let mut short_name = None;
    if !zone.is_empty() && !place.is_empty() {
        let utc = cal.utc_seconds(0).map_err(|_| BAD_DATE)?;
        let offset = ((cal.seconds - utc).to_i64().ok_or(TYPE)? / SECONDS_PER_MINUTE) as i16;
        let instant = day
            .and_hms_opt(0, 0, 0)
            .ok_or(BAD_DATE)?
            .and_utc()
            .timestamp_millis()
            + (time - i64::from(offset) * SECONDS_PER_MINUTE) * MILLIS_PER_SECOND;
        if let Some((target, name)) = icu::zone(place, instant, offset) {
            time += i64::from(target - offset) * SECONDS_PER_MINUTE;
            let shifted = day
                .checked_add_signed(chrono::TimeDelta::days(time.div_euclid(SECONDS_PER_DAY)))
                .ok_or(BAD_DATE)?;
            year = year
                .checked_add(shifted.year() - day.year())
                .ok_or(BAD_DATE)?;
            day = shifted;
            time = time.rem_euclid(SECONDS_PER_DAY);
            zone = schema::temporal::zone_name(target).into();
            short_name = Some(name);
        } else if place.len() == 2 {
            // Use conventional labels for UTC and Indian Standard Time when no local zone matches.
            short_name = match offset {
                0 => Some("UTC".into()),
                330 => Some("IST".into()),
                _ => None,
            };
        }
    }
    let invalid = BAD_DATE;
    let mut out = String::new();
    let mut chars = p.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '[' | ']') && chars.next_if_eq(&c).is_some() {
            out.push(c);
            continue;
        }
        if c == ']' {
            return Err(invalid);
        }
        if c != '[' {
            out.push(c);
            continue;
        }
        let mut marker = String::new();
        loop {
            match chars.next().ok_or(invalid)? {
                ']' => break,
                c if !c.is_whitespace() => marker.push(c),
                _ => (),
            }
        }
        let tag = marker.chars().next().ok_or(invalid)?;
        let date = matches!(tag, 'Y' | 'M' | 'D' | 'F' | 'W' | 'w' | 'd' | 'E');
        if kind == "format-date" && matches!(tag, 'H' | 'h' | 'P' | 'm' | 's' | 'f')
            || kind == "format-time" && date
        {
            return Err((FOFD1350, "absent calendar component"));
        }
        let (pic, lo, hi) = match marker[tag.len_utf8()..].rsplit_once(',') {
            Some((pic, w)) => {
                let (a, b) = w.split_once('-').unwrap_or((w, "*"));
                let (lo, hi) = (width(a)?.unwrap_or(1), width(b)?);
                if hi.is_some_and(|h| h < lo) {
                    return Err(invalid);
                }
                (pic, lo, hi)
            }
            None => (&marker[tag.len_utf8()..], 1, None),
        };
        let mut n = match tag {
            'Y' => i64::from(year).abs(),
            'M' => day.month().into(),
            'D' => day.day().into(),
            'd' => day.ordinal().into(),
            'W' => day.iso_week().week().into(),
            'w' => {
                // The Thursday determines the month to which an ISO week belongs.
                let thursday = day
                    .checked_add_signed(chrono::TimeDelta::days(
                        ISO_THURSDAY_INDEX - i64::from(day.weekday().number_from_monday()),
                    ))
                    .ok_or(invalid)?;
                (thursday.day0() / DAYS_PER_WEEK + 1).into()
            }
            'F' => day.weekday().number_from_monday().into(),
            'H' => time / SECONDS_PER_HOUR,
            'h' => (time / SECONDS_PER_HOUR + TWELVE_HOUR_OFFSET) % HOURS_PER_HALF_DAY + 1,
            'm' => time / SECONDS_PER_MINUTE % SECONDS_PER_MINUTE,
            's' => time % SECONDS_PER_MINUTE,
            'P' | 'C' | 'E' | 'f' | 'Z' | 'z' => 0,
            _ => return Err(invalid),
        };
        let pic = match pic {
            "" => match tag {
                'm' | 's' => "01",
                'F' => "Nn",
                'P' => "n",
                'Z' | 'z' => "01:01",
                _ => "1",
            },
            _ => pic,
        };
        if matches!(tag, 'Z' | 'z') {
            if zone.is_empty() {
                if pic == "Z" {
                    out.push('J')
                }
                continue;
            }
            if matches!(pic, "N" | "n" | "Nn")
                && let Some(name) = &short_name
            {
                match pic {
                    "N" => out.push_str(&name.to_uppercase()),
                    "n" => out.push_str(&name.to_lowercase()),
                    _ => out.push_str(name),
                }
                continue;
            }
            let zone = if zone == "Z" { "+00:00" } else { zone.as_ref() };
            if zone == "+00:00" && pic.ends_with('t') {
                out.push('Z');
                continue;
            }
            if tag == 'z' {
                out.push_str("GMT")
            }
            if pic == "Z" && &zone[4..] == "00" {
                let h = zone[..3].parse::<i32>().map_err(|_| invalid)?;
                if (-MILITARY_ZONE_LIMIT..=MILITARY_ZONE_LIMIT).contains(&h) {
                    out.push(
                        b"YXWVUTSRQPONZABCDEFGHIKLM"[(h + MILITARY_ZONE_LIMIT) as usize] as char,
                    );
                    continue;
                }
            }
            let pic = pic.trim_end_matches('t');
            out.push_str(&zone[..1]);
            let count = pic.chars().filter(|&c| zero(c).is_some()).count();
            let mut body = String::from(if matches!(count, 1 | 3) && zone.as_bytes()[1] == b'0' {
                &zone[2..3]
            } else {
                &zone[1..3]
            });
            if count > 2 || count == 0 || &zone[4..] != "00" {
                if count < COMPACT_ZONE_DIGITS {
                    body.push(':')
                } else if let Some(separator) = pic.chars().find(|&c| zero(c).is_none()) {
                    body.push(separator)
                }
                body.push_str(&zone[4..])
            }
            let z = pic.chars().find_map(zero).unwrap_or(ASCII_ZERO);
            for c in body.chars() {
                out.push(
                    c.to_digit(DECIMAL_RADIX)
                        .and_then(|d| char::from_u32(z + d))
                        .unwrap_or(c),
                )
            }
            continue;
        }
        let fields = pic
            .chars()
            .filter(|&c| zero(c).is_some() || c == '#')
            .count();
        if tag == 'f' {
            if pic
                .split_once('#')
                .is_some_and(|(_, s)| s.chars().any(|c| zero(c).is_some()))
                || pic
                    .chars()
                    .filter_map(zero)
                    .any(|z| Some(z) != pic.chars().find_map(zero))
            {
                return Err(invalid);
            }
            let seconds = cal.seconds.normalize().to_string();
            let fraction = seconds.split_once('.').map_or("", |(_, s)| s);
            let min = (fields - pic.matches('#').count()).max(lo);
            let max = hi
                .unwrap_or(if fields > 1 { fields } else { usize::MAX })
                .max(min);
            let s = format!(
                "{:0<min$}",
                fraction[..fraction.len().min(max)].trim_end_matches('0')
            );
            let zero = pic.chars().find_map(zero).unwrap_or(ASCII_ZERO);
            let mut chars = s.bytes().peekable();
            for c in pic.chars().chain(std::iter::repeat('0')) {
                if chars.peek().is_none() {
                    break;
                }
                if c == '#' || self::zero(c).is_some() {
                    if let Some(b) = chars.next()
                        && let Some(ch) = char::from_u32(zero + u32::from(b - b'0'))
                    {
                        out.push(ch);
                    }
                } else if !c.is_alphanumeric() {
                    out.push(c)
                }
            }
            continue;
        }
        if matches!(tag, 'P' | 'C' | 'E')
            || matches!(tag, 'M' | 'F') && matches!(pic, "N" | "n" | "Nn")
        {
            let name = match tag {
                'M' => crate::query::icu::date_name(lang, true, day.month0()).ok_or(OTHER)?,
                'F' => {
                    crate::query::icu::date_name(lang, false, day.weekday().number_from_sunday())
                        .ok_or(OTHER)?
                }
                'C' => "Gregorian".into(),
                'E' => if year > 0 { "AD" } else { "BC" }.into(),
                _ => if time < SECONDS_PER_HALF_DAY { "Am" } else { "Pm" }.into(),
            };
            let name = match pic {
                "N" => name.to_uppercase(),
                "n" => name.to_lowercase(),
                _ => name,
            };
            let limit = if tag == 'F'
                && lang.starts_with("en")
                && lo <= ABBREV_WEEKDAY_LEN
                && hi.is_some_and(|h| (ABBREV_WEEKDAY_LEN..=ABBREV_WEEKDAY_MAX).contains(&h))
            {
                ABBREV_WEEKDAY_LEN
            } else {
                hi.unwrap_or(usize::MAX)
            };
            let name: String = name.chars().take(limit).collect();
            out.push_str(&format!("{name:lo$}"));
            continue;
        }
        if tag == 'Y'
            && let Some(max) = hi.or_else(|| (fields >= 2).then_some(fields))
            && max < MAX_TRUNCATED_YEAR_DIGITS
        {
            n %= DECIMAL_BASE_I64.pow(max as u32)
        }
        let (pic, ordinal) = pic.strip_suffix('o').map_or((pic, false), |p| (p, true));
        let s = if fields > 0 && !ordinal {
            digits(&format!("{n:0>lo$}"), pic)
        } else {
            integer_picture(
                n.into(),
                &format!("{pic}{}", if ordinal { ";o" } else { "" }),
                lang,
            )
        }
        .map_err(|_| invalid)?;
        if s.is_empty() {
            return Err(invalid);
        }
        out.push_str(&format!("{s:lo$}"))
    }
    Ok(out)
}
