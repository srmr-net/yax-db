use super::schema::temporal;
use super::{BigInt, CastError, Collation, ErrorCode, axes, functions, integer, schema};
use super::ErrorCode::{FOAR0001, FOAR0002, FOCA0005, FODT0001, FODT0002, FORG0001, FOTY0012, XPTY0004};
use crate::atomic::compare::{self as atomic_cmp, CompareOptions, promotes_to_float};
use crate::query::{Atomic, Item, Sequence};
use rust_decimal::Decimal;
use num_traits::FromPrimitive;

pub(super) type Fault = (ErrorCode, &'static str);
type Result<T> = std::result::Result<T, Fault>;
pub(super) const TYPE: Fault = (XPTY0004, "incompatible operand types");
pub(super) const MATH: Fault = (FOAR0002, "numeric overflow");
const ZERO: Fault = (FOAR0001, "division by zero");
const LEXICAL: Fault = (FORG0001, "invalid lexical value");

fn cast_fault(code: CastError) -> Fault {
    match ErrorCode::from(code) {
        XPTY0004 => TYPE,
        FOAR0001 => ZERO,
        FOAR0002 => MATH,
        FORG0001 => LEXICAL,
        FODT0001 => (FODT0001, "calendar overflow"),
        FODT0002 => (FODT0002, "duration overflow"),
        FOCA0005 => (FOCA0005, "NaN duration factor"),
        other => (other, "invalid operand"),
    }
}

pub(super) fn atomize(item: &Item<'_>) -> Result<Atomic> {
    item.atomize().map_err(|code| {
        (
            code,
            if code == FOTY0012 {
                "element has no typed value"
            } else {
                "cannot atomize a function item"
            },
        )
    })
}

pub(super) fn single(seq: &[Item<'_>]) -> Result<Option<Atomic>> {
    match functions::collections::expand(seq).as_ref() {
        [] => Ok(None),
        [item] => atomize(item).map(Some),
        _ => Err((XPTY0004, "expected at most one item")),
    }
}

pub(super) fn numeric(a: Atomic) -> Result<Atomic> {
    atomic_cmp::numeric(a).map_err(cast_fault)
}
pub(super) fn double(n: &Atomic) -> Result<f64> {
    atomic_cmp::double(n).map_err(cast_fault)
}
fn decimal(n: &Atomic) -> Result<Decimal> {
    atomic_cmp::decimal(n).map_err(cast_fault)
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
            // xs:decimal has a single zero, including when later cast to float.
            Atomic::Decimal(n) if n.is_zero() => Atomic::Decimal(Decimal::ZERO),
            Atomic::Decimal(n) => Atomic::Decimal(-n),
            Atomic::Double(f) => Atomic::Double(-f),
            _ => return Err(TYPE),
        }
    };
    Ok(vec![Item::Atomic(value)])
}

const ZERO_F32: f32 = 0.0;
const ZERO_F64: f64 = 0.0;
const DECIMAL_BASE: u32 = 10;

pub(super) fn arithmetic(op: &str, a: Atomic, b: Atomic, tz: i16) -> Result<Atomic> {
    if matches!(a.primitive(), Atomic::Schema(_)) || matches!(b.primitive(), Atomic::Schema(_)) {
        return temporal::arithmetic(op, a.into_primitive(), b.into_primitive(), tz)
            .map_err(cast_fault);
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
            "idiv" if y == ZERO_F32 => return Err(ZERO),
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
        if op == "idiv" && y == ZERO_F64 {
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
        return integer::quotient(result, BigInt::from(DECIMAL_BASE).pow(scale))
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

pub(super) fn compare(
    op: &str,
    a: Atomic,
    b: Atomic,
    (general, tz): (bool, i16),
    collation: &Collation,
) -> Result<bool> {
    atomic_cmp::compare(
        op,
        a,
        b,
        CompareOptions { general, tz },
        |x, y| collation.compare(x, y),
    )
    .map_err(cast_fault)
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
                    Atomic::Boolean(compare(op, x, y, (false, tz), collation)?)
                }
                _ => arithmetic(op, x, y, tz)?,
            }
        }
    };
    Ok(vec![Item::Atomic(atom)])
}
