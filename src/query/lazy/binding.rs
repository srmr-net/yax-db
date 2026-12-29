//! A binding owns the lexical environment at its definition. Readers have
//! independent positions and share one producer, including its terminal error.
use super::{Arc, Atomic, BigInt, DynamicContext, Error, Expr, Item, Kind, Locals, Query, Range, Sequence, Stream, types};
use crate::query::{QName, parser};
use crate::query::ErrorCode::{XPTY0004, XQDY0054};
use std::sync::{
    Mutex,
    atomic::{AtomicU64, Ordering},
};

// A lazy initializer belongs to its binding site. A later try expression
// that first forces it must not intercept its errors. Only relative creation
// order matters, so independent evaluations may freely interleave.
static EPOCH: AtomicU64 = AtomicU64::new(0);
pub(super) fn begin_try() -> u64 {
    EPOCH.fetch_add(1, Ordering::Relaxed) + 1
}

#[derive(Clone)]
pub(in crate::query) enum Stored<'a> {
    Items(Arc<Sequence<'a>>),
    Global(Arc<Global<'a>>),
    Deferred(Arc<Mutex<State<'a>>>, u64),
}

// Detect circular dependencies before re-entering a producer's mutex.
// Independent readers on other threads still share the replay buffer.
pub(in crate::query) struct Global<'a> {
    value: Stored<'a>,
    source: Arc<str>,
    offset: usize,
}

thread_local! {
    static ACTIVE: std::cell::RefCell<Vec<usize>> = const { std::cell::RefCell::new(Vec::new()) };
}

struct ActiveGlobal;
impl Drop for ActiveGlobal {
    fn drop(&mut self) {
        ACTIVE.with_borrow_mut(|stack| stack.pop());
    }
}

impl Global<'_> {
    fn enter(&self) -> Result<ActiveGlobal, Error> {
        let id = std::ptr::from_ref(self).addr();
        ACTIVE.with_borrow_mut(|stack| {
            if stack.contains(&id) {
                return Err(Error::new(
                    &self.source,
                    self.offset,
                    XQDY0054,
                    "circular global variable dependency",
                ));
            }
            stack.push(id);
            Ok(ActiveGlobal)
        })
    }
}

pub(in crate::query) enum State<'a> {
    Pending(Box<(Query, Expr, DynamicContext<'a>)>, bool),
    Range(Range),
    Ranges(Vec<Range>),
    Replay {
        source: Option<Stream<'a>>,
        prefix: Sequence<'a>,
        error: Option<Error>,
    },
    Failed(Error),
}

impl parser::ForBinding {
    pub(in crate::query) fn bind<'q, 'a>(
        &'q self,
        (pos, value): (usize, Sequence<'a>),
        locals: &mut Locals<'q, 'a>,
        source: &str,
        offset: usize,
    ) -> Result<(), Error> {
        if self.required.as_ref().is_some_and(|ty| !ty.matches(&value)) {
            return Err(Error::new(
                source,
                offset,
                XPTY0004,
                "value does not match binding type",
            ));
        }
        locals.push((&self.name, Stored::items(value)));
        if let Some(name) = &self.position {
            let position = Atomic::from_integer(pos.into());
            locals.push((name, Stored::items(vec![Item::Atomic(position)])));
        }
        Ok(())
    }
}

impl<'a> DynamicContext<'a> {
    pub(in crate::query) fn capture(&self, locals: &Locals<'_, 'a>) -> Self {
        let mut ctx = self.clone();
        for (name, value) in locals {
            Arc::make_mut(&mut ctx.variables).insert((*name).clone(), value.clone());
        }
        ctx
    }
}

impl<'a> Stored<'a> {
    // Passing a directly referenced global into a lazy function call
    // establishes a dependency even before the callee pulls any items.
    pub(in crate::query) fn check_argument(&self) -> Result<(), Error> {
        if let Self::Global(global) = self {
            global.enter()?;
        }
        Ok(())
    }

    // Reuse globals forced by a context-item initializer. A pending
    // binding must instead capture the newly established focus.
    pub(in crate::query) fn initialized_global(&self) -> bool {
        let Self::Global(global) = self else {
            return false;
        };
        match &global.value {
            Self::Deferred(shared, _) => !matches!(*shared.lock().unwrap(), State::Pending(..)),
            Self::Global(_) => global.value.initialized_global(),
            Self::Items(_) => true,
        }
    }

    pub(in crate::query) fn global(q: &Query, expr: &Expr, ctx: &DynamicContext<'a>) -> Self {
        Self::Global(Arc::new(Global {
            value: Self::defer(q, expr, ctx, &vec![]),
            source: q.source.clone(),
            offset: expr.offset,
        }))
    }

    pub(in crate::query) fn items(v: Sequence<'a>) -> Self {
        Self::Items(Arc::new(v))
    }
    pub(in crate::query) fn from_stream(stream: Stream<'a>) -> Self {
        match stream {
            Stream::Items(items) if items.len() <= 1 => Self::items(items.collect()),
            stream => Self::Deferred(
                Arc::new(Mutex::new(State::ready(stream))),
                EPOCH.load(Ordering::Relaxed),
            ),
        }
    }
    pub(in crate::query) fn defer(
        q: &Query,
        e: &Expr,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Self {
        if let Kind::Literal(value) = &e.kind {
            return Self::items(vec![Item::Atomic(value.clone())]);
        }
        if let Kind::Variable(name) = &e.kind
            && let Some(value) = locals
                .iter()
                .rev()
                .find(|(k, _)| *k == name)
                .map(|(_, v)| v)
                .or_else(|| ctx.variables.get(name))
        {
            return value.clone();
        }
        if let Kind::Variable(name) = &e.kind
            && let Some(module) = &ctx.module
            && let Some(complete) = module.complete.get().and_then(std::sync::Weak::upgrade)
            && let Some(value) = complete.globals.get(name)
        {
            return value.clone();
        }
        if let Some(mut ranges) = literal_ranges(e) {
            if ranges.len() == 1
                && let Some(range) = ranges.pop()
            {
                return Self::from_stream(Stream::Range(range));
            }
            return Self::Deferred(
                Arc::new(Mutex::new(State::Ranges(ranges))),
                EPOCH.load(Ordering::Relaxed),
            );
        }
        Self::Deferred(
            Arc::new(Mutex::new(State::Pending(
                Box::new((q.clone(), e.clone(), ctx.capture(locals))),
                false,
            ))),
            EPOCH.load(Ordering::Relaxed),
        )
    }

    pub(in crate::query) fn for_body(mut self, name: &QName, body: &Expr) -> Self {
        // A shared binding may already have readers outside this scope.
        if let Self::Deferred(shared, _) = &mut self
            && let Some(state) = Arc::get_mut(shared)
            && let State::Pending(_, linear) = state.get_mut().unwrap_or_else(|e| e.into_inner())
        {
            *linear = reads(body, name) <= 1;
        }
        self
    }

    pub(in crate::query) fn open(&self) -> Result<Stream<'a>, Error> {
        let (shared, epoch) = match self {
            Self::Items(v) => return Ok(Stream::items(v.as_ref().clone())),
            Self::Global(global) => {
                let _guard = global.enter()?;
                let stream = global.value.open()?;
                let Stream::Pull(mut source) = stream else {
                    return Ok(stream);
                };
                let global = global.clone();
                return Ok(Stream::pull(std::iter::from_fn(move || {
                    let _guard = match global.enter() {
                        Ok(guard) => guard,
                        Err(e) => return Some(Err(e)),
                    };
                    source.next()
                })));
            }
            Self::Deferred(shared, epoch) => (shared, *epoch),
        };
        let origin = move |mut e: Error| {
            e.binding_epoch = e.binding_epoch.min(epoch);
            e
        };
        let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
        if let State::Pending(plan, linear) = &*state {
            let (q, e, ctx) = plan.as_ref();
            let result = stacker::maybe_grow(
                crate::query::STACK_RED_ZONE,
                crate::query::STACK_GROW_SIZE,
                || q.stream(e, ctx, &mut vec![]),
            );
            if *linear {
                return match result.map_err(origin)? {
                    Stream::Pull(source) => {
                        Ok(Stream::pull(source.map(move |v| v.map_err(origin))))
                    }
                    other => Ok(other),
                };
            }
            *state = match result {
                Ok(s) => State::ready(s),
                Err(e) => State::Failed(origin(e)),
            };
        }
        match &*state {
            State::Range(r) => return Ok(Stream::Range(r.clone())),
            State::Ranges(ranges) => {
                return Ok(Stream::pull(
                    ranges.clone().into_iter().flat_map(Stream::Range),
                ));
            }
            State::Failed(e) => return Err(e.clone()),
            _ => {}
        }
        drop(state);
        let shared = shared.clone();
        let mut pos = 0;
        let mut done = false;
        Ok(Stream::pull(std::iter::from_fn(move || {
            if done {
                return None;
            }
            let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
            let State::Replay {
                source,
                prefix,
                error,
            } = &mut *state
            else {
                done = true;
                return None;
            };
            if let Some(v) = prefix.get(pos) {
                pos += 1;
                return Some(Ok(v.clone()));
            }
            match source.as_mut().and_then(Iterator::next) {
                Some(Ok(v)) => {
                    // Once only this cursor remains, no future reader can rewind.
                    if Arc::strong_count(&shared) > 1 {
                        prefix.push(v.clone());
                        pos += 1;
                    } else {
                        prefix.clear();
                    }
                    Some(Ok(v))
                }
                result => {
                    *source = None;
                    if let Some(Err(e)) = result {
                        *error = Some(origin(e));
                    }
                    done = true;
                    error.clone().map(Err)
                }
            }
        })))
    }
}

impl<'a> State<'a> {
    fn ready(s: Stream<'a>) -> Self {
        match s {
            Stream::Range(r) => Self::Range(r),
            source => Self::Replay {
                source: Some(source),
                prefix: vec![],
                error: None,
            },
        }
    }
}

// Literal integer lists and ranges are replayable from their bounds. A
// declared sequence type can be checked once without expanding the ranges.
fn literal_ranges(expr: &Expr) -> Option<Vec<Range>> {
    use types::{Occurrence, Operator, SequenceType};
    let (value, required) = match &expr.kind {
        Kind::Type(
            Operator::Declared(
                ty @ SequenceType::Items(_, Occurrence::Many | Occurrence::NonEmpty),
            ),
            value,
        ) => (value.as_ref(), Some(ty)),
        Kind::Sequence(_) => (expr, None),
        _ => return None,
    };
    fn append(expr: &Expr, ranges: &mut Vec<Range>) -> Option<()> {
        let (first, len) = match &expr.kind {
            Kind::Sequence(parts) => {
                for part in parts {
                    append(part, ranges)?;
                }
                return Some(());
            }
            Kind::Binary(op, lo, hi) if op == "to" => {
                let (Kind::Literal(lo), Kind::Literal(hi)) = (&lo.kind, &hi.kind) else {
                    return None;
                };
                let first = lo.as_integer()?;
                let len = hi.as_integer()? - &first + 1u8;
                if len <= BigInt::ZERO {
                    return Some(());
                }
                (first, len)
            }
            Kind::Literal(n) => (n.as_integer()?, 1u8.into()),
            _ => return None,
        };
        ranges.push(Range {
            first,
            len,
            descending: false,
        });
        Some(())
    }
    let mut ranges = Vec::new();
    append(value, &mut ranges)?;
    if let Some(SequenceType::Items(item, size)) = required {
        // All emitted items are xs:integer, even when their values fit a
        // narrower type. A variable declaration does not cast them.
        if ranges.is_empty() {
            if matches!(size, Occurrence::NonEmpty) {
                return None;
            }
        } else if !matches!(item, types::ItemType::Any)
            && !matches!(item, types::ItemType::Atomic(name) if types::subtype("integer", name))
        {
            return None;
        }
    }
    Some(ranges)
}

// Count only reads that can be proved to occur at most once. In particular,
// an inline function may escape, and a predicate or loop body can run once
// per input item. Passing a variable on can also create a replayable alias.
fn reads(e: &Expr, name: &QName) -> usize {
    let repeated = |e: &Expr| if reads(e, name) == 0 { 0 } else { 2 };
    match &e.kind {
        Kind::Literal(_) | Kind::Context | Kind::Reference(..) => 0,
        Kind::Variable(n) => usize::from(n == name),
        Kind::ExternalDefault(_, value) => reads(value, name),
        Kind::Validate(_, a) | Kind::Unary(_, a) | Kind::Type(_, a) | Kind::Constructor(_, a) => {
            reads(a, name)
        }
        Kind::StringConstructor(v) | Kind::Sequence(v) | Kind::Array(v, _) | Kind::Call(_, v) => {
            v.iter().map(|e| reads(e, name)).sum()
        }
        Kind::Map(v) => v.iter().map(|(k, v)| reads(k, name) + reads(v, name)).sum(),
        Kind::ComputedStep {
            input: l, step: r, ..
        } => reads(l, name) + repeated(r),
        Kind::Binary(op, l, r) if op == "!" => reads(l, name) + repeated(r),
        Kind::Binary(_, l, r) => reads(l, name) + reads(r, name),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => reads(condition, name) + reads(then_branch, name).max(reads(else_branch, name)),
        Kind::For(binding, input, body) => {
            let shadows = &binding.name == name || binding.position.as_ref() == Some(name);
            reads(input, name) + if shadows { 0 } else { repeated(body) }
        }
        Kind::Quantified(_, n, input, body) => {
            reads(input, name) + if &n.name == name { 0 } else { repeated(body) }
        }
        Kind::Let(n, value, body) => {
            repeated(value) + if n == name { 0 } else { reads(body, name) }
        }
        Kind::Inline(def) => repeated(&def.body),
        Kind::Filter(input, preds) => {
            reads(input, name) + preds.iter().map(repeated).sum::<usize>()
        }
        Kind::Lookup(input, key) => {
            reads(input, name) + key.as_deref().map_or(0, |k| reads(k, name))
        }
        Kind::UpdatingInvoke(_, f, args) | Kind::Invoke(f, args) => {
            reads(f, name) + args.iter().flatten().map(repeated).sum::<usize>()
        }
        Kind::Control(_)
        | Kind::Flwor(..)
        | Kind::Path(..)
        | Kind::Direct(_)
        | Kind::Transform(_)
        | Kind::Update(..)
        | Kind::Computed(_) => 2,
    }
}
