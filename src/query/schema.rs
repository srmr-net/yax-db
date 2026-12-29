//! XML Schema constructor functions. Resolve names at compile time and
//! atomize the optional argument before casting it at evaluation time.
pub(super) mod temporal;
use super::{BigInt, ErrorCode, HashMap, integer};
use super::ErrorCode::{FOCA0001, FOCA0002, FONS0004, FORG0001, XPTY0004};
use crate::query::{Atomic, SchemaValue};
use crate::import::ncname;
use base64::{Engine, engine::general_purpose::STANDARD};
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};

type Cast<T> = Result<T, ErrorCode>;
const SPACE: [char; 4] = [' ', '\t', '\n', '\r'];
const ZERO_F32: f32 = 0.0;
const SCIENTIFIC_MIN_F32: f32 = 1e-6;
const SCIENTIFIC_MAX_F32: f32 = 1e6;
const MAX_LANGUAGE_SUBTAG_LEN: usize = 8;

fn bounds(name: &str) -> Option<(i128, i128)> {
    Some(match name {
        "integer" => (i128::MIN, i128::MAX),
        "positiveInteger" => (1, i128::MAX),
        "nonNegativeInteger" => (0, i128::MAX),
        "negativeInteger" => (i128::MIN, -1),
        "nonPositiveInteger" => (i128::MIN, 0),
        "long" => (i64::MIN.into(), i64::MAX.into()),
        "int" => (i32::MIN.into(), i32::MAX.into()),
        "short" => (i16::MIN.into(), i16::MAX.into()),
        "byte" => (i8::MIN.into(), i8::MAX.into()),
        "unsignedLong" => (0, u64::MAX.into()),
        "unsignedInt" => (0, u32::MAX.into()),
        "unsignedShort" => (0, u16::MAX.into()),
        "unsignedByte" => (0, u8::MAX.into()),
        _ => return None,
    })
}

pub(super) fn known(name: &str) -> bool {
    bounds(name).is_some()
        || matches!(
            name,
            "string"
                | "untypedAtomic"
                | "normalizedString"
                | "token"
                | "language"
                | "NMTOKEN"
                | "Name"
                | "NCName"
                | "ID"
                | "IDREF"
                | "ENTITY"
                | "NMTOKENS"
                | "IDREFS"
                | "ENTITIES"
                | "boolean"
                | "decimal"
                | "float"
                | "double"
                | "numeric"
                | "anyURI"
                | "QName"
                | "base64Binary"
                | "hexBinary"
                | "date"
                | "time"
                | "dateTime"
                | "dateTimeStamp"
                | "gDay"
                | "gMonth"
                | "gYear"
                | "gYearMonth"
                | "gMonthDay"
                | "duration"
                | "dayTimeDuration"
                | "yearMonthDuration"
                | "error"
        )
}

pub(super) fn derived(name: &str, lexical: String, primitive: Option<Atomic>) -> Atomic {
    Atomic::Schema(SchemaValue {
        restrictions: Default::default(),
        name: name.into(),
        lexical,
        primitive: primitive.map(Box::new),
    })
}

pub(super) fn parse_double(s: &str) -> Option<f64> {
    match s.trim_matches(SPACE) {
        "INF" | "+INF" => Some(f64::INFINITY),
        "-INF" => Some(f64::NEG_INFINITY),
        "NaN" => Some(f64::NAN),
        s if s
            .bytes()
            .all(|c| c.is_ascii_digit() || b"+-.eE".contains(&c)) =>
        {
            s.parse().ok()
        }
        _ => None,
    }
}

fn integer(name: &str, v: &Atomic, lo: i128, hi: i128) -> Cast<Atomic> {
    let base = match v {
        Atomic::Integer(_) | Atomic::BigInteger(_) => v.clone(),
        Atomic::Boolean(b) => Atomic::Integer(i64::from(*b)),
        Atomic::Decimal(d) => Atomic::from_integer(d.trunc().mantissa().into()),
        Atomic::Double(n) => Atomic::from_integer(BigInt::from_f64(*n).ok_or(FOCA0002)?),
        Atomic::String(s) | Atomic::UntypedAtomic(s) => {
            Atomic::parse_integer(s.trim_matches(SPACE)).ok_or(FORG0001)?
        }
        _ => return Err(XPTY0004),
    };
    if name == "integer" {
        return Ok(base);
    }
    let n = base.as_integer().unwrap();
    if (lo != i128::MIN && n < lo.into()) || (hi != i128::MAX && n > hi.into()) {
        return Err(FORG0001);
    }
    Ok(derived(name, n.to_string(), Some(base)))
}

fn numeric(name: &str, v: &Atomic) -> Cast<Atomic> {
    use Atomic::{BigInteger, Boolean, Decimal, Double, Integer, String, UntypedAtomic};
    if name == "decimal" {
        return Ok(Decimal(match v {
            Integer(n) => (*n).into(),
            BigInteger(n) => integer::decimal(n).ok_or(FOCA0001)?,
            Boolean(b) => i32::from(*b).into(),
            Decimal(d) => *d,
            Double(n) if !n.is_finite() => return Err(FOCA0002),
            Double(n) => super::Decimal::from_f64(*n).ok_or(FOCA0001)?,
            String(s) | UntypedAtomic(s) => {
                let s = s.trim_matches(SPACE);
                if !s.bytes().all(|c| c.is_ascii_digit() || b"+-.".contains(&c)) {
                    return Err(FORG0001);
                }
                super::Decimal::from_str_exact(s).map_err(|_| FORG0001)?
            }
            _ => return Err(XPTY0004),
        }));
    }
    let n = match v {
        String(s) | UntypedAtomic(s) => parse_double(s).ok_or(FORG0001)?,
        Integer(n) => *n as f64,
        BigInteger(n) => n.to_f64().ok_or(FOCA0002)?,
        Decimal(n) => n.to_f64().ok_or(FOCA0002)?,
        Boolean(b) => i32::from(*b) as f64,
        Double(n) => *n,
        _ => return Err(XPTY0004),
    };
    if name == "float" {
        Ok(float(n as f32))
    } else {
        Ok(Double(n))
    }
}

pub(super) fn float(f: f32) -> Atomic {
    let value = Atomic::Double(f as f64);
    let lexical = if !f.is_finite() {
        value.string_value()
    } else if f != ZERO_F32 && !(SCIENTIFIC_MIN_F32..SCIENTIFIC_MAX_F32).contains(&f.abs()) {
        let s = format!("{f:E}");
        if s.contains('.') {
            s
        } else {
            s.replace('E', ".0E")
        }
    } else {
        f.to_string()
    };
    derived("float", lexical, Some(value))
}

fn string_type(name: &str, s: &str) -> Cast<Atomic> {
    let value = if name == "normalizedString" {
        s.replace(['\r', '\n', '\t'], " ")
    } else {
        s.split(SPACE)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>()
            .join(" ")
    };
    let valid = match name {
        "NCName" | "ID" | "IDREF" | "ENTITY" => ncname(&value),
        "Name" => ncname(&value.replace(':', "_")),
        "NMTOKEN" => !value.is_empty() && ncname(&format!("_{}", value.replace(':', "_"))),
        "language" => value.split('-').enumerate().all(|(i, part)| {
            (1..=MAX_LANGUAGE_SUBTAG_LEN).contains(&part.len())
                && part
                    .bytes()
                    .all(|c| c.is_ascii_alphabetic() || i > 0 && c.is_ascii_digit())
        }),
        _ => true,
    };
    if !valid {
        return Err(FORG0001);
    }
    Ok(derived(name, value.clone(), Some(Atomic::String(value))))
}

pub(super) fn construct(
    name: &str,
    input: Atomic,
    ns: &HashMap<String, String>,
) -> Cast<Vec<Atomic>> {
    use Atomic::{BigInteger, Boolean, Decimal, Double, Integer, QName, String, UntypedAtomic};
    let lexical = input.string_value();
    let s = lexical.trim_matches(SPACE);
    let v = input.primitive();
    let from_string = matches!(v, String(_) | UntypedAtomic(_));
    if input.type_name() == "anyURI"
        && !matches!(
            name,
            "string"
                | "untypedAtomic"
                | "anyURI"
                | "normalizedString"
                | "token"
                | "language"
                | "Name"
                | "NCName"
                | "NMTOKEN"
                | "ID"
                | "IDREF"
                | "ENTITY"
        )
    {
        return Err(XPTY0004);
    }
    let value = match name {
        "error" => return Err(FORG0001),
        "string" => String(lexical),
        "untypedAtomic" => UntypedAtomic(lexical),
        "normalizedString" | "token" | "language" | "Name" | "NCName" | "NMTOKEN" | "ID"
        | "IDREF" | "ENTITY" => string_type(name, &lexical)?,
        "NMTOKENS" | "IDREFS" | "ENTITIES" => {
            if !from_string {
                return Err(XPTY0004);
            }
            if s.is_empty() {
                return Err(FORG0001);
            }
            let base = match name {
                "NMTOKENS" => "NMTOKEN",
                "IDREFS" => "IDREF",
                _ => "ENTITY",
            };
            return s
                .split(SPACE)
                .filter(|v| !v.is_empty())
                .map(|v| string_type(base, v))
                .collect();
        }
        "boolean" => Boolean(match v {
            Boolean(b) => *b,
            Integer(i) => *i != 0,
            BigInteger(i) => i != &BigInt::ZERO,
            Double(n) => *n != crate::query::ZERO_F64 && !n.is_nan(),
            Decimal(n) => !n.is_zero(),
            String(_) | UntypedAtomic(_) => match s {
                "true" | "1" => true,
                "false" | "0" => false,
                _ => return Err(FORG0001),
            },
            _ => return Err(XPTY0004),
        }),
        "numeric" if matches!(v, Integer(_) | BigInteger(_) | Decimal(_) | Double(_)) => input,
        "float" | "double" | "decimal" | "numeric" => numeric(name, v)?,
        "QName" if matches!(v, QName(_)) => input,
        "QName" if from_string => {
            let (prefix, local) = s.split_once(':').unwrap_or(("", s));
            if !ncname(local) || s.contains(':') && !ncname(prefix) {
                return Err(FORG0001);
            }
            let uri = match ns.get(prefix) {
                Some(uri) => uri.clone(),
                None if prefix.is_empty() => Default::default(),
                None => return Err(FONS0004),
            };
            let q = QName(super::QName {
                uri,
                local: local.into(),
            });
            if prefix.is_empty() {
                q
            } else {
                derived(name, s.into(), Some(q))
            }
        }
        "anyURI" if from_string => string_type(name, s)?,
        "base64Binary" | "hexBinary" => {
            let bytes = match input.type_name() {
                "hexBinary" => hex::decode(s).map_err(|_| FORG0001)?,
                "base64Binary" => STANDARD.decode(s).map_err(|_| FORG0001)?,
                _ if !from_string => return Err(XPTY0004),
                _ if name == "hexBinary" => hex::decode(s).map_err(|_| FORG0001)?,
                _ => STANDARD
                    .decode(s.replace(SPACE, ""))
                    .map_err(|_| FORG0001)?,
            };
            derived(
                name,
                if name == "hexBinary" {
                    hex::encode_upper(bytes)
                } else {
                    STANDARD.encode(bytes)
                },
                None,
            )
        }
        _ if bounds(name).is_some() => {
            let (lo, hi) = bounds(name).unwrap();
            integer(name, v, lo, hi)?
        }
        "QName" | "anyURI" => return Err(XPTY0004),
        _ => derived(
            name,
            temporal::cast(name, input.type_name(), s, from_string)?,
            None,
        ),
    };
    Ok(vec![value])
}
