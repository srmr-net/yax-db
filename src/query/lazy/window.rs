//! One cursor per incoming tuple. Retain overlapping input only until the
//! earliest candidate start has been processed, so results stay in start order.
use super::{Arc, Atomic, DynamicContext, Error, Item, LIMIT, Query, Sequence, Stored, Stream, effective_boolean};
use crate::query::{Variables, parser};
use crate::query::ErrorCode::{FORG0006, Unsupported, XPTY0004};
use parser::{Window, WindowBoundary};
use std::collections::VecDeque;

pub(super) struct Windows<'a> {
    query: Query,
    ctx: DynamicContext<'a>,
    spec: Arc<Window>,
    input: Stream<'a>,
    buffer: VecDeque<Item<'a>>,
    previous: Option<Item<'a>>,
    position: usize,
    pending: Option<Variables<'a>>,
    exhausted: bool,
}

impl<'a> Windows<'a> {
    pub(super) fn new(
        query: Query,
        ctx: DynamicContext<'a>,
        spec: Arc<Window>,
        input: Stream<'a>,
    ) -> Self {
        Self {
            query,
            ctx,
            spec,
            input,
            buffer: VecDeque::new(),
            previous: None,
            position: 1,
            pending: None,
            exhausted: false,
        }
    }

    fn ensure(&mut self, i: usize) -> Result<bool, Error> {
        while self.buffer.len() <= i && !self.exhausted {
            match self.input.next().transpose()? {
                Some(item) => self.buffer.push_back(item),
                None => self.exhausted = true,
            }
        }
        Ok(i < self.buffer.len())
    }

    fn advance(&mut self, n: usize) {
        self.previous = self.buffer.drain(..n).next_back();
        self.position += n;
    }

    fn boundary(
        &mut self,
        boundary: &WindowBoundary,
        i: usize,
        mut vars: Variables<'a>,
    ) -> Result<(bool, Variables<'a>), Error> {
        if boundary.variables[3].is_some() {
            self.ensure(i + 1)?;
        }
        for (slot, name) in boundary.variables.iter().enumerate() {
            let Some(name) = name else {
                continue;
            };
            let value = match slot {
                0 => Some(self.buffer[i].clone()),
                1 => Some(Item::Atomic(Atomic::from_integer(
                    (self.position + i).into(),
                ))),
                2 if i == 0 => self.previous.clone(),
                2 => Some(self.buffer[i - 1].clone()),
                _ => self.buffer.get(i + 1).cloned(),
            };
            Arc::make_mut(&mut vars)
                .insert(name.clone(), Stored::items(value.into_iter().collect()));
        }
        let mut ctx = self.ctx.clone();
        ctx.variables = vars;
        let test = &boundary.condition;
        let values = self.query.eval(test, &ctx, &mut vec![])?;
        let matches = effective_boolean(&values).ok_or_else(|| {
            Error::new(
                &self.query.source,
                test.offset,
                FORG0006,
                "undefined effective boolean value in window condition",
            )
        })?;
        Ok((matches, ctx.variables))
    }

    fn next_window(&mut self) -> Result<Option<Variables<'a>>, Error> {
        let spec = self.spec.clone();
        while self.ensure(0)? {
            let start = if let Some(vars) = self.pending.take() {
                vars
            } else {
                let (yes, vars) = self.boundary(&spec.start, 0, self.ctx.variables.clone())?;
                if !yes {
                    self.advance(1);
                    continue;
                }
                vars
            };
            let mut len = 1;
            let mut result = loop {
                if len > LIMIT {
                    return Err(Error::new(
                        &self.query.source,
                        spec.input.offset,
                        Unsupported,
                        "window exceeds one million items",
                    ));
                }
                if let Some(end) = &spec.end {
                    let (matched, vars) = self.boundary(end, len - 1, start.clone())?;
                    if matched {
                        break Some(vars);
                    }
                    if !self.ensure(len)? {
                        break (!spec.only).then_some(vars);
                    }
                } else {
                    // A new start terminates the prior window immediately before it.
                    if !self.ensure(len)? {
                        break Some(start);
                    }
                    let (matched, vars) =
                        self.boundary(&spec.start, len, self.ctx.variables.clone())?;
                    if matched {
                        self.pending = Some(vars);
                        break Some(start);
                    }
                }
                len += 1;
            };
            if let Some(vars) = &mut result {
                let items: Sequence<'a> = self.buffer.iter().take(len).cloned().collect();
                if spec.required.as_ref().is_some_and(|ty| !ty.matches(&items)) {
                    return Err(Error::new(
                        &self.query.source,
                        spec.input.offset,
                        XPTY0004,
                        "window does not match declared type",
                    ));
                }
                Arc::make_mut(vars).insert(spec.name.clone(), Stored::items(items));
            }
            self.advance(if spec.sliding { 1 } else { len });
            if result.is_some() {
                return Ok(result);
            }
        }
        Ok(None)
    }
}

impl<'a> Iterator for Windows<'a> {
    type Item = Result<Variables<'a>, Error>;
    fn next(&mut self) -> Option<Self::Item> {
        self.next_window().transpose()
    }
}
