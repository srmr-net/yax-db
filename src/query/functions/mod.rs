//! Standard functions shared by XPath and XQuery.
use super::{BigInt, Collation, DynamicContext, effective_boolean, operators, schema};
use crate::query::{Atomic, ErrorCode::{FOCA0002, FOER0000, FONS0005, FORG0001, FORG0002, FORG0003, FORG0004, FORG0005, FORG0006, FOTY0014, XPDY0002}, Item, QName, Sequence};
use operators::{Fault, MATH, TYPE, atomize, double, numeric, single};
pub(super) mod collections;
mod data;
pub(crate) use patterns::compile as compile_regex;
pub(crate) use collections::{flatten as flatten_arrays, map_key, merge_maps};
pub(crate) use data::Serialization;
pub(super) use data::{output_option, serialize_bytes, serialize_put, serialize_query};
mod equality;
pub(super) use equality::{bucket as numeric_bucket, check_comparable, deep_equal};

pub(crate) fn group_bucket(value: &Atomic, collation: &Collation) -> Vec<u8> {
    match value.primitive() {
        Atomic::String(s) | Atomic::UntypedAtomic(s) => collation.sort_key(s),
        n @ (Atomic::Integer(_) | Atomic::BigInteger(_) | Atomic::Decimal(_) | Atomic::Double(_)) =>
            double(n).map(|n| numeric_bucket(n).to_be_bytes().to_vec()).unwrap_or_default(),
        Atomic::QName(q) => q.local.as_bytes().to_vec(),
        _ => vec![],
    }
}
pub(crate) use equality::equal as atomic_equal;
mod higher_order;
mod library;
pub(crate) use library::{stable_order, compare_keys};
pub(super) mod nodes;
mod numbers;
pub(super) use numbers::Aggregate;
mod patterns;
mod picture;
pub(crate) use picture::integer_picture;

// Keep integer and decimal inputs exact. Other values follow fn:number().
pub(crate) fn numbering_integer(value: Atomic) -> Option<BigInt> {
    if let Some(n) = value.as_integer() {
        return Some(n);
    }
    let numeric = match value.primitive() {
        Atomic::Decimal(_) | Atomic::Double(_) => value,
        _ => numbers::scalar("number", &[Item::Atomic(value)], &[]).ok()??,
    };
    let rounded = numbers::scalar("round", &[Item::Atomic(numeric)], &[]).ok()??;
    schema::construct("integer", rounded, &std::collections::HashMap::new())
        .ok()?.pop()?.as_integer()
}
pub(super) mod signatures;
mod strings;
pub(super) use strings::StringBuilder;
pub(crate) use strings::string as optional_string;
mod xml;
pub(super) use higher_order::{CallEnv, invoke};
type Result<T> = std::result::Result<T, Fault>;

fn exact_integer(items: &[Item<'_>]) -> Result<Atomic> {
    match single(items)?.ok_or(TYPE)?.into_primitive() {
        n @ (Atomic::Integer(_) | Atomic::BigInteger(_)) => Ok(n),
        Atomic::UntypedAtomic(s) => {
            Atomic::parse_integer(s.trim()).ok_or((FORG0001, "invalid integer"))
        }
        _ => Err(TYPE),
    }
}

// Positions, arities, codepoints and precision only distinguish whether
// an out-of-range argument is above or below the supported domain.
pub(super) fn integer(items: &[Item<'_>]) -> Result<i64> {
    match exact_integer(items)? {
        Atomic::Integer(i) => Ok(i),
        Atomic::BigInteger(i) => {
            Ok(i64::try_from(&i).unwrap_or(if i < BigInt::ZERO { i64::MIN } else { i64::MAX }))
        }
        _ => Err(TYPE),
    }
}

pub(super) fn window(args: &[Sequence<'_>]) -> Result<(f64, f64)> {
    let position = |seq: &Sequence<'_>| -> Result<f64> {
        let n = double(&numeric(single(seq)?.ok_or(TYPE)?.into_primitive())?)?;
        Ok(numbers::round(n, false))
    };
    let start = position(&args[0])?;
    let end = if args.len() > 1 {
        start + position(&args[1])?
    } else {
        f64::INFINITY
    };
    Ok((start, end))
}

fn bounds(args: &[Sequence<'_>]) -> Result<impl Fn(usize) -> bool + use<>> {
    let (start, end) = window(args)?;
    Ok(move |i| {
        let p = (i + 1) as f64;
        p >= start && p < end
    })
}

pub(super) fn resolve_collation(
    seq: Option<&Sequence<'_>>,
    default: &Collation,
    ctx: &DynamicContext<'_>,
) -> Result<Collation> {
    let Some(seq) = seq else {
        return Ok(default.clone());
    };
    if seq.is_empty() {
        return Err(TYPE);
    }
    Collation::resolve_at(&strings::string(seq)?, ctx.base_uri.as_deref())
        .map_err(|code| (code, "unknown or unsupported collation"))
}

fn call<'a>(
    name: &str,
    mut args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    default: &Collation,
) -> Result<Sequence<'a>> {
    use Atomic::{Boolean, Integer, String};
    let focus = || ctx.focus.as_ref().ok_or((XPDY0002, "absent context item"));
    if args.is_empty()
        && matches!(
            name,
            "data"
                | "copy-of"
                | "snapshot"
                | "string"
                | "number"
                | "normalize-space"
                | "string-length"
                | "node-name"
                | "name"
                | "local-name"
                | "namespace-uri"
                | "document-uri"
                | "base-uri"
                | "generate-id"
                | "root"
                | "has-children"
                | "nilled"
                | "path"
        )
    {
        let item = &focus()?.0;
        args.push(vec![
            if matches!(name, "string-length" | "normalize-space") {
                if matches!(item, Item::Function(_)) {
                    return Err((FOTY0014, "function has no string value"));
                }
                Item::Atomic(String(item.string_value()))
            } else {
                item.clone()
            },
        ]);
    }
    if name == "current-merge-group" && args.first().is_some_and(Vec::is_empty) {
        return Err(TYPE);
    }
    let mut input = if args.is_empty() {
        vec![]
    } else {
        args.remove(0)
    };
    let value = match name {
        "error" => return Err((FOER0000, "explicit error")),
        "true" | "false" => Boolean(name == "true"),
        "default-collation" => String(default.uri().into()),
        "snapshot" => return input.into_iter().map(|item| {
            let copy = crate::xslt::snapshot(item.clone()).map_err(|_| TYPE)?;
            if let (Item::Node(source), Item::Node(target), Some(sheet)) = (&item, &copy, &ctx.evaluation.stylesheet) {
                sheet.register_copy(source, target);
            }
            Ok(copy)
        }).collect(),
        "copy-of" => return input.into_iter().map(|item| match item {
            Item::Node(n) => {
                let copy = n.copied(true).map_err(|code| (code, "cannot copy node"))?;
                if let Some(sheet) = &ctx.evaluation.stylesheet {
                    sheet.register_copy(&n, &copy);
                }
                Ok(Item::Node(copy))
            }
            other => Ok(other),
        }).collect(),
        "xslt:unparsed-entity-uri" | "xslt:unparsed-entity-public-id" => {
            let uri = name == "xslt:unparsed-entity-uri";
            if !matches!(ctx.focus.as_ref(), Some((Item::Node(n), _, _)) if n.root_pre()==0 && n.document().table().records()[0].kind()==crate::NodeKind::Document) {
                return Err((if uri {crate::query::ErrorCode::XTDE1370} else {crate::query::ErrorCode::XTDE1380}, "expected a document tree"));
            }
            // The XML importer rejects DTDs, so no unparsed entity is declared.
            if uri { library::text_type("anyURI", Default::default()) } else { String(Default::default()) }
        }
        "xslt:regex-group" => {
            let index = integer(&input)?;
            String(usize::try_from(index).ok()
                .and_then(|i| ctx.captures.as_ref()?.get(i)).cloned().unwrap_or_default())
        }
        "current" => return ctx.current.clone().map(|item| vec![item])
            .ok_or((crate::query::ErrorCode::XTDE1360, "absent current item")),
        "current-output-uri" => return Ok(ctx.output_uri.iter()
            .map(|uri| Item::Atomic(library::text_type("anyURI", uri.clone()))).collect()),
        "current-merge-key" => {
            let group = ctx.merge.as_ref().ok_or((crate::query::ErrorCode::XTDE3510, "no current merge key"))?;
            return Ok(group.key.iter().cloned().map(Item::Atomic).collect());
        }
        "current-merge-group" => {
            let group = ctx.merge.as_ref().ok_or((crate::query::ErrorCode::XTDE3480, "no current merge group"))?;
            let source = if input.is_empty() {
                None
            } else {
                let name = strings::string(&input)?;
                Some(*group.names.get(&name).ok_or((crate::query::ErrorCode::XTDE3490, "unknown merge source"))?)
            };
            return Ok(group.members.iter().filter(|(index, _)| source.is_none_or(|id| id == *index))
                .map(|(_, item)| item.clone()).collect());
        }
        "current-group" => return ctx.group.as_ref().map(|g| g.members.clone())
            .ok_or((crate::query::ErrorCode::XTDE1061, "absent current group")),
        "current-grouping-key" => return ctx.group.as_ref().and_then(|g| g.key.as_ref())
            .map(|k| k.iter().cloned().map(Item::Atomic).collect())
            .ok_or((crate::query::ErrorCode::XTDE1071, "absent grouping key")),
        "position" => Integer(focus()?.1 as i64),
        "last" => Integer(focus()?.2 as i64),
        "QName" => {
            let uri = strings::string(&input)?;
            if args[0].is_empty() {
                return Err(TYPE);
            }
            let lexical = strings::string(&args[0])?;
            let (prefix, local) = lexical
                .split_once(':')
                .map_or((None, lexical.as_str()), |(p, l)| (Some(p), l));
            if !crate::import::ncname(local)
                || prefix.is_some_and(|p| uri.is_empty() || !crate::import::ncname(p))
            {
                return Err((FOCA0002, "invalid QName"));
            }
            let q = Atomic::QName(QName {
                uri,
                local: local.into(),
            });
            if prefix.is_some() {
                schema::derived("QName", lexical, Some(q))
            } else {
                q
            }
        }
        "count" => Integer(input.len() as i64),
        "exists" | "empty" => Boolean((name == "empty") == input.is_empty()),
        "function-name" | "function-arity" => {
            let [Item::Function(f)] = input.as_slice() else {
                return Err(TYPE);
            };
            if name == "function-name" {
                return Ok(f
                    .name()
                    .cloned()
                    .map(|q| Item::Atomic(Atomic::QName(q)))
                    .into_iter()
                    .collect());
            } else {
                Integer(i64::try_from(f.arity()).map_err(|_| MATH)?)
            }
        }
        "data" => {
            return collections::expand(&input)
                .iter()
                .map(|i| atomize(i).map(Item::Atomic))
                .collect();
        }
        "string" if matches!(input.as_slice(), [Item::Function(_)]) => {
            return Err((FOTY0014, "function has no string value"));
        }
        "string" if input.len() <= 1 => {
            String(input.first().map(Item::string_value).unwrap_or_default())
        }
        "string" => return Err(TYPE),
        "boolean" | "not" => Boolean(
            (name == "not")
                ^ effective_boolean(&input)
                    .ok_or((FORG0006, "undefined effective boolean value"))?,
        ),
        "distinct-values" => {
            let collation = resolve_collation(args.first(), default, ctx)?;
            return equality::distinct(
                collections::expand(&input).into_owned(),
                &collation,
                ctx.implicit_timezone,
            );
        }
        "deep-equal" => {
            let collation = resolve_collation(args.get(1), default, ctx)?;
            Boolean(equality::deep_equal(
                &input,
                &args[0],
                &collation,
                ctx.implicit_timezone,
            )?)
        }
        "head" => {
            input.truncate(1);
            return Ok(input);
        }
        "tail" => return Ok(input.into_iter().skip(1).collect()),
        "reverse" => {
            input.reverse();
            return Ok(input);
        }
        "zero-or-one" | "one-or-more" | "exactly-one" => {
            return match name {
                "zero-or-one" if input.len() > 1 => Err((FORG0003, "expected at most one item")),
                "one-or-more" if input.is_empty() => Err((FORG0004, "expected at least one item")),
                "exactly-one" if input.len() != 1 => Err((FORG0005, "expected exactly one item")),
                _ => Ok(input),
            };
        }
        "subsequence" => {
            let keep = bounds(&args)?;
            return Ok(input
                .into_iter()
                .enumerate()
                .filter_map(|(i, item)| keep(i).then_some(item))
                .collect());
        }
        "remove" | "insert-before" => {
            let pos = integer(&args[0])?;
            if name == "remove" {
                if pos > 0 && pos as usize <= input.len() {
                    input.remove(pos as usize - 1);
                }
            } else {
                let index = (pos.max(1) as usize - 1).min(input.len());
                input.splice(index..index, args.remove(1));
            }
            return Ok(input);
        }
        "sum" | "avg" | "min" | "max" => {
            let mut aggregate = Aggregate::new(name, &args, ctx, default)?;
            for item in collections::expand(&input).iter() {
                aggregate.push(item)?;
            }
            return Ok(aggregate
                .finish(&args)?
                .map(Item::Atomic)
                .into_iter()
                .collect());
        }
        "abs" | "round" | "round-half-to-even" | "ceiling" | "floor" | "number" => {
            return Ok(numbers::scalar(name, &input, &args)?
                .map(Item::Atomic)
                .into_iter()
                .collect());
        }
        "matches" | "replace" | "tokenize" | "analyze-string" => {
            return patterns::call(name, &input, &args);
        }
        _ => return library::call(name, input, args, ctx, default),
    };
    Ok(vec![Item::Atomic(value)])
}
pub(crate) fn resolve_uri(relative: &str, base: Option<&str>) -> Result<String> {
    use iri_string::types::{IriAbsoluteStr, IriReferenceStr};
    let bad = (FORG0002, "invalid URI");
    let relative = relative.trim();
    let r = IriReferenceStr::new(relative).map_err(|_| bad)?;
    if r.to_iri().is_ok() {
        return Ok(relative.into());
    }
    let base = base.ok_or((FONS0005, "no static base URI"))?.trim();
    if base
        .split_once(':')
        .is_some_and(|(_, p)| !p.starts_with('/'))
    {
        return Err(bad);
    }
    Ok(
        r.resolve_against(IriAbsoluteStr::new(base).map_err(|_| bad)?)
            .to_string(),
    )
}
