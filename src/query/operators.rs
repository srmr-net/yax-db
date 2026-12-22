use super::schema::temporal;
use super::*;
use num_traits::{FromPrimitive, ToPrimitive};
use std::cmp::Ordering;

pub(super) type Fault = (ErrorCode, &'static str);
type Result<T> = std::result::Result<T, Fault>;
pub(super) const TYPE: Fault = (XPTY0004, "incompatible operand types");
pub(super) const MATH: Fault = (FOAR0002, "numeric overflow");
const ZERO: Fault = (FOAR0001, "division by zero");
const LEXICAL: Fault = (FORG0001, "invalid lexical value");

fn temporal_error(code: ErrorCode) -> Fault {
    match code {
        XPTY0004 => TYPE,
        FOAR0001 => ZERO,
        FODT0001 => (code, "calendar overflow"),
        FODT0002 => (code, "duration overflow"),
        FOCA0005 => (code, "NaN duration factor"),
        _ => (code, "invalid temporal value"),
    }
}

pub(super) fn atomize(item: &Item<'_>) -> Result<Atomic> {
    item.atomize()
        .map_err(|code| (code, "cannot atomize a function item"))
}

pub(super) fn single(seq: &[Item<'_>]) -> Result<Option<Atomic>> {
    match functions::collections::expand(seq).as_ref() {
        [] => Ok(None),
        [item] => atomize(item).map(Some),
        _ => Err((XPTY0004, "expected at most one item")),
    }
}

pub(super) fn numeric(a: Atomic) -> Result<Atomic> {
    match a {
        Atomic::UntypedAtomic(s) => schema::parse_double(&s).map(Atomic::Double).ok_or(LEXICAL),
        Atomic::Integer(_) | Atomic::BigInteger(_) | Atomic::Decimal(_) | Atomic::Double(_) => {
            Ok(a)
        }
        _ => Err(TYPE),
    }
}
pub(super) fn double(n: &Atomic) -> Result<f64> {
    match n {
        Atomic::Integer(n) => Ok(*n as f64),
        Atomic::BigInteger(n) => n.to_f64().ok_or(MATH),
        Atomic::Decimal(n) => n.to_f64().ok_or(MATH),
        Atomic::Double(n) => Ok(*n),
        _ => Err(TYPE),
    }
}
fn decimal(n: &Atomic) -> Result<Decimal> {
    match n {
        Atomic::Integer(i) => Ok((*i).into()),
        Atomic::BigInteger(i) => integer::decimal(i).ok_or(MATH),
        Atomic::Decimal(n) => Ok(*n),
        _ => Err(TYPE),
    }
}

pub(super) fn unary<'a>(negative: bool, seq: Sequence<'a>) -> Result<Sequence<'a>> {
    let Some(a) = single(&seq)? else {
        return Ok(vec![]);
    };
    if a.type_name() == "float" {
        let n = double(a.primitive())? as f32;
        return Ok(vec![Item::Atomic(schema::float(if negative {
            -n
        } else {
            n
        }))]);
    }
    let n = numeric(a.into_primitive())?;
    let value = if !negative {
        n
    } else {
        match n {
            Atomic::Integer(i) => i
                .checked_neg()
                .map(Atomic::Integer)
                .unwrap_or_else(|| Atomic::from_integer(-BigInt::from(i))),
            Atomic::BigInteger(i) => Atomic::from_integer(-i),
            Atomic::Decimal(n) => Atomic::Decimal(-n),
            Atomic::Double(f) => Atomic::Double(-f),
            _ => unreachable!(),
        }
    };
    Ok(vec![Item::Atomic(value)])
}

fn promotes_to_float(a: &Atomic, b: &Atomic) -> bool {
    (a.type_name() == "float" || b.type_name() == "float")
        && !matches!(a.type_name(), "double" | "untypedAtomic")
        && !matches!(b.type_name(), "double" | "untypedAtomic")
}

pub(super) fn arithmetic(op: &str, a: Atomic, b: Atomic, tz: i16) -> Result<Atomic> {
    if matches!(a.primitive(), Atomic::Schema(_)) || matches!(b.primitive(), Atomic::Schema(_)) {
        return temporal::arithmetic(op, a.into_primitive(), b.into_primitive(), tz)
            .map_err(temporal_error);
    }
    let float = promotes_to_float(&a, &b);
    let (a, b) = (numeric(a.into_primitive())?, numeric(b.into_primitive())?);
    if float {
        let (x, y) = (double(&a)? as f32, double(&b)? as f32);
        return Ok(schema::float(match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x * y,
            "div" => x / y,
            "mod" => x % y,
            "idiv" if y == 0.0 => return Err(ZERO),
            "idiv" => {
                return BigInt::from_f32(x / y)
                    .map(Atomic::from_integer)
                    .ok_or(MATH);
            }
            _ => return Err(TYPE),
        }));
    }
    if let (Atomic::Integer(x), Atomic::Integer(y)) = (&a, &b)
        && op != "div"
    {
        if *y == 0 && matches!(op, "mod" | "idiv") {
            return Err(ZERO);
        }
        if let Some(i) = match op {
            "+" => x.checked_add(*y),
            "-" => x.checked_sub(*y),
            "*" => x.checked_mul(*y),
            "mod" => x.checked_rem(*y),
            "idiv" => x.checked_div(*y),
            _ => None,
        } {
            return Ok(Atomic::Integer(i));
        }
    }
    if matches!(a, Atomic::Double(_)) || matches!(b, Atomic::Double(_)) {
        let (x, y) = (double(&a)?, double(&b)?);
        if op == "idiv" && y == 0.0 {
            return Err(ZERO);
        }
        return Ok(Atomic::Double(match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x * y,
            "div" => x / y,
            "mod" => x % y,
            "idiv" => {
                return BigInt::from_f64(x / y)
                    .map(Atomic::from_integer)
                    .ok_or(MATH);
            }
            _ => return Err(TYPE),
        }));
    }
    if op == "idiv"
        || matches!(a, Atomic::BigInteger(_))
        || matches!(b, Atomic::BigInteger(_))
        || (op != "div" && matches!((&a, &b), (Atomic::Integer(_), Atomic::Integer(_))))
    {
        let (x, y, scale) = integer::aligned(&a, &b).ok_or(TYPE)?;
        if y == BigInt::ZERO && matches!(op, "div" | "idiv" | "mod") {
            return Err(ZERO);
        }
        if op == "idiv" {
            return Ok(Atomic::from_integer(x / y));
        }
        if op == "div" {
            return integer::quotient(x, y).map(Atomic::Decimal).ok_or(MATH);
        }
        let result = match op {
            "+" => x + y,
            "-" => x - y,
            "*" => x * y,
            "mod" => x % y,
            _ => return Err(TYPE),
        };
        if !matches!(a, Atomic::Decimal(_)) && !matches!(b, Atomic::Decimal(_)) {
            return Ok(Atomic::from_integer(result));
        }
        let scale = if op == "*" { scale * 2 } else { scale };
        return integer::quotient(result, BigInt::from(10).pow(scale))
            .map(Atomic::Decimal)
            .ok_or(MATH);
    }
    let (x, y) = (decimal(&a)?, decimal(&b)?);
    if y.is_zero() && matches!(op, "div" | "idiv" | "mod") {
        return Err(ZERO);
    }
    match op {
        "+" => x.checked_add(y),
        "-" => x.checked_sub(y),
        "*" => x.checked_mul(y),
        "div" => x.checked_div(y),
        "mod" => x.checked_rem(y),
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
            Atomic::Integer(_) | Atomic::BigInteger(_) | Atomic::Decimal(_) | Atomic::Double(_) => {
                return numeric(Atomic::UntypedAtomic(s));
            }
            Atomic::Schema(v) => {
                let name = if v.name == "dateTimeStamp" {
                    "dateTime"
                } else {
                    &v.name
                };
                return schema::construct(name, Atomic::UntypedAtomic(s), &HashMap::new())
                    .map_err(|code| (code, "invalid comparison operand"))?
                    .pop()
                    .ok_or(TYPE);
            }
            Atomic::Boolean(_) => {
                return match s.trim() {
                    "true" | "1" => Ok(Atomic::Boolean(true)),
                    "false" | "0" => Ok(Atomic::Boolean(false)),
                    _ => Err(LEXICAL),
                };
            }
            _ => {}
        }
    }
    Ok(Atomic::String(s))
}

pub(super) fn compare(
    op: &str,
    a: Atomic,
    b: Atomic,
    general: bool,
    tz: i16,
    collation: &Collation,
) -> Result<bool> {
    use Ordering::*;
    let promote_float = promotes_to_float(&a, &b);
    let (a, b) = (a.into_primitive(), b.into_primitive());
    let a = convert(a, &b, general)?;
    let b = convert(b, &a, general)?;
    let cmp = match (&a, &b) {
        (Atomic::String(x), Atomic::String(y)) => Some(collation.compare(x, y)),
        (Atomic::Boolean(x), Atomic::Boolean(y)) => Some(x.cmp(y)),
        (Atomic::QName(x), Atomic::QName(y)) => {
            return match op {
                "=" | "eq" => Ok(x == y),
                "!=" | "ne" => Ok(x != y),
                _ => Err(TYPE),
            };
        }
        _ if promote_float => (double(&a)? as f32).partial_cmp(&(double(&b)? as f32)),
        (Atomic::Double(_), _) | (_, Atomic::Double(_)) => double(&a)?.partial_cmp(&double(&b)?),
        (Atomic::Schema(x), Atomic::Schema(y))
            if x.name == y.name && matches!(x.name.as_str(), "base64Binary" | "hexBinary") =>
        {
            if x.name == "hexBinary" {
                Some(x.lexical.cmp(&y.lexical))
            } else {
                use base64::{Engine, engine::general_purpose::STANDARD};
                Some(
                    STANDARD
                        .decode(&x.lexical)
                        .map_err(|_| TYPE)?
                        .cmp(&STANDARD.decode(&y.lexical).map_err(|_| TYPE)?),
                )
            }
        }
        (Atomic::Schema(x), Atomic::Schema(y)) => {
            Some(temporal::compare(op, x, y, tz).map_err(temporal_error)?)
        }
        (Atomic::BigInteger(_), _) | (_, Atomic::BigInteger(_)) => {
            let (x, y, _) = integer::aligned(&a, &b).ok_or(TYPE)?;
            Some(x.cmp(&y))
        }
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

pub(super) fn binary<'a>(
    op: &str,
    mut a: Sequence<'a>,
    b: Sequence<'a>,
    tz: i16,
    collation: &Collation,
) -> Result<Sequence<'a>> {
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
            let a = functions::collections::expand(&a);
            let b = functions::collections::expand(&b);
            for x in a.iter() {
                for y in b.iter() {
                    if compare(op, atomize(x)?, atomize(y)?, true, tz, collation)? {
                        return Ok(vec![Item::Atomic(Atomic::Boolean(true))]);
                    }
                }
            }
            Atomic::Boolean(false)
        }
        "||" => {
            let string = |s: &[Item<'_>]| {
                Ok::<_, Fault>(single(s)?.map(|a| a.string_value()).unwrap_or_default())
            };
            Atomic::String(string(&a)? + &string(&b)?)
        }
        _ => {
            let (Some(x), Some(y)) = (single(&a)?, single(&b)?) else {
                return Ok(vec![]);
            };
            match op {
                "eq" | "ne" | "lt" | "le" | "gt" | "ge" => {
                    Atomic::Boolean(compare(op, x, y, false, tz, collation)?)
                }
                "to" => {
                    let bound = |v: Atomic| match v.into_primitive() {
                        Atomic::UntypedAtomic(s) => {
                            Atomic::parse_integer(s.trim_matches([' ', '\t', '\n', '\r']))
                                .and_then(|a| a.as_integer())
                                .ok_or(LEXICAL)
                        }
                        n => n.as_integer().ok_or(TYPE),
                    };
                    let (lo, hi) = (bound(x)?, bound(y)?);
                    if hi < lo {
                        return Ok(vec![]);
                    }
                    let len = (&hi - &lo)
                        .to_usize()
                        .filter(|n| *n < 1_000_000)
                        .ok_or((Unsupported, "materialized range exceeds one million items"))?;
                    if let (Some(x), Some(y)) = (lo.to_i64(), hi.to_i64()) {
                        return Ok((x..=y).map(|n| Item::Atomic(Atomic::Integer(n))).collect());
                    }
                    return Ok((0..=len)
                        .map(|i| Item::Atomic(Atomic::from_integer(&lo + i)))
                        .collect());
                }
                _ => arithmetic(op, x, y, tz)?,
            }
        }
    };
    Ok(vec![Item::Atomic(atom)])
}
