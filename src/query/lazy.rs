//! Pull-based expression evaluation. A range is replayable and reversible
//! without allocating its members. Other producers can fail between items.
use super::*;
use num_traits::{FromPrimitive, ToPrimitive};

const LIMIT: usize = 1_000_000;
type StepResult<'a> = Result<Item<'a>, Error>;

#[derive(Debug, Clone)]
pub(super) enum Stored<'a> {
    Items(Arc<Sequence<'a>>),
    Range(Range),
}
impl<'a> Stored<'a> {
    pub(super) fn items(items: Sequence<'a>) -> Self {
        Self::Items(Arc::new(items))
    }
}

#[derive(Debug, Clone)]
pub(super) struct Range {
    first: BigInt,
    len: BigInt,
    descending: bool,
}
impl Range {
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

pub(super) enum Stream<'q, 'a> {
    Range(Range),
    Items(std::vec::IntoIter<Item<'a>>),
    Pull(Box<dyn Iterator<Item = StepResult<'a>> + 'q>),
}

impl<'a> Iterator for Stream<'_, 'a> {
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

impl<'q, 'a: 'q> Stream<'q, 'a> {
    fn items(v: Sequence<'a>) -> Self {
        Self::Items(v.into_iter())
    }
    fn pull(it: impl Iterator<Item = StepResult<'a>> + 'q) -> Self {
        Self::Pull(Box::new(it))
    }
    fn deferred(result: Result<Self, Error>) -> Self {
        result.unwrap_or_else(|e| Self::pull(std::iter::once(Err(e))))
    }
    fn len_known(&self) -> Option<BigInt> {
        match self {
            Self::Range(r) => Some(r.len.clone()),
            Self::Items(v) => Some(v.len().into()),
            Self::Pull(_) => None,
        }
    }
    pub(super) fn materialize(self, q: &Query, e: &Expr) -> Result<Sequence<'a>, Error> {
        if let Self::Items(v) = self {
            return Ok(v.collect());
        }
        let limit = || {
            Error::new(
                &q.source,
                e.offset,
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

    fn reverse(self, q: &Query, e: &Expr) -> Result<Self, Error> {
        if let Self::Range(mut r) = self {
            r.reverse();
            return Ok(Self::Range(r));
        }
        let mut v = self.materialize(q, e)?;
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

// Be conservative for indirect calls and expressions with nested scopes.
fn needs_size(e: &Expr) -> bool {
    match &e.kind {
        Kind::Literal(_) | Kind::Variable(_) | Kind::Context => false,
        Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => needs_size(e),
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
        "sum"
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
    /// Pull result items on demand. Dropping the iterator stops evaluation.
    /// Dynamic errors are yielded once, then iteration ends.
    pub fn evaluate_iter<'q, 'a: 'q>(
        &'q self,
        context: &DynamicContext<'a>,
    ) -> impl Iterator<Item = Result<Item<'a>, Error>> + 'q + use<'q, 'a> {
        let mut pending = Some(self.prepare(context));
        let mut stream = None;
        std::iter::from_fn(move || {
            if let Some(ctx) = pending.take() {
                stream = Some(Stream::deferred(
                    ctx.and_then(|ctx| self.stream(&self.expr, &ctx, &mut vec![])),
                ));
            }
            let next = stream.as_mut()?.next();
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
    ) -> Result<Stream<'q, 'a>, Error> {
        let error = |code, msg| Error::new(&self.source, expr.offset, code, msg);
        let fault = |(c, m)| error(c, m);
        match &expr.kind {
            Kind::Variable(name) => {
                match locals
                    .iter()
                    .rev()
                    .find(|(key, _)| *key == name)
                    .map(|(_, v)| v)
                    .or_else(|| ctx.variables.get(name))
                    .ok_or_else(|| error(XPST0008, "unbound variable"))?
                {
                    Stored::Items(v) => Ok(Stream::items(v.as_ref().clone())),
                    Stored::Range(r) => Ok(Stream::Range(r.clone())),
                }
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
                let (ctx, mut scope) = (ctx.clone(), locals.clone());
                Ok(Stream::pull(v.iter().flat_map(move |e| {
                    Stream::deferred(self.stream(e, &ctx, &mut scope))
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
            Kind::Let(name, value, body) => {
                let stored = match self.stream(value, ctx, locals)? {
                    Stream::Range(r) => Stored::Range(r),
                    other => Stored::items(other.materialize(self, value)?),
                };
                locals.push((name, stored));
                let output = self.stream(body, ctx, locals);
                locals.pop();
                output
            }
            Kind::For(name, input, body) => {
                let input = self.stream(input, ctx, locals)?;
                let (ctx, mut scope) = (ctx.clone(), locals.clone());
                Ok(Stream::pull(input.flat_map(move |item| {
                    Stream::deferred(item.and_then(|item| {
                        scope.push((name, Stored::items(vec![item])));
                        let out = self.stream(body, &ctx, &mut scope);
                        scope.pop();
                        out
                    }))
                })))
            }
            Kind::Binary(op, input, body) if op == "!" => {
                let (items, size) = self
                    .stream(input, ctx, locals)?
                    .with_focus_size(self, input, body)?;
                let (mut ctx, mut scope) = (ctx.clone(), locals.clone());
                Ok(Stream::pull(items.enumerate().flat_map(
                    move |(i, item)| {
                        Stream::deferred(item.and_then(|item| {
                            ctx.focus = Some((item, i + 1, size));
                            self.stream(body, &ctx, &mut scope)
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
                    if let Kind::Literal(n) = &pred.kind
                        && let Some(pos) = n.as_integer()
                    {
                        items = if pos <= BigInt::ZERO {
                            Stream::items(vec![])
                        } else {
                            items.slice(pos - 1, Some(1.into()))
                        };
                        continue;
                    }
                    let (source, size) = items.with_focus_size(self, input, pred)?;
                    let (mut ctx, mut scope) = (ctx.clone(), locals.clone());
                    items = Stream::pull(source.enumerate().filter_map(move |(i, item)| {
                        item.and_then(|item| {
                            ctx.focus = Some((item.clone(), i + 1, size));
                            let result = self.eval(pred, &ctx, &mut scope)?;
                            Ok(self.predicate(&result, pred, i)?.then_some(item))
                        })
                        .transpose()
                    }));
                }
                Ok(items)
            }
            Kind::Call(name, args) if handles(name) => {
                self.stream_call(name, args, expr, ctx, locals)
            }
            _ => self.eval(expr, ctx, locals).map(Stream::items),
        }
    }
}

impl Query {
    fn stream_call<'q, 'a: 'q>(
        &'q self,
        name: &'q str,
        args: &'q [Expr],
        expr: &Expr,
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
    ) -> Result<Stream<'q, 'a>, Error> {
        let mut input = self.stream(&args[0], ctx, locals)?;
        let fault = |(code, msg)| Error::new(&self.source, expr.offset, code, msg);
        let single = |v| Ok(Stream::items(vec![Item::Atomic(v)]));
        match name {
            "head" => return Ok(input.slice(0.into(), Some(1.into()))),
            "tail" => return Ok(input.slice(1.into(), None)),
            "reverse" => return input.reverse(self, expr),
            "exists" | "empty" => {
                return single(Atomic::Boolean(
                    input.next().transpose()?.is_none() == (name == "empty"),
                ));
            }
            "sum" | "avg" | "min" | "max" => {
                if args.len() == 1
                    && let Stream::Range(r) = &input
                    && r.len != BigInt::ZERO
                {
                    let distance = &r.len - 1u8;
                    let (lo, hi) = if r.descending {
                        (&r.first - distance, r.first.clone())
                    } else {
                        (r.first.clone(), &r.first + distance)
                    };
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
                let mut values = vec![input.materialize(self, &args[0])?];
                for arg in &args[1..] {
                    values.push(self.eval(arg, ctx, locals)?);
                }
                return functions::invoke(
                    name,
                    values,
                    ctx,
                    &self.collation,
                    &self.namespaces,
                    &self.source,
                    expr.offset,
                )
                .map(Stream::items);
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
                let params = args[1..]
                    .iter()
                    .map(|a| self.eval(a, ctx, locals))
                    .collect::<Result<Vec<_>, _>>()?;
                let (start, end) = functions::window(&params).map_err(fault)?;
                if start.is_nan() || end.is_nan() || end <= start.max(1.) {
                    return Ok(Stream::items(vec![]));
                }
                let offset = BigInt::from_f64(start.max(1.)).unwrap() - 1u8;
                let limit = BigInt::from_f64(end).map(|n| n - 1 - &offset);
                return Ok(input.slice(offset, limit));
            }
            _ => {}
        }
        let mut second = if name == "for-each-pair" {
            Some(self.stream(&args[1], ctx, locals)?)
        } else {
            None
        };
        let fold = matches!(name, "fold-left" | "fold-right");
        let mut acc = if fold {
            self.eval(&args[1], ctx, locals)?
        } else {
            vec![]
        };
        let callback = args.last().unwrap();
        let signature = functions::signatures::builtin(name, args.len());
        let mut converted = types::convert(
            self.eval(callback, ctx, locals)?,
            signature.params.last(),
            &self.namespaces,
        )
        .map_err(|c| fault((c, "invalid callback")))?;
        let Some(Item::Function(f)) = converted.pop() else {
            return Err(fault(operators::TYPE));
        };
        let (depth, offset) = (ctx.call_depth, expr.offset);
        let apply = move |values| f.invoke_checked(values, depth, &self.source, offset);
        match name {
            "for-each" => Ok(Stream::pull(input.flat_map(move |item| {
                Stream::deferred(item.and_then(|v| apply(vec![vec![v]])).map(Stream::items))
            }))),
            "for-each-pair" => {
                let mut right = second.take().unwrap();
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
                    Stream::deferred(pair.and_then(&apply).map(Stream::items))
                })))
            }
            "filter" => Ok(Stream::pull(input.filter_map(move |item| {
                item.and_then(|v| {
                    let result = apply(vec![vec![v.clone()]])?;
                    Ok(
                        matches!(result.as_slice(), [Item::Atomic(Atomic::Boolean(true))])
                            .then_some(v),
                    )
                })
                .transpose()
            }))),
            "fold-left" | "fold-right" => {
                let right = name == "fold-right";
                if right {
                    input = input.reverse(self, expr)?;
                }
                let stop = matches!(input, Stream::Range(_))
                    .then(|| stable_guard(callback, right))
                    .flatten();
                for item in input {
                    let item = vec![item?];
                    acc = apply(if right {
                        vec![item, acc]
                    } else {
                        vec![acc, item]
                    })?;
                    if let Some((op, bound)) = stop
                        && let [Item::Atomic(n)] = acc.as_slice()
                        && matches!(n, Atomic::Integer(_) | Atomic::BigInteger(_))
                        && operators::compare(
                            op,
                            n.clone(),
                            bound.clone(),
                            false,
                            ctx.implicit_timezone,
                            &self.collation,
                        )
                        .map_err(fault)?
                    {
                        break;
                    }
                }
                Ok(Stream::items(acc))
            }
            _ => unreachable!(),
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
