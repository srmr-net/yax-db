//! Keep common integer values inline and promote only when necessary.
use super::BigInt;
use crate::query::Atomic;
use rust_decimal::Decimal;
use num_traits::{Signed, ToPrimitive};

const DECIMAL_BASE: u32 = 10;
const DECIMAL_MANTISSA_BITS: u64 = 96;

impl Atomic {
    pub fn from_integer(n: BigInt) -> Self {
        match n.to_i64() {
            Some(i) => Self::Integer(i),
            None => Self::BigInteger(n),
        }
    }

    pub fn parse_integer(s: &str) -> Option<Self> {
        if let Ok(i) = s.parse() {
            return Some(Self::Integer(i));
        }
        // BigInt also accepts underscores, which XML Schema disallows.
        let digits = s.strip_prefix(['+', '-']).unwrap_or(s);
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        s.parse().ok().map(Self::from_integer)
    }

    pub fn as_integer(&self) -> Option<BigInt> {
        match self.primitive() {
            Self::Integer(i) => Some((*i).into()),
            Self::BigInteger(i) => Some(i.clone()),
            _ => None,
        }
    }
}

pub(super) fn decimal(n: &BigInt) -> Option<Decimal> {
    Decimal::try_from_i128_with_scale(n.to_i128()?, 0).ok()
}

pub(super) fn round(n: BigInt, places: u64, even: bool) -> Atomic {
    if places > n.bits() {
        return Atomic::Integer(0);
    }
    let unit = BigInt::from(DECIMAL_BASE).pow(places as u32);
    let mut q = &n / &unit;
    let twice = (&n % &unit).abs() * 2;
    if twice > unit || (twice == unit && if even { q.bit(0) } else { n.is_positive() }) {
        q += n.signum();
    }
    Atomic::from_integer(q * unit)
}

// Align finite decimal operands without narrowing an integer to 96 bits.
pub(super) fn aligned(a: &Atomic, b: &Atomic) -> Option<(BigInt, BigInt, u32)> {
    fn parts(n: &Atomic) -> Option<(BigInt, u32)> {
        match n {
            Atomic::Decimal(d) => Some((d.mantissa().into(), d.scale())),
            _ => Some((n.as_integer()?, 0)),
        }
    }
    let ((mut x, s), (mut y, t)) = (parts(a)?, parts(b)?);
    if s < t {
        x *= BigInt::from(DECIMAL_BASE).pow(t - s);
    }
    if t < s {
        y *= BigInt::from(DECIMAL_BASE).pow(s - t);
    }
    Some((x, y, s.max(t)))
}

// Compute the quotient before applying the bounded xs:decimal result type.
pub(super) fn quotient(x: BigInt, y: BigInt) -> Option<Decimal> {
    let mut scaled = x.abs() * BigInt::from(DECIMAL_BASE).pow(Decimal::MAX_SCALE);
    let divisor = y.abs();
    for scale in (0..=Decimal::MAX_SCALE).rev() {
        let mut q = &scaled / &divisor;
        if q.bits() <= DECIMAL_MANTISSA_BITS {
            let twice = (&scaled % &divisor) * 2;
            if twice > divisor || (twice == divisor && q.bit(0)) {
                q += 1;
            }
            if let Ok(d) = Decimal::try_from_i128_with_scale(q.to_i128()?, scale) {
                return Some(if x.sign() == y.sign() { d } else { -d }.normalize());
            }
        }
        scaled /= DECIMAL_BASE;
    }
    None
}
