//! A binding owns the lexical environment at its definition. Readers have
//! independent positions and share one producer, including its terminal error.
use super::*;
use std::sync::Mutex;

#[derive(Clone)]
pub(in crate::query) enum Stored<'a> {
    Items(Arc<Sequence<'a>>),
    Deferred(Arc<Mutex<State<'a>>>),
}

pub(in crate::query) enum State<'a> {
    Pending(Box<(Query, Expr, DynamicContext<'a>)>),
    Range(Range),
    Replay {
        source: Option<Stream<'a>>,
        prefix: Sequence<'a>,
        error: Option<Error>,
    },
    Failed(Error),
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
    pub(in crate::query) fn items(v: Sequence<'a>) -> Self {
        Self::Items(Arc::new(v))
    }
    pub(in crate::query) fn from_stream(stream: Stream<'a>) -> Self {
        Self::Deferred(Arc::new(Mutex::new(State::ready(stream))))
    }
    pub(super) fn defer(
        q: &Query,
        e: &Expr,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Self {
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
        Self::Deferred(Arc::new(Mutex::new(State::Pending(Box::new((
            q.clone(),
            e.clone(),
            ctx.capture(locals),
        ))))))
    }

    pub(in crate::query) fn open(&self) -> Result<Stream<'a>, Error> {
        let shared = match self {
            Self::Items(v) => return Ok(Stream::items(v.as_ref().clone())),
            Self::Deferred(shared) => shared,
        };
        let mut state = shared.lock().unwrap();
        if let State::Pending(plan) = &*state {
            let (q, e, ctx) = plan.as_ref();
            *state = match stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                q.stream(e, ctx, &mut vec![])
            }) {
                Ok(s) => State::ready(s),
                Err(e) => State::Failed(e),
            };
        }
        match &*state {
            State::Range(r) => return Ok(Stream::Range(r.clone())),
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
            let mut state = shared.lock().unwrap();
            let State::Replay {
                source,
                prefix,
                error,
            } = &mut *state
            else {
                unreachable!()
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
                        *error = Some(e);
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
