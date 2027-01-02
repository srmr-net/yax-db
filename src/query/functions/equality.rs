//! Equality for XDM sequences and trees.
use super::{Atomic, Collation, Item, Result, Sequence, atomize, double, operators};
use crate::query::{ErrorCode::{FOTY0015, XPTY0004}, HashMap, Node, integer};
use crate::{Document, NodeKind, ValueKind};
use rust_decimal::Decimal;
use std::collections::HashSet;

pub(crate) fn equal(
    a: &Atomic,
    b: &Atomic,
    collation: &Collation,
    tz: i16,
) -> Result<bool> {
    let nan = |v: &Atomic| matches!(v.primitive(),Atomic::Double(n) if n.is_nan());
    if nan(a) && nan(b) {
        return Ok(true);
    }
    match operators::compare("eq", a.clone(), b.clone(), (false, tz), collation) {
        // Incomparable primitive types are distinct, not a type error.
        Err((XPTY0004, _)) => Ok(false),
        result => result,
    }
}

// Keep exact decimal keys for integer and decimal sequences. Mixed numeric
// equality depends on the pair being compared, so rounded keys are only
// used to narrow candidates, never to decide equality.
const ZERO_F32: f32 = 0.0;

pub(in crate::query) fn bucket(n: f64) -> u32 {
    if n.is_nan() {
        return f32::NAN.to_bits();
    }
    let f = n as f32;
    if f == ZERO_F32 { 0 } else { f.to_bits() }
}

pub(super) fn distinct<'a>(
    input: Sequence<'a>,
    collation: &Collation,
    tz: i16,
) -> Result<Sequence<'a>> {
    let mut values: Vec<Atomic> = input
        .into_iter()
        .map(|item| match item {
            Item::Atomic(a) => Ok(a),
            node => atomize(&node),
        })
        .collect::<Result<_>>()?;
    let mut keep = vec![true; values.len()];
    let mut strings = Vec::new();
    let mut keys = HashSet::new();
    let mut names = HashSet::new();
    let mut booleans = HashSet::new();
    let mut exact = HashSet::new();
    let mut large = HashSet::new();
    let mut numbers: HashMap<u32, Vec<&Atomic>> = HashMap::new();
    let mut other = Vec::new();
    let mixed = values
        .iter()
        .any(|a| matches!(a.primitive(), Atomic::Double(_)));
    for (i, a) in values.iter().enumerate() {
        keep[i] = match a.primitive() {
            Atomic::String(s) | Atomic::UntypedAtomic(s) => {
                if matches!(collation, Collation::Locale(_)) {
                    strings.push((i, s.as_str()));
                    true
                } else {
                    keys.insert(collation.key(s))
                }
            }
            Atomic::QName(q) => names.insert(q),
            Atomic::Boolean(v) => booleans.insert(*v),
            Atomic::Integer(n) if !mixed => exact.insert(Decimal::from(*n)),
            Atomic::BigInteger(n) if !mixed => match integer::decimal(n) {
                Some(d) => exact.insert(d),
                None => large.insert(n),
            },
            Atomic::Decimal(n) if !mixed => exact.insert(*n),
            n @ (Atomic::Double(_)
            | Atomic::Decimal(_)
            | Atomic::Integer(_)
            | Atomic::BigInteger(_)) => {
                let group = numbers.entry(bucket(double(n)?)).or_default();
                insert_unique(group, a, collation, tz)?
            }
            Atomic::Schema(_) => insert_unique(&mut other, a, collation, tz)?,
        };
    }
    // Stable sorting puts the earliest representative first even for
    // locale-sensitive collations that don't expose a hashable sort key.
    strings.sort_by(|a, b| collation.compare(a.1, b.1));
    for pair in strings.windows(2) {
        if collation.compare(pair[0].1, pair[1].1).is_eq() {
            keep[pair[1].0] = false;
        }
    }
    let mut flags = keep.into_iter();
    values.retain(|_| flags.next().unwrap_or(false));
    Ok(values.into_iter().map(Item::Atomic).collect())
}

fn insert_unique<'a>(
    group: &mut Vec<&'a Atomic>,
    a: &'a Atomic,
    collation: &Collation,
    tz: i16,
) -> Result<bool> {
    for b in group.iter() {
        if equal(a, b, collation, tz)? {
            return Ok(false);
        }
    }
    group.push(a);
    Ok(true)
}

pub(in crate::query) fn check_comparable(items: &[Item<'_>]) -> Result<()> {
    if items.iter().any(
        |item| matches!(item, Item::Function(f) if f.as_map().is_none() && f.as_array().is_none()),
    ) {
        return Err((FOTY0015, "cannot compare function items"));
    }
    Ok(())
}

pub(in crate::query) fn deep_equal<'a>(
    left: &[Item<'a>],
    right: &[Item<'a>],
    collation: &Collation,
    tz: i16,
) -> Result<bool> {
    check_comparable(left)?;
    check_comparable(right)?;
    if left.len() != right.len() {
        return Ok(false);
    }
    for (a, b) in left.iter().zip(right) {
        let same = match (a, b) {
            (Item::Function(x), Item::Function(y)) => {
                if let (Some(a), Some(b)) = (x.as_array(), y.as_array()) {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    for (l, r) in a.iter().zip(b) {
                        if !deep_equal(l, r, collation, tz)? {
                            return Ok(false);
                        }
                    }
                    true
                } else if let (Some(a), Some(b)) = (x.as_map(), y.map_data()) {
                    if a.len() != b.len() {
                        return Ok(false);
                    }
                    for (k, v) in a {
                        let Some(other) = b.get(k)? else {
                            return Ok(false);
                        };
                        if !deep_equal(v, other, collation, tz)? {
                            return Ok(false);
                        }
                    }
                    true
                } else {
                    false
                }
            }
            (Item::Atomic(x), Item::Atomic(y)) => equal(x, y, collation, tz)?,
            (Item::Node(x), Item::Node(y)) => x == y || trees(x, y, collation, tz),
            _ => false,
        };
        if !same {
            return Ok(false);
        }
    }
    Ok(true)
}

fn expanded(doc: &Document, p: usize) -> Option<(&str, &str)> {
    doc.name(p).map(|n| (n.uri, n.local))
}

fn value_equal(a: &Node<'_>, b: &Node<'_>, c: &Collation, tz: i16) -> bool {
    let values = |n: &Node<'_>| {
        n.typed_values()
            .map(<[Atomic]>::to_vec)
            .unwrap_or_else(|| vec![Atomic::UntypedAtomic(n.string_value())])
    };
    let (a, b) = (values(a), values(b));
    a.len() == b.len()
        && a.iter()
            .zip(&b)
            .all(|(x, y)| equal(x, y, c, tz).unwrap_or(false))
}
fn attributes(
    (lhs, x): (&Node<'_>, usize),
    (rhs, y): (&Node<'_>, usize),
    collation: &Collation,
    tz: i16,
) -> bool {
    let (a, b) = (lhs.document(), rhs.document());
    let (Some(left), Some(right)) = (a.table().attributes(x), b.table().attributes(y)) else {
        return false;
    };
    if left.len() != right.len() {
        return false;
    }
    if left.is_empty() {
        return true;
    }
    let attrs: HashMap<_, _> = left.map(|p| (expanded(a, p), p)).collect();
    right.into_iter().all(|p| {
        attrs
            .get(&expanded(b, p))
            .is_some_and(|&i| value_equal(&lhs.at(i), &rhs.at(p), collation, tz))
    })
}

fn children(doc: &Document, p: usize) -> impl Iterator<Item = usize> + '_ {
    let t = doc.table();
    let mut previous_text = false;
    std::iter::successors(t.first_child(p), move |&child| t.next_sibling(child)).filter(
        move |&child| {
            let kind = t.records()[child].kind();
            let text = kind == NodeKind::Value(ValueKind::Text);
            // Builder text fragments form one XDM node. A comment or PI still
            // separates text nodes even though it isn't compared as a child.
            let include = matches!(kind, NodeKind::Element(_)) || text && !previous_text;
            previous_text = text;
            include
        },
    )
}

fn trees(left: &Node<'_>, right: &Node<'_>, collation: &Collation, tz: i16) -> bool {
    use NodeKind::{Document, Element, Value};
    use ValueKind::{Attribute, Comment, ProcessingInstruction, Text};
    let (a, b) = (left.document(), right.document());
    // Use PRE pairs instead of recursive calls for deeply nested documents.
    let mut pending = vec![(left.pre(), right.pre())];
    while let Some((x, y)) = pending.pop() {
        if expanded(a, x) != expanded(b, y) {
            return false;
        }
        match (a.table().records()[x].kind(), b.table().records()[y].kind()) {
            (Document, Document) => {}
            (Element(_), Element(_)) => {
                if !attributes((left, x), (right, y), collation, tz) {
                    return false;
                }
                let l = left.at(x);
                let r = right.at(y);
                let content = |n: &Node<'_>| {
                    n.types
                        .as_ref()
                        .map(|t| {
                            (
                                t.empty_content.contains(&n.pre()),
                                t.unavailable.contains(&n.pre()),
                                t.values.contains_key(&n.pre()),
                                n.nilled(),
                            )
                        })
                        .unwrap_or_default()
                };
                if content(&l) != content(&r) {
                    return false;
                }
                if l.typed_values().is_some() {
                    if !value_equal(&l, &r, collation, tz) {
                        return false;
                    }
                    continue;
                }
            }
            (Value(Attribute(_)), Value(Attribute(_))) => {
                if !value_equal(&left.at(x), &right.at(y), collation, tz) {
                    return false;
                }
                continue;
            }
            (Value(ValueKind::Namespace(_)), Value(ValueKind::Namespace(_)))
            | (Value(Text), Value(Text))
            | (Value(Comment), Value(Comment))
            | (Value(ProcessingInstruction(_)), Value(ProcessingInstruction(_))) => {
                if !collation
                    .compare(&left.at(x).string_value(), &right.at(y).string_value())
                    .is_eq()
                {
                    return false;
                }
                continue;
            }
            _ => return false,
        }
        let mut rhs = children(b, y);
        for l in children(a, x) {
            let Some(r) = rhs.next() else { return false };
            pending.push((l, r));
        }
        if rhs.next().is_some() {
            return false;
        }
    }
    true
}
