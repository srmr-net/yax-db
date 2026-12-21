//! Static calls and named references share the same callback conversions
//! and error locations. Iteration does not install a new XPath focus.
use super::*;
use std::result::Result as StdResult;

pub(in crate::query) fn invoke<'a>(
    name: &str,
    mut args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
    collation: &Collation,
    namespaces: &Arc<HashMap<String, String>>,
    source: &str,
    offset: usize,
) -> StdResult<Sequence<'a>, Error> {
    let error = |(code, msg): Fault| Error::new(source, offset, code, msg);
    match name {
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
            if signatures::available(&q, n) != Some(true) {
                return Ok(vec![]);
            }
            return Ok(vec![Item::Function(FunctionItem::new(
                &q, n, collation, namespaces, ctx,
            ))]);
        }
        "for-each" | "filter" | "for-each-pair" | "fold-left" | "fold-right" => {}
        _ => return call(name, args, ctx, collation).map_err(error),
    }
    // Convert once even for empty input. This checks the function arity
    // immediately and applies argument and result contracts at each call.
    let signature = signatures::builtin(name, args.len());
    let callback = types::convert(args.pop().unwrap(), signature.params.last(), namespaces)
        .map_err(|code| error((code, "invalid callback")))?;
    let [Item::Function(f)] = callback.as_slice() else {
        return Err(error(TYPE));
    };
    let apply = |args| f.invoke_checked(args, ctx.call_depth, source, offset);
    let mut inputs = args.into_iter();
    let input = inputs.next().unwrap();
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
            for (left, right) in input.into_iter().zip(inputs.next().unwrap()) {
                out.extend(apply(vec![vec![left], vec![right]])?);
            }
        }
        "fold-left" => {
            out = inputs.next().unwrap();
            for item in input {
                out = apply(vec![out, vec![item]])?;
            }
        }
        "fold-right" => {
            out = inputs.next().unwrap();
            for item in input.into_iter().rev() {
                out = apply(vec![vec![item], out])?;
            }
        }
        _ => unreachable!(),
    }
    Ok(out)
}
