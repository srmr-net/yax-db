//! XPath decimal, integer and calendar pictures.
use super::{Atomic, BigInt, Fault, Item, Result, Sequence, TYPE, exact_integer, schema, single, strings};
use crate::query::{HashMap, decimal_format, icu, resolve_eqname};
use crate::query::ErrorCode::{FODF1280, FODF1310, FOFD1340, FOFD1350, Unsupported};
const OTHER: Fault = (Unsupported, "unsupported formatting picture or locale");
const INVALID: Fault = (FODF1310, "invalid numeric picture");
const BAD_DATE: Fault = (FOFD1340, "invalid date/time picture");
const ASCII_ZERO: u32 = b'0' as u32;
const ALPHABET_LEN: u8 = 26;
const MAX_ROMAN: u32 = 3999;
const ROMAN_NUMERALS: [(u32, &str); 13] = [
    (1000, "M"),
    (900, "CM"),
    (500, "D"),
    (400, "CD"),
    (100, "C"),
    (90, "XC"),
    (50, "L"),
    (40, "XL"),
    (10, "X"),
    (9, "IX"),
    (5, "V"),
    (4, "IV"),
    (1, "I"),
];
const ORDINAL_HUNDRED: u8 = 100;
const ORDINAL_TEN: u8 = 10;
const PER_MILLE_SCALE: i32 = 3;
const DECIMAL_BASE_F64: f64 = 10.0;
const DECIMAL_BASE_I64: i64 = 10;
const DECIMAL_RADIX: u32 = 10;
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
const PLACE_ARG_INDEX: usize = 3;

use decimal_format::{DecimalFormat, DecimalFormats, zero};

fn digits(s: &str, p: &str) -> Result<String> {
    let mut family = None;
    let mut width = 0;
    let mut count = 0;
    let mut separators = Vec::new();
    let mut separator = true;
    for c in p.chars() {
        if let Some(z) = zero(c) {
            if family.replace(z).is_some_and(|old| old != z) {
                return Err(INVALID);
            }
            width += 1;
        } else if c == '#' && width == 0 {
        } else {
            if separator || c.is_alphanumeric() || c == '#' {
                return Err(INVALID);
            }
            separators.push((count, c));
            separator = true;
            continue;
        }
        count += 1;
        separator = false;
    }
    if separator && count > 0 {
        return Err(INVALID);
    }
    let s = format!("{s:0>width$}");
    let mut out = String::new();
    let z = family.unwrap_or(ASCII_ZERO);
    let mut groups = separators
        .into_iter()
        .rev()
        .map(|(i, c)| (count - i, c))
        .peekable();
    let regular = groups.peek().copied().filter(|&(step, c)| {
        count <= step * (groups.len() + 1)
            && groups
                .clone()
                .enumerate()
                .all(|(i, p)| p == ((i + 1) * step, c))
    });
    for (i, b) in s.bytes().rev().enumerate() {
        if i > 0
            && let Some((_, c)) = regular
                .filter(|(step, _)| i % step == 0)
                .or_else(|| groups.next_if(|(pos, _)| *pos == i))
        {
            out.push(c)
        }
        out.push(char::from_u32(z + u32::from(b - b'0')).unwrap_or(b as char));
    }
    Ok(out.chars().rev().collect())
}
fn integer_picture(n: BigInt, p: &str, lang: &str) -> Result<String> {
    let (p, modifier) = p.rsplit_once(';').unwrap_or((p, ""));
    let modifier = modifier.strip_suffix(['a', 't']).unwrap_or(modifier);
    let ordinal = modifier.starts_with('o');
    if !modifier.is_empty()
        && !(modifier.starts_with(['c', 'o'])
            && (modifier.len() == 1 || modifier[1..].starts_with('(') && modifier.ends_with(')')))
    {
        return Err(INVALID);
    }
    if matches!(p, "W" | "w" | "Ww") {
        let s = crate::query::icu::words(
            lang,
            i64::try_from(n.magnitude()).map_err(|_| OTHER)?,
            modifier,
        )
        .ok_or(OTHER)?;
        let mut s = match p {
            "W" => s.to_uppercase(),
            "Ww" => s
                .split([' ', '-'])
                .map(|w| {
                    let mut chars = w.chars();
                    chars.next().map_or(String::new(), |c| {
                        c.to_uppercase().to_string() + chars.as_str()
                    })
                })
                .collect::<Vec<_>>()
                .join(" "),
            _ => s,
        };
        if n < BigInt::ZERO {
            s.insert(0, '-')
        }
        return Ok(s);
    }
    if p.is_empty() {
        return Err((FODF1310, "empty integer picture"));
    }
    let mut v = n.magnitude().clone();
    let mut s = String::new();
    if matches!(p, "a" | "A") && v != num_bigint::BigUint::ZERO {
        while v != num_bigint::BigUint::ZERO {
            v -= 1u8;
            s.insert(
                0,
                (p.as_bytes()[0] + u8::try_from(&v % ALPHABET_LEN).unwrap_or(0)) as char,
            );
            v /= ALPHABET_LEN
        }
    } else if matches!(p, "I" | "i")
        && let Ok(mut v) = u32::try_from(&v)
        && (1..=MAX_ROMAN).contains(&v)
    {
        for (value, roman) in ROMAN_NUMERALS {
            while v >= value {
                s.push_str(roman);
                v -= value
            }
        }
        if p == "i" {
            s.make_ascii_lowercase()
        }
    } else if !p.chars().any(|c| zero(c).is_some()) {
        s = v.to_string()
    } else {
        s = digits(&v.to_string(), p)?
    }
    if ordinal && !matches!(p, "A" | "a" | "I" | "i") {
        let v = u8::try_from(&v % ORDINAL_HUNDRED).unwrap_or(0);
        s.push_str(match (v % ORDINAL_HUNDRED, v % ORDINAL_TEN) {
            (11..=13, _) => "th",
            (_, 1) => "st",
            (_, 2) => "nd",
            (_, 3) => "rd",
            _ => "th",
        })
    }
    if n < BigInt::ZERO {
        s.insert(0, '-')
    }
    Ok(s)
}

// Shift the decimal point in the original digits, then round ties to even.
// Neither percent scaling nor scientific notation needs a floating conversion.
fn rounded(raw: &str, shift: i32, places: usize) -> (String, String) {
    let mut digits = raw.replace('.', "").into_bytes();
    let point = raw.find('.').unwrap_or(raw.len()) as i32 + shift;
    if point <= 0 {
        digits.splice(..0, std::iter::repeat_n(b'0', (1 - point) as usize));
    }
    let point = point.max(1) as usize;
    let end = point + places;
    if digits.len() > end
        && (digits[end] > b'5'
            || digits[end] == b'5'
                && (digits[end - 1] % 2 == 1 || digits[end + 1..].iter().any(|&b| b != b'0')))
    {
        for d in digits[..end].iter_mut().rev() {
            if *d != b'9' {
                *d += 1;
                break;
            }
            *d = b'0';
        }
        if digits[..end].iter().all(|&b| b == b'0') {
            return (format!("1{}", "0".repeat(point)), "0".repeat(places));
        }
    }
    digits.resize(end, b'0');
    let s = String::from_utf8(digits).unwrap_or_default();
    let whole = s[..point].trim_start_matches('0');
    (
        if whole.is_empty() {
            "0".into()
        } else {
            whole.into()
        },
        s[point..].into(),
    )
}
fn number(value: Option<&Atomic>, picture: &str, f: &DecimalFormat) -> Result<String> {
    let raw = match value.map(Atomic::primitive) {
        None => "NaN".into(),
        // Shortest round-tripping strings can have just one significant
        // digit for subnormals. Preserve at least two in that case.
        Some(Atomic::Double(d)) if d.is_subnormal() => {
            let s = d.to_string();
            if s.trim_start_matches(['-', '0', '.']).len() == 1 {
                let places = 1 - d.abs().log10().floor() as i32;
                format!("{d:.prec$}", prec = places as usize)
            } else {
                s
            }
        }
        Some(Atomic::Double(d)) => d.to_string(),
        Some(v) => v.string_value(),
    };
    let negative = raw.starts_with('-');
    let raw = raw.trim_start_matches('-');
    let (positive, neg) = picture
        .split_once(f.separator)
        .map_or((picture, None), |(a, b)| (a, Some(b)));
    if neg.is_some_and(|p| p.contains(f.separator)) {
        return Err(INVALID);
    }
    let mut result = String::new();
    for (i, p) in std::iter::once(positive).chain(neg).enumerate() {
        // Canonicalize only the numeric part. Literal affixes can contain
        // ASCII digits and punctuation outside the selected symbol family.
        let active = |c: char| f.is_digit(c) || [f.digit, f.decimal, f.grouping].contains(&c);
        let start = p.find(active).ok_or(INVALID)?;
        let (last, c) = p.rmatch_indices(active).next().ok_or(INVALID)?;
        let end = last + c.len();
        let mut pattern = String::new();
        for c in p[start..end].chars() {
            pattern.push(if f.is_digit(c) {
                '0'
            } else if c == f.digit {
                '#'
            } else if c == f.decimal {
                '.'
            } else if c == f.grouping {
                ','
            } else if c == f.exponent {
                'e'
            } else {
                return Err(INVALID);
            });
        }
        let (mantissa, exponent) = pattern.split_once('e').unwrap_or((&pattern, ""));
        let (left, right) = mantissa.split_once('.').unwrap_or((mantissa, ""));
        let scale = if p.contains(f.percent) {
            2
        } else if p.contains(f.per_mille) {
            PER_MILLE_SCALE
        } else {
            0
        };
        if !mantissa.contains(['0', '#'])
            || right.contains('.')
            || right.starts_with(',')
            || right.ends_with(',')
            || left.ends_with(',')
            || mantissa.contains(",,")
            || left.replace(',', "").contains("0#")
            || right.replace(',', "").contains("#0")
            || p.matches([f.percent, f.per_mille]).count() > 1
            || !exponent.is_empty() && (scale != 0 || !exponent.chars().all(|c| c == '0'))
        {
            return Err(INVALID);
        }
        if (negative && neg.is_some()) != (i == 1) || raw == "NaN" {
            continue;
        }
        let scaled;
        let (raw, scale) = if let Some(Atomic::Double(d)) = value.map(Atomic::primitive)
            && scale != 0
        {
            scaled = (d.abs() * DECIMAL_BASE_F64.powi(scale)).to_string();
            (scaled.as_str(), 0)
        } else {
            (raw, scale)
        };
        let mut body = String::new();
        if raw == "inf" {
            body.push_str(&f.infinity)
        } else {
            let min = left.matches('0').count();
            let mut places = right.replace(',', "").len();
            let mut mandatory = right.matches('0').count();
            if min == 0
                && mandatory == 0
                && (left.is_empty() || !exponent.is_empty() && places == 0)
            {
                places = places.max(1);
                mandatory = 1
            }
            let exp = if exponent.is_empty() {
                0
            } else {
                raw.bytes()
                    .filter(|&b| b != b'.')
                    .position(|b| b != b'0')
                    .map_or(0, |first| {
                        raw.find('.').unwrap_or(raw.len()) as i32 - first as i32 - min as i32
                    })
            };
            let (whole, frac) = rounded(raw, scale - exp, places);
            if whole == "0" && min == 0 && places > 0 && exponent.is_empty() {
                mandatory = mandatory.max(1)
            }
            let len = frac.trim_end_matches('0').len().max(mandatory);
            if whole != "0" || min > 0 || !left.is_empty() && (len == 0 || !exponent.is_empty()) {
                body = digits(&whole, left.trim_start_matches(','))?;
                if left.starts_with(',') && !left[1..].contains(',') && whole.len() > left.len() - 1
                {
                    body = digits(&whole, &format!("#{}", left))?
                }
            }
            if len > 0 {
                body.push('.');
                let mut j = 0;
                for c in right.chars().chain(std::iter::repeat('0')) {
                    if j >= len {
                        break;
                    }
                    if c == ',' {
                        body.push(c)
                    } else {
                        body.push(frac.as_bytes()[j] as char);
                        j += 1
                    }
                }
            }
            if !exponent.is_empty() {
                body.push('e');
                if exp < 0 {
                    body.push('-')
                }
                body.push_str(&format!(
                    "{:0width$}",
                    exp.unsigned_abs(),
                    width = exponent.len()
                ));
            }
        }
        if negative && neg.is_none() {
            result.push(f.minus);
        }
        result.push_str(&p[..start]);
        if raw == "inf" {
            result.push_str(&body);
        } else {
            result.extend(body.chars().map(|c| f.output(c)));
        }
        result.push_str(&p[end..]);
    }
    Ok(if raw == "NaN" { f.nan.clone() } else { result })
}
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
fn calendar(kind: &str, value: &Atomic, p: &str, lang: &str, place: &str) -> Result<String> {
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
pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    namespaces: &HashMap<String, String>,
    formats: &DecimalFormats,
) -> Result<Sequence<'a>> {
    let p = strings::string(&args[0])?;
    let third = args
        .get(1)
        .filter(|a| !a.is_empty())
        .map(|a| strings::string(a))
        .transpose()?;
    if name == "format-number" {
        let format = if let Some(name) = third {
            let unknown = (FODF1280, "unknown decimal format");
            let key = resolve_eqname(&name, namespaces).map_err(|_| unknown)?;
            formats.named.get(&key).ok_or(unknown)?
        } else {
            &formats.default
        };
        let text = number(single(&input)?.as_ref(), &p, format)?;
        return Ok(vec![Item::Atomic(Atomic::String(text))]);
    }
    let lang = third.as_deref().unwrap_or("en");
    let value = single(&input)?;
    let s = match name {
        "format-integer" if input.is_empty() => String::new(),
        "format-integer" => {
            integer_picture(exact_integer(&input)?.as_integer().ok_or(TYPE)?, &p, lang)?
        }
        _ => {
            let Some(v) = value else { return Ok(vec![]) };
            let calendar_name = args
                .get(2)
                .map(|a| strings::string(a))
                .transpose()?
                .unwrap_or_default();
            let place = args
                .get(PLACE_ARG_INDEX)
                .map(|a| strings::string(a))
                .transpose()?
                .unwrap_or_default();
            let text = calendar(name, &v, &p, lang, &place)?;
            let (uri, local) = if let Some(eq) = calendar_name.strip_prefix("Q{") {
                let (uri, local) = eq.split_once('}').ok_or(BAD_DATE)?;
                if uri.contains('{') || !crate::import::ncname(local) {
                    return Err(BAD_DATE);
                }
                (uri.trim(), local)
            } else if let Some((prefix, local)) = calendar_name.split_once(':') {
                if prefix.is_empty() || !crate::import::ncname(local) {
                    return Err(BAD_DATE);
                }
                (namespaces.get(prefix).ok_or(BAD_DATE)?.as_str(), local)
            } else {
                ("", calendar_name.as_str())
            };
            match (uri, local) {
                ("", "" | "AD" | "ISO") => text,
                ("", _) => return Err((FOFD1340, "unknown calendar")),
                _ => format!("[Calendar: AD]{text}"),
            }
        }
    };
    Ok(vec![Item::Atomic(Atomic::String(s))])
}
