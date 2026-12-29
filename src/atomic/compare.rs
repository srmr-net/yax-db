//! Pure atomic numeric conversions and value comparisons shared between
//! `schema` facet checks and `query` operators.
use super::CastError::{self, FOAR0002, FORG0001, XPTY0004};
use super::{Atomic, Decimal, construct, integer};
use base64::{Engine, engine::general_purpose::STANDARD};
use num_traits::ToPrimitive;
use std::cmp::Ordering;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug)]
pub(crate) struct CompareOptions {
    pub general: bool,
    pub tz: i16,
}

pub(crate) fn numeric(a: Atomic) -> Result<Atomic, CastError> {
    match a {
        Atomic::UntypedAtomic(s) => construct::parse_double(&s)
            .map(Atomic::Double)
            .ok_or(FORG0001),
        Atomic::Integer(_) | Atomic::BigInteger(_) | Atomic::Decimal(_) | Atomic::Double(_) => {
            Ok(a)
        }
        _ => Err(XPTY0004),
    }
}

pub(crate) fn double(n: &Atomic) -> Result<f64, CastError> {
    match n {
        Atomic::Integer(n) => Ok(*n as f64),
        Atomic::BigInteger(n) => n.to_f64().ok_or(FOAR0002),
        Atomic::Decimal(n) => n.to_f64().ok_or(FOAR0002),
        Atomic::Double(n) => Ok(*n),
        _ => Err(XPTY0004),
    }
}

pub(crate) fn decimal(n: &Atomic) -> Result<Decimal, CastError> {
    match n {
        Atomic::Integer(i) => Ok((*i).into()),
        Atomic::BigInteger(i) => integer::decimal(i).ok_or(FOAR0002),
        Atomic::Decimal(n) => Ok(*n),
        _ => Err(XPTY0004),
    }
}

pub(crate) fn promotes_to_float(a: &Atomic, b: &Atomic) -> bool {
    (a.type_name() == "float" || b.type_name() == "float")
        && !matches!(a.type_name(), "double" | "untypedAtomic")
        && !matches!(b.type_name(), "double" | "untypedAtomic")
}

// Value comparisons treat untyped values as strings. General comparisons
// convert them according to the other operand before existential matching.
fn convert(a: Atomic, b: &Atomic, general: bool) -> Result<Atomic, CastError> {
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
                return construct::construct(name, Atomic::UntypedAtomic(s), &HashMap::new())?
                    .pop()
                    .ok_or(XPTY0004);
            }
            Atomic::Boolean(_) => {
                return match s.trim() {
                    "true" | "1" => Ok(Atomic::Boolean(true)),
                    "false" | "0" => Ok(Atomic::Boolean(false)),
                    _ => Err(FORG0001),
                };
            }
            _ => {}
        }
    }
    Ok(Atomic::String(s))
}

pub(crate) fn compare(
    op: &str,
    a: Atomic,
    b: Atomic,
    opts: CompareOptions,
    cmp_str: impl Fn(&str, &str) -> Ordering,
) -> Result<bool, CastError> {
    use Ordering::{Equal, Greater, Less};
    let promote_float = promotes_to_float(&a, &b);
    let (a, b) = (a.into_primitive(), b.into_primitive());
    let a = convert(a, &b, opts.general)?;
    let b = convert(b, &a, opts.general)?;
    let cmp = match (&a, &b) {
        (Atomic::String(x), Atomic::String(y)) => Some(cmp_str(x, y)),
        (Atomic::Boolean(x), Atomic::Boolean(y)) => Some(x.cmp(y)),
        (Atomic::QName(x), Atomic::QName(y)) => {
            return match op {
                "=" | "eq" => Ok(x == y),
                "!=" | "ne" => Ok(x != y),
                _ => Err(XPTY0004),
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
                Some(
                    STANDARD
                        .decode(&x.lexical)
                        .map_err(|_| XPTY0004)?
                        .cmp(&STANDARD.decode(&y.lexical).map_err(|_| XPTY0004)?),
                )
            }
        }
        (Atomic::Schema(x), Atomic::Schema(y)) => {
            Some(construct::temporal::compare(op, x, y, opts.tz)?)
        }
        (Atomic::BigInteger(_), _) | (_, Atomic::BigInteger(_)) => {
            let (x, y, _) = integer::aligned(&a, &b).ok_or(XPTY0004)?;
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
        _ => return Err(XPTY0004),
    })
}
