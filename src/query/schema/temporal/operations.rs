//! XPath temporal operators. Calendar shifts use local fields, while
//! subtraction and comparison use a common UTC timeline.
use super::*;
use chrono::{Days, Months};
use std::cmp::Ordering;

const YM: &str = "yearMonthDuration";
const DT: &str = "dayTimeDuration";
const DAY: i64 = 86400;

fn kind(v: &SchemaValue) -> &str {
    match v.name.as_str() {
        "dateTimeStamp" => "dateTime",
        name => name,
    }
}

fn span(v: &SchemaValue) -> Cast<(Decimal, Decimal)> {
    let (negative, months, seconds, frac) = components(kind(v), kind(v), &v.lexical)?;
    let seconds = if frac.is_empty() {
        Decimal::from(seconds)
    } else {
        Decimal::from_str_exact(&format!("{seconds}.{frac}")).map_err(|_| FODT0002)?
    };
    let months = Decimal::from(months);
    Ok(if negative {
        (-months, -seconds)
    } else {
        (months, seconds)
    })
}

fn magnitude(v: &SchemaValue) -> Cast<Decimal> {
    match kind(v) {
        YM => Ok(span(v)?.0),
        DT => Ok(span(v)?.1),
        _ => Err(XPTY0004),
    }
}

fn fraction_digits(n: Decimal) -> String {
    let s = n.fract().abs().normalize().to_string();
    s.strip_prefix("0.").unwrap_or("").to_owned()
}

// Accumulate signed months directly so a long aggregate does not need to
// serialize and parse a fresh duration for every intermediate result.
pub(in crate::query) fn sum_months(values: &[Atomic]) -> Cast<Atomic> {
    let total = values.iter().try_fold(0i64, |sum, value| {
        let Atomic::Schema(v) = value else {
            return Err(FORG0006);
        };
        if kind(v) != YM {
            return Err(FORG0006);
        }
        let months = magnitude(v)?.to_i64().ok_or(FODT0002)?;
        sum.checked_add(months).ok_or(FODT0002)
    })?;
    duration_value(YM, total.into())
}

fn duration_value(name: &str, n: Decimal) -> Cast<Atomic> {
    let value = n.abs().trunc().to_u64().ok_or(FODT0002)?;
    if name == YM {
        check_months(n.is_sign_negative(), value)?;
    }
    let (months, seconds) = if name == YM { (value, 0) } else { (0, value) };
    Ok(derived(
        name,
        format_duration(
            name,
            n.is_sign_negative(),
            months,
            seconds,
            &fraction_digits(n),
        ),
        None,
    ))
}

struct Calendar<'a> {
    day: NaiveDate,
    seconds: Decimal,
    zone: &'a str,
}

impl<'a> Calendar<'a> {
    fn parse(v: &'a SchemaValue) -> Cast<Self> {
        let (body, zone) = zone(&v.lexical)?;
        // Supply missing fields from the XML Schema reference date.
        let (day, clock) = match kind(v) {
            "dateTime" => body.split_once('T').ok_or(FORG0001)?,
            "time" => ("1972-12-31", body),
            "date" => (body, "00:00:00"),
            name => {
                let full = match name {
                    "gYear" => format!("{body}-01-01"),
                    "gYearMonth" => format!("{body}-01"),
                    "gMonthDay" => format!("1972-{}", &body[2..]),
                    "gMonth" => format!("1972-{}-01", &body[2..]),
                    "gDay" => format!("1972-12-{}", &body[3..]),
                    _ => return Err(XPTY0004),
                };
                return Ok(Self {
                    day: date(&full)?,
                    seconds: Decimal::ZERO,
                    zone,
                });
            }
        };
        let seconds = Decimal::from_str_exact(&clock[6..])
            .map_err(|_| FODT0001)?
            .checked_add(Decimal::from(
                pair(&clock[..2])? * 3600 + pair(&clock[3..5])? * 60,
            ))
            .ok_or(FODT0001)?;
        Ok(Self {
            day: date(day)?,
            seconds,
            zone,
        })
    }

    fn utc_seconds(&self, tz: i16) -> Cast<Decimal> {
        let minutes = match self.zone {
            "" => i64::from(tz),
            "Z" => 0,
            z => {
                let offset = i64::from(pair(&z[1..3])? * 60 + pair(&z[4..])?);
                if z.starts_with('-') { -offset } else { offset }
            }
        };
        Ok(self.seconds - Decimal::from(minutes * 60))
    }

    fn difference(&self, other: &Self, tz: i16) -> Cast<Decimal> {
        let days = (self.day - other.day).num_days();
        Ok(self.utc_seconds(tz)? - other.utc_seconds(tz)? + Decimal::from(days * DAY))
    }

    fn shift(mut self, name: &str, unit: &str, amount: Decimal) -> Cast<Atomic> {
        if unit == YM {
            if name == "time" {
                return Err(XPTY0004);
            }
            let months = Months::new(amount.abs().to_u32().ok_or(FODT0001)?);
            self.day = if amount.is_sign_negative() {
                self.day.checked_sub_months(months)
            } else {
                self.day.checked_add_months(months)
            }
            .ok_or(FODT0001)?;
        } else {
            // Split before adding to keep large day counts out of the clock.
            let day = Decimal::from(DAY);
            let remainder = amount % day;
            self.seconds += remainder;
            let mut days = (amount - remainder) / day;
            if self.seconds < Decimal::ZERO {
                self.seconds += day;
                days -= Decimal::ONE;
            } else if self.seconds >= day {
                self.seconds -= day;
                days += Decimal::ONE;
            }
            if name != "time" {
                let delta = Days::new(days.abs().to_u64().ok_or(FODT0001)?);
                self.day = if days.is_sign_negative() {
                    self.day.checked_sub_days(delta)
                } else {
                    self.day.checked_add_days(delta)
                }
                .ok_or(FODT0001)?;
            }
        }
        let mut out = String::new();
        if name != "time" {
            out.push_str(self.day.to_string().trim_start_matches('+'));
        }
        if name == "dateTime" {
            out.push('T')
        }
        if name != "date" {
            let s = self.seconds.trunc().to_u32().ok_or(FODT0001)?;
            out.push_str(&format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60));
            let frac = fraction_digits(self.seconds);
            if !frac.is_empty() {
                out.push('.');
                out.push_str(&frac)
            }
        }
        out.push_str(self.zone);
        Ok(derived(name, out, None))
    }
}

pub(in crate::query) fn compare(
    op: &str,
    x: &SchemaValue,
    y: &SchemaValue,
    tz: i16,
) -> Cast<Ordering> {
    let equality = matches!(op, "=" | "!=" | "eq" | "ne");
    let (a, b) = (kind(x), kind(y));
    match (a, b) {
        ("duration" | YM | DT, "duration" | YM | DT) if equality || a == b && a != "duration" => {
            Ok(span(x)?.cmp(&span(y)?))
        }
        _ if a == b && (equality || matches!(a, "date" | "time" | "dateTime")) => {
            Ok(Calendar::parse(x)?
                .difference(&Calendar::parse(y)?, tz)?
                .cmp(&Decimal::ZERO))
        }
        _ => Err(XPTY0004),
    }
}

fn scale(v: &SchemaValue, factor: Atomic, divide: bool) -> Cast<Atomic> {
    let n = magnitude(v)?;
    let factor = match factor {
        Atomic::UntypedAtomic(s) => parse_double(&s).ok_or(FORG0001)?,
        Atomic::Double(f) => f,
        Atomic::Decimal(d) => d.to_f64().ok_or(FODT0002)?,
        Atomic::Integer(i) => i as f64,
        _ => return Err(XPTY0004),
    };
    if factor.is_nan() {
        return Err(FOCA0005);
    }
    if factor.is_infinite() {
        return if divide {
            duration_value(kind(v), Decimal::ZERO)
        } else {
            Err(FODT0002)
        };
    }
    if divide && factor == 0.0 {
        return Err(FODT0002);
    }
    // Very large or tiny doubles can have a representable result even
    // when the factor itself falls outside the decimal range.
    let mut result = match Decimal::from_f64(factor) {
        Some(f) if !f.is_zero() => {
            if divide {
                n.checked_div(f)
            } else {
                n.checked_mul(f)
            }
        }
        _ => {
            let n = n.to_f64().ok_or(FODT0002)?;
            Decimal::from_f64(if divide { n / factor } else { n * factor })
        }
    }
    .ok_or(FODT0002)?;
    if kind(v) == YM {
        // XPath round resolves ties toward positive infinity.
        result = if result.fract() == -Decimal::new(5, 1) {
            result.ceil()
        } else {
            result.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
        };
    }
    duration_value(kind(v), result)
}

pub(in crate::query) fn arithmetic(op: &str, a: Atomic, b: Atomic, tz: i16) -> Cast<Atomic> {
    use Atomic::Schema;
    match (a, b) {
        (Schema(x), Schema(y)) => {
            let (a, b) = (kind(&x), kind(&y));
            if matches!(a, YM | DT) && a == b {
                let (m, n) = (magnitude(&x)?, magnitude(&y)?);
                return match op {
                    "+" => duration_value(a, m + n),
                    "-" => duration_value(a, m - n),
                    "div" if n.is_zero() => Err(FOAR0001),
                    "div" => m.checked_div(n).map(Atomic::Decimal).ok_or(FOAR0002),
                    _ => Err(XPTY0004),
                };
            }
            if op == "-" && a == b && matches!(a, "date" | "time" | "dateTime") {
                return duration_value(
                    DT,
                    Calendar::parse(&x)?.difference(&Calendar::parse(&y)?, tz)?,
                );
            }
            let (cal, dur) = if op == "+" && matches!(a, YM | DT) {
                (&y, &x)
            } else {
                (&x, &y)
            };
            if !matches!(op, "+" | "-") || !matches!(kind(cal), "date" | "time" | "dateTime") {
                return Err(XPTY0004);
            }
            let n = magnitude(dur)?;
            Calendar::parse(cal)?.shift(kind(cal), kind(dur), if op == "-" { -n } else { n })
        }
        (Schema(v), n) if matches!(op, "*" | "div") => scale(&v, n, op == "div"),
        (n, Schema(v)) if op == "*" => scale(&v, n, false),
        _ => Err(XPTY0004),
    }
}
