use super::*;
use rust_decimal::prelude::ToPrimitive;
use std::cmp::Ordering;

type Result<T> = std::result::Result<T, &'static str>;
const TYPE: &str = "incompatible operand types";
const MATH: &str = "numeric overflow or division by zero";

fn single(seq: &[Item<'_>]) -> Result<Option<Atomic>> {
    match seq {
        [] => Ok(None),
        [item] => Ok(Some(item.atomize())),
        _ => Err("expected at most one item"),
    }
}

fn numeric(a: Atomic) -> Result<Atomic> {
    match a {
        Atomic::UntypedAtomic(s) => s.trim().parse().map(Atomic::Double).map_err(|_| TYPE),
        Atomic::Integer(_) | Atomic::Decimal(_) | Atomic::Double(_) => Ok(a),
        _ => Err(TYPE),
    }
}
fn double(n: &Atomic) -> Result<f64> {
    match n {
        Atomic::Integer(n) => Ok(*n as f64),
        Atomic::Decimal(n) => n.to_f64().ok_or(MATH),
        Atomic::Double(n) => Ok(*n),
        _ => Err(TYPE),
    }
}
fn decimal(n: &Atomic) -> Result<Decimal> {
    match n {
        Atomic::Integer(i) => Ok((*i).into()),
        Atomic::Decimal(n) => Ok(*n),
        _ => Err(TYPE),
    }
}

pub(super) fn unary<'a>(negative: bool, seq: Sequence<'a>) -> Result<Sequence<'a>> {
    let Some(a) = single(&seq)? else {
        return Ok(vec![]);
    };
    let n = numeric(a)?;
    let value = if !negative {
        n
    } else {
        match n {
            Atomic::Integer(i) => Atomic::Integer(i.checked_neg().ok_or(MATH)?),
            Atomic::Decimal(n) => Atomic::Decimal(-n),
            Atomic::Double(f) => Atomic::Double(-f),
            _ => unreachable!(),
        }
    };
    Ok(vec![Item::Atomic(value)])
}

fn arithmetic(op: &str, a: Atomic, b: Atomic) -> Result<Atomic> {
    let (a, b) = (numeric(a)?, numeric(b)?);
    if let (Atomic::Integer(x), Atomic::Integer(y)) = (&a, &b)
        && op != "div"
    {
        return match op {
            "+" => x.checked_add(*y),
            "-" => x.checked_sub(*y),
            "*" => x.checked_mul(*y),
            "mod" => x.checked_rem(*y),
            "idiv" => x.checked_div(*y),
            _ => None,
        }
        .map(Atomic::Integer)
        .ok_or(MATH);
    }
    if matches!(a, Atomic::Double(_)) || matches!(b, Atomic::Double(_)) {
        let (x, y) = (double(&a)?, double(&b)?);
        return Ok(Atomic::Double(match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x * y,
            "div" => x / y,
            "mod" => x % y,
            "idiv" => return (x / y).trunc().to_i64().map(Atomic::Integer).ok_or(MATH),
            _ => return Err(TYPE),
        }));
    }
    let (x, y) = (decimal(&a)?, decimal(&b)?);
    match op {
        "+" => x.checked_add(y),
        "-" => x.checked_sub(y),
        "*" => x.checked_mul(y),
        "div" => x.checked_div(y),
        "mod" => x.checked_rem(y),
        "idiv" => {
            return x
                .checked_div(y)
                .and_then(|v| v.trunc().to_i64())
                .map(Atomic::Integer)
                .ok_or(MATH);
        }
        _ => return Err(TYPE),
    }
    .map(Atomic::Decimal)
    .ok_or(MATH)
}

// Value comparisons treat untyped values as strings. General comparisons
// convert them according to the other operand before existential matching.
fn convert(a: Atomic, b: &Atomic, general: bool) -> Result<Atomic> {
    let Atomic::UntypedAtomic(s) = a else {
        return Ok(a);
    };
    if general {
        match b {
            Atomic::Integer(_) | Atomic::Decimal(_) | Atomic::Double(_) => {
                return numeric(Atomic::UntypedAtomic(s));
            }
            Atomic::Boolean(_) => {
                return match s.trim() {
                    "true" | "1" => Ok(Atomic::Boolean(true)),
                    "false" | "0" => Ok(Atomic::Boolean(false)),
                    _ => Err(TYPE),
                };
            }
            _ => {}
        }
    }
    Ok(Atomic::String(s))
}

fn compare(op: &str, a: Atomic, b: Atomic, general: bool) -> Result<bool> {
    use Ordering::*;
    let a = convert(a, &b, general)?;
    let b = convert(b, &a, general)?;
    let cmp = match (&a, &b) {
        (Atomic::String(x), Atomic::String(y)) => Some(x.cmp(y)),
        (Atomic::Boolean(x), Atomic::Boolean(y)) => Some(x.cmp(y)),
        (Atomic::QName(x), Atomic::QName(y)) => {
            return match op {
                "=" | "eq" => Ok(x == y),
                "!=" | "ne" => Ok(x != y),
                _ => Err(TYPE),
            };
        }
        (Atomic::Double(_), _) | (_, Atomic::Double(_)) => double(&a)?.partial_cmp(&double(&b)?),
        _ => Some(decimal(&a)?.cmp(&decimal(&b)?)),
    };
    Ok(match op {
        "=" | "eq" => cmp == Some(Equal),
        "!=" | "ne" => cmp != Some(Equal),
        "<" | "lt" => cmp == Some(Less),
        ">" | "gt" => cmp == Some(Greater),
        "<=" | "le" => matches!(cmp, Some(Less | Equal)),
        ">=" | "ge" => matches!(cmp, Some(Greater | Equal)),
        _ => return Err(TYPE),
    })
}

pub(super) fn binary<'a>(op: &str, mut a: Sequence<'a>, b: Sequence<'a>) -> Result<Sequence<'a>> {
    let atom = match op {
        "union" | "|" | "intersect" | "except" => {
            if a.iter().chain(&b).any(|i| !matches!(i, Item::Node(_))) {
                return Err(TYPE);
            }
            if matches!(op, "union" | "|") {
                a.extend(b)
            } else {
                let keys: std::collections::HashSet<_> = b
                    .iter()
                    .filter_map(|i| {
                        if let Item::Node(n) = i {
                            Some(n.order_key())
                        } else {
                            None
                        }
                    })
                    .collect();
                a.retain(|i|matches!(i,Item::Node(n) if keys.contains(&n.order_key())==(op=="intersect")));
            }
            axes::normalize(&mut a);
            return Ok(a);
        }
        "is" | "<<" | ">>" => {
            if a.is_empty() || b.is_empty() {
                return Ok(vec![]);
            }
            let ([Item::Node(x)], [Item::Node(y)]) = (a.as_slice(), b.as_slice()) else {
                return Err(TYPE);
            };
            Atomic::Boolean(match op {
                "is" => x == y,
                "<<" => x.order_key() < y.order_key(),
                _ => x.order_key() > y.order_key(),
            })
        }
        "=" | "!=" | "<" | ">" | "<=" | ">=" => {
            for x in &a {
                for y in &b {
                    if compare(op, x.atomize(), y.atomize(), true)? {
                        return Ok(vec![Item::Atomic(Atomic::Boolean(true))]);
                    }
                }
            }
            Atomic::Boolean(false)
        }
        "||" => {
            let string = |s: &[Item<'_>]| {
                Ok::<_, &'static str>(single(s)?.map(|a| a.string_value()).unwrap_or_default())
            };
            Atomic::String(string(&a)? + &string(&b)?)
        }
        _ => {
            let (Some(x), Some(y)) = (single(&a)?, single(&b)?) else {
                return Ok(vec![]);
            };
            match op {
                "eq" | "ne" | "lt" | "le" | "gt" | "ge" => {
                    Atomic::Boolean(compare(op, x, y, false)?)
                }
                "to" => {
                    let (Atomic::Integer(lo), Atomic::Integer(hi)) = (x, y) else {
                        return Err(TYPE);
                    };
                    if hi.saturating_sub(lo) >= 1_000_000 {
                        return Err("materialized range exceeds one million items");
                    }
                    return Ok((lo..=hi)
                        .map(|n| Item::Atomic(Atomic::Integer(n)))
                        .collect());
                }
                _ => arithmetic(op, x, y)?,
            }
        }
    };
    Ok(vec![Item::Atomic(atom)])
}
