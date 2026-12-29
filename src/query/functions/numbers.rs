use super::{Atomic, Collation, DynamicContext, Fault, Item, MATH, Result, Sequence, TYPE, atomize, double, integer, numeric, operators, resolve_collation, schema, single};
use crate::query::{ErrorCode::{FORG0006, XPTY0004}, HashMap};
use rust_decimal::{Decimal, RoundingStrategy};

const NEG_HALF: f64 = -0.5;
const DECIMAL_MIN_PRECISION: i64 = -29;
const DECIMAL_BASE: u128 = 10;
const DECIMAL_HALF_DIGIT: u32 = 5;
const DECIMAL_MAX_EXP: u32 = 28;
const DOUBLE_MAX_PRECISION: i64 = 323;
const DOUBLE_MIN_PRECISION: i64 = -308;
const DOUBLE_DECIMAL_BASE: f64 = 10.0;
const DOUBLE_SIGNIFICAND_BITS: i32 = 52;
const RANK_DOUBLE: u8 = 3;

pub(super) fn round(n: f64, even: bool) -> f64 {
    if even {
        n.round_ties_even()
    } else if n.fract() == NEG_HALF {
        n.ceil()
    } else {
        n.round()
    }
}

fn rounded_decimal(d: Decimal, p: i64, even: bool) -> Result<Decimal> {
    if p >= d.scale() as i64 {
        return Ok(d);
    }
    if p < DECIMAL_MIN_PRECISION {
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
    if p == DECIMAL_MIN_PRECISION {
        let midpoint = Decimal::from(DECIMAL_HALF_DIGIT) * Decimal::from(DECIMAL_BASE.pow(DECIMAL_MAX_EXP));
        return if d.abs() > midpoint || (!even && d == midpoint) {
            Err(MATH)
        } else {
            Ok(Decimal::ZERO)
        };
    }
    let scale = Decimal::from(DECIMAL_BASE.pow((-p) as u32));
    (d / scale)
        .round_dp_with_strategy(0, strategy)
        .checked_mul(scale)
        .ok_or(MATH)
}

fn rounded_double(n: f64, p: i64, even: bool) -> f64 {
    if !n.is_finite() || n == crate::query::ZERO_F64 || p > DOUBLE_MAX_PRECISION {
        return n;
    }
    if p < DOUBLE_MIN_PRECISION {
        return 0f64.copysign(n);
    }
    let scale = DOUBLE_DECIMAL_BASE.powi(p.unsigned_abs() as i32);
    if p < 0 {
        return round(n / scale, even) * scale;
    }
    let shifted = n * scale;
    if !shifted.is_finite() || shifted.abs() >= 2f64.powi(DOUBLE_SIGNIFICAND_BITS) {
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
        n @ (Atomic::Integer(_) | Atomic::BigInteger(_)) => match name {
            "abs" => Atomic::from_integer(num_traits::Signed::abs(&n.as_integer().ok_or(TYPE)?)),
            _ if p >= 0 => n,
            _ => crate::query::integer::round(n.as_integer().ok_or(TYPE)?, p.unsigned_abs(), even),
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
        _ => return Err(TYPE),
    };
    if float {
        return Ok(schema::construct("float", result, &HashMap::new())
            .map_err(|_| TYPE)?
            .pop());
    }
    Ok(Some(result))
}

const INVALID: Fault = (FORG0006, "incompatible aggregate values");

// The final numeric type depends on every item. Keep floating candidates
// alongside the exact reduction so a late double can promote earlier inputs
// individually, even if the intermediate decimal sum overflowed.
pub(in crate::query) struct Aggregate<'n> {
    name: &'n str,
    tz: i16,
    collation: Collation,
    count: u64,
    exact: Result<Option<Atomic>>,
    floats: Option<(f64, f64)>,
    promotion: u8,
    all_uri: bool,
    months: Option<i64>,
}

impl<'n> Aggregate<'n> {
    pub(in crate::query) fn new(
        name: &'n str,
        args: &[Sequence<'_>],
        ctx: &DynamicContext<'_>,
        default: &Collation,
    ) -> Result<Self> {
        let collation = if matches!(name, "min" | "max") {
            resolve_collation(args.first(), default, ctx)?
        } else {
            Collation::Codepoint
        };
        Ok(Self {
            name,
            tz: ctx.implicit_timezone,
            collation,
            count: 0,
            exact: Ok(None),
            floats: None,
            promotion: 0,
            all_uri: true,
            months: None,
        })
    }

    pub(in crate::query) fn push(&mut self, item: &Item<'_>) -> Result<()> {
        let select = matches!(self.name, "min" | "max");
        let mut a = atomize(item)?;
        if matches!(a, Atomic::UntypedAtomic(_)) {
            a = numeric(a)?;
        }
        if !select && a.type_name() == "yearMonthDuration" {
            if self.count > 0 && self.months.is_none() {
                return Err(INVALID);
            }
            self.months = Some(
                schema::temporal::add_months(self.months.unwrap_or(0), &a)
                    .map_err(|code| (code.into(), "invalid year-month duration sum"))?,
            );
            self.count += 1;
            return Ok(());
        }
        if self.months.is_some() {
            return Err(INVALID);
        }
        let rank = match a.primitive() {
            Atomic::Double(_) if a.type_name() == "float" => 2,
            Atomic::Double(_) => RANK_DOUBLE,
            Atomic::Decimal(_) => 1,
            Atomic::Integer(_) | Atomic::BigInteger(_) => 0,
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
        };
        let numeric = matches!(
            a.primitive(),
            Atomic::Integer(_) | Atomic::BigInteger(_) | Atomic::Decimal(_) | Atomic::Double(_)
        );
        if self.count != 0 && self.floats.is_some() != numeric {
            return Err(INVALID);
        }
        self.count += 1;
        self.all_uri &= a.type_name() == "anyURI";
        self.promotion = self.promotion.max(rank);
        if numeric {
            let d = double(a.primitive())?;
            let f = d as f32 as f64;
            let reduce = |prev: f64, v: f64| match self.name {
                "min" => {
                    if v.is_nan() || v < prev {
                        v
                    } else {
                        prev
                    }
                }
                "max" => {
                    if v.is_nan() || v > prev {
                        v
                    } else {
                        prev
                    }
                }
                _ => prev + v,
            };
            self.floats = Some(match self.floats {
                Some((x, y)) => (reduce(x, f), reduce(y, d)),
                None => (f, d),
            });
            if self.promotion >= 2 {
                return Ok(());
            }
        }
        let Ok(previous) = &mut self.exact else {
            return Ok(());
        };
        let Some(prev) = previous.take() else {
            *previous = Some(a);
            return Ok(());
        };
        let combined = if select {
            let op = if self.name == "min" { "lt" } else { "gt" };
            operators::compare(op, a.clone(), prev.clone(), (false, self.tz), &self.collation)
                .map(|better| if better { a } else { prev })
        } else {
            operators::arithmetic("+", prev, a, self.tz)
        };
        match combined {
            Ok(v) => self.exact = Ok(Some(v)),
            Err(e) if numeric && e == MATH => self.exact = Err(e),
            Err((XPTY0004, _)) => return Err(INVALID),
            Err(e) => return Err(e),
        }
        Ok(())
    }

    pub(in crate::query) fn finish(self, args: &[Sequence<'_>]) -> Result<Option<Atomic>> {
        if self.count == 0 {
            return match (self.name, args.first()) {
                ("sum", Some(z)) => single(z),
                ("sum", None) => Ok(Some(Atomic::Integer(0))),
                _ => Ok(None),
            };
        }
        let mut result = if let Some(months) = self.months {
            schema::temporal::month_total(months)
                .map_err(|code| (code.into(), "invalid year-month duration sum"))?
        } else if self.promotion >= 2 {
            let Some((f, d)) = self.floats else {
                return Err(INVALID);
            };
            Atomic::Double(if self.promotion == 2 { f } else { d })
        } else {
            let Some(v) = self.exact? else {
                return Ok(None);
            };
            v
        };
        if self.promotion == 1
            && let Some(i) = result.as_integer()
        {
            result = Atomic::Decimal(crate::query::integer::decimal(&i).ok_or(MATH)?);
        }
        if result.type_name() == "anyURI" && !self.all_uri {
            result = result.into_primitive();
        }
        if self.name == "avg" {
            result = operators::arithmetic(
                "div",
                result,
                Atomic::from_integer(self.count.into()),
                self.tz,
            )?;
        }
        if self.promotion == 2 {
            return Ok(schema::construct("float", result, &HashMap::new())
                .map_err(|_| TYPE)?
                .pop());
        }
        Ok(Some(result))
    }
}
