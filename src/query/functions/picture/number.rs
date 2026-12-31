//! Numeric and integer picture formatting (`fn:format-number`, `fn:format-integer`).
use super::{Atomic, BigInt, DecimalFormat, INVALID, OTHER, Result, zero};
use crate::query::ErrorCode::FODF1310;
pub(super) const ASCII_ZERO: u32 = b'0' as u32;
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
pub(super) const DECIMAL_BASE_I64: i64 = 10;
pub(super) const DECIMAL_RADIX: u32 = 10;

pub(super) fn digits(s: &str, p: &str) -> Result<String> {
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
pub(crate) fn integer_picture(n: BigInt, p: &str, lang: &str) -> Result<String> {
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
pub(super) fn number(value: Option<&Atomic>, picture: &str, f: &DecimalFormat) -> Result<String> {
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
