use super::*;
use rust_decimal::{RoundingStrategy, prelude::ToPrimitive};

pub(super) fn round(n: f64, even: bool) -> f64 {
    if even {
        n.round_ties_even()
    } else if n.fract() == -0.5 {
        n.ceil()
    } else {
        n.round()
    }
}

fn rounded_decimal(d: Decimal, p: i64, even: bool) -> Result<Decimal> {
    if p >= d.scale() as i64 {
        return Ok(d);
    }
    if p < -29 {
        return Ok(Decimal::ZERO);
    }
    let strategy = if even {
        RoundingStrategy::MidpointNearestEven
    } else if d.is_sign_negative() {
        RoundingStrategy::MidpointTowardZero
    } else {
        RoundingStrategy::MidpointAwayFromZero
    };
    if p >= 0 {
        return Ok(d.round_dp_with_strategy(p as u32, strategy));
    }
    if p == -29 {
        return if d.abs() > Decimal::from(5) * Decimal::from(10u128.pow(28))
            || (!even && d == Decimal::from(5) * Decimal::from(10u128.pow(28)))
        {
            Err(MATH)
        } else {
            Ok(Decimal::ZERO)
        };
    }
    let scale = Decimal::from(10u128.pow((-p) as u32));
    (d / scale)
        .round_dp_with_strategy(0, strategy)
        .checked_mul(scale)
        .ok_or(MATH)
}

fn rounded_double(n: f64, p: i64, even: bool) -> f64 {
    if !n.is_finite() || n == 0. || p > 323 {
        return n;
    }
    if p < -308 {
        return 0f64.copysign(n);
    }
    let scale = 10f64.powi(p.unsigned_abs() as i32);
    if p < 0 {
        return round(n / scale, even) * scale;
    }
    let shifted = n * scale;
    if !shifted.is_finite() || shifted.abs() >= 2f64.powi(52) {
        n
    } else {
        round(shifted, even) / scale
    }
}

pub(super) fn scalar(
    name: &str,
    items: &[Item<'_>],
    args: &[Sequence<'_>],
) -> Result<Option<Atomic>> {
    let p = args.first().map(|a| integer(a)).transpose()?.unwrap_or(0);
    let Some(a) = single(items)? else {
        return Ok((name == "number").then_some(Atomic::Double(f64::NAN)));
    };
    if name == "number" {
        return Ok(Some(
            schema::construct("double", a, &HashMap::new())
                .ok()
                .and_then(|mut v| v.pop())
                .unwrap_or(Atomic::Double(f64::NAN)),
        ));
    }
    let float = a.type_name() == "float";
    let even = name == "round-half-to-even";
    let result = match numeric(a.into_primitive())? {
        Atomic::Integer(i) => match name {
            "abs" if i == i64::MIN => Atomic::Decimal(Decimal::from(i).abs()),
            "abs" => Atomic::Integer(i.abs()),
            _ if p >= 0 => Atomic::Integer(i),
            _ => Atomic::Integer(rounded_decimal(i.into(), p, even)?.to_i64().ok_or(MATH)?),
        },
        Atomic::Decimal(d) => Atomic::Decimal(match name {
            "abs" => d.abs(),
            "floor" => d.floor(),
            "ceiling" => d.ceil(),
            _ => rounded_decimal(d, p, even)?,
        }),
        Atomic::Double(n) => Atomic::Double(match name {
            "abs" => n.abs(),
            "floor" => n.floor(),
            "ceiling" => n.ceil(),
            _ => rounded_double(n, p, even),
        }),
        _ => unreachable!(),
    };
    if float {
        return Ok(schema::construct("float", result, &HashMap::new())
            .map_err(|_| TYPE)?
            .pop());
    }
    Ok(Some(result))
}

const INVALID: Fault = (FORG0006, "incompatible aggregate values");

pub(super) fn aggregate(
    name: &str,
    items: &[Item<'_>],
    args: &[Sequence<'_>],
    tz: i16,
) -> Result<Option<Atomic>> {
    let select = matches!(name, "min" | "max");
    let collation = if select {
        Collation::parse(args.first())?
    } else {
        Collation::Codepoint
    };
    if items.is_empty() {
        return match (name, args.first()) {
            ("sum", Some(z)) => single(z),
            ("sum", None) => Ok(Some(Atomic::Integer(0))),
            _ => Ok(None),
        };
    }
    let mut values = Vec::with_capacity(items.len());
    let mut promotion = 0;
    let mut all_uri = true;
    for item in items {
        let a = item.atomize();
        all_uri &= a.type_name() == "anyURI";
        let float = a.type_name() == "float";
        let a = match a {
            v @ Atomic::UntypedAtomic(_) => numeric(v)?,
            v => v,
        };
        promotion = promotion.max(match a.primitive() {
            Atomic::Double(_) if float => 2,
            Atomic::Double(_) => 3,
            Atomic::Decimal(_) => 1,
            Atomic::Integer(_) => 0,
            _ if matches!(a.type_name(), "yearMonthDuration" | "dayTimeDuration") => 0,
            _ if select
                && matches!(
                    a.primitive().type_name(),
                    "string"
                        | "boolean"
                        | "date"
                        | "dateTime"
                        | "dateTimeStamp"
                        | "time"
                        | "base64Binary"
                        | "hexBinary"
                ) =>
            {
                0
            }
            _ => return Err(INVALID),
        });
        values.push(a);
    }
    if !select && values[0].type_name() == "yearMonthDuration" {
        let total = schema::temporal::sum_months(&values)
            .map_err(|code| (code, "invalid year-month duration sum"))?;
        return if name == "avg" {
            operators::arithmetic("div", total, Atomic::Integer(items.len() as i64), tz).map(Some)
        } else {
            Ok(Some(total))
        };
    }
    let mut acc: Option<Atomic> = None;
    for mut v in values {
        if !select
            || promotion >= 2
            || (promotion == 1 && matches!(v.primitive(), Atomic::Integer(_)))
            || (v.type_name() == "anyURI" && !all_uri)
        {
            v = v.into_primitive();
        }
        if promotion >= 2 {
            let n = double(&v).map_err(|_| INVALID)?;
            v = Atomic::Double(if promotion == 2 { n as f32 as f64 } else { n });
        } else if promotion == 1
            && let Atomic::Integer(i) = v
        {
            v = Atomic::Decimal(i.into())
        }
        let Some(prev) = acc else {
            acc = Some(v);
            continue;
        };
        let aggregate_error = |e: Fault| if e.0 == XPTY0004 { INVALID } else { e };
        acc = Some(if select {
            let op = if name == "min" { "lt" } else { "gt" };
            let better = match (v.primitive(), prev.primitive()) {
                (Atomic::String(a), Atomic::String(b)) => {
                    let order = collation.key(a).cmp(&collation.key(b));
                    if name == "min" {
                        order.is_lt()
                    } else {
                        order.is_gt()
                    }
                }
                _ => operators::compare(op, v.clone(), prev.clone(), false, tz)
                    .map_err(aggregate_error)?,
            };
            if better || matches!(v,Atomic::Double(n) if n.is_nan()) {
                v
            } else {
                prev
            }
        } else {
            operators::arithmetic("+", prev, v, tz).map_err(aggregate_error)?
        });
    }
    let mut result = acc.unwrap();
    if name == "avg" {
        result = operators::arithmetic("div", result, Atomic::Integer(items.len() as i64), tz)?
    }
    if promotion == 2 {
        return Ok(schema::construct("float", result, &HashMap::new())
            .map_err(|_| TYPE)?
            .pop());
    }
    Ok(Some(result))
}
