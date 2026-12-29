//! XDM maps and arrays preserve sequence-valued entries, including empty ones.
use super::{Atomic, BigInt, Collation, DynamicContext, Fault, Item, Result, Sequence, TYPE, atomize, equality, integer, library, schema, single, strings};
use crate::query::{Error, FunctionItem, HashMap};
use crate::query::ErrorCode::{FOAP0001, FOAY0001, FOAY0002, FOJS0003, FOJS0005};
use rust_decimal::Decimal;
use crate::query::map::{Map, string_key};
use Atomic::{Boolean, Integer};
use std::hash::{DefaultHasher, Hash, Hasher};
const BOUNDS: Fault = (FOAY0001, "array position out of bounds");
const ZERO_F64: f64 = 0.0;
const SPLITMIX_INCREMENT: u64 = 0x9e3779b97f4a7c15;
const SPLITMIX_SHIFT_1: u32 = 30;
const SPLITMIX_MULT_1: u64 = 0xbf58476d1ce4e5b9;
const SPLITMIX_SHIFT_2: u32 = 27;
const SPLITMIX_MULT_2: u64 = 0x94d049bb133111eb;
const SPLITMIX_SHIFT_3: u32 = 31;
const DOUBLE_SIGNIFICAND_SHIFT: u32 = 11;
const DOUBLE_SIGNIFICAND_BITS: u32 = 53;
const SUBARRAY_WITH_LENGTH_ARITY: usize = 3;
// Map keys must agree on timezone presence. Avoid rounding a decimal key
// to the nearest double when comparing it to a floating-point key.
fn same_key(a: &Atomic, b: &Atomic) -> Result<bool> {
    use Atomic::{Decimal as Dec, Double, Schema};
    match (a.primitive(), b.primitive()) {
        (Schema(x), Schema(y))
            if schema::temporal::has_timezone(x) != schema::temporal::has_timezone(y) =>
        {
            Ok(false)
        }
        (Double(x), Dec(y)) | (Dec(y), Double(x)) => {
            Ok(Decimal::from_f64_retain(*x) == Some(*y) && (*x == ZERO_F64 || !y.is_zero()))
        }
        (Double(x), Atomic::BigInteger(y)) | (Atomic::BigInteger(y), Double(x)) => Ok(x.fract()
            == ZERO_F64
            && <BigInt as num_traits::FromPrimitive>::from_f64(*x).as_ref() == Some(y)),
        (Double(x), Integer(y)) | (Integer(y), Double(x)) => {
            Ok(Decimal::from_f64_retain(*x) == Some(Decimal::from(*y)) && x.fract() == ZERO_F64)
        }
        _ => equality::equal(a, b, &Collation::Codepoint, 0),
    }
}
pub(in crate::query) fn position(
    m: &[(Atomic, Sequence<'_>)],
    key: &Atomic,
) -> Result<Option<usize>> {
    for (i, (k, _)) in m.iter().enumerate() {
        if same_key(k, key)? {
            return Ok(Some(i));
        }
    }
    Ok(None)
}
fn index(key: &[Item<'_>], len: usize) -> Result<usize> {
    let i = usize::try_from(integer(key)?).map_err(|_| BOUNDS)?;
    if i == 0 || i > len {
        return Err(BOUNDS);
    }
    Ok(i - 1)
}
pub(in crate::query) fn lookup<'a>(f: &FunctionItem<'a>, key: &[Item<'a>]) -> Result<Sequence<'a>> {
    if let Some(a) = f.as_array() {
        return Ok(a[index(key, a.len())?].clone());
    }
    let m = f.map_data().ok_or(TYPE)?;
    Ok(m.get(&single(key)?.ok_or(TYPE)?)?
        .cloned()
        .unwrap_or_default())
}
/// Lookup concatenates one level of member sequences in input and key order.
pub(in crate::query) fn select<'a>(
    input: &[Item<'a>],
    keys: Option<&[Item<'a>]>,
) -> Result<Sequence<'a>> {
    let keys = keys.map(expand);
    let mut out = vec![];
    for item in input {
        let Item::Function(f) = item else {
            return Err(TYPE);
        };
        if f.as_array().is_none() && f.map_data().is_none() {
            return Err(TYPE);
        }
        if let Some(keys) = &keys {
            for key in keys.iter() {
                out.extend(lookup(f, std::slice::from_ref(key))?);
            }
        } else if let Some(a) = f.as_array() {
            out.extend(a.iter().flatten().cloned());
        } else if let Some(m) = f.as_map() {
            for (_, v) in m {
                out.extend_from_slice(v)
            }
        }
    }
    Ok(out)
}
pub(super) fn function<'b, 'a>(v: &'b [Item<'a>]) -> Result<&'b FunctionItem<'a>> {
    if let [Item::Function(f)] = v {
        Ok(f)
    } else {
        Err(TYPE)
    }
}
pub(super) fn option(v: &[Item<'_>], key: &str) -> Result<Option<String>> {
    let f = function(v)?;
    let m = f.as_map().ok_or(TYPE)?;
    position(m, &Atomic::String(key.into()))?
        .map(|i| strings::string(&m[i].1))
        .transpose()
}
pub(in crate::query) fn expand<'b, 'a>(items: &'b [Item<'a>]) -> std::borrow::Cow<'b, [Item<'a>]> {
    let mut flat = if items
        .iter()
        .any(|x| matches!(x,Item::Function(f) if f.as_array().is_some()))
    {
        std::borrow::Cow::Owned(flatten(items))
    } else {
        std::borrow::Cow::Borrowed(items)
    };
    if flat
        .iter()
        .any(|x| matches!(x,Item::Node(n) if n.typed_values().is_some()))
    {
        let mut expanded = vec![];
        for item in flat.into_owned() {
            if let Item::Node(n) = &item
                && let Some(v) = n.typed_values()
            {
                expanded.extend(v.iter().cloned().map(Item::Atomic));
            } else {
                expanded.push(item)
            }
        }
        flat = std::borrow::Cow::Owned(expanded);
    }
    flat
}
pub(super) fn flatten<'a>(input: &[Item<'a>]) -> Sequence<'a> {
    let mut out = vec![];
    let mut stack: Vec<_> = input.iter().rev().collect();
    while let Some(x) = stack.pop() {
        if let Item::Function(f) = x
            && let Some(a) = f.as_array()
        {
            stack.extend(a.iter().flatten().rev())
        } else {
            out.push(x.clone())
        }
    }
    out
}
fn find<'a>(input: &[Item<'a>], key: &Atomic) -> Result<Vec<Sequence<'a>>> {
    let mut stack: Vec<_> = input.iter().rev().collect();
    let mut found = vec![];
    while let Some(x) = stack.pop() {
        if let Item::Function(f) = x {
            if let Some(m) = f.as_map() {
                if let Some(i) = position(m, key)? {
                    found.push(m[i].1.clone())
                }
                stack.extend(m.iter().rev().flat_map(|(_, v)| v.iter().rev()))
            }
            if let Some(a) = f.as_array() {
                stack.extend(a.iter().flatten().rev())
            }
        }
    }
    Ok(found)
}
// SplitMix64. A generator is immutable, so repeated calls to next() agree.
pub(in crate::query) fn random<'a>(mut seed: u64, input: Option<Sequence<'a>>) -> Sequence<'a> {
    let mut draw = || {
        seed = seed.wrapping_add(SPLITMIX_INCREMENT);
        let mut z = seed;
        z = (z ^ (z >> SPLITMIX_SHIFT_1)).wrapping_mul(SPLITMIX_MULT_1);
        z = (z ^ (z >> SPLITMIX_SHIFT_2)).wrapping_mul(SPLITMIX_MULT_2);
        z ^ (z >> SPLITMIX_SHIFT_3)
    };
    if let Some(mut v) = input {
        for i in (1..v.len()).rev() {
            v.swap(i, draw() as usize % (i + 1))
        }
        return v;
    }
    let n = (draw() >> DOUBLE_SIGNIFICAND_SHIFT) as f64 / (1u64 << DOUBLE_SIGNIFICAND_BITS) as f64;
    vec![Item::Function(FunctionItem::map(vec![
        (
            Atomic::String("number".into()),
            vec![Item::Atomic(Atomic::Double(n))],
        ),
        (
            Atomic::String("next".into()),
            vec![Item::Function(FunctionItem::random(seed, false))],
        ),
        (
            Atomic::String("permute".into()),
            vec![Item::Function(FunctionItem::random(seed, true))],
        ),
    ]))]
}

pub(super) fn call<'a>(
    name: &str,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    col: &Collation,
    source: &str,
    offset: usize,
) -> std::result::Result<Sequence<'a>, Error> {
    let err = |(code, msg): Fault| Error::new(source, offset, code, msg);
    let array = |v| Ok(vec![Item::Function(FunctionItem::array(v))]);
    let map = |v| Ok(vec![Item::Function(FunctionItem::map(v))]);
    let scalar = |x| Ok(vec![Item::Atomic(x)]);
    let key = |i: usize| single(&args[i]).and_then(|v| v.ok_or(TYPE)).map_err(err);
    let fun = |i: usize| function(&args[i]).map_err(err);
    let members = |i| fun(i)?.as_array().ok_or_else(|| err(TYPE));
    let invoke = |v| fun(args.len() - 1)?.invoke_checked(v, ctx.call_depth, source, offset);
    match name {
        "random-number-generator" => {
            let mut h = DefaultHasher::new();
            if args.first().is_some_and(|v| !v.is_empty()) {
                key(0)?.string_value().hash(&mut h)
            } else {
                ctx.evaluation
                    .clock
                    .get_or_init(|| std::time::SystemTime::now().into())
                    .hash(&mut h)
            }
            return Ok(random(h.finish(), None));
        }
        "apply" => {
            let f = fun(0)?;
            let a = members(1)?;
            if a.len() != f.arity() {
                return Err(err((FOAP0001, "argument count does not match arity")));
            }
            return f.invoke_checked(a.to_vec(), ctx.call_depth, source, offset);
        }
        "array:get" | "map:get" => return lookup(fun(0)?, &args[1]).map_err(err),
        "array:flatten" => return Ok(flatten(&args[0])),
        "array:join" => {
            let mut v = vec![];
            for x in &args[0] {
                if let Item::Function(f) = x
                    && let Some(items) = f.as_array()
                {
                    v.extend_from_slice(items)
                }
            }
            return array(v);
        }
        "map:find" => return array(find(&args[0], &key(1)?).map_err(err)?),
        "map:entry" => return map(vec![(key(0)?, args[1].clone())]),
        "map:merge" => {
            let policy = args
                .get(1)
                .map(|v| option(v, "duplicates"))
                .transpose()
                .map_err(err)?
                .flatten()
                .unwrap_or_else(|| "use-first".into());
            if !matches!(
                policy.as_str(),
                "use-first" | "use-any" | "use-last" | "combine" | "reject"
            ) {
                return Err(err((FOJS0005, "invalid duplicates option")));
            }
            let mut m = vec![];
            // Strings never compare equal to numeric keys. Other numeric
            // types require full same-key comparisons for promotion.
            #[derive(PartialEq, Eq, Hash)]
            enum Key<'a> {
                String(&'a str),
                Small(i64),
                Large(&'a BigInt),
            }
            let mut indexed = Some(HashMap::new());
            for x in &args[0] {
                if let Item::Function(f) = x
                    && let Some(entries) = f.as_map()
                {
                    for (k, v) in entries {
                        let key = match k.primitive() {
                            Atomic::String(s) | Atomic::UntypedAtomic(s) => Some(Key::String(s)),
                            Integer(n) => Some(Key::Small(*n)),
                            Atomic::BigInteger(n) => {
                                Some(i64::try_from(n).map_or(Key::Large(n), Key::Small))
                            }
                            _ => None,
                        };
                        let existing = if let (Some(index), Some(key)) = (&mut indexed, key) {
                            match index.entry(key) {
                                std::collections::hash_map::Entry::Occupied(entry) => {
                                    Some(*entry.get())
                                }
                                std::collections::hash_map::Entry::Vacant(entry) => {
                                    entry.insert(m.len());
                                    None
                                }
                            }
                        } else {
                            indexed = None;
                            position(&m, k).map_err(err)?
                        };
                        if let Some(i) = existing {
                            match policy.as_str() {
                                "reject" => return Err(err((FOJS0003, "duplicate map key"))),
                                "use-last" => m[i] = (k.clone(), v.clone()),
                                "combine" => m[i].1.extend_from_slice(v),
                                _ => (),
                            }
                        } else {
                            m.push((k.clone(), v.clone()))
                        }
                    }
                }
            }
            return map(m);
        }
        _ => (),
    }
    if let Some(m) = fun(0)?.map_data() {
        match name {
            "map:size" => return scalar(Integer(m.len() as i64)),
            "map:keys" => {
                return Ok(m
                    .entries()
                    .iter()
                    .map(|(k, _)| Item::Atomic(k.clone()))
                    .collect());
            }
            "map:contains" => {
                return scalar(Boolean(m.get(&key(1)?).map_err(err)?.is_some()));
            }
            "map:for-each" => {
                let mut out = vec![];
                for (k, v) in m.entries() {
                    out.extend(invoke(vec![vec![Item::Atomic(k.clone())], v.clone()])?)
                }
                return Ok(out);
            }
            _ => {
                if args[1].len() == 1 {
                    let k = key(1)?;
                    if string_key(&k).is_some() {
                        let value = (name == "map:put").then(|| args[2].clone());
                        return Ok(vec![Item::Function(
                            Map::update(fun(0)?, k, value).map_err(err)?,
                        )]);
                    }
                }
                let mut m = m.entries().to_vec();
                for k in &args[1] {
                    let k = atomize(k).map_err(err)?;
                    if let Some(i) = position(&m, &k).map_err(err)? {
                        m.remove(i);
                    }
                    if name == "map:put" {
                        m.push((k, args[2].clone()))
                    }
                }
                return map(m);
            }
        }
    }
    let a = members(0)?;
    let mut out = vec![];
    match name {
        "array:size" => return scalar(Integer(a.len() as i64)),
        "array:head" => return a.first().cloned().ok_or_else(|| err(BOUNDS)),
        "array:tail" => out = a.get(1..).ok_or_else(|| err(BOUNDS))?.to_vec(),
        "array:reverse" => out = a.iter().rev().cloned().collect(),
        "array:append" => {
            out = a.to_vec();
            out.push(args[1].clone())
        }
        "array:insert-before" | "array:put" => {
            out = a.to_vec();
            if name == "array:put" {
                out[index(&args[1], a.len()).map_err(err)?] = args[2].clone()
            } else {
                out.insert(index(&args[1], a.len() + 1).map_err(err)?, args[2].clone())
            }
        }
        "array:remove" => {
            let mut keep = vec![true; a.len()];
            for x in &args[1] {
                keep[index(std::slice::from_ref(x), a.len()).map_err(err)?] = false
            }
            out.extend(a.iter().zip(keep).filter(|x| x.1).map(|x| x.0.clone()))
        }
        "array:subarray" => {
            let i = index(&args[1], a.len() + 1).map_err(err)?;
            let len = if args.len() == SUBARRAY_WITH_LENGTH_ARITY {
                usize::try_from(integer(&args[2]).map_err(err)?)
                    .map_err(|_| err((FOAY0002, "negative length")))?
            } else {
                a.len() - i
            };
            out = a
                .get(i..i.saturating_add(len))
                .ok_or_else(|| err(BOUNDS))?
                .to_vec()
        }
        "array:fold-left" | "array:fold-right" => {
            let mut acc = args[1].clone();
            if name == "array:fold-left" {
                for v in a {
                    acc = invoke(vec![acc, v.clone()])?
                }
            } else {
                for v in a.iter().rev() {
                    acc = invoke(vec![v.clone(), acc])?
                }
            }
            return Ok(acc);
        }
        "array:for-each" => {
            for v in a {
                out.push(invoke(vec![v.clone()])?)
            }
        }
        "array:for-each-pair" => {
            for (v, w) in a.iter().zip(members(1)?) {
                out.push(invoke(vec![v.clone(), w.clone()])?)
            }
        }
        "array:filter" => {
            for v in a {
                if matches!(
                    invoke(vec![v.clone()])?.as_slice(),
                    [Item::Atomic(Boolean(true))]
                ) {
                    out.push(v.clone())
                }
            }
        }
        "array:sort" => {
            return array(library::sorted(
                a.to_vec(),
                &args[1..],
                ctx,
                col,
                source,
                offset,
            )?);
        }
        _ => unreachable!(),
    }
    array(out)
}
