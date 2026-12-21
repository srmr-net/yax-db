//! Decimal pictures and Gregorian calendar components.
use super::*;
const OTHER: Fault = (Unsupported, "unsupported formatting picture or locale");
const INVALID: Fault = (FODF1310, "invalid numeric picture");

fn digits(s: &str, p: &str) -> Result<String> {
    if !p
        .chars()
        .all(|c| c.is_ascii_digit() || matches!(c, '#' | ','))
    {
        return Err(OTHER);
    }
    if p.split_once(|c: char| c.is_ascii_digit())
        .is_some_and(|(_, rest)| rest.contains('#'))
    {
        return Err(INVALID);
    }
    let width = p.bytes().filter(u8::is_ascii_digit).count();
    let s = format!("{s:0>width$}");
    let Some((_, group)) = p.rsplit_once(',') else {
        return Ok(s);
    };
    if group.is_empty() || p.starts_with(',') || p.contains(",,") {
        return Err(INVALID);
    }
    let groups: Vec<_> = p.rsplit(',').map(str::len).collect();
    let regular = groups.last().unwrap() <= &group.len()
        && groups[..groups.len() - 1].iter().all(|n| *n == group.len());
    let mut positions = std::collections::HashSet::new();
    let mut position = 0;
    for len in &groups[..groups.len() - 1] {
        position += len;
        positions.insert(position);
    }
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0
            && (if regular {
                (s.len() - i).is_multiple_of(group.len())
            } else {
                positions.contains(&(s.len() - i))
            })
        {
            out.push(',')
        }
        out.push(c)
    }
    Ok(out)
}
fn integer_picture(n: i64, p: &str) -> Result<String> {
    if p.is_empty() {
        return Err((FODF1310, "empty integer picture"));
    }
    let mut v = n.unsigned_abs();
    let mut s = String::new();
    if matches!(p, "a" | "A") && v > 0 {
        while v > 0 {
            v -= 1;
            s.insert(0, (p.as_bytes()[0] + (v % 26) as u8) as char);
            v /= 26
        }
    } else if matches!(p, "I" | "i") && (1..=3999).contains(&v) {
        for (value, roman) in [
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
        ] {
            while v >= value {
                s.push_str(roman);
                v -= value
            }
        }
        if p == "i" {
            s.make_ascii_lowercase()
        }
    } else if matches!(p, "A" | "a" | "i" | "I") {
        s = v.to_string()
    } else {
        s = digits(&v.to_string(), p)?
    }
    if n < 0 {
        s.insert(0, '-')
    }
    Ok(s)
}
fn number(n: f64, p: &str) -> Result<String> {
    let (positive, negative) = p.split_once(';').map_or((p, None), |(a, b)| (a, Some(b)));
    if positive.is_empty() || negative.is_some_and(|s| s.is_empty() || s.contains(';')) {
        return Err(INVALID);
    }
    let p = if n.is_sign_negative() {
        negative.unwrap_or(positive)
    } else {
        positive
    };
    let start = p.find(['#', '0', '.']).ok_or(INVALID)?;
    let end = p.rfind(['#', '0', '.']).unwrap() + 1;
    let (left, right) = p[start..end]
        .split_once('.')
        .unwrap_or((&p[start..end], ""));
    if right.len() > 100 || !right.chars().all(|c| matches!(c, '#' | '0')) || p[end..].contains('e')
    {
        return Err(OTHER);
    }
    if left.is_empty() && right.is_empty()
        || right.contains("#0")
        || left.contains("0#")
        || p.matches(['%', '‰']).count() > 1
    {
        return Err(INVALID);
    }
    if n.is_nan() {
        return Ok("NaN".into());
    }
    let scale = if p.contains('%') {
        100.
    } else if p.contains('‰') {
        1000.
    } else {
        1.
    };
    let value = n.abs() * scale;
    let mut body = if value.is_infinite() {
        "Infinity".into()
    } else {
        let raw = format!("{:.*}", right.len(), value);
        let (whole, frac) = raw.split_once('.').unwrap_or((&raw, ""));
        let mut s = digits(whole, left)?;
        let len = frac
            .trim_end_matches('0')
            .len()
            .max(right.matches('0').count())
            .max(usize::from(
                !right.is_empty() && !left.contains('0') && s == "0",
            ));
        if len > 0 {
            if !left.contains('0') && s == "0" {
                s.clear()
            }
            s.push('.');
            s.push_str(&frac[..len])
        }
        s
    };
    body.insert_str(0, &p[..start]);
    body.push_str(&p[end..]);
    if n.is_sign_negative() && negative.is_none() {
        body.insert(0, '-')
    }
    Ok(body)
}
fn calendar(kind: &str, value: &Atomic, p: &str, ctx: &DynamicContext<'_>) -> Result<String> {
    let invalid = (FOFD1340, "invalid date/time picture");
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
        let part = match tag {
            'Y' => "year",
            'M' => "month",
            'D' => "day",
            'H' | 'h' | 'P' => "hours",
            'm' => "minutes",
            's' => "seconds",
            'F' | 'W' | 'w' | 'd' | 'f' | 'Z' | 'z' | 'C' | 'E' => return Err(OTHER),
            _ => return Err(invalid),
        };
        if kind == "format-date" && !matches!(tag, 'Y' | 'M' | 'D')
            || kind == "format-time" && matches!(tag, 'Y' | 'M' | 'D')
        {
            return Err((FOFD1350, "absent calendar component"));
        }
        let component = schema::temporal::component(part, Some(value), None, ctx)
            .map_err(|c| (c, "invalid component"))?
            .ok_or(TYPE)?;
        let mut n = double(&component)? as i64;
        let picture = &marker[1..];
        if tag == 'P' {
            out.push_str(if n < 12 { "am" } else { "pm" });
            continue;
        }
        if tag == 'h' {
            n = (n + 11) % 12 + 1
        }
        if tag == 'M' && matches!(picture, "N" | "n" | "Nn") {
            let m = [
                "January",
                "February",
                "March",
                "April",
                "May",
                "June",
                "July",
                "August",
                "September",
                "October",
                "November",
                "December",
            ][n as usize - 1];
            out.push_str(&match picture {
                "N" => m.to_uppercase(),
                "n" => m.to_lowercase(),
                _ => m.into(),
            });
            continue;
        }
        if tag == 'Y' {
            n = n.abs();
            if picture.len() >= 2
                && picture.len() < 10
                && picture.bytes().all(|x| x.is_ascii_digit())
            {
                n %= 10i64.pow(picture.len() as u32)
            }
        }
        let pic = match picture {
            "" if matches!(tag, 'm' | 's') => "01",
            "" => "1",
            _ => picture,
        };
        out.push_str(&integer_picture(n, pic)?)
    }
    Ok(out)
}
pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    let p = strings::string(&args[0])?;
    if let Some(lang) = args.get(1)
        && !lang.is_empty()
    {
        if name == "format-number" {
            return Err((FODF1280, "unknown decimal format"));
        }
        if !strings::string(lang)?.starts_with("en") {
            return Err(OTHER);
        }
    }
    if args.iter().skip(2).any(|v| !v.is_empty()) {
        return Err(OTHER);
    }
    let value = single(&input)?;
    let s = match name {
        "format-number" => number(
            value
                .as_ref()
                .map(|a| double(a.primitive()))
                .transpose()?
                .unwrap_or(f64::NAN),
            &p,
        )?,
        "format-integer" if input.is_empty() => String::new(),
        "format-integer" => integer_picture(integer(&input)?, &p)?,
        _ => {
            if let Some(v) = value {
                calendar(name, &v, &p, ctx)?
            } else {
                return Ok(vec![]);
            }
        }
    };
    Ok(vec![Item::Atomic(Atomic::String(s))])
}
