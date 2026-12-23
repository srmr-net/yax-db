//! Materialize tuples at XQuery ordering and grouping clauses. The return expression
//! runs on demand after the final stage and can emit any number of items per tuple.
use super::*;
use parser::{Binding, FlworStage, GroupKey, TupleOperation};

pub(super) struct Row<'a> {
    pub(super) variables: Variables<'a>,
    pub(super) keys: Vec<Option<Atomic>>,
}

impl Query {
    pub(super) fn flwor<'a>(
        &self,
        stages: &[FlworStage],
        body: &Arc<Expr>,
        mut ctx: DynamicContext<'a>,
    ) -> Result<Stream<'a>, Error> {
        let mut tuples = vec![ctx.variables.clone()];
        for stage in stages {
            let mut rows = Vec::new();
            for variables in tuples {
                ctx.variables = variables;
                self.collect_rows(
                    &stage.bindings,
                    &stage.operation,
                    &ctx,
                    &mut vec![],
                    &mut rows,
                )?;
            }
            let tz = ctx.implicit_timezone;
            tuples = match &stage.operation {
                TupleOperation::Group { keys, members } => {
                    self.group_rows(rows, keys, members, tz)?
                }
                TupleOperation::Order(keys) => self.order_rows(rows, keys, tz)?,
            };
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
        operation: &'q TupleOperation,
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
        rows: &mut Vec<Row<'a>>,
    ) -> Result<(), Error> {
        if let Some((binding, rest)) = bindings.split_first() {
            let remaining = LIMIT - rows.len();
            let outer = locals.len();
            let mut next = |locals: &mut Locals<'q, 'a>| {
                let result = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                    self.collect_rows(rest, operation, ctx, locals, rows)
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
                            "FLWOR stage exceeds one million tuples",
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
                match operation {
                    TupleOperation::Order(k) => k[0].expr.offset,
                    TupleOperation::Group { keys, .. } => keys[0].offset,
                },
                Unsupported,
                "FLWOR stage exceeds one million tuples",
            ));
        }
        let tuple = ctx.capture(locals);
        let keys = match operation {
            TupleOperation::Order(specs) => specs
                .iter()
                .map(|spec| {
                    let stream = self.stream(&spec.expr, &tuple, &mut vec![])?;
                    Ok(self.tuple_key(stream, spec.expr.offset)?.map(|a| match a {
                        Atomic::UntypedAtomic(s) => Atomic::String(s),
                        other => other,
                    }))
                })
                .collect::<Result<Vec<_>, Error>>()?,
            TupleOperation::Group { keys, .. } => keys
                .iter()
                .map(|spec| {
                    let key = self.tuple_key(tuple.variables[&spec.name].open()?, spec.offset)?;
                    if let Some(ty) = &spec.required {
                        let value = key.clone().map(Item::Atomic);
                        if !ty.matches(value.as_slice()) {
                            return Err(Error::new(
                                &self.source,
                                spec.offset,
                                XPTY0004,
                                "group key does not match declared type",
                            ));
                        }
                    }
                    Ok(key)
                })
                .collect::<Result<Vec<_>, Error>>()?,
        };
        rows.push(Row {
            variables: tuple.variables,
            keys,
        });
        Ok(())
    }

    fn tuple_key(&self, stream: Stream<'_>, offset: usize) -> Result<Option<Atomic>, Error> {
        let mut items = stream.expanded();
        let key = items
            .next()
            .transpose()?
            .map(|item| item.atomize())
            .transpose()
            .map_err(|code| Error::new(&self.source, offset, code, "cannot atomize FLWOR key"))?;
        if items.next().transpose()?.is_some() {
            return Err(Error::new(
                &self.source,
                offset,
                XPTY0004,
                "FLWOR key must be empty or singleton",
            ));
        }
        Ok(key)
    }
}

// Hashing only narrows the search. Cross-type numeric promotion and temporal
// comparisons still need the same equality rules as distinct-values().
#[derive(Hash, Eq, PartialEq)]
enum Bucket {
    Empty,
    String(Vec<u8>),
    Number(u32),
    Boolean(bool),
    Name(QName),
    Other,
}

impl GroupKey {
    fn bucket(&self, key: Option<&Atomic>) -> Bucket {
        match key.map(Atomic::primitive) {
            None => Bucket::Empty,
            Some(Atomic::String(s) | Atomic::UntypedAtomic(s)) => {
                Bucket::String(self.collation.sort_key(s))
            }
            Some(Atomic::Boolean(v)) => Bucket::Boolean(*v),
            Some(Atomic::QName(q)) => Bucket::Name(q.clone()),
            Some(Atomic::Schema(_)) => Bucket::Other,
            Some(n) => operators::double(n).map_or(Bucket::Other, |value| {
                Bucket::Number(functions::numeric_bucket(value))
            }),
        }
    }
}

impl Query {
    fn group_rows<'a>(
        &self,
        rows: Vec<Row<'a>>,
        specs: &[GroupKey],
        members: &[QName],
        tz: i16,
    ) -> Result<Vec<Variables<'a>>, Error> {
        let mut index: HashMap<Vec<Bucket>, Vec<usize>> = HashMap::new();
        let mut groups: Vec<Vec<usize>> = Vec::new();
        for (i, row) in rows.iter().enumerate() {
            let bucket = specs
                .iter()
                .zip(&row.keys)
                .map(|(spec, key)| spec.bucket(key.as_ref()))
                .collect();
            let candidates = index.entry(bucket).or_default();
            let mut found = None;
            'candidate: for &g in candidates.iter() {
                let first = &rows[groups[g][0]];
                for ((a, b), spec) in first.keys.iter().zip(&row.keys).zip(specs) {
                    let equal = match (a, b) {
                        (None, None) => true,
                        (Some(a), Some(b)) => functions::atomic_equal(a, b, &spec.collation, tz)
                            .map_err(|(code, msg)| {
                                Error::new(&self.source, spec.offset, code, msg)
                            })?,
                        _ => false,
                    };
                    if !equal {
                        continue 'candidate;
                    }
                }
                found = Some(g);
                break;
            }
            if let Some(g) = found {
                groups[g].push(i);
            } else {
                candidates.push(groups.len());
                groups.push(vec![i]);
            }
        }

        drop(index);

        // Keep the first representative and concatenate member sequences in
        // tuple order. Open each binding lazily so unused values stay deferred.
        let mut result = Vec::with_capacity(groups.len());
        for group in groups {
            let first = &rows[group[0]];
            let mut vars = (*first.variables).clone();
            for (spec, key) in specs.iter().zip(&first.keys) {
                vars.insert(
                    spec.name.clone(),
                    Stored::items(key.clone().map(Item::Atomic).into_iter().collect()),
                );
            }
            if group.len() > 1 {
                for name in members {
                    let parts: Vec<_> = group
                        .iter()
                        .map(|&i| rows[i].variables[name].clone())
                        .collect();
                    let items = Stream::pull(
                        parts
                            .into_iter()
                            .flat_map(|part| Stream::deferred(part.open())),
                    );
                    vars.insert(name.clone(), Stored::from_stream(items));
                }
            }
            result.push(Arc::new(vars));
        }
        Ok(result)
    }
}
