//! XPath temporal operators. Calendar shifts use local fields, while
//! subtraction and comparison use a common UTC timeline.
use super::{Cast, NaiveDate, SchemaValue, check_months, components, date, format_duration, gregorian, ietf, pair, zone};
use crate::atomic::Atomic;
use crate::atomic::CastError::{FOAR0001, FOAR0002, FOCA0005, FODT0001, FODT0002, FODT0003, FORG0001, FORG0006, FORG0008, FORG0010, XPTY0004};
use crate::atomic::construct::{derived, parse_double};
use num_traits::{FromPrimitive, ToPrimitive};
use rust_decimal::Decimal;
use chrono::{Datelike, Days, Months};
use std::cmp::Ordering;

const YM: &str = "yearMonthDuration";
const DT: &str = "dayTimeDuration";
const DAY: i64 = 86400;
const DAY_I128: i128 = 86400;
const HOUR_U32: u32 = 3600;
const HOUR_I64: i64 = 3600;
const HOUR_I128: i128 = 3600;
const MINUTE_U32: u32 = 60;
const MINUTE_I32: i32 = 60;
const MINUTE_I64: i64 = 60;
const MINUTE_I128: i128 = 60;
const HOURS_PER_DAY_I128: i128 = 24;
const MONTHS_PER_YEAR_I64: i64 = 12;
const MAX_TIMEZONE_SECONDS: i64 = 50_400;
const ZERO_F64: f64 = 0.0;
const HALF_TENTHS: i64 = 5;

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
pub(crate) fn add_months(sum: i64, value: &Atomic) -> Cast<i64> {
    let Atomic::Schema(v) = value else {
        return Err(FORG0006);
    };
    if kind(v) != YM {
        return Err(FORG0006);
    }
    let months = magnitude(v)?.to_i64().ok_or(FODT0002)?;
    sum.checked_add(months).ok_or(FODT0002)
}
pub(crate) fn month_total(total: i64) -> Cast<Atomic> {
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

pub(crate) struct Calendar<'a> {
    pub(crate) day: NaiveDate,
    pub(crate) seconds: Decimal,
    pub(crate) zone: &'a str,
}

impl<'a> Calendar<'a> {
    pub(crate) fn for_picture(v: &'a SchemaValue) -> Cast<(i32, Self)> {
        if kind(v) == "date" {
            let (body, zone) = zone(&v.lexical)?;
            let (year, day) = gregorian(body)?;
            return Ok((
                year,
                Self {
                    day,
                    zone,
                    seconds: Decimal::ZERO,
                },
            ));
        }
        let cal = Self::parse(v)?;
        Ok((cal.day.year(), cal))
    }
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
                pair(&clock[..2])? * HOUR_U32 + pair(&clock[3..5])? * MINUTE_U32,
            ))
            .ok_or(FODT0001)?;
        Ok(Self {
            day: date(day)?,
            seconds,
            zone,
        })
    }

    pub(crate) fn utc_seconds(&self, tz: i16) -> Cast<Decimal> {
        let minutes = match self.zone {
            "" => i64::from(tz),
            "Z" => 0,
            z => {
                let offset = i64::from(pair(&z[1..3])? * MINUTE_U32 + pair(&z[4..])?);
                if z.starts_with('-') { -offset } else { offset }
            }
        };
        Ok(self.seconds - Decimal::from(minutes * MINUTE_I64))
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
            // Distinguish an unrepresentable duration from a representable
            // month count that would shift the date outside the calendar.
            let months = Months::new(amount.abs().to_u32().ok_or(FODT0002)?);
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

pub(crate) fn compare(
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
        _ if a == b && (equality || op == "facet" || matches!(a, "date" | "time" | "dateTime")) => {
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
        Atomic::BigInteger(i) => i.to_f64().ok_or(FODT0002)?,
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
    if divide && factor == ZERO_F64 {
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
        result = if result.fract() == -Decimal::new(HALF_TENTHS, 1) {
            result.ceil()
        } else {
            result.round_dp_with_strategy(0, rust_decimal::RoundingStrategy::MidpointAwayFromZero)
        };
    }
    duration_value(kind(v), result)
}

pub(crate) fn arithmetic(op: &str, a: Atomic, b: Atomic, tz: i16) -> Cast<Atomic> {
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

pub(crate) fn zone_name(minutes: i16) -> String {
    if minutes == 0 {
        return "Z".into();
    }
    let abs = minutes.unsigned_abs();
    format!(
        "{}{:02}:{:02}",
        if minutes < 0 { "-" } else { "+" },
        abs / 60,
        abs % 60
    )
}

fn as_schema(value: &Atomic) -> Cast<&SchemaValue> {
    match value {
        Atomic::Schema(s) => Ok(s),
        _ => Err(XPTY0004),
    }
}

pub(crate) enum TemporalArg<'a> {
    Absent,
    Empty,
    Atomic(&'a Atomic),
    Invalid,
}

pub(crate) struct TemporalContext<'a> {
    pub implicit_timezone: i16,
    pub clock: &'a std::sync::OnceLock<chrono::DateTime<chrono::Utc>>,
}

pub(crate) fn component(
    name: &str,
    first: Option<&Atomic>,
    second: TemporalArg<'_>,
    ctx: &TemporalContext<'_>,
) -> Cast<Option<Atomic>> {
    use Atomic::Integer;
    if name == "implicit-timezone" {
        return duration_value(DT, (i64::from(ctx.implicit_timezone) * MINUTE_I64).into())
            .map(Some);
    }
    if let Some(kind) = name.strip_prefix("current-") {
        let utc = ctx.clock.get_or_init(|| std::time::SystemTime::now().into());
        let offset =
            chrono::FixedOffset::east_opt(i32::from(ctx.implicit_timezone) * MINUTE_I32)
                .ok_or(FODT0003)?;
        let dt = utc.with_timezone(&offset);
        let pattern = match kind {
            "date" => "%Y-%m-%d",
            "time" => "%H:%M:%S%.f",
            _ => "%Y-%m-%dT%H:%M:%S%.f",
        };
        return Ok(Some(derived(
            kind,
            format!("{}{}", dt.format(pattern), zone_name(ctx.implicit_timezone)),
            None,
        )));
    }
    let Some(v) = first else { return Ok(None) };
    if name == "parse-ietf-date" {
        return ietf::parse(&v.string_value()).map(Some).ok_or(FORG0010);
    }
    let v = as_schema(v)?;
    let part = name.split('-').next().ok_or(XPTY0004)?;
    if name.ends_with("-from-duration") {
        let (m, s) = span(v)?;
        let i = s.trunc().to_i128().ok_or(FODT0002)?;
        let months = m.to_i64().ok_or(FODT0002)?;
        return Ok(Some(match part {
            "years" => Integer(months / MONTHS_PER_YEAR_I64),
            "months" => Integer(months % MONTHS_PER_YEAR_I64),
            "days" => Integer((i / DAY_I128) as i64),
            "hours" => Integer((i / HOUR_I128 % HOURS_PER_DAY_I128) as i64),
            "minutes" => Integer((i / MINUTE_I128 % MINUTE_I128) as i64),
            _ => Atomic::Decimal(s % Decimal::from(MINUTE_I64)),
        }));
    }
    let mut c = Calendar::parse(v)?;
    let n = c.seconds.trunc().to_i64().ok_or(FODT0001)?;
    let off = c.seconds - c.utc_seconds(0)?;
    Ok(Some(match part {
        "dateTime" => {
            let TemporalArg::Atomic(time) = second else {
                return Ok(None);
            };
            let t = Calendar::parse(as_schema(time)?)?;
            if !c.zone.is_empty() && !t.zone.is_empty() && c.zone != t.zone {
                return Err(FORG0008);
            }
            if c.zone.is_empty() {
                c.zone = t.zone;
            }
            c.seconds = t.seconds;
            c.shift("dateTime", DT, Decimal::ZERO)?
        }
        "adjust" => {
            let zone = match second {
                TemporalArg::Absent => Some(ctx.implicit_timezone),
                TemporalArg::Empty => None,
                TemporalArg::Atomic(zone) => {
                    let delta = magnitude(as_schema(zone)?)?;
                    if delta.abs() > Decimal::from(MAX_TIMEZONE_SECONDS)
                        || !(delta % Decimal::from(MINUTE_I64)).is_zero()
                    {
                        return Err(FODT0003);
                    }
                    Some(
                        (delta / Decimal::from(MINUTE_I64))
                            .to_i16()
                            .ok_or(FODT0003)?,
                    )
                }
                TemporalArg::Invalid => return Err(XPTY0004),
            };
            let change = if !c.zone.is_empty() && zone.is_some() {
                Decimal::from(i32::from(zone.unwrap_or_default()) * MINUTE_I32) - off
            } else {
                Decimal::ZERO
            };
            let z = zone.map(zone_name).unwrap_or_default();
            c.zone = &z;
            c.shift(kind(v), DT, change)?
        }
        "year" => Integer(c.day.year().into()),
        "month" => Integer(c.day.month().into()),
        "day" => Integer(c.day.day().into()),
        "hours" => Integer(n / HOUR_I64),
        "minutes" => Integer(n / MINUTE_I64 % MINUTE_I64),
        "seconds" => Atomic::Decimal(c.seconds % Decimal::from(MINUTE_I64)),
        "timezone" if c.zone.is_empty() => return Ok(None),
        "timezone" => duration_value(DT, off)?,
        _ => return Err(XPTY0004),
    }))
}
