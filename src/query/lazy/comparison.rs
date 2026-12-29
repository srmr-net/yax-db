//! Existential comparisons stop on the first matching pair.
use super::{Atomic, BigInt, Error, Item, Query, StepResult, Stream, operators};
use crate::query::schema;

impl Stream<'_> {
    pub(super) fn interval(&self) -> Option<(BigInt, BigInt)> {
        match self {
            Self::Range(r) if !r.is_empty() => {
                let distance = &r.len - 1u8;
                Some(if r.descending {
                    (&r.first - distance, r.first.clone())
                } else {
                    (r.first.clone(), &r.first + distance)
                })
            }
            Self::Items(items) => {
                let [Item::Atomic(a)] = items.as_slice() else {
                    return None;
                };
                let n = a.as_integer()?;
                Some((n.clone(), n))
            }
            _ => None,
        }
    }
}

impl Query {
    pub(in crate::query) fn general_compare<'a>(
        &self,
        op: &str,
        left: Stream<'a>,
        right: Stream<'a>,
        tz: i16,
        offset: usize,
    ) -> Result<bool, Error> {
        if (matches!(left, Stream::Range(_)) || matches!(right, Stream::Range(_)))
            && let (Some((a, b)), Some((c, d))) = (left.interval(), right.interval())
        {
            return Ok(match op {
                "=" => a <= d && c <= b,
                "!=" => a != b || c != d || a != c,
                "<" => a < d,
                "<=" => a <= d,
                ">" => b > c,
                ">=" => b >= c,
                _ => return Err(Error::new(&self.source, offset, operators::TYPE.0, operators::TYPE.1)),
            });
        }
        let fault = |(c, m)| Error::new(&self.source, offset, c, m);
        let compare = |a: &Atomic, b: &Atomic| {
            // A QName cast uses the static bindings of the comparison site.
            let operand = |value: &Atomic, other: &Atomic| {
                if matches!(value, Atomic::UntypedAtomic(_))
                    && matches!(other.primitive(), Atomic::QName(_))
                {
                    return schema::construct("QName", value.clone(), &self.namespaces)
                        .map_err(|code| fault((code.into(), "invalid QName comparison operand")))?
                        .pop()
                        .ok_or_else(|| fault(operators::TYPE));
                }
                Ok(value.clone())
            };
            operators::compare(
                op,
                operand(a, b)?,
                operand(b, a)?,
                (true, tz),
                &self.collation,
            )
            .map_err(fault)
        };
        let atom = |v: StepResult<'a>| operators::atomize(&v?).map_err(fault);
        let mut xs = left.atomizing();
        let mut ys = right.atomizing();
        let Some(x) = xs.next().transpose()? else {
            return Ok(false);
        };
        let Some(y) = ys.next().transpose()? else {
            return Ok(false);
        };
        let x = operators::atomize(&x).map_err(fault)?;
        let y = operators::atomize(&y).map_err(fault)?;
        if compare(&x, &y)? {
            return Ok(true);
        }
        // Keep the common scalar case allocation-free. For two producers
        // grow both prefixes together until the shorter input is exhausted.
        let Some(y2) = ys.next() else {
            for v in xs {
                if compare(&atom(v)?, &y)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        let y2 = atom(y2)?;
        if compare(&x, &y2)? {
            return Ok(true);
        }
        let Some(x2) = xs.next() else {
            for v in ys {
                if compare(&x, &atom(v)?)? {
                    return Ok(true);
                }
            }
            return Ok(false);
        };
        let mut a = vec![x];
        let mut b = vec![y, y2];
        let mut xs = std::iter::once(x2).chain(xs);
        loop {
            let Some(v) = xs.next() else {
                for v in ys {
                    let v = atom(v)?;
                    for x in &a {
                        if compare(x, &v)? {
                            return Ok(true);
                        }
                    }
                }
                return Ok(false);
            };
            let v = atom(v)?;
            for y in &b {
                if compare(&v, y)? {
                    return Ok(true);
                }
            }
            a.push(v);
            let Some(v) = ys.next() else {
                for v in xs {
                    let v = atom(v)?;
                    for y in &b {
                        if compare(&v, y)? {
                            return Ok(true);
                        }
                    }
                }
                return Ok(false);
            };
            let v = atom(v)?;
            for x in &a {
                if compare(x, &v)? {
                    return Ok(true);
                }
            }
            b.push(v);
        }
    }
}
