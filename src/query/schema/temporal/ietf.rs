//! XPath parse-ietf-date accepts both email and asctime field order.
use super::*;

fn named_zone(s: &str) -> Option<i16> {
    Some(
        match s {
            "ut" | "utc" | "gmt" => 0,
            "edt" => -4,
            "est" | "cdt" => -5,
            "cst" | "mdt" => -6,
            "mst" | "pdt" => -7,
            "pst" => -8,
            _ => return None,
        } * 60,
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
    (m < 60 && h <= 14 && h * 60 + m <= 840).then(|| sign * (h * 60 + m) as i16)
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
        2 => 1900 + digits(year).ok()?,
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
