//! Replace a named call's frame when its only remaining work is to return
//! the callee's stream. Keep result conversion outside the iteration.
use super::{Arc, DynamicContext, Error, Item, Locals, Query, SequenceType, Stored, Stream, convert_argument, parser, types, unrestricted};
use crate::query::{Expr, Kind, effective_boolean};
use crate::query::ErrorCode::{FORG0006, Unsupported};

// Bound nonproductive recursion even when a sequence prefix is empty.
const MAX_STEPS: usize = 1_000_000;

struct Call<'a> {
    definition: Arc<parser::Inline>,
    args: Vec<Stored<'a>>,
    offset: usize,
}

enum Step<'a> {
    Done(Stream<'a>),
    Next(Call<'a>),
    Prefix(Stream<'a>, Call<'a>),
}

fn target<'q>(
    query: &'q Query,
    caller: &parser::Inline,
    expr: &'q Expr,
) -> Option<(&'q Arc<parser::Inline>, &'q [Option<Expr>])> {
    let Kind::Invoke(function, args) = &expr.kind else {
        return None;
    };
    let Kind::Reference(name, arity) = &function.kind else {
        return None;
    };
    // Zero-argument cycles cannot change their inputs. Leave them under
    // the ordinary recursion guard, as well as partial applications.
    if args.is_empty() || args.len() != *arity || args.iter().any(Option::is_none) {
        return None;
    }
    let callee = query.declarations.functions.get(&(name.clone(), *arity))?;
    if callee.is_updating() {
        return None;
    }
    let same_contract = match (&caller.result, &callee.result) {
        (Some(a), Some(b)) => a.subtype_of(b) && b.subtype_of(a),
        (a, b) => unrestricted(a.as_ref()) && unrestricted(b.as_ref()),
    };
    same_contract.then_some((callee, args))
}

// A deferred accumulator such as $total + $n would otherwise retain
// every previous frame until the last iteration. Only fold arithmetic
// on values already in hand. Leave failures and unused producers lazy.
fn argument<'q, 'a: 'q>(
    query: &'q Query,
    expr: &'q Expr,
    ctx: &DynamicContext<'a>,
    locals: &mut Locals<'q, 'a>,
) -> Stored<'a> {
    let ready = |e: &Expr| match &e.kind {
        Kind::Literal(_) => true,
        Kind::Variable(n) => matches!(
            locals.iter().rev().find(|(name, _)| *name == n),
            Some((_, Stored::Items(items))) if matches!(items.as_slice(), [Item::Atomic(_)])
        ),
        _ => false,
    };
    if let Kind::Binary(op, left, right) = &expr.kind
        && matches!(op.as_str(), "+" | "-" | "*" | "div" | "idiv" | "mod")
        && ready(left)
        && ready(right)
        && let Ok(value) = query.eval(expr, ctx, locals)
    {
        return Stored::items(value);
    }
    Stored::defer(query, expr, ctx, locals)
}

fn step<'a>(
    query: &Query,
    ctx: &DynamicContext<'a>,
    call: Call<'a>,
    caller: &Query,
) -> Result<Step<'a>, Error> {
    let def = &call.definition;
    let mut locals = Vec::with_capacity(call.args.len());
    for ((name, ty), arg) in def.params.iter().zip(call.args) {
        let value = convert_argument(arg, ty.as_ref(), &query.namespaces, caller, call.offset)?;
        locals.push((name, value.for_body(name, &def.body)));
    }
    let mut expr = &def.body;
    loop {
        match &expr.kind {
            Kind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let test = effective_boolean(&query.eval(condition, ctx, &mut locals)?)
                    .ok_or_else(|| {
                        Error::new(
                            &query.source,
                            expr.offset,
                            FORG0006,
                            "undefined effective boolean value in if condition",
                        )
                    })?;
                expr = if test { then_branch } else { else_branch };
            }
            Kind::Let(name, value, body) => {
                let value = Stored::defer(query, value, ctx, &locals).for_body(name, body);
                locals.push((name, value));
                expr = body;
            }
            Kind::Sequence(parts) if parts.len() == 1 => expr = &parts[0],
            _ => break,
        }
    }
    // A comma expression can yield a prefix before the next call. Never
    // move singleton or nonempty result checks across that boundary.
    let (prefix, last) = match &expr.kind {
        Kind::Sequence(parts)
            if !parts.is_empty()
                && (unrestricted(def.result.as_ref())
                    || matches!(
                        def.result,
                        Some(SequenceType::Items(_, types::Occurrence::Many))
                    )) =>
        {
            let (last, prefix) = parts.split_last().unwrap();
            (prefix, last)
        }
        _ => (&[][..], expr),
    };
    let Some((callee, args)) = target(query, def, last) else {
        return query.stream(expr, ctx, &mut locals).map(Step::Done);
    };
    let next = Call {
        definition: callee.clone(),
        args: args
            .iter()
            .flatten()
            .map(|arg| argument(query, arg, ctx, &mut locals))
            .collect(),
        offset: last.offset,
    };
    if prefix.is_empty() {
        return Ok(Step::Next(next));
    }
    let (ctx, query, prefix) = (ctx.capture(&locals), query.clone(), prefix.to_vec());
    let output = Stream::pull(
        prefix
            .into_iter()
            .flat_map(move |part| Stream::deferred(query.stream(&part, &ctx, &mut vec![]))),
    );
    Ok(Step::Prefix(output, next))
}

// Stop at the first output boundary. A consumer such as head() may
// never request the continuation, including its argument conversions.
fn advance<'a>(
    query: &Query,
    ctx: &DynamicContext<'a>,
    mut call: Call<'a>,
    caller: &Query,
    remaining: &mut usize,
) -> Result<(Stream<'a>, Option<Call<'a>>), Error> {
    let mut origin = caller;
    while *remaining > 0 {
        *remaining -= 1;
        match step(query, ctx, call, origin)? {
            Step::Done(output) => return Ok((output, None)),
            Step::Next(next) => call = next,
            Step::Prefix(output, next) => return Ok((output, Some(next))),
        }
        origin = query;
    }
    Err(Error::new(
        &query.source,
        call.offset,
        Unsupported,
        "tail call iteration limit exceeded",
    ))
}

pub(super) fn run<'a>(
    query: &Query,
    ctx: DynamicContext<'a>,
    definition: &Arc<parser::Inline>,
    args: Vec<Stored<'a>>,
    caller: &Query,
    offset: usize,
) -> Result<Stream<'a>, Error> {
    let call = Call {
        definition: definition.clone(),
        args,
        offset,
    };
    let mut remaining = MAX_STEPS;
    let (mut output, mut pending) = advance(query, &ctx, call, caller, &mut remaining)?;
    if pending.is_none() {
        return Ok(output);
    }
    let query = query.clone();
    Ok(Stream::pull(std::iter::from_fn(move || {
        loop {
            if let Some(item) = output.next() {
                remaining = MAX_STEPS;
                return Some(item);
            }
            let next = pending.take()?;
            match stacker::maybe_grow(
                crate::query::STACK_RED_ZONE,
                crate::query::STACK_GROW_SIZE,
                || advance(&query, &ctx, next, &query, &mut remaining),
            ) {
                Ok(pair) => (output, pending) = pair,
                Err(e) => return Some(Err(e)),
            }
        }
    })))
}
