//! Pull-based expression evaluation. A range is replayable and reversible
//! without allocating its members. Other producers can fail between items.
use super::{Arc, BigInt, DynamicContext, Error, Expr, FunctionItem, Kind, Locals, Module, Query, STACK_GROW_SIZE, STACK_RED_ZONE, effective_boolean, functions, operators, types};
use super::ErrorCode::{FORG0001, FORG0006, Unsupported, XPST0008, XPTY0004, XQDY0054};
use crate::query::{Atomic, Item, Node, Sequence};
use num_traits::{FromPrimitive, ToPrimitive};

const LIMIT: usize = 1_000_000;
type StepResult<'a> = Result<Item<'a>, Error>;

mod binding;
mod comparison;
mod control;
mod flwor;
mod order;
mod window;
pub(super) use binding::Stored;

#[derive(Debug, Clone)]
pub(super) struct Range {
    first: BigInt,
    len: BigInt,
    descending: bool,
}
impl Range {
    pub(super) fn is_empty(&self) -> bool {
        self.len == BigInt::ZERO
    }
    fn advance(&mut self, n: &BigInt) {
        if self.descending {
            self.first -= n;
        } else {
            self.first += n;
        }
        self.len -= n;
    }

    fn reverse(&mut self) {
        if self.len != BigInt::ZERO {
            let distance = &self.len - 1;
            if self.descending {
                self.first -= distance;
            } else {
                self.first += distance;
            }
            self.descending = !self.descending;
        }
    }
}

pub(super) enum Stream<'a> {
    Range(Range),
    Items(std::vec::IntoIter<Item<'a>>),
    Pull(Box<dyn Iterator<Item = StepResult<'a>> + Send + 'a>),
}

impl<'a> Iterator for Stream<'a> {
    type Item = StepResult<'a>;
    fn next(&mut self) -> Option<Self::Item> {
        match self {
            Self::Range(r) if r.len == BigInt::ZERO => None,
            Self::Range(r) => {
                let n = r
                    .first
                    .to_i64()
                    .map(Atomic::Integer)
                    .unwrap_or_else(|| Atomic::BigInteger(r.first.clone()));
                if r.descending {
                    r.first -= 1;
                } else {
                    r.first += 1;
                }
                r.len -= 1;
                Some(Ok(Item::Atomic(n)))
            }
            Self::Items(v) => v.next().map(Ok),
            Self::Pull(it) => it.next(),
        }
    }
}

impl<'a> Stream<'a> {
    pub(super) fn items(v: Sequence<'a>) -> Self {
        Self::Items(v.into_iter())
    }
    pub(super) fn pull(it: impl Iterator<Item = StepResult<'a>> + Send + 'a) -> Self {
        Self::Pull(Box::new(it))
    }
    pub(super) fn deferred(result: Result<Self, Error>) -> Self {
        result.unwrap_or_else(|e| Self::pull(std::iter::once(Err(e))))
    }
    // Walk array members in order without copying a flattened sequence.
    // Each open array needs just its handle and two cursor positions.
    pub(super) fn expanded(mut self) -> impl Iterator<Item = StepResult<'a>> {
        let mut stack: Vec<(FunctionItem<'a>, usize, usize)> = Vec::new();
        std::iter::from_fn(move || {
            loop {
                let next = if let Some((array, member, index)) = stack.last_mut() {
                    let Some(items) = array.as_array().and_then(|a| a.get(*member)) else {
                        stack.pop();
                        continue;
                    };
                    let Some(item) = items.get(*index) else {
                        *member += 1;
                        *index = 0;
                        continue;
                    };
                    *index += 1;
                    Ok(item.clone())
                } else {
                    self.next()?
                };
                match next {
                    Ok(Item::Function(f)) if f.as_array().is_some() => stack.push((f, 0, 0)),
                    other => return Some(other),
                }
            }
        })
    }
    // Only atomizing callers expand typed nodes. Constructors and update
    // targets must retain the original node and its identity.
    pub(super) fn atomizing(self) -> impl Iterator<Item = StepResult<'a>> {
        let mut source = self.expanded();
        let mut list: Option<(Node<'a>, usize)> = None;
        std::iter::from_fn(move || {
            loop {
                if let Some((node, pos)) = &mut list
                    && let Some(value) = node.typed_values().and_then(|items| items.get(*pos))
                {
                    *pos += 1;
                    return Some(Ok(Item::Atomic(value.clone())));
                }
                match source.next()? {
                    Ok(Item::Node(n)) if n.typed_values().is_some() => list = Some((n, 0)),
                    item => return Some(item),
                }
            }
        })
    }
    // Empty input contributes exactly one tuple at position zero only when
    // requested. An error from the first pull is never treated as empty.
    fn for_items(
        mut self,
        allowing_empty: bool,
    ) -> impl Iterator<Item = Result<(usize, Sequence<'a>), Error>> + use<'a> {
        let mut pos = 0;
        std::iter::from_fn(move || match self.next() {
            Some(item) => {
                pos += 1;
                Some(item.map(|v| (pos, vec![v])))
            }
            None if allowing_empty && pos == 0 => {
                pos = 1;
                Some(Ok((0, vec![])))
            }
            None => None,
        })
    }

    fn len_known(&self) -> Option<BigInt> {
        match self {
            Self::Range(r) => Some(r.len.clone()),
            Self::Items(v) => Some(v.len().into()),
            Self::Pull(_) => None,
        }
    }
    pub(super) fn materialize(self, q: &Query, e: &Expr) -> Result<Sequence<'a>, Error> {
        self.collect_at(&q.source, e.offset)
    }
    pub(super) fn collect_at(self, source: &str, offset: usize) -> Result<Sequence<'a>, Error> {
        if let Self::Items(v) = self {
            return Ok(v.collect());
        }
        let limit = || {
            Error::new(
                source,
                offset,
                Unsupported,
                "materialized sequence exceeds one million items",
            )
        };
        if let Self::Range(r) = &self
            && r.len > LIMIT.into()
        {
            return Err(limit());
        }
        let mut out = Vec::new();
        for item in self {
            if out.len() == LIMIT {
                return Err(limit());
            }
            out.push(item?);
        }
        Ok(out)
    }

    fn with_focus_size(self, q: &Query, e: &Expr, body: &Expr) -> Result<(Self, usize), Error> {
        // An unknown size need not force the input when the expression
        // cannot inspect or capture last().
        if !needs_size(body) {
            return Ok((self, 0));
        }
        if let Some(len) = self.len_known() {
            let size = len
                .to_usize()
                .filter(|n| *n <= i64::MAX as usize)
                .ok_or_else(|| {
                    Error::new(
                        &q.source,
                        e.offset,
                        Unsupported,
                        "focus size exceeds supported range",
                    )
                })?;
            return Ok((self, size));
        }
        let v = self.materialize(q, e)?;
        let len = v.len();
        Ok((Self::items(v), len))
    }

    fn reverse(self, q: &Query, offset: usize) -> Result<Self, Error> {
        if let Self::Range(mut r) = self {
            r.reverse();
            return Ok(Self::Range(r));
        }
        let mut v = self.collect_at(&q.source, offset)?;
        v.reverse();
        Ok(Self::items(v))
    }

    // Zero-based offset and optional maximum number of items.
    fn slice(mut self, offset: BigInt, limit: Option<BigInt>) -> Self {
        if let Self::Range(mut r) = self {
            r.advance(&offset.min(r.len.clone()));
            if let Some(n) = limit {
                r.len = r.len.min(n);
            }
            return Self::Range(r);
        }
        let mut skip = offset.to_usize().unwrap_or(usize::MAX);
        let mut remaining = limit.and_then(|n| n.to_usize()).unwrap_or(usize::MAX);
        Self::pull(std::iter::from_fn(move || {
            if remaining == 0 {
                return None;
            }
            while skip > 0 {
                if let Err(e) = self.next()? {
                    return Some(Err(e));
                }
                skip -= 1;
            }
            remaining -= 1;
            self.next()
        }))
    }
}

// A comparison with one integer literal selects a contiguous interval.
// Keep dynamic operands on the general path for cardinality and type checks.
fn positional_slice(pred: &Expr) -> Option<(BigInt, Option<BigInt>)> {
    let position =
        |e: &Expr| matches!(&e.kind, Kind::Call(name,args) if name=="position" && args.is_empty());
    let (op, literal, reversed) = match &pred.kind {
        Kind::Literal(n) => ("=", n, false),
        Kind::Binary(op, left, right) => match (&left.kind, &right.kind) {
            (_, Kind::Literal(n)) if position(left) => (op.as_str(), n, false),
            (Kind::Literal(n), _) if position(right) => (op.as_str(), n, true),
            _ => return None,
        },
        _ => return None,
    };
    let n = literal.as_integer()?;
    // Positions are one-based, while slice offsets are zero-based.
    let before = || (&n - 1u8).max(BigInt::ZERO);
    Some(match (op, reversed) {
        ("=" | "eq", _) if n <= BigInt::ZERO => (BigInt::ZERO, Some(BigInt::ZERO)),
        ("=" | "eq", _) => (before(), Some(1.into())),
        ("<" | "lt", false) | (">" | "gt", true) => (BigInt::ZERO, Some(before())),
        ("<=" | "le", false) | (">=" | "ge", true) => (BigInt::ZERO, Some(n.max(BigInt::ZERO))),
        (">" | "gt", false) | ("<" | "lt", true) => (n.max(BigInt::ZERO), None),
        (">=" | "ge", false) | ("<=" | "le", true) => (before(), None),
        _ => return None,
    })
}

// Be conservative for indirect calls and expressions with nested scopes.
fn needs_size(e: &Expr) -> bool {
    match &e.kind {
        Kind::Literal(_) | Kind::Variable(_) | Kind::Context => false,
        Kind::Validate(_, e) | Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => {
            needs_size(e)
        }
        Kind::Binary(_, a, b) => needs_size(a) || needs_size(b),
        Kind::Sequence(items) => items.iter().any(needs_size),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => needs_size(condition) || needs_size(then_branch) || needs_size(else_branch),
        Kind::Call(name, args) => {
            matches!(name.as_str(), "last" | "function-lookup") || args.iter().any(needs_size)
        }
        _ => true,
    }
}

pub(super) fn handles(name: &str) -> bool {
    matches!(
        name,
        "string-join"
            | "codepoints-to-string"
            | "sum"
            | "avg"
            | "min"
            | "max"
            | "head"
            | "tail"
            | "reverse"
            | "subsequence"
            | "count"
            | "empty"
            | "exists"
            | "fold-left"
            | "fold-right"
            | "for-each"
            | "filter"
            | "for-each-pair"
    )
}

impl Query {
    pub(crate) fn needs_focus_size(&self) -> bool {
        !self.record_local() && needs_size(&self.expr)
    }

    // qual:api
    /// Pull result items on demand. Dropping the iterator stops evaluation.
    /// Dynamic errors are yielded once, then iteration ends.
    pub fn evaluate_iter<'q, 'a: 'q>(
        &'q self,
        context: &DynamicContext<'a>,
    ) -> impl Iterator<Item = Result<Item<'a>, Error>> + 'q + use<'q, 'a> {
        let values = Arc::default();
        let prepared = self.prepare(context, &values);
        let graph = prepared
            .as_ref()
            .ok()
            .and_then(|ctx| ctx.module.as_ref()?.links.owner.clone());
        let mut pending = Some(prepared);
        let mut stream = None;
        std::iter::from_fn(move || {
            let _keep_alive = &values;
            if let Some(ctx) = pending.take() {
                stream = Some(Stream::deferred(
                    ctx.and_then(|ctx| self.stream(&self.expr, &ctx, &mut vec![])),
                ));
            }
            let mut next = stream.as_mut()?.next();
            if let Some(Ok(Item::Function(f))) = &mut next
                && let Some(graph) = &graph
            {
                f.retain_libraries(graph);
            }
            if !matches!(next, Some(Ok(_))) {
                stream = None;
            }
            next
        })
    }

    pub(super) fn stream<'q, 'a: 'q>(
        &'q self,
        expr: &'q Expr,
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
    ) -> Result<Stream<'a>, Error> {
        let error = |code, msg| Error::new(&self.source, expr.offset, code, msg);
        let fault = |(c, m)| error(c, m);
        match &expr.kind {
            Kind::Transform(t) => stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                let transformed = self.transform_context(t, ctx.capture(locals))?;
                self.stream(&t.result, &transformed, &mut vec![])
            }),
            Kind::Control(c) => self.control(c, ctx, locals),
            Kind::ExternalDefault(name, default) => match ctx.variables.get(name) {
                Some(value) => value.open(),
                None => self.stream(default, ctx, locals),
            },
            Kind::Variable(name) => {
                if let Some(value) = locals
                    .iter()
                    .rev()
                    .find(|(key, _)| *key == name)
                    .map(|(_, v)| v)
                    .or_else(|| ctx.variables.get(name))
                {
                    return value.open();
                }
                // A function created in a global initializer can reference a
                // later global. Evaluate it in the module focus, never with
                // parameters or FLWOR variables from the calling expression.
                let Some(module) = &ctx.module else {
                    return Err(error(XPST0008, "unbound variable"));
                };
                if let Some(value) = module.imported_variable(name) {
                    return value.open();
                }
                if let Some(complete) = module.complete.get().and_then(std::sync::Weak::upgrade)
                    && let Some(value) = complete.globals.get(name)
                {
                    return value.open();
                }
                // An escaped function can outlive the evaluation that created it.
                let Some((_, init)) = module
                    .query
                    .declarations
                    .globals
                    .iter()
                    .find(|(n, _)| n == name)
                else {
                    return Err(error(XPST0008, "unbound variable"));
                };
                if module.resolving.contains(name) {
                    return Err(error(XQDY0054, "circular global variable dependency"));
                }
                let mut resolving = module.resolving.clone();
                resolving.push(name.clone());
                let mut global = ctx.clone();
                global.variables = module.globals.clone();
                global.focus = module.focus.clone();
                global.module = Some(Arc::new(Module {
                    links: module.links.clone(),
                    query: module.query.clone(),
                    globals: module.globals.clone(),
                    complete: module.complete.clone(),
                    focus: module.focus.clone(),
                    resolving,
                }));
                stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                    module.query.stream(init, &global, &mut vec![])
                })
            }
            Kind::Binary(op, l, r) if op == "to" => {
                let a = self.eval(l, ctx, locals)?;
                let b = self.eval(r, ctx, locals)?;
                let bound = |v: Atomic| match v.into_primitive() {
                    Atomic::UntypedAtomic(s) => {
                        Atomic::parse_integer(s.trim_matches([' ', '\t', '\n', '\r']))
                            .and_then(|n| n.as_integer())
                            .ok_or_else(|| error(FORG0001, "invalid integer"))
                    }
                    n => n.as_integer().ok_or_else(|| fault(operators::TYPE)),
                };
                let (Some(a), Some(b)) = (
                    operators::single(&a).map_err(fault)?,
                    operators::single(&b).map_err(fault)?,
                ) else {
                    return Ok(Stream::items(vec![]));
                };
                let first = bound(a)?;
                let len = (bound(b)? - &first + 1u8).max(BigInt::ZERO);
                Ok(Stream::Range(Range {
                    first,
                    len,
                    descending: false,
                }))
            }
            Kind::Sequence(v) if v.len() == 1 => self.stream(&v[0], ctx, locals),
            Kind::Sequence(v) => {
                let (ctx, q) = (ctx.capture(locals), self.clone());
                Ok(Stream::pull(v.clone().into_iter().flat_map(move |e| {
                    Stream::deferred(q.stream(&e, &ctx, &mut vec![]))
                })))
            }
            Kind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                let test =
                    effective_boolean(&self.eval(condition, ctx, locals)?).ok_or_else(|| {
                        error(
                            FORG0006,
                            "undefined effective boolean value in if condition",
                        )
                    })?;
                self.stream(if test { then_branch } else { else_branch }, ctx, locals)
            }
            Kind::Flwor(stages, body) => self.flwor(stages, body, ctx.capture(locals)),
            Kind::Let(..) => {
                let outer = locals.len();
                let mut tail = expr;
                while let Kind::Let(name, value, body) = &tail.kind {
                    let stored = Stored::defer(self, value, ctx, locals).for_body(name, body);
                    locals.push((name, stored));
                    tail = body;
                }
                let output = self.stream(tail, ctx, locals);
                locals.truncate(outer);
                output
            }
            Kind::For(binding, input, body) => {
                let items = self
                    .stream(input, ctx, locals)?
                    .for_items(binding.allowing_empty);
                let (ctx, q) = (ctx.capture(locals), self.clone());
                let (binding, body, offset) = (binding.clone(), body.clone(), input.offset);
                Ok(Stream::pull(items.flat_map(move |item| {
                    Stream::deferred(item.and_then(|tuple| {
                        let mut locals = vec![];
                        binding.bind(tuple, &mut locals, &q.source, offset)?;
                        q.stream(&body, &ctx, &mut locals)
                    }))
                })))
            }
            Kind::Binary(op, input, body) if op == "!" => {
                let (items, size) = self
                    .stream(input, ctx, locals)?
                    .with_focus_size(self, input, body)?;
                let (mut ctx, q, body) = (ctx.capture(locals), self.clone(), body.clone());
                Ok(Stream::pull(items.enumerate().flat_map(
                    move |(i, item)| {
                        Stream::deferred(item.and_then(|item| {
                            ctx.focus = Some((item, i + 1, size));
                            q.stream(&body, &ctx, &mut vec![])
                        }))
                    },
                )))
            }
            Kind::Filter(input, preds) => {
                let mut items = self.stream(input, ctx, locals)?;
                for pred in preds {
                    if let Kind::Call(name, _) = &pred.kind
                        && name == "last"
                        && let Some(len) = items.len_known()
                    {
                        items = items.slice((len - 1u8).max(BigInt::ZERO), Some(1.into()));
                        continue;
                    }
                    if let Some((offset, limit)) = positional_slice(pred) {
                        items = items.slice(offset, limit);
                        continue;
                    }
                    let (source, size) = items.with_focus_size(self, input, pred)?;
                    let (mut ctx, q, pred) = (ctx.capture(locals), self.clone(), pred.clone());
                    items = Stream::pull(source.enumerate().filter_map(move |(i, item)| {
                        item.and_then(|item| {
                            ctx.focus = Some((item.clone(), i + 1, size));
                            let result = q.eval(&pred, &ctx, &mut vec![])?;
                            Ok(q.predicate(&result, &pred, i)?.then_some(item))
                        })
                        .transpose()
                    }));
                }
                Ok(items)
            }
            Kind::UpdatingInvoke(_, target, args) | Kind::Invoke(target, args) => {
                let updating = matches!(expr.kind, Kind::UpdatingInvoke(..))
                    || matches!(target.kind, Kind::Reference(..))
                        && self.declarations.updating_calls.contains(&target.offset);
                let target = self.eval(target, ctx, locals)?;
                let [Item::Function(f)] = target.as_slice() else {
                    return Err(error(XPTY0004, "expected exactly one function item"));
                };
                if f.arity() != args.len() {
                    return Err(error(XPTY0004, "wrong dynamic function arity"));
                }
                if args.iter().any(Option::is_none) {
                    // Start fixed expressions in the partial application's focus.
                    // Their tails remain demand-driven across later calls.
                    let fixed = args
                        .iter()
                        .map(|arg| {
                            arg.as_ref()
                                .map(|e| self.stream(e, ctx, locals).map(Stored::from_stream))
                                .transpose()
                        })
                        .collect::<Result<Vec<_>, _>>()?;
                    return Ok(Stream::items(vec![Item::Function(f.partial(self, fixed))]));
                }
                let values = args
                    .iter()
                    .flatten()
                    .map(|e| Stored::defer(self, e, ctx, locals))
                    .collect();
                f.invoke_with_context(
                    values,
                    ctx.call_depth,
                    self,
                    expr.offset,
                    updating.then_some(ctx),
                )
            }
            Kind::Call(name, args) if handles(name) => {
                let inputs = args
                    .iter()
                    .map(|a| self.stream(a, ctx, locals))
                    .collect::<Result<Vec<_>, _>>()?;
                self.stream_call(name, inputs, expr.offset, ctx, args.last())
            }
            _ => self.eval(expr, ctx, locals).map(Stream::items),
        }
    }
}

impl Query {
    pub(super) fn stream_call<'a>(
        &self,
        name: &str,
        args: Vec<Stream<'a>>,
        offset: usize,
        ctx: &DynamicContext<'a>,
        callback: Option<&Expr>,
    ) -> Result<Stream<'a>, Error> {
        let arity = args.len();
        let mut args = args.into_iter();
        let fault = |(code, msg)| Error::new(&self.source, offset, code, msg);
        let mut input = args.next().ok_or_else(|| fault(operators::TYPE))?;
        let single = |v| Ok(Stream::items(vec![Item::Atomic(v)]));
        match name {
            "string-join" | "codepoints-to-string" => {
                let separator = args
                    .next()
                    .map(|s| s.atomizing().take(2).collect::<Result<Vec<_>, _>>())
                    .transpose()?;
                let mut builder =
                    functions::StringBuilder::new(name, separator.as_ref()).map_err(fault)?;
                for item in input.atomizing() {
                    builder.push(&item?).map_err(fault)?;
                }
                return single(Atomic::String(builder.output));
            }
            "head" => return Ok(input.slice(0.into(), Some(1.into()))),
            "tail" => return Ok(input.slice(1.into(), None)),
            "reverse" => return input.reverse(self, offset),
            "exists" | "empty" => {
                return single(Atomic::Boolean(
                    input.next().transpose()?.is_none() == (name == "empty"),
                ));
            }
            "sum" | "avg" | "min" | "max" => {
                if arity == 1
                    && let Stream::Range(r) = &input
                    && let Some((lo, hi)) = input.interval()
                {
                    let value = match name {
                        "min" => Atomic::from_integer(lo),
                        "max" => Atomic::from_integer(hi),
                        "sum" => Atomic::from_integer((lo + hi) * &r.len / 2),
                        _ => operators::arithmetic(
                            "div",
                            Atomic::from_integer(lo + hi),
                            Atomic::Integer(2),
                            ctx.implicit_timezone,
                        )
                        .map_err(fault)?,
                    };
                    return single(value);
                }
                let params = args
                    .map(|a| a.collect_at(&self.source, offset))
                    .collect::<Result<Vec<_>, _>>()?;
                let mut aggregate = functions::Aggregate::new(name, &params, ctx, &self.collation)
                    .map_err(fault)?;
                for item in input.atomizing() {
                    aggregate.push(&item?).map_err(fault)?;
                }
                let result = aggregate.finish(&params).map_err(fault)?;
                return Ok(Stream::items(
                    result.map(Item::Atomic).into_iter().collect(),
                ));
            }
            "count" => {
                let count = if let Some(n) = input.len_known() {
                    n
                } else {
                    input.try_fold(BigInt::ZERO, |n, item| item.map(|_| n + 1))?
                };
                return single(Atomic::from_integer(count));
            }
            "subsequence" => {
                const FIRST_POSITION: f64 = 1.0;
                let params = args
                    .map(|a| a.collect_at(&self.source, offset))
                    .collect::<Result<Vec<_>, _>>()?;
                let (start, end) = functions::window(&params).map_err(fault)?;
                if start.is_nan() || end.is_nan() || end <= start.max(FIRST_POSITION) {
                    return Ok(Stream::items(vec![]));
                }
                let Some(start_int) = BigInt::from_f64(start.max(FIRST_POSITION)) else {
                    return Ok(Stream::items(vec![]));
                };
                let offset = start_int - 1u8;
                let limit = BigInt::from_f64(end).map(|n| n - 1 - &offset);
                return Ok(input.slice(offset, limit));
            }
            _ => {}
        }
        let mut second = if name == "for-each-pair" {
            args.next()
        } else {
            None
        };
        let fold = matches!(name, "fold-left" | "fold-right");
        let mut acc = if fold {
            args.next()
                .ok_or_else(|| fault(operators::TYPE))?
                .collect_at(&self.source, offset)?
        } else {
            vec![]
        };

        let signature = functions::signatures::builtin(name, arity);
        let mut converted = types::convert(
            args.next()
                .ok_or_else(|| fault(operators::TYPE))?
                .collect_at(&self.source, offset)?,
            signature.params.last(),
            &self.namespaces,
        )
        .map_err(|c| fault((c, "invalid callback")))?;
        let Some(Item::Function(f)) = converted.pop() else {
            return Err(fault(operators::TYPE));
        };
        let depth = ctx.call_depth;
        let query = self.clone();
        let callback_fn = f.clone();
        let apply = move |values: Vec<Sequence<'a>>| {
            callback_fn.invoke_stream(
                values.into_iter().map(Stored::items).collect(),
                depth,
                &query,
                offset,
            )
        };
        match name {
            "for-each" => Ok(Stream::pull(input.flat_map(move |item| {
                Stream::deferred(item.and_then(|v| apply(vec![vec![v]])))
            }))),
            "for-each-pair" => {
                let mut right = second.take().ok_or_else(|| fault(operators::TYPE))?;
                // zip would discard an error pulled from the left when the
                // right iterator ends on the same step.
                let pairs = std::iter::from_fn(move || {
                    let a = match input.next()? {
                        Ok(v) => v,
                        Err(e) => return Some(Err(e)),
                    };
                    Some(right.next()?.map(|b| vec![vec![a], vec![b]]))
                });
                Ok(Stream::pull(pairs.flat_map(move |pair| {
                    Stream::deferred(pair.and_then(&apply))
                })))
            }
            "filter" => {
                let source = self.source.clone();
                Ok(Stream::pull(input.filter_map(move |item| {
                    item.and_then(|v| {
                        let result =
                            f.invoke_checked(vec![vec![v.clone()]], depth, &source, offset)?;
                        Ok(
                            matches!(result.as_slice(), [Item::Atomic(Atomic::Boolean(true))])
                                .then_some(v),
                        )
                    })
                    .transpose()
                })))
            }
            "fold-left" | "fold-right" => {
                let right = name == "fold-right";
                if right {
                    input = input.reverse(self, offset)?;
                }
                let stop = matches!(input, Stream::Range(_))
                    .then(|| callback.and_then(|c| stable_guard(c, right)))
                    .flatten();
                for item in input {
                    let item = vec![item?];
                    acc = f.invoke_checked(
                        if right {
                            vec![item, acc]
                        } else {
                            vec![acc, item]
                        },
                        depth,
                        &self.source,
                        offset,
                    )?;
                    if let Some((op, bound)) = stop
                        && let [Item::Atomic(n)] = acc.as_slice()
                        && matches!(n, Atomic::Integer(_) | Atomic::BigInteger(_))
                        && operators::compare(
                            op,
                            n.clone(),
                            bound.clone(),
                            (false, ctx.implicit_timezone),
                            &self.collation,
                        )
                        .map_err(fault)?
                    {
                        break;
                    }
                }
                Ok(Stream::items(acc))
            }
            _ => Err(fault(operators::TYPE)),
        }
    }
}

// The guard depends only on the accumulator, and the selected branch
// returns it unchanged. Only an infallible range can be abandoned here.
// Annotations could still reject a later item, so require untyped parameters.
fn stable_guard(callback: &Expr, right: bool) -> Option<(&str, &Atomic)> {
    let Kind::Inline(def) = &callback.kind else {
        return None;
    };
    if def.result.is_some()
        || def.params.len() != 2
        || def.params.iter().any(|(_, ty)| ty.is_some())
    {
        return None;
    }
    let acc = &def.params[usize::from(right)].0;
    let Kind::If {
        condition,
        then_branch,
        ..
    } = &def.body.kind
    else {
        return None;
    };
    let Kind::Binary(op, left, bound) = &condition.kind else {
        return None;
    };
    if !matches!(
        op.as_str(),
        "gt" | "ge" | "lt" | "le" | "eq" | "ne" | ">" | ">=" | "<" | "<=" | "=" | "!="
    ) {
        return None;
    }
    let Kind::Literal(n @ (Atomic::Integer(_) | Atomic::BigInteger(_))) = &bound.kind else {
        return None;
    };
    let identity = |e: &Expr| matches!(&e.kind,Kind::Variable(name) if name==acc);
    (identity(left) && identity(then_branch)).then_some((op, n))
}
