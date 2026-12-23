//! Materialize tuples at each XQuery ordering clause. The return expression
//! runs on demand after sorting and can emit any number of items per tuple.
use super::*;
use parser::{Binding, OrderKey, OrderStage};
use std::cmp::Ordering;

struct Row<'a> {
    variables: Variables<'a>,
    keys: Vec<Option<Atomic>>,
}

impl Query {
    pub(super) fn ordered<'a>(
        &self,
        stages: &[OrderStage],
        body: &Arc<Expr>,
        mut ctx: DynamicContext<'a>,
    ) -> Result<Stream<'a>, Error> {
        let mut tuples = vec![ctx.variables.clone()];
        for stage in stages {
            let mut rows = Vec::new();
            for variables in tuples {
                ctx.variables = variables;
                self.collect_rows(&stage.bindings, &stage.keys, &ctx, &mut vec![], &mut rows)?;
            }
            let tz = ctx.implicit_timezone;
            for (column, spec) in stage.keys.iter().enumerate() {
                self.prepare_column(&mut rows, column, spec, tz)?;
            }
            let order = functions::stable_order(rows.len(), |i, j| {
                for (column, spec) in stage.keys.iter().enumerate() {
                    let ord = spec
                        .compare(
                            rows[i].keys[column].as_ref(),
                            rows[j].keys[column].as_ref(),
                            tz,
                        )
                        .map_err(|(code, msg)| {
                            Error::new(&self.source, spec.expr.offset, code, msg)
                        })?;
                    if ord != Ordering::Equal {
                        return Ok(ord);
                    }
                }
                Ok(Ordering::Equal)
            })?;
            tuples = order
                .into_iter()
                .map(|i| rows[i].variables.clone())
                .collect();
        }
        let (q, body) = (self.clone(), body.clone());
        Ok(Stream::pull(tuples.into_iter().flat_map(
            move |variables| {
                ctx.variables = variables;
                Stream::deferred(q.stream(&body, &ctx, &mut vec![]))
            },
        )))
    }

    fn collect_rows<'a: 'q, 'q>(
        &'q self,
        bindings: &'q [Binding],
        specs: &'q [OrderKey],
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
        rows: &mut Vec<Row<'a>>,
    ) -> Result<(), Error> {
        if let Some((binding, rest)) = bindings.split_first() {
            let remaining = LIMIT - rows.len();
            let outer = locals.len();
            let mut next = |locals: &mut Locals<'q, 'a>| {
                let result = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                    self.collect_rows(rest, specs, ctx, locals, rows)
                });
                locals.truncate(outer);
                result
            };
            match binding {
                Binding::Where(expr) => {
                    if effective_boolean(&self.eval(expr, ctx, locals)?).ok_or_else(|| {
                        Error::new(
                            &self.source,
                            expr.offset,
                            FORG0006,
                            "undefined effective boolean value in where",
                        )
                    })? {
                        next(locals)?;
                    }
                }
                Binding::Let(name, expr) => {
                    locals.push((name, Stored::defer(self, expr, ctx, locals)));
                    next(locals)?
                }
                Binding::For(binding, expr) => {
                    let input = self.stream(expr, ctx, locals)?;
                    if rest.iter().all(|b| matches!(b, Binding::Let(..)))
                        && input
                            .len_known()
                            .is_some_and(|n| n > BigInt::from(remaining))
                    {
                        return Err(Error::new(
                            &self.source,
                            expr.offset,
                            Unsupported,
                            "order by exceeds one million tuples",
                        ));
                    }
                    for tuple in input.for_items(binding.allowing_empty) {
                        binding.bind(tuple?, locals, &self.source, expr.offset)?;
                        next(locals)?;
                    }
                }
            }
            return Ok(());
        }
        if rows.len() == LIMIT {
            return Err(Error::new(
                &self.source,
                specs[0].expr.offset,
                Unsupported,
                "order by exceeds one million tuples",
            ));
        }
        let mut keys = Vec::with_capacity(specs.len());
        for spec in specs {
            let expr = &spec.expr;
            let mut items = self.stream(expr, ctx, locals)?.expanded();
            let key = items
                .next()
                .transpose()?
                .map(|item| item.atomize())
                .transpose()
                .map_err(|code| {
                    Error::new(&self.source, expr.offset, code, "cannot atomize order key")
                })?;
            if items.next().transpose()?.is_some() {
                return Err(Error::new(
                    &self.source,
                    expr.offset,
                    XPTY0004,
                    "order key must be empty or singleton",
                ));
            }
            keys.push(key.map(|a| match a {
                Atomic::UntypedAtomic(s) => Atomic::String(s),
                other => other,
            }));
        }
        rows.push(Row {
            variables: ctx.capture(locals).variables,
            keys,
        });
        Ok(())
    }

    // Promote numerics across the whole column and check comparability even
    // when an earlier key distinguishes every tuple.
    fn prepare_column(
        &self,
        rows: &mut [Row<'_>],
        column: usize,
        spec: &OrderKey,
        tz: i16,
    ) -> Result<(), Error> {
        let error = |(code, msg)| Error::new(&self.source, spec.expr.offset, code, msg);
        let mut float = false;
        let mut double = false;
        let mut first = None;
        for key in rows.iter().filter_map(|r| r.keys[column].as_ref()) {
            let reference = first.get_or_insert_with(|| key.clone());
            operators::compare(
                "lt",
                reference.clone(),
                key.clone(),
                false,
                tz,
                &spec.collation,
            )
            .map_err(error)?;
            float |= key.type_name() == "float";
            double |= key.type_name() == "double";
        }
        if float || double {
            for key in rows.iter_mut().filter_map(|r| r.keys[column].as_mut()) {
                let value = operators::double(key.primitive()).map_err(error)?;
                *key = Atomic::Double(if double { value } else { value as f32 as f64 });
            }
        }
        Ok(())
    }
}

impl OrderKey {
    fn compare(
        &self,
        a: Option<&Atomic>,
        b: Option<&Atomic>,
        tz: i16,
    ) -> Result<Ordering, operators::Fault> {
        // Empty lies beyond NaN, which itself lies beyond all ordinary values.
        let rank = |v: Option<&Atomic>| match v {
            None => 0,
            Some(Atomic::Double(n)) if n.is_nan() => 1,
            _ => 2,
        };
        let ord = match (a, b) {
            (Some(x), Some(y)) if rank(a) == 2 && rank(b) == 2 => {
                if operators::compare("lt", x.clone(), y.clone(), false, tz, &self.collation)? {
                    Ordering::Less
                } else if operators::compare(
                    "eq",
                    x.clone(),
                    y.clone(),
                    false,
                    tz,
                    &self.collation,
                )? {
                    Ordering::Equal
                } else {
                    Ordering::Greater
                }
            }
            _ if self.empty_greatest => rank(b).cmp(&rank(a)),
            _ => rank(a).cmp(&rank(b)),
        };
        Ok(if self.descending { ord.reverse() } else { ord })
    }
}
