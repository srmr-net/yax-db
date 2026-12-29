//! Stream FLWOR bindings, collecting tuples only for ordering and grouping.
use super::{Arc, Atomic, BigInt, DynamicContext, Error, Expr, Item, LIMIT, Query, Stored, Stream, effective_boolean, functions, operators, window::Windows};
use crate::query::{ErrorCode::{FORG0006, Unsupported, XPTY0004}, HashMap, QName, Variables, parser::{Binding, FlworStage, GroupKey, TupleOperation}};

pub(super) struct Row<'a> {
    pub(super) variables: Variables<'a>,
    pub(super) keys: Vec<Option<Atomic>>,
}

type Tuples<'a> = Box<dyn Iterator<Item = Result<Variables<'a>, Error>> + Send + 'a>;

impl Query {
    pub(super) fn flwor<'a>(
        &self,
        stages: &[FlworStage],
        body: &Arc<Expr>,
        mut ctx: DynamicContext<'a>,
    ) -> Result<Stream<'a>, Error> {
        let mut tuples: Tuples<'a> = Box::new(std::iter::once(Ok(ctx.variables.clone())));
        for stage in stages {
            for (i, binding) in stage.bindings.iter().enumerate() {
                let bounded = !matches!(stage.operation, TupleOperation::Emit)
                    && stage.bindings[i + 1..]
                        .iter()
                        .all(|b| matches!(b, Binding::Let(..) | Binding::Count(_)));
                tuples = self.bind_tuples(tuples, binding.clone(), ctx.clone(), bounded);
            }
            if matches!(stage.operation, TupleOperation::Emit) {
                continue;
            }
            let mut rows = Vec::new();
            for variables in tuples {
                ctx.variables = variables?;
                self.collect_row(&stage.operation, &ctx, &mut rows)?;
            }
            let tz = ctx.implicit_timezone;
            let results = match &stage.operation {
                TupleOperation::Group { keys, members } => {
                    self.group_rows(rows, keys, members, tz)?
                }
                TupleOperation::Order(keys) => self.order_rows(rows, keys, tz)?,
                TupleOperation::Emit => {
                    return Err(Error::new(&self.source, 0, Unsupported, "unexpected emit stage"));
                }
            };
            tuples = Box::new(results.into_iter().map(Ok));
        }
        let (q, body) = (self.clone(), body.clone());
        Ok(Stream::pull(tuples.flat_map(move |tuple| {
            Stream::deferred(tuple.and_then(|variables| {
                ctx.variables = variables;
                q.stream(&body, &ctx, &mut vec![])
            }))
        })))
    }

    fn bind_tuples<'a>(
        &self,
        tuples: Tuples<'a>,
        binding: Binding,
        mut ctx: DynamicContext<'a>,
        bounded: bool,
    ) -> Tuples<'a> {
        let q = self.clone();
        match binding {
            Binding::Count(name) => Box::new(tuples.enumerate().map(move |(i, tuple)| {
                let mut vars = tuple?;
                Arc::make_mut(&mut vars).insert(
                    name.clone(),
                    Stored::items(vec![Item::Atomic(Atomic::from_integer((i + 1).into()))]),
                );
                Ok(vars)
            })),
            Binding::Let(name, expr) => Box::new(tuples.map(move |tuple| {
                ctx.variables = tuple?;
                let value = Stored::defer(&q, &expr, &ctx, &vec![]);
                let mut vars = ctx.variables.clone();
                Arc::make_mut(&mut vars).insert(name.clone(), value);
                Ok(vars)
            })),
            Binding::Where(expr) => Box::new(tuples.filter_map(move |tuple| {
                tuple
                    .and_then(|vars| {
                        ctx.variables = vars;
                        let keep = effective_boolean(&q.eval(&expr, &ctx, &mut vec![])?)
                            .ok_or_else(|| {
                                Error::new(
                                    &q.source,
                                    expr.offset,
                                    FORG0006,
                                    "undefined effective boolean value in where",
                                )
                            })?;
                        Ok(keep.then(|| ctx.variables.clone()))
                    })
                    .transpose()
            })),
            Binding::For(binding, expr) => Box::new(tuples.flat_map(move |tuple| -> Tuples<'a> {
                let input = tuple.and_then(|vars| {
                    ctx.variables = vars;
                    let input = q.stream(&expr, &ctx, &mut vec![])?;
                    if bounded && input.len_known().is_some_and(|n| n > BigInt::from(LIMIT)) {
                        return Err(Error::new(
                            &q.source,
                            expr.offset,
                            Unsupported,
                            "FLWOR stage exceeds one million tuples",
                        ));
                    }
                    Ok(input)
                });
                let input = Stream::deferred(input);
                let (binding, ctx, source) = (binding.clone(), ctx.clone(), q.source.clone());
                Box::new(input.for_items(binding.allowing_empty).map(move |item| {
                    let mut locals = vec![];
                    binding.bind(item?, &mut locals, &source, expr.offset)?;
                    Ok(ctx.capture(&locals).variables)
                }))
            })),
            Binding::Window(spec) => Box::new(tuples.flat_map(move |tuple| -> Tuples<'a> {
                let input = tuple.and_then(|vars| {
                    ctx.variables = vars;
                    q.stream(&spec.input, &ctx, &mut vec![])
                });
                Box::new(Windows::new(
                    q.clone(),
                    ctx.clone(),
                    spec.clone(),
                    Stream::deferred(input),
                ))
            })),
        }
    }

    fn collect_row<'a>(
        &self,
        operation: &TupleOperation,
        tuple: &DynamicContext<'a>,
        rows: &mut Vec<Row<'a>>,
    ) -> Result<(), Error> {
        if rows.len() == LIMIT {
            return Err(Error::new(
                &self.source,
                match operation {
                    TupleOperation::Emit => 0,
                    TupleOperation::Order(k) => k[0].expr.offset,
                    TupleOperation::Group { keys, .. } => keys[0].offset,
                },
                Unsupported,
                "FLWOR stage exceeds one million tuples",
            ));
        }
        let keys = match operation {
            TupleOperation::Emit => Vec::new(),
            TupleOperation::Order(specs) => specs
                .iter()
                .map(|spec| {
                    let stream = self.stream(&spec.expr, tuple, &mut vec![])?;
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
            variables: tuple.variables.clone(),
            keys,
        });
        Ok(())
    }

    fn tuple_key(&self, stream: Stream<'_>, offset: usize) -> Result<Option<Atomic>, Error> {
        let mut items = stream.atomizing();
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
