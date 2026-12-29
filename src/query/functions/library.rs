//! Standard scalar functions and stable sorting by atomized sequence keys.
use super::{Atomic, Collation, DynamicContext, Fault, Item, Result, Sequence, TYPE, atomize, collections, data, double, nodes, operators, resolve_collation, resolve_uri, schema, single, strings, xml};
use crate::query::{Error, HashMap, Node};
use crate::query::ErrorCode::{FOCH0003, FODC0006, XPTY0004};
use Atomic::{Boolean, Double, Integer};
use std::cmp::Ordering;
use std::fmt::Write;

const ASCII_PRINTABLE_START: u8 = 32;
const ASCII_VISIBLE_START: u8 = 33;
const ASCII_PRINTABLE_END: u8 = 126;
const EXP10_BASE: f64 = 10.0;
const ONE_F64: f64 = 1.0;
const NEG_ONE_F64: f64 = -1.0;

pub(super) fn text_type(t: &str, s: String) -> Atomic {
    schema::derived(t, s.clone(), Some(Atomic::String(s)))
}
fn escape(name: &str, s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let keep = match name {
            "encode-for-uri" => b.is_ascii_alphanumeric() || b"-_.~".contains(&b),
            "iri-to-uri" => {
                (ASCII_VISIBLE_START..=ASCII_PRINTABLE_END).contains(&b)
                    && !b"\"<>\\^`{|}".contains(&b)
            }
            _ => (ASCII_PRINTABLE_START..=ASCII_PRINTABLE_END).contains(&b),
        };
        if keep {
            out.push(b as char)
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    default: &Collation,
) -> Result<Sequence<'a>> {
    let first = || single(&input);
    let text = || strings::string(&input);
    let arg = |i: usize| strings::string(&args[i]);
    let scalar = match name {
        "collation-key" => {
            use base64::prelude::*;
            let c = resolve_collation(args.first(), default, ctx)?;
            schema::derived(
                "base64Binary",
                BASE64_STANDARD.encode(c.sort_key(&text()?)),
                None,
            )
        }
        "load-xquery-module"
        | "transform"
        | "doc"
        | "doc-available"
        | "collection"
        | "uri-collection"
        | "unparsed-text"
        | "unparsed-text-lines"
        | "unparsed-text-available"
        | "xml-to-json"
        | "serialize" => return data::call(name, input, args, ctx),
        "parse-xml" | "parse-xml-fragment" => {
            if input.is_empty() {
                return Ok(vec![]);
            }
            let xml = text()?;
            let doc = xml::parse(&xml, name == "parse-xml-fragment", ctx)
                .map_err(|_| (FODC0006, "invalid XML"))?;
            return Ok(vec![Item::Node(
                Node::generated(doc, 0).with_base(ctx.base_uri.clone()),
            )]);
        }
        "trace" => {
            if let Some(trace) = ctx.resources.trace {
                trace(
                    &if args.is_empty() {
                        String::new()
                    } else {
                        arg(0)?
                    },
                    &input,
                )
            }
            return Ok(input);
        }
        "unordered" => return Ok(input),
        "environment-variable" => {
            return Ok(ctx
                .resources
                .environment
                .get(&text()?)
                .map(|s| Item::Atomic(Atomic::String(s.clone())))
                .into_iter()
                .collect());
        }
        "available-environment-variables" => {
            return Ok(ctx
                .resources
                .environment
                .keys()
                .map(|s| Item::Atomic(Atomic::String(s.clone())))
                .collect());
        }
        "static-base-uri" => {
            return Ok(ctx
                .base_uri
                .iter()
                .map(|s| Item::Atomic(text_type("anyURI", s.to_string())))
                .collect());
        }
        "default-language" => text_type("language", "en".into()),
        "math:pi" => Double(std::f64::consts::PI),
        n if n.starts_with("math:") => {
            let Some(x) = first()? else { return Ok(vec![]) };
            let x = double(x.primitive())?;
            let y = || double(single(&args[0])?.ok_or(TYPE)?.primitive());
            Double(match n {
                "math:exp" => x.exp(),
                "math:exp10" => EXP10_BASE.powf(x),
                "math:log" => x.ln(),
                "math:log10" => x.log10(),
                "math:pow" => {
                    let y = y()?;
                    if x == ONE_F64 || x == NEG_ONE_F64 && y.is_infinite() {
                        ONE_F64
                    } else {
                        x.powf(y)
                    }
                }
                "math:sqrt" => x.sqrt(),
                "math:sin" => x.sin(),
                "math:cos" => x.cos(),
                "math:tan" => x.tan(),
                "math:asin" => x.asin(),
                "math:acos" => x.acos(),
                "math:atan" => x.atan(),
                "math:atan2" => x.atan2(y()?),
                _ => return Err(TYPE),
            })
        }
        "index-of" => {
            let key = single(&args[0])?.ok_or(TYPE)?;
            let col = resolve_collation(args.get(1), default, ctx)?;
            let mut result = Vec::new();
            for (i, item) in collections::expand(&input).iter().enumerate() {
                match operators::compare(
                    "eq",
                    atomize(item)?,
                    key.clone(),
                    false,
                    ctx.implicit_timezone,
                    &col,
                ) {
                    Ok(true) => result.push(Item::Atomic(Integer(i as i64 + 1))),
                    Ok(false) | Err((XPTY0004, _)) => {}
                    Err(e) => return Err(e),
                }
            }
            return Ok(result);
        }
        "contains-token" => {
            let token = arg(0)?;
            let token = token.trim_matches([' ', '\t', '\n', '\r']);
            let col = resolve_collation(args.get(1), default, ctx)?;
            Boolean(
                !token.is_empty()
                    && input.iter().any(|v| {
                        v.string_value()
                            .split([' ', '\t', '\n', '\r'])
                            .any(|t| !t.is_empty() && col.compare(token, t).is_eq())
                    }),
            )
        }
        "translate" => {
            let mut map = HashMap::new();
            let to = arg(1)?;
            let mut chars = to.chars();
            for c in arg(0)?.chars() {
                map.entry(c).or_insert(chars.next());
            }
            Atomic::String(
                text()?
                    .chars()
                    .filter_map(|c| map.get(&c).copied().unwrap_or(Some(c)))
                    .collect(),
            )
        }
        "normalize-unicode" => {
            use icu_normalizer::{ComposingNormalizer as C, DecomposingNormalizer as D};
            let s = text()?;
            let form = if args.is_empty() {
                "NFC".into()
            } else {
                arg(0)?
                    .trim_matches([' ', '\t', '\r', '\n'])
                    .to_ascii_uppercase()
            };
            Atomic::String(match form.as_str() {
                "" => s,
                "NFC" => C::new_nfc().normalize(&s),
                "NFD" => D::new_nfd().normalize(&s),
                "NFKC" => C::new_nfkc().normalize(&s),
                "NFKD" => D::new_nfkd().normalize(&s),
                _ => return Err((FOCH0003, "unknown Unicode normalization form")),
            })
        }
        "encode-for-uri" | "iri-to-uri" | "escape-html-uri" => {
            Atomic::String(escape(name, &text()?))
        }
        "resolve-uri" => {
            if input.is_empty() {
                return Ok(vec![]);
            }
            let explicit = args.first().map(|v| strings::string(v)).transpose()?;
            let resolved = resolve_uri(&text()?, explicit.as_deref().or(ctx.base_uri.as_deref()))?;
            text_type("anyURI", resolved)
        }
        "prefix-from-QName" | "local-name-from-QName" | "namespace-uri-from-QName" => {
            let Some(v) = first()? else { return Ok(vec![]) };
            let Atomic::QName(q) = v.primitive() else {
                return Err(TYPE);
            };
            match name {
                "namespace-uri-from-QName" => text_type("anyURI", q.uri.clone()),
                "local-name-from-QName" => text_type("NCName", q.local.clone()),
                _ => {
                    let s = v.string_value();
                    let Some((p, _)) = s.split_once(':') else {
                        return Ok(vec![]);
                    };
                    text_type("NCName", p.into())
                }
            }
        }
        "dateTime" | "parse-ietf-date" | "implicit-timezone" => {
            return temporal(name, &input, &args, ctx);
        }
        n if n.starts_with("adjust-") || n.starts_with("current-") || n.contains("-from-") => {
            return temporal(name, &input, &args, ctx);
        }
        "node-name"
        | "root"
        | "has-children"
        | "path"
        | "name"
        | "local-name"
        | "namespace-uri"
        | "document-uri"
        | "base-uri"
        | "generate-id"
        | "nilled"
        | "id"
        | "idref"
        | "element-with-id"
        | "lang"
        | "innermost"
        | "outermost"
        | "in-scope-prefixes"
        | "resolve-QName"
        | "namespace-uri-for-prefix" => return nodes::call(name, input, args, ctx),
        _ => return strings::call(name, &input, &args, default, ctx),
    };
    Ok(vec![Item::Atomic(scalar)])
}

fn temporal<'a>(
    name: &str,
    input: &[Item<'a>],
    args: &[Sequence<'a>],
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    use schema::temporal::{TemporalArg, TemporalContext};
    let second = match args.first().map(Vec::as_slice) {
        None => TemporalArg::Absent,
        Some([]) => TemporalArg::Empty,
        Some([Item::Atomic(atom)]) => TemporalArg::Atomic(atom),
        Some([Item::Atomic(atom), ..]) if name == "dateTime" => TemporalArg::Atomic(atom),
        Some(_) => TemporalArg::Invalid,
    };
    let tctx = TemporalContext {
        implicit_timezone: ctx.implicit_timezone,
        clock: &ctx.evaluation.clock,
    };
    Ok(schema::temporal::component(name, single(input)?.as_ref(), second, &tctx)
        .map_err(|code| (code.into(), "invalid temporal argument"))?
        .into_iter()
        .map(Item::Atomic)
        .collect())
}

pub(super) fn compare_keys(
    a: &[Atomic],
    b: &[Atomic],
    tz: i16,
    col: &Collation,
) -> Result<Ordering> {
    let nan = |x: &Atomic| matches!(x.primitive(),Double(n) if n.is_nan());
    for (x, y) in a.iter().zip(b) {
        let order = if nan(x) || nan(y) {
            nan(y).cmp(&nan(x))
        } else if operators::compare("eq", x.clone(), y.clone(), false, tz, col)? {
            Ordering::Equal
        } else if operators::compare("lt", x.clone(), y.clone(), false, tz, col)? {
            Ordering::Less
        } else {
            Ordering::Greater
        };
        if order != Ordering::Equal {
            return Ok(order);
        }
    }
    Ok(a.len().cmp(&b.len()))
}

pub(super) fn sort<'a>(
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    default: &Collation,
    source: &str,
    offset: usize,
) -> std::result::Result<Sequence<'a>, Error> {
    let mut args = args.into_iter();
    let members = args
        .next()
        .unwrap_or_default()
        .into_iter()
        .map(|x| vec![x])
        .collect();
    Ok(
        sorted(members, args.as_slice(), ctx, default, source, offset)?
            .into_iter()
            .flatten()
            .collect(),
    )
}
pub(super) fn sorted<'a>(
    input: Vec<Sequence<'a>>,
    args: &[Sequence<'a>],
    ctx: &DynamicContext<'a>,
    default: &Collation,
    source: &str,
    offset: usize,
) -> std::result::Result<Vec<Sequence<'a>>, Error> {
    let error = |(code, msg): Fault| Error::new(source, offset, code, msg);
    let mut args = args.iter();
    let col =
        resolve_collation(args.next().filter(|v| !v.is_empty()), default, ctx).map_err(error)?;
    let f = args.next();
    let mut keyed = Vec::with_capacity(input.len());
    for item in input {
        let key = if let Some([Item::Function(f)]) = f.map(Vec::as_slice) {
            f.invoke_checked(vec![item.clone()], ctx.call_depth, source, offset)?
                .iter()
                .map(atomize)
                .collect::<Result<Vec<_>>>()
                .map_err(error)?
        } else {
            collections::flatten(&item)
                .iter()
                .map(atomize)
                .collect::<Result<Vec<_>>>()
                .map_err(error)?
        };
        keyed.push((item, key));
    }
    let order = stable_order(keyed.len(), |l, r| {
        compare_keys(&keyed[l].1, &keyed[r].1, ctx.implicit_timezone, &col).map_err(error)
    })?;
    Ok(order
        .into_iter()
        .map(|i| std::mem::take(&mut keyed[i].0))
        .collect())
}

pub(in crate::query) fn stable_order(
    len: usize,
    mut compare: impl FnMut(usize, usize) -> std::result::Result<Ordering, Error>,
) -> std::result::Result<Vec<usize>, Error> {
    // Pairwise XPath numeric promotion can make equality non-transitive.
    // Merge bounded runs of indices instead of passing a partial order to
    // slice::sort_by. Keep the left item on ties and propagate comparison errors.
    let mut order: Vec<_> = (0..len).collect();
    let mut scratch = order.clone();
    let mut width = 1;
    while width < order.len() {
        for (run, merged) in order.chunks(2 * width).zip(scratch.chunks_mut(2 * width)) {
            let (mut left, mut right) = run.split_at(width.min(run.len()));
            for dest in merged {
                let take_left = match (left.first(), right.first()) {
                    (Some(&l), Some(&r)) => compare(l, r)? != Ordering::Greater,
                    _ => right.is_empty(),
                };
                let side = if take_left { &mut left } else { &mut right };
                *dest = side[0];
                *side = &side[1..];
            }
        }
        std::mem::swap(&mut order, &mut scratch);
        width *= 2;
    }
    Ok(order)
}
