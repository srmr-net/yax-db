//! XPath parse-ietf-date accepts both email and asctime field order.
use super::{MAX_TIMEZONE_HOURS, calendar, digits, pair};
use crate::query::Atomic;
use crate::query::schema::derived;

const EDT_OFFSET_HOURS: i16 = -4;
const EST_CDT_OFFSET_HOURS: i16 = -5;
const CST_MDT_OFFSET_HOURS: i16 = -6;
const MST_PDT_OFFSET_HOURS: i16 = -7;
const PST_OFFSET_HOURS: i16 = -8;
const MINUTES_PER_HOUR_I16: i16 = 60;
const MINUTES_PER_HOUR_U32: u32 = 60;
const MAX_OFFSET_MINUTES_U32: u32 = 840;
const TWO_DIGIT_YEAR_BASE: u32 = 1900;

fn named_zone(s: &str) -> Option<i16> {
    Some(
        match s {
            "ut" | "utc" | "gmt" => 0,
            "edt" => EDT_OFFSET_HOURS,
            "est" | "cdt" => EST_CDT_OFFSET_HOURS,
            "cst" | "mdt" => CST_MDT_OFFSET_HOURS,
            "mst" | "pdt" => MST_PDT_OFFSET_HOURS,
            "pst" => PST_OFFSET_HOURS,
            _ => return None,
        } * MINUTES_PER_HOUR_I16,
    )
}

fn offset(s: &str) -> Option<i16> {
    if s.is_empty() {
        return Some(0);
    }
    if let Some(z) = named_zone(s) {
        return Some(z);
    }
    let sign = match s.as_bytes().first()? {
        b'+' => 1,
        b'-' => -1,
        _ => return None,
    };
    let mut raw = &s[1..];
    if let Some((z, comment)) = raw.split_once('(') {
        named_zone(comment.strip_suffix(')')?.trim())?;
        raw = z.trim_end();
    }
    let numeric = raw.strip_suffix(':').unwrap_or(raw);
    let (h, m) = if let Some((h, m)) = numeric.split_once(':') {
        (h, m)
    } else if matches!(numeric.len(), 1 | 2) {
        (numeric, "00")
    } else if matches!(numeric.len(), 3 | 4) {
        numeric.split_at(numeric.len() - 2)
    } else {
        return None;
    };
    if !(1..=2).contains(&h.len()) || m.len() != 2 {
        return None;
    }
    let h = digits(h).ok()?;
    let m = pair(m).ok()?;
    (m < MINUTES_PER_HOUR_U32
        && h <= MAX_TIMEZONE_HOURS
        && h * MINUTES_PER_HOUR_U32 + m <= MAX_OFFSET_MINUTES_U32)
        .then(|| sign * (h * MINUTES_PER_HOUR_U32 + m) as i16)
}

pub(super) fn parse(s: &str) -> Option<Atomic> {
    if !s.is_ascii() {
        return None;
    }
    let s = s.to_ascii_lowercase();
    let mut raw = s.trim();
    if let Some((weekday, rest)) = raw.split_once(char::is_whitespace)
        && matches!(
            weekday.trim_end_matches(','),
            "mon"
                | "monday"
                | "tue"
                | "tuesday"
                | "wed"
                | "wednesday"
                | "thu"
                | "thursday"
                | "fri"
                | "friday"
                | "sat"
                | "saturday"
                | "sun"
                | "sunday"
        )
    {
        raw = rest.trim_start();
    }
    let colon = raw.find(':')?;
    let sep = raw[..colon].rfind(char::is_whitespace)?;
    let date_fields = raw[..sep].replace('-', " ");
    let fields = date_fields.split_whitespace().collect::<Vec<_>>();
    let mut rest = raw[sep..].trim();
    let (day, month, year) = match fields.as_slice() {
        [d, m, y] => (*d, *m, *y),
        [m, d] => {
            let (t, y) = rest.rsplit_once(char::is_whitespace)?;
            rest = t.trim();
            (*d, *m, y)
        }
        _ => return None,
    };
    if day.len() > 2 {
        return None;
    }
    let year = match year.len() {
        2 => TWO_DIGIT_YEAR_BASE + digits(year).ok()?,
        4 => digits(year).ok()?,
        _ => return None,
    };
    let m = [
        "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
    ]
    .iter()
    .position(|&m| m == month)?
        + 1;
    let end = rest
        .find(|c: char| !c.is_ascii_digit() && c != ':' && c != '.')
        .unwrap_or(rest.len());
    let zone = offset(rest[end..].trim())?;
    let clock = &rest[..end];
    let (h, ms) = clock.split_once(':')?;
    if h.len() > 2 {
        return None;
    }
    let h = digits(h).ok()?;
    let (min, sec) = ms.split_once(':').unwrap_or((ms, "00"));
    let stamp = format!(
        "{year:04}-{m:02}-{:02}T{h:02}:{min}:{sec}",
        digits(day).ok()?
    );
    let mut stamp = calendar("dateTime", &stamp).ok()?;
    let abs = zone.unsigned_abs();
    if zone == 0 {
        stamp.push('Z')
    } else {
        stamp.push_str(&format!(
            "{}{:02}:{:02}",
            if zone < 0 { "-" } else { "+" },
            abs / 60,
            abs % 60
        ))
    }
    Some(derived("dateTime", stamp, None))
}
