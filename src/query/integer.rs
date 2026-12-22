//! Keep common integer values inline and promote only when necessary.
use super::*;
use num_traits::{Signed, ToPrimitive};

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
    let unit = BigInt::from(10).pow(places as u32);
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
        x *= BigInt::from(10).pow(t - s);
    }
    if t < s {
        y *= BigInt::from(10).pow(s - t);
    }
    Some((x, y, s.max(t)))
}

// Compute the quotient before applying the bounded xs:decimal result type.
pub(super) fn quotient(x: BigInt, y: BigInt) -> Option<Decimal> {
    let mut scaled = x.abs() * BigInt::from(10).pow(Decimal::MAX_SCALE);
    let divisor = y.abs();
    for scale in (0..=Decimal::MAX_SCALE).rev() {
        let mut q = &scaled / &divisor;
        if q.bits() <= 96 {
            let twice = (&scaled % &divisor) * 2;
            if twice > divisor || (twice == divisor && q.bit(0)) {
                q += 1;
            }
            if let Ok(d) = Decimal::try_from_i128_with_scale(q.to_i128()?, scale) {
                return Some(if x.sign() == y.sign() { d } else { -d }.normalize());
            }
        }
        scaled /= 10;
    }
    None
}

// A general comparison is existential. For a literal range the endpoints
// suffice, even when the sequence is too large to materialize.
pub(super) fn range_comparison(op: &str, left: &Expr, right: &Expr) -> Option<bool> {
    fn ungroup(mut e: &Expr) -> &Expr {
        while let Kind::Sequence(items) = &e.kind
            && let [inner] = items.as_slice()
        {
            e = inner;
        }
        e
    }
    fn literal(e: &Expr) -> Option<BigInt> {
        match &ungroup(e).kind {
            Kind::Literal(a) => a.as_integer(),
            Kind::Unary(negative, e) => literal(e).map(|n| if *negative { -n } else { n }),
            _ => None,
        }
    }
    let (range, scalar, reverse) = match (&ungroup(left).kind, &ungroup(right).kind) {
        (_, Kind::Binary(s, lo, hi)) if s == "to" => ((lo, hi), left, false),
        (Kind::Binary(s, lo, hi), _) if s == "to" => ((lo, hi), right, true),
        _ => return None,
    };
    let (x, lo, hi) = (literal(scalar)?, literal(range.0)?, literal(range.1)?);
    let found = match (op, reverse) {
        ("=", _) => lo <= x && x <= hi,
        ("!=", _) => lo != hi || x != lo,
        ("<", false) | (">", true) => x < hi,
        ("<=", false) | (">=", true) => x <= hi,
        (">", false) | ("<", true) => x > lo,
        (">=", false) | ("<=", true) => x >= lo,
        _ => return None,
    };
    Some(lo <= hi && found)
}
