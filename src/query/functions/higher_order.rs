//! Static calls and named references share the same callback conversions
//! and error locations. Iteration does not install a new XPath focus.
use super::{Atomic, Collation, DynamicContext, Fault, Item, Sequence, TYPE, call, collections, data, integer, picture, signatures, single, strings};
use crate::query::{Arc, Bindings, DecimalFormats, Error, ErrorValue, FN, FunctionItem, types};
use crate::query::ErrorCode::{FOER0000, XPTY0117};
use std::result::Result as StdResult;

pub(in crate::query) struct CallEnv<'a> {
    pub collation: &'a Collation,
    pub namespaces: &'a Arc<Bindings>,
    pub formats: &'a Arc<DecimalFormats>,
}

pub(in crate::query) fn invoke<'a>(
    name: &str,
    mut args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    env: CallEnv<'_>,
    (source, offset): (&str, usize),
) -> StdResult<Sequence<'a>, Error> {
    let CallEnv {
        collation,
        namespaces,
        formats,
    } = env;
    let error = |(code, msg): Fault| Error::new(source, offset, code, msg);
    if signatures::extended(name, args.len()).is_some() {
        let signature = signatures::builtin(name, args.len());
        for (value, ty) in args.iter_mut().zip(&signature.params) {
            *value = types::convert(std::mem::take(value), Some(ty), namespaces)
                .map_err(|code| error((code, "invalid standard function argument")))?;
        }
    }
    match name {
        "xslt:accumulator-before" | "xslt:accumulator-after" => {
            use crate::query::ErrorCode::{XTDE3340, XTDE3350, XTTE3360};
            let raw = strings::string(&args[0]).map_err(error)?;
            let key = crate::query::static_context::resolve_eqname(&raw, &namespaces.prefixes)
                .map_err(|_| error((XTDE3340, "invalid accumulator name")))?;
            let sheet = ctx.evaluation.stylesheet.as_ref()
                .ok_or_else(|| error((XTDE3340, "undeclared accumulator")))?;
            let Some((item, _, _)) = &ctx.focus else {
                return Err(error((XTDE3350, "absent accumulator context")));
            };
            let Item::Node(node) = item else {
                return Err(error((XTTE3360, "accumulator requires a node")));
            };
            return sheet.accumulator(key, node, name == "xslt:accumulator-after")
                .map_err(|e| Error::stylesheet(source, offset, e));
        }
        "xslt:key" => {
            use crate::query::ErrorCode::{XTDE1260, XTDE1270};
            let raw = strings::string(&args[0]).map_err(error)?;
            let name = crate::query::static_context::resolve_eqname(&raw, &namespaces.prefixes)
                .map_err(|_| error((XTDE1260, "invalid key name")))?;
            let sheet = ctx.evaluation.stylesheet.as_ref()
                .ok_or_else(|| error((XTDE1260, "undeclared key")))?;
            let subtree = args.len() == 3;
            let origin = if subtree {
                args.pop().and_then(|mut v| v.pop())
            } else {
                ctx.focus.as_ref().map(|f| f.0.clone())
            };
            let Some(Item::Node(node)) = origin else {
                return Err(error((XTDE1270, "key requires a context node")));
            };
            return sheet.key(name, args.pop().unwrap(), &node, subtree)
                .map_err(|e| Error::stylesheet(source, offset, e));
        }
        "doc" if ctx.xslt => {
            let uri = strings::string(&args[0]).map_err(error)?;
            return call(name, args, ctx, collation).map_err(|fault| {
                let mut e = error(fault);
                e.message = format!("{}: {uri}", e.message);
                e
            });
        }
        "xslt:system-property" => {
            let raw = strings::string(&args[0]).map_err(error)?;
            let q = crate::query::static_context::resolve_eqname(&raw, &namespaces.prefixes)
                .map_err(|_| error((crate::query::ErrorCode::XTDE1390, "invalid property name")))?;
            let value = if q.uri == "http://www.w3.org/1999/XSL/Transform" {
                match q.local.as_str() {
                    "version" => "3.0",
                    "vendor-url" => "https://github.com/srmr-net/yax-db",
                    "vendor" | "product-name" => "yax-db",
                    "product-version" => env!("CARGO_PKG_VERSION"),
                    "xpath-version" => "3.1",
                    "xsd-version" => "1.0",
                    "is-schema-aware" | "supports-serialization" | "supports-higher-order-functions" => "yes",
                    "supports-dynamic-evaluation" if !ctx.disable_evaluation => "yes",
                    "supports-dynamic-evaluation" | "supports-streaming" | "supports-backwards-compatibility" => "no",
                    _ => "",
                }
            } else { "" };
            return Ok(vec![Item::Atomic(Atomic::String(value.into()))]);
        }
        "xslt:element-available" => {
            let raw = strings::string(&args[0]).map_err(error)?;
            let q = crate::query::static_context::resolve_eqname(&raw, &namespaces.prefixes)
                .map_err(|_| error((crate::query::ErrorCode::XTDE1440, "invalid element name")))?;
            let available = crate::xslt::element_available(&q)
                && !(ctx.disable_evaluation && q.local == "evaluate");
            return Ok(vec![Item::Atomic(Atomic::Boolean(available))]);
        }
        "xslt:function-available" => {
            let raw = strings::string(&args[0]).map_err(error)?;
            let mut q = crate::query::static_context::resolve_eqname(&raw, &namespaces.prefixes)
                .map_err(|_| error((crate::query::ErrorCode::XTDE1400, "invalid function name")))?;
            if q.uri.is_empty() && !raw.trim().starts_with("Q{") {
                q.uri = FN.into();
            }
            let arity = args.get(1).map(|v| integer(v)).transpose().map_err(error)?;
            let matches = |n| arity.is_none_or(|a| usize::try_from(a) == Ok(n));
            let available = ctx.evaluation.stylesheet.as_ref().is_some_and(|s| s.available(&q, arity))
                || (matches(1) && namespaces.schemas.constructor(&q))
                || (q.uri == FN && match q.local.as_str() {
                    "accumulator-before" | "accumulator-after" => ctx.xslt && matches(1),
                    "current-merge-group" => ctx.xslt && (matches(0) || matches(1)),
                    "current-merge-key" => ctx.xslt && matches(0),
                    "current" | "current-output-uri" | "current-group" | "current-grouping-key" => ctx.xslt && matches(0),
                    "element-available" | "system-property" => matches(1),
                    "regex-group" | "unparsed-entity-uri" | "unparsed-entity-public-id" => ctx.xslt && matches(1),
                    "copy-of" | "snapshot" => ctx.xslt && (matches(0) || matches(1)),
                    "key" => ctx.xslt && (matches(2) || matches(3)),
                    "function-available" => matches(1) || matches(2),
                    _ => false,
                })
                || (!(q.uri == FN && q.local == "put") && match arity {
                    Some(a) => usize::try_from(a).is_ok_and(|n| signatures::available(&q, n) == Some(true)),
                    // Every built-in has a minimum arity of five or less.
                    None => (0..=5).any(|n| signatures::available(&q, n) == Some(true)),
                });
            return Ok(vec![Item::Atomic(Atomic::Boolean(available))]);
        }
        "error" => {
            let mut e = error((FOER0000, "explicit error"));
            if let Some([Item::Atomic(a)]) = args.first().map(Vec::as_slice)
                && let Atomic::QName(q) = a.primitive()
            {
                e.error_name = Some(q.clone())
            }
            if let Some(description) = args.get(1) {
                e.message = strings::string(description).map_err(error)?;
            }
            if let Some(values) = ctx.evaluation.error_values.upgrade() {
                let token = Arc::new(());
                let mut values = values.lock().unwrap_or_else(|e| e.into_inner());
                values.retain(|v| v.token.strong_count() != 0);
                values.push(ErrorValue {
                    token: Arc::downgrade(&token),
                    code: args.first_mut().and_then(Vec::pop),
                    value: args.get_mut(2).map(std::mem::take).unwrap_or_default(),
                });
                e.payload = Some(token);
            }
            return Err(e);
        }
        "apply" | "random-number-generator" => {
            return collections::call(name, args, ctx, collation, (source, offset));
        }
        n if n.starts_with("map:") || n.starts_with("array:") => {
            return collections::call(name, args, ctx, collation, (source, offset));
        }
        n if n.starts_with("format-") => {
            let input = args.remove(0);
            return picture::call(n, input, args, namespaces, formats).map_err(error);
        }
        "parse-json" | "json-to-xml" | "json-doc" => {
            return data::json::call(name, args, ctx, namespaces, (source, offset));
        }
        "sort" => return super::library::sort(args, ctx, collation, source, offset),
        "function-lookup" => {
            let q = match single(&args[0]).map_err(error)?.map(Atomic::into_primitive) {
                Some(Atomic::QName(q)) => q,
                Some(Atomic::UntypedAtomic(_)) => {
                    return Err(error((
                        XPTY0117,
                        "cannot implicitly convert untypedAtomic to QName",
                    )));
                }
                _ => return Err(error(TYPE)),
            };
            let Ok(n) = usize::try_from(integer(&args[1]).map_err(error)?) else {
                return Ok(vec![]);
            };
            if q.uri == FN && q.local == "put" && !ctx.evaluation.xquery {
                return Ok(vec![]);
            }
            if signatures::available(&q, n) != Some(true)
                && !(ctx.xslt && q.uri == FN && ((q.local == "current-merge-group" && n <= 1)
                    || (q.local == "current-merge-key" && n == 0)))
                && !(ctx.xslt && q.uri == FN && matches!(q.local.as_str(), "regex-group" | "accumulator-before" | "accumulator-after") && n == 1)
                && !(ctx.xslt && ctx.evaluation.stylesheet.is_some()
                    && q.uri == FN
                    && q.local == "key"
                    && matches!(n, 2 | 3))
                && !ctx
                    .evaluation
                    .stylesheet
                    .as_ref()
                    .is_some_and(|s| s.contains(&q, n))
                && !(n == 1 && namespaces.schemas.constructor(&q))
                && !ctx
                    .module
                    .as_ref()
                    .is_some_and(|m| m.function(&(q.clone(), n)).is_some())
            {
                return Ok(vec![]);
            }
            return Ok(vec![Item::Function(FunctionItem::new(
                (&q, n),
                collation,
                namespaces,
                formats,
                ctx,
            ))]);
        }
        "for-each" | "filter" | "for-each-pair" | "fold-left" | "fold-right" => {}
        _ => return call(name, args, ctx, collation).map_err(error),
    }
    // Convert once even for empty input. This checks the function arity
    // immediately and applies argument and result contracts at each call.
    let signature = signatures::builtin(name, args.len());
    let callback = types::convert(
        args.pop().ok_or_else(|| error(TYPE))?,
        signature.params.last(),
        namespaces,
    )
    .map_err(|code| error((code, "invalid callback")))?;
    let [Item::Function(f)] = callback.as_slice() else {
        return Err(error(TYPE));
    };
    let apply = |args| f.invoke_checked(args, ctx.call_depth, source, offset);
    let mut inputs = args.into_iter();
    let input = inputs.next().ok_or_else(|| error(TYPE))?;
    let mut out = Vec::new();
    match name {
        "for-each" => {
            for item in input {
                out.extend(apply(vec![vec![item]])?);
            }
        }
        "filter" => {
            for item in input {
                let result = apply(vec![vec![item.clone()]])?;
                if matches!(result.as_slice(), [Item::Atomic(Atomic::Boolean(true))]) {
                    out.push(item);
                }
            }
        }
        "for-each-pair" => {
            for (left, right) in input.into_iter().zip(inputs.next().ok_or_else(|| error(TYPE))?) {
                out.extend(apply(vec![vec![left], vec![right]])?);
            }
        }
        "fold-left" => {
            out = inputs.next().ok_or_else(|| error(TYPE))?;
            for item in input {
                out = apply(vec![out, vec![item]])?;
            }
        }
        "fold-right" => {
            out = inputs.next().ok_or_else(|| error(TYPE))?;
            for item in input.into_iter().rev() {
                out = apply(vec![vec![item], out])?;
            }
        }
        _ => return Err(error(TYPE)),
    }
    Ok(out)
}
