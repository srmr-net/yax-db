mod conditional;
use super::*;
use std::io::{BufRead, Write};

fn io_error(e: std::io::Error) -> Error {
    error("SERE0008", e.to_string())
}

enum Input<R> {
    Single(R),
    Merge(HashMap<String, R>),
}

struct Guard<'s> {
    test: &'s Query,
    event: Option<(Query, bool)>,
    found: bool,
    body: &'s [Instruction],
}

enum AfterFold<'s> {
    Header(&'s [Instruction], &'s Query),
    Choose(&'s [Instruction], &'s [Instruction]),
    ForEach(&'s [Instruction]),
    Dispatch(Mode),
}

enum Action<'s> {
    Gate(&'s [Instruction], bool, Box<Plan<'s>>),
    Population(conditional::Content<'s>),
    Header(&'s [Instruction], &'s Query, Option<&'s [Segment]>),
    AttributeBody(&'s Construction, &'s [Instruction]),
    First(&'s [Instruction], Query),
    Choose(Vec<(Query, Plan<'s>)>, Box<Plan<'s>>),
    Inspect(Vec<Guard<'s>>, &'s [Instruction]),
    Fixed(&'s [Instruction]),
    Reduce(
        Vec<(crate::query::Reduction<'s>, Option<&'s [Segment]>)>,
        Option<AfterFold<'s>>,
    ),
    Merge(&'s Merge),
    Sequence,
    Copy(bool),
    Value(&'s [Segment]),
    Body(&'s [Instruction]),
    Dispatch(Mode),
    Iterate(&'s Iteration),
    Group(&'s Grouping, &'s [Instruction], Option<&'s [Sort]>),
}

struct Plan<'s> {
    bindings: Vec<&'s Binding>,
    root: Option<(&'s QName, usize)>,
    wrappers: Vec<&'s Instruction>,
    select: Option<crate::query::Batch>,
    action: Action<'s>,
    mode: Mode,
    accumulators: &'s AccumulatorNames,
}

fn constant_parts(parts: &[Segment]) -> bool {
    parts.iter().all(|p| match p {
        Segment::Text(_) => true,
        Segment::Expression(q) => q.source_independent(),
    })
}

// Wrapper names and attributes are replayed on each writer batch. They
// must be independent of the source focus and safe to evaluate again.
fn open_wrapper(
    wrapper: &Instruction,
    initial: &Focus<'static>,
    globals: &Globals<'_, 'static>,
    out: &mut Output<'static>,
) -> Result<()> {
    if let Instruction::Build(c) = wrapper {
        out.stripping |= c.options.validation == Validation::Strip;
        let tag = c.tag(initial, globals)?;
        out.start(
            tag.name(),
            &ElementOptions {
                inherit: c.options.inherit,
                ..Default::default()
            },
        )?;
        return Ok(());
    }
    let Instruction::Literal(tag, attrs, _, options) = wrapper else {
        unreachable!()
    };
    out.stripping |= options.validation == Validation::Strip;
    out.start(tag.name(), options)?;
    for (name, parts) in attrs {
        out.attribute(name.name(), &expand(parts, initial, globals)?)?;
    }
    Ok(())
}

fn wrapper_body(ins: &Instruction) -> Option<&[Instruction]> {
    let (options, body) = match ins {
        Instruction::Literal(_, attrs, body, options)
            if attrs.iter().all(|(_, v)| constant_parts(v)) =>
        {
            (options, body)
        }
        Instruction::Build(c)
            if matches!(c.kind, Constructor::Element)
                && constant_parts(&c.name)
                && c.namespace.as_ref().is_none_or(|v| constant_parts(v)) =>
        {
            (&c.options, &c.body)
        }
        _ => return None,
    };
    (options.sets.is_empty()
        && matches!(options.validation, Validation::Strip | Validation::Preserve))
    .then_some(body)
}

fn literal_body(body: &[Instruction]) -> bool {
    let fixed = |segments: &[Segment]| segments.iter().all(|s| matches!(s, Segment::Text(_)));
    body.iter().all(|ins| match ins {
        Instruction::Text(parts) => fixed(parts),
        Instruction::Build(c) => {
            matches!(
                c.kind,
                Constructor::Attribute
                    | Constructor::Element
                    | Constructor::Namespace
                    | Constructor::Value
            ) && fixed(&c.name)
                && c.options.sets.is_empty()
                && c.namespace.as_ref().is_none_or(|v| fixed(v))
                && c.separator.as_ref().is_none_or(|v| fixed(v))
                && c.select.as_ref().is_none_or(Query::constant_initializer)
                && literal_body(&c.body)
        }
        Instruction::Literal(_, attrs, body, opts) => {
            opts.sets.is_empty() && attrs.iter().all(|(_, v)| fixed(v)) && literal_body(body)
        }
        _ => false,
    })
}

fn fixed_binding(binding: &Binding) -> bool {
    match &binding.init {
        Initializer::Constant(_) | Initializer::Empty => true,
        Initializer::Select(q) => q.source_independent(),
        Initializer::Body(body) => {
            literal_body(body)
                || matches!(body.as_slice(),[Instruction::Value(q,sep)] if q.source_independent() && constant_parts(sep))
        }
    }
}

// Defer a constructor until the single source-dependent field is complete.
// Other fields and siblings must be independent of the input document.
fn header_field(body: &[Instruction]) -> Option<(&Query, Option<&[Segment]>)> {
    let mut fields = Vec::new();
    for ins in body {
        let mut parts = vec![];
        match ins {
            Instruction::Literal(_, attrs, inner, opts)
                if opts.sets.is_empty() && literal_body(inner) =>
            {
                parts.extend(attrs.iter().map(|(_, v)| v));
            }
            Instruction::Build(c)
                if matches!(c.kind, Constructor::Element | Constructor::Attribute)
                    && c.options.sets.is_empty()
                    && literal_body(&c.body) =>
            {
                parts.push(&c.name);
                parts.extend(c.namespace.iter());
                parts.extend(c.separator.iter());
                if let Some(q) = &c.select
                    && !q.source_independent()
                {
                    fields.push((q, c.separator.as_deref()));
                }
            }
            Instruction::Text(v) if constant_parts(v) => (),
            _ => return None,
        }
        for segment in parts.into_iter().flatten() {
            if let Segment::Expression(q) = segment
                && !q.source_independent()
            {
                fields.push((q, None));
            }
        }
    }
    (fields.len() == 1).then(|| fields[0])
}

fn local(body: &[Instruction]) -> bool {
    local_in(body, None)
}

fn local_in(body: &[Instruction], dispatch: Option<&Mode>) -> bool {
    local_body(body, dispatch, false)
}

fn group_local(group: &Grouping) -> bool {
    match group {
        Grouping::Key {
            query, collation, ..
        } => query.record_local() && collation.as_ref().is_none_or(|v| constant_parts(v)),
        Grouping::Pattern {
            patterns,
            predicates,
            ..
        } => patterns.iter().all(|p| p.group_local()) && predicates.iter().all(Query::record_local),
    }
}

fn sort_local(sort: &Sort) -> bool {
    let key = match &sort.key {
        Initializer::Select(q) => q.group_local(),
        Initializer::Body(b) => local_body(b, None, true),
        _ => true,
    };
    key && [
        &sort.order,
        &sort.data_type,
        &sort.collation,
        &sort.lang,
        &sort.case_order,
        &sort.stable,
    ]
    .into_iter()
    .flatten()
    .all(|v| constant_parts(v))
}

fn local_body(body: &[Instruction], dispatch: Option<&Mode>, sized: bool) -> bool {
    let check = |q: &Query| q.record_local() || (sized && q.group_local());
    let local = |body: &[Instruction]| local_body(body, dispatch, sized);
    let binding = |b: &Binding| match &b.init {
        Initializer::Select(q) => check(q),
        Initializer::Body(body) => local(body),
        _ => true,
    };
    let parts = |v: &[Segment]| {
        v.iter().all(|s| match s {
            Segment::Text(_) => true,
            Segment::Expression(q) => check(q),
        })
    };
    body.iter().all(|ins| match ins {
        Instruction::Apply(select, target, args, sorts) => {
            dispatch.is_some_and(|mode| target.as_ref().is_none_or(|m| m == mode))
                && select.as_ref().is_none_or(check)
                && args.is_empty()
                && sorts.is_empty()
        }
        Instruction::Bind(b) => binding(b),
        Instruction::Break(b) => local(b),
        Instruction::NextIteration(args) => args.iter().all(binding),
        Instruction::Group(q, group, sorts, inner) => {
            check(q)
                && group_local(group)
                && sorts.iter().all(sort_local)
                && local_body(inner, dispatch, true)
        }
        Instruction::ForEach(q, sorts, inner) => sorts.is_empty() && check(q) && local(inner),
        Instruction::Build(c) => {
            c.select.as_ref().is_none_or(check)
                && parts(&c.name)
                && [&c.namespace, &c.separator]
                    .into_iter()
                    .flatten()
                    .all(|v| parts(v))
                && local(&c.body)
        }
        Instruction::Text(v) => parts(v),
        Instruction::Value(q, v) => check(q) && parts(v),
        Instruction::Fork(b)
        | Instruction::Block(b)
        | Instruction::Conditional(b)
        | Instruction::OnEmpty(b)
        | Instruction::OnNonEmpty(b)
        | Instruction::WherePopulated(b) => local(b),
        Instruction::Sequence(q) => check(q),
        Instruction::Choose(branches, other) => {
            branches.iter().all(|(q, b)| check(q) && local(b)) && local(other)
        }
        Instruction::Literal(_, attrs, b, _) => attrs.iter().all(|(_, v)| parts(v)) && local(b),
        _ => false,
    })
}

impl Executable {
    fn record_plan(&self, options: &Options) -> Option<Plan<'_>> {
        self.plan(options, None, false)
    }

    fn plan(&self, options: &Options, source_uri: Option<&str>, merging: bool) -> Option<Plan<'_>> {
        // Keys span the document and set bodies can access ancestors.
        if self
            .program
            .sets
            .values()
            .flatten()
            .any(|set| !local(&self.program.bodies[set.body]))
            || !self.program.keys.is_empty()
        {
            return None;
        }
        if !self.program.globals.iter().all(|b| match &b.init {
            Initializer::Constant(_) | Initializer::Empty => true,
            Initializer::Select(q) => q.source_independent(),
            Initializer::Body(body) => literal_body(body),
        }) || self
            .program
            .outputs
            .principal
            .params
            .values
            .contains_key("item-separator")
        {
            return None;
        }
        let mode = if options.unnamed_mode {
            None
        } else {
            options
                .initial_mode
                .clone()
                .or_else(|| self.program.default_mode.clone())
        };
        if let Some(scope) = &self.program.package
            && let Some(name) = &mode
            && mode != self.program.default_mode
            && !scope.entry("mode", name)
        {
            return None;
        }
        let rules = self.program.modes.get(&mode)?;
        let id = match &options.initial_template {
            Some(name) => {
                if self
                    .program
                    .package
                    .as_ref()
                    .is_some_and(|s| !s.entry("template", name))
                {
                    return None;
                }
                *self.program.named.get(name)?
            }
            None if source_uri.is_none() => rules.sole_document_rule()?,
            None => return None,
        };
        let mut body = self.program.bodies[id].as_slice();
        let mut names = &rules.accumulators;
        let mut wrappers = vec![];
        let mut bindings = vec![];
        let mut requested = source_uri;
        let mut root = None;
        loop {
            if !merging
                && root.is_none()
                && let [Instruction::Bind(b), rest @ ..] = body
                && fixed_binding(b)
            {
                bindings.push(b.as_ref());
                body = rest;
                continue;
            }
            if let (Some(uri), [Instruction::SourceDocument(href, _, acc, true, inner)]) =
                (requested, body)
            {
                if uri.contains('#') || !matches!(href.as_slice(),[Segment::Text(s)] if s == uri) {
                    return None;
                }
                requested = None;
                names = acc;
                body = inner;
                continue;
            }
            if root.is_none()
                && !merging
                && names.is_empty()
                && let [Instruction::Apply(Some(q), target, args, sorts)] = body
                && args.is_empty()
                && sorts.is_empty()
                && let Some(name) = q.root_element_name()
                && let Some(rules) = self.program.modes.get(target.as_ref().unwrap_or(&mode))
                && let Some(id) = rules.root_element_rule(name)
            {
                root = Some((q, name, wrappers.len()));
                body = &self.program.bodies[id];
                continue;
            }
            let [ins] = body else { break };
            let Some(inner) = wrapper_body(ins) else {
                break;
            };
            wrappers.push(ins);
            body = inner;
        }
        if root.is_some() && !matches!(body, [Instruction::Group(..) | Instruction::ForEach(..)]) {
            return None;
        }
        if requested.is_some() {
            return None;
        }
        for name in names {
            let acc = self.program.accumulators.get(name)?;
            if !acc.initial.constant_initializer()
                || !acc.rules.iter().all(|rule| {
                    rule.patterns
                        .iter()
                        .all(|p| p.key().is_some() && p.record_local())
                        && matches!(&rule.action, Initializer::Select(q) if q.scalar_fold())
                })
            {
                return None;
            }
        }
        if merging {
            let [Instruction::Merge(m)] = body else {
                return None;
            };
            if options.initial_template.is_none()
                || !self.program.accumulators.is_empty()
                || !local(&m.action)
                || !m.sources.iter().all(|s| {
                    s.snapshot
                        && !s.sort
                        && s.load.is_some()
                        && matches!(s.validation, Validation::Preserve | Validation::Strip)
                        && s.select.selects_records()
                        && s.keys
                            .iter()
                            .all(|k| matches!(&k.key, Initializer::Select(q) if q.record_local()))
                })
            {
                return None;
            }
            return Some(Plan {
                bindings: vec![],
                root: None,
                wrappers,
                select: None,
                mode,
                action: Action::Merge(m),
                accumulators: names,
            });
        }
        let mut plan = self.plan_body(body, mode, names, wrappers, root)?;
        plan.bindings = bindings;
        Some(plan)
    }

    fn plan_body<'s>(
        &'s self,
        mut body: &'s [Instruction],
        mode: Mode,
        names: &'s AccumulatorNames,
        wrappers: Vec<&'s Instruction>,
        root: Option<(&'s Query, &'s QName, usize)>,
    ) -> Option<Plan<'s>> {
        if root.is_none() && names.is_empty() {
            if let [ins @ (Instruction::Conditional(_) | Instruction::WherePopulated(_))] = body {
                let (action, select) = if let Instruction::Conditional(parts) = ins
                    && let Some((last, prefix)) = parts.split_last()
                    && let Instruction::OnEmpty(branch) | Instruction::OnNonEmpty(branch) = last
                    && !prefix
                        .iter()
                        .any(|i| matches!(i, Instruction::OnNonEmpty(_)))
                    && conditional::fixed(prefix)
                    && !conditional::fixed(branch)
                {
                    let mut inner = branch.as_slice();
                    let mut nested = wrappers.clone();
                    while let [one] = inner
                        && let Some(next) = wrapper_body(one)
                    {
                        nested.push(one);
                        inner = next;
                    }
                    let chosen = self.plan_body(inner, mode.clone(), names, nested, None)?;
                    (
                        Action::Gate(
                            prefix,
                            matches!(last, Instruction::OnNonEmpty(_)),
                            Box::new(chosen),
                        ),
                        None,
                    )
                } else if matches!(ins,Instruction::Conditional(b) | Instruction::WherePopulated(b) if conditional::fixed(b))
                {
                    (Action::Fixed(body), None)
                } else {
                    let (content, batch) = conditional::Content::plan(ins)?;
                    (Action::Population(content), Some(batch))
                };
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select,
                    action,
                    mode,
                    accumulators: names,
                });
            }
            // The folded selection is grounded. Template matching can use
            // the complete result focus, including atomic-item patterns.
            if let [Instruction::Apply(Some(q), target, args, sorts)] = body
                && args.is_empty()
                && sorts.is_empty()
                && q.batch().is_none()
                && let Some(fold) = q.reduction()
            {
                let target = target.as_ref().unwrap_or(&mode).clone();
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select: None,
                    mode,
                    action: Action::Reduce(vec![(fold, None)], Some(AfterFold::Dispatch(target))),
                    accumulators: names,
                });
            }
            if let [Instruction::ForEach(select, sorts, inner)] = body
                && sorts.is_empty()
                && local_body(inner, None, true)
                && select.batch().is_none()
                && let Some(fold) = select.reduction()
            {
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select: None,
                    action: Action::Reduce(vec![(fold, None)], Some(AfterFold::ForEach(inner))),
                    mode,
                    accumulators: names,
                });
            }
            if let Some((query, separator)) = header_field(body) {
                let (action, select) = if let Some(probe) = query.first_probe() {
                    (Action::First(body, probe), None)
                } else if let Some(batch) = query.batch() {
                    (Action::Header(body, query, separator), Some(batch))
                } else {
                    (
                        Action::Reduce(
                            vec![(query.reduction()?, separator)],
                            Some(AfterFold::Header(body, query)),
                        ),
                        None,
                    )
                };
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select,
                    action,
                    mode,
                    accumulators: names,
                });
            }
            if let [Instruction::Build(c)] = body
                && c.kind == Constructor::Attribute
                && constant_parts(&c.name)
                && c.namespace.as_ref().is_none_or(|v| constant_parts(v))
                && c.separator.as_ref().is_none_or(|v| constant_parts(v))
                && let [Instruction::ForEach(q, sorts, inner)] = c.body.as_slice()
                && sorts.is_empty()
                && local(inner)
            {
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select: Some(q.batch()?),
                    action: Action::AttributeBody(c, inner),
                    mode,
                    accumulators: names,
                });
            }
        }
        if let [Instruction::Choose(arms, fallback)] = body {
            let fixed = |body: &[Instruction]| {
                body.iter().all(|ins| match ins {
                    Instruction::Sequence(q) => q.source_independent(),
                    Instruction::Value(q, sep) => q.source_independent() && constant_parts(sep),
                    _ => literal_body(std::slice::from_ref(ins)),
                })
            };
            let action = if arms.iter().all(|(test, _)| test.source_independent()) {
                let branch = |mut part: &'s [Instruction]| {
                    let mut wrappers = wrappers.clone();
                    while let [ins] = part
                        && let Some(inner) = wrapper_body(ins)
                    {
                        wrappers.push(ins);
                        part = inner;
                    }
                    if fixed(part) {
                        return Some(Plan {
                            bindings: vec![],
                            root: None,
                            wrappers,
                            select: None,
                            action: Action::Fixed(part),
                            mode: mode.clone(),
                            accumulators: names,
                        });
                    }
                    self.plan_body(part, mode.clone(), names, wrappers, None)
                };
                let plans = arms
                    .iter()
                    .map(|(q, b)| Some((q.clone(), branch(b)?)))
                    .collect::<Option<Vec<_>>>()?;
                Action::Choose(plans, Box::new(branch(fallback)?))
            } else {
                // Once a test reads the document, no branch can read it again.
                if !fixed(fallback) {
                    return None;
                }
                if let [(test, yes)] = arms.as_slice()
                    && fixed(yes)
                    && test.event_test().is_none()
                    && let Some(fold) = test.test_reduction()
                {
                    return Some(Plan {
                        bindings: vec![],
                        root: None,
                        wrappers,
                        select: None,
                        mode,
                        action: Action::Reduce(
                            vec![(fold, None)],
                            Some(AfterFold::Choose(yes, fallback)),
                        ),
                        accumulators: names,
                    });
                }
                let guards = arms
                    .iter()
                    .map(|(test, b)| {
                        if !fixed(b) {
                            return None;
                        }
                        let event = if test.source_independent() {
                            None
                        } else {
                            Some(test.event_test()?)
                        };
                        Some(Guard {
                            test,
                            event,
                            found: false,
                            body: b,
                        })
                    })
                    .collect::<Option<Vec<_>>>()?;
                Action::Inspect(guards, fallback)
            };
            return Some(Plan {
                bindings: vec![],
                root: None,
                wrappers,
                select: None,
                action,
                mode,
                accumulators: names,
            });
        }
        let prongs = match body {
            [Instruction::Fork(prongs)]
                if !matches!(prongs.as_slice(), [Instruction::Group(..)]) =>
            {
                prongs.as_slice()
            }
            [Instruction::Sequence(q) | Instruction::Value(q, _)] if q.batch().is_none() => body,
            [Instruction::Build(c)] if c.select.as_ref().is_some_and(|q| q.batch().is_none()) => {
                body
            }
            [Instruction::Fork(prongs)]
                if matches!(prongs.as_slice(), [Instruction::Group(..)]) =>
            {
                &[]
            }
            _ => &[],
        };
        if !prongs.is_empty() && names.is_empty() {
            if let [Instruction::Sequence(q) | Instruction::Value(q, _)] = prongs
                && let Some((test, yes, no)) = q.conditional_reductions()
            {
                let sep = match &prongs[0] {
                    Instruction::Value(_, sep) if constant_parts(sep) => Some(sep.as_slice()),
                    Instruction::Sequence(_) => None,
                    _ => return None,
                };
                let branch = |fold| Plan {
                    bindings: vec![],
                    root: None,
                    wrappers: wrappers.clone(),
                    select: None,
                    action: Action::Reduce(vec![(fold, sep)], None),
                    mode: mode.clone(),
                    accumulators: names,
                };
                let action = Action::Choose(vec![(test, branch(yes))], Box::new(branch(no)));
                return Some(Plan {
                    bindings: vec![],
                    root: None,
                    wrappers,
                    select: None,
                    action,
                    mode,
                    accumulators: names,
                });
            }
            let reductions = prongs
                .iter()
                .map(|prong| {
                    let prong = match prong {
                        Instruction::Block(body) if body.len() == 1 => &body[0],
                        p => p,
                    };
                    match prong {
                        Instruction::Sequence(q) => Some((q.reduction()?, None)),
                        Instruction::Build(c) if matches!(c.kind, Constructor::CopyOf) => {
                            Some((c.select.as_ref()?.reduction()?, None))
                        }
                        Instruction::Value(q, sep)
                            if sep.iter().all(|s| matches!(s, Segment::Text(_))) =>
                        {
                            Some((q.reduction()?, Some(sep.as_slice())))
                        }
                        _ => None,
                    }
                })
                .collect::<Option<Vec<_>>>()?;
            if !reductions.iter().all(|(r, _)| r.events())
                && !reductions.iter().all(|(r, _)| r.split().is_some())
            {
                return None;
            }
            return Some(Plan {
                bindings: vec![],
                root: None,
                wrappers,
                select: None,
                mode,
                action: Action::Reduce(reductions, None),
                accumulators: names,
            });
        }
        if let [Instruction::Fork(prongs)] = body {
            body = prongs;
        }
        let (select, action) = match body {
            [Instruction::Sequence(q)] => (q, Action::Sequence),
            [Instruction::Build(c)]
                if matches!(c.kind, Constructor::CopyOf)
                    && matches!(
                        c.options.validation,
                        Validation::Strip | Validation::Preserve
                    ) =>
            {
                (c.select.as_ref()?, Action::Copy(c.preserve))
            }
            [Instruction::Value(q, sep)] if sep.iter().all(|s| matches!(s, Segment::Text(_))) => {
                (q, Action::Value(sep))
            }
            [Instruction::ForEach(select, sorts, body)] if sorts.is_empty() && local(body) => {
                (select, Action::Body(body))
            }
            [Instruction::Apply(Some(select), target, args, sorts)]
                if args.is_empty() && sorts.is_empty() =>
            {
                let target = target.as_ref().unwrap_or(&mode);
                let rules = self
                    .program
                    .modes
                    .get(target)
                    .unwrap_or(&self.program.all_modes);
                if !rules.record_rules(|i| local_in(&self.program.bodies[i], Some(target))) {
                    return None;
                }
                (select, Action::Dispatch(target.clone()))
            }
            [Instruction::Iterate(it)]
                if local(&it.body)
                    && local(&it.completion)
                    && it.params.iter().all(|b| match &b.init {
                        Initializer::Select(q) => q.constant_initializer(),
                        Initializer::Body(_) => false,
                        _ => true,
                    }) =>
            {
                (&it.select, Action::Iterate(it))
            }
            [Instruction::Group(select, group, sorts, body)] if local_body(body, None, true) => {
                let safe = group_local(group) && sorts.iter().all(sort_local);
                if !safe {
                    return None;
                }
                (
                    select,
                    Action::Group(
                        group,
                        body,
                        (!sorts.is_empty() || !local(body)).then_some(sorts.as_slice()),
                    ),
                )
            }
            _ => return None,
        };
        if !names.is_empty() && matches!(action, Action::Group(..) | Action::Iterate(..)) {
            return None;
        }
        let batch = match root {
            Some((q, _, _)) => select.under_root(q)?.batch()?,
            None => select.batch()?,
        };
        if !names.is_empty() && batch.split()?.crawling() {
            // Accumulators must also visit elements outside selected records.
            return None;
        }
        Some(Plan {
            bindings: vec![],
            root: root.map(|(_, name, n)| (name, n)),
            accumulators: names,
            wrappers,
            action,
            select: Some(batch),
            mode,
        })
    }

    /// Whether transform_reader can read the source incrementally. Non-adjacent
    /// group-by retains all groups, so this does not imply bounded memory.
    pub fn streams_input(&self, options: &Options) -> bool {
        self.record_plan(options).is_some()
    }

    /// Literal host resource for an eligible named source-document entry.
    pub fn stream_source_uri(&self, options: &Options) -> Option<&str> {
        let id = self.program.named.get(options.initial_template.as_ref()?)?;
        let mut body = self.program.bodies[*id].as_slice();
        loop {
            match body {
                [Instruction::Bind(b), rest @ ..] if fixed_binding(b) => body = rest,
                [ins] if let Some(inner) = wrapper_body(ins) => body = inner,
                _ => break,
            }
        }
        let [Instruction::SourceDocument(href, _, _, true, _)] = body else {
            return None;
        };
        let [Segment::Text(uri)] = href.as_slice() else {
            return None;
        };
        self.plan(options, Some(uri), false)?;
        Some(uri)
    }

    /// Strict streaming entry. Unlike transform_reader, never materializes
    /// the input as a fallback. The principal result tree is retained so
    /// callers can evaluate assertions or apply stylesheet serialization.
    pub fn transform_streaming<'a>(
        &self,
        input: impl BufRead,
        uri: Option<&str>,
        options: Options,
        tree: Option<bool>,
    ) -> Result<Transformation<'a>> {
        self.transform_streaming_with_parameters(input, uri, options, tree, Parameters::default())
    }

    /// Strict streaming with per-invocation atomic stylesheet parameters.
    /// Template parameters, context nodes and resource bindings require tree execution.
    pub fn transform_streaming_with_parameters<'a>(
        &self,
        input: impl BufRead,
        uri: Option<&str>,
        options: Options,
        tree: Option<bool>,
        params: Parameters<'a>,
    ) -> Result<Transformation<'a>> {
        if params.global_context.is_some()
            || !params.template.is_empty()
            || !params.tunnel.is_empty()
            || !params.documents.is_empty()
            || !params.text_resources.is_empty()
        {
            return Err(unsupported("streaming context bindings"));
        }
        let mut supplied = HashMap::new();
        for (name, items) in params.global {
            let mut values = Vec::with_capacity(items.len());
            for item in items {
                let Item::Atomic(value) = item else {
                    return Err(unsupported("non-atomic streaming parameter"));
                };
                values.push(Item::Atomic(value));
            }
            supplied.insert(name, values);
        }
        let definition = self.program.outputs.principal.clone();
        if !tree.unwrap_or_else(|| definition.build_tree()) {
            return Err(unsupported("raw streaming result"));
        }
        let plan = self
            .plan(&options, uri, false)
            .ok_or_else(|| unsupported("no incremental input plan"))?;
        let doc = self.read_plan(Input::Single(input), options, plan, supplied, None)?;
        let types = doc.annotations.clone();
        let mut root = Node::generated(doc, 0);
        root.types = types;
        Ok(Transformation {
            principal: ResultDocument {
                items: vec![Item::Node(root)],
                definition,
            },
            messages: vec![],
            secondary: Default::default(),
        })
    }

    /// Merge presorted URI inputs using one reader per anchor. A named
    /// entry template must contain a streamable merge, optionally wrapped
    /// in literal elements. Each resolved URI must have a unique binding.
    pub fn transform_merge_readers_into<R: BufRead>(
        &self,
        inputs: HashMap<String, R>,
        options: Options,
        mut writer: impl Write,
    ) -> Result<()> {
        let plan = self
            .plan(&options, None, true)
            .ok_or_else(|| unsupported("merge requires a streamable named entry"))?;
        self.read_plan(
            Input::Merge(inputs),
            options,
            plan,
            HashMap::new(),
            Some(&mut writer),
        )
        .map(drop)
    }

    /// Stream a host-bound xsl:source-document from a named entry template.
    /// The literal href must match the supplied URI. Refuse unsupported plans
    /// before consuming input or writing to the destination.
    pub fn transform_source_reader_into(
        &self,
        uri: &str,
        input: impl BufRead,
        options: Options,
        mut writer: impl Write,
    ) -> Result<()> {
        let plan = self
            .plan(&options, Some(uri), false)
            .ok_or_else(|| unsupported("source-document is not streamable with this binding"))?;
        self.read_plan(
            Input::Single(input),
            options,
            plan,
            HashMap::new(),
            Some(&mut writer),
        )
        .map(drop)
    }

    /// Transform encoded XML from a buffered reader. Eligible selections
    /// retain one record or boundary group plus lookahead, except that group-by
    /// buffers all groups. Other stylesheets use a complete source tree.
    /// The principal result document is always retained.
    pub fn transform_reader(&self, input: impl BufRead, options: Options) -> Result<Document> {
        let invalid = |e: crate::ImportError| error("FODC0006", e.to_string());
        let Some(plan) = self.record_plan(&options) else {
            let doc = Document::from_reader(input).map_err(invalid)?;
            return self.transform(Node::stored(&doc, 0).unwrap(), options);
        };
        self.read_plan(Input::Single(input), options, plan, HashMap::new(), None)
    }

    /// Write UTF-8 XML equivalent to transform_reader followed by Document::write_xml.
    /// Completed records are written immediately. On error the destination may
    /// contain a partial document. Check streams_input to rule out tree fallback.
    pub fn transform_reader_into(
        &self,
        input: impl BufRead,
        options: Options,
        mut writer: impl Write,
    ) -> Result<()> {
        if let Some(plan) = self.record_plan(&options) {
            self.read_plan(
                Input::Single(input),
                options,
                plan,
                HashMap::new(),
                Some(&mut writer),
            )?;
            Ok(())
        } else {
            self.transform_reader(input, options)?
                .write_xml(writer)
                .map_err(io_error)
        }
    }

    fn read_plan<R: BufRead>(
        &self,
        input: Input<R>,
        options: Options,
        mut plan: Plan<'_>,
        supplied: Values<'static>,
        mut writer: Option<&mut dyn Write>,
    ) -> Result<Document> {
        let invalid = |e: crate::ImportError| error("FODC0006", e.to_string());
        let mut initial = Focus {
            current: None,
            locals: Default::default(),
            passed: Default::default(),
            item: None,
            pos: 1,
            size: 1,
            mode: plan.mode.clone(),
            depth: 0,
        };
        let globals = Globals::new(
            self,
            initial.clone(),
            supplied,
            options.scan,
            options.enable_assertions,
            options.disable_evaluation,
            Default::default(),
        )?;
        for b in &plan.bindings {
            self.bind_local(b, &mut initial, &globals)?;
        }
        let test = |q: &Query| -> Result<bool> {
            crate::query::effective_boolean(&initial.evaluate(q, &globals)?)
                .ok_or_else(|| error("FORG0006", "invalid effective boolean value for test"))
        };
        let mut prefixes = Vec::new();
        loop {
            if let Action::Gate(prefix, when, branch) = plan.action {
                let items = self
                    .render(Frame::Body(prefix, initial.clone()), &globals, true)?
                    .value()?;
                let significant = items.iter().any(|v| population::significant(v, false));
                if significant || when {
                    prefixes.push((plan.wrappers.len(), items));
                }
                if significant == when {
                    plan = *branch;
                    continue;
                }
                plan.action = Action::Fixed(&[]);
                break;
            }
            let Action::Choose(arms, fallback) = plan.action else {
                break;
            };
            let mut selected = *fallback;
            for (condition, branch) in arms {
                if test(&condition)? {
                    selected = branch;
                    break;
                }
            }
            plan = selected;
        }
        let initialize = |window: &mut Option<crate::query::Window>| -> Result<()> {
            if let Some(w) = window {
                w.initialize(
                    |q| initial.evaluate(q, &globals),
                    |(code, msg)| error(code.to_string(), msg),
                )?;
            }
            Ok(())
        };
        let apply_window = |window: &mut Option<crate::query::Window>,
                            items: Sequence<'static>,
                            finish: bool|
         -> Result<Sequence<'static>> {
            let Some(w) = window else { return Ok(items) };
            w.apply(
                items,
                finish,
                |q, item, pos| initial.at(item, pos, pos).evaluate(q, &globals),
                || error("FORG0006", "invalid window predicate"),
            )
        };
        let start = |limit: usize, first: bool| -> Result<Output<'static>> {
            let mut out = Output::new(false);
            for depth in 0..=limit {
                if first {
                    for (_, items) in prefixes.iter().filter(|(level, _)| *level == depth) {
                        out.sequence(items.clone())?;
                    }
                }
                if depth == limit {
                    break;
                }
                let wrapper = plan.wrappers[depth];
                open_wrapper(wrapper, &initial, &globals, &mut out)?;
            }
            Ok(out)
        };
        let mut out = start(plan.wrappers.len(), true)?;
        let mut closing = Vec::new();
        let depth = plan.wrappers.len();
        let mut drain = |out: &mut Output<'static>| -> Result<()> {
            let Some(w) = writer.as_deref_mut() else {
                return Ok(());
            };
            if !out.batch_ready()
                || prefixes
                    .iter()
                    .any(|(level, items)| *level < depth && !items.is_empty())
            {
                return Ok(());
            }
            let atomic = out.atomic_run();
            let mut batch = std::mem::replace(out, start(depth, false)?);
            for _ in 0..depth {
                batch.end()?;
            }
            batch
                .document()?
                .write_xml_batch(w, depth, &mut closing)
                .map_err(io_error)?;
            out.resume_batch(atomic)
        };
        match input {
            Input::Merge(readers) => {
                let Action::Merge(m) = plan.action else {
                    unreachable!()
                };
                self.stream_merge(m, readers, &initial, &globals, |row| {
                    self.render_into(Frame::Body(&m.action, row), &globals, &mut out)?;
                    drain(&mut out)
                })?;
            }
            Input::Single(input) if matches!(plan.action, Action::First(..)) => {
                let Action::First(body, probe) = plan.action else {
                    unreachable!()
                };
                let mut matched = false;
                for doc in Document::record_batches(input, probe.record_split().unwrap(), false)
                    .map_err(invalid)?
                {
                    let doc = doc.map_err(invalid)?;
                    if matched {
                        continue;
                    }
                    let node = Node::generated(doc, 0);
                    let root = initial.at(
                        Item::Node(self.program.whitespace.prepare(&node)?.root),
                        1,
                        1,
                    );
                    if !root.evaluate(&probe, &globals)?.is_empty() {
                        self.render_into(Frame::Body(body, root), &globals, &mut out)?;
                        matched = true;
                    }
                }
                if !matched {
                    let empty = Document::read_xml(&b""[..], true).map_err(invalid)?;
                    let root = initial.at(Item::Node(Node::generated(empty, 0)), 1, 1);
                    self.render_into(Frame::Body(body, root), &globals, &mut out)?;
                }
            }
            Input::Single(input)
                if matches!(plan.action, Action::Fixed(_) | Action::Inspect(..)) =>
            {
                let (mut guards, mut selected) = match plan.action {
                    Action::Fixed(body) => (vec![], body),
                    Action::Inspect(guards, fallback) => (guards, fallback),
                    _ => unreachable!(),
                };
                Document::walk_elements(input, |path| {
                    for guard in &mut guards {
                        if let Some((q, _)) = &guard.event {
                            guard.found = guard.found || q.matches_event(path);
                        }
                    }
                })
                .map_err(invalid)?;
                for guard in guards {
                    let pass = match guard.event {
                        Some((_, invert)) => guard.found != invert,
                        None => test(guard.test)?,
                    };
                    if pass {
                        selected = guard.body;
                        break;
                    }
                }
                self.render_into(Frame::Body(selected, initial.clone()), &globals, &mut out)?;
            }
            Input::Single(input) if matches!(plan.action, Action::Reduce(..)) => {
                let Action::Reduce(mut reductions, header) = plan.action else {
                    unreachable!()
                };
                for (fold, _) in &mut reductions {
                    fold.prepare(
                        |q| initial.evaluate(q, &globals),
                        |e| error(e.to_string(), "streamed collation"),
                    )?;
                    fold.batch.resolve(test)?;
                    initialize(&mut fold.batch.window)?;
                    if let Some(prefix) = fold.batch.prefix.take() {
                        fold.accept_fixed(initial.evaluate(&prefix, &globals)?)
                            .map_err(|e| error(e.to_string(), "streamed prefix"))?;
                    }
                }
                if reductions.iter().all(|(r, _)| r.events()) {
                    Document::walk_elements(input, |path| {
                        for (fold, _) in &mut reductions {
                            fold.start_element(path)
                        }
                    })
                    .map_err(invalid)?;
                } else {
                    let split = reductions
                        .iter()
                        .map(|(r, _)| r.split().unwrap())
                        .reduce(crate::query::RecordSplit::combine)
                        .unwrap();
                    for doc in Document::record_batches(input, split, false).map_err(invalid)? {
                        let node = Node::generated(doc.map_err(invalid)?, 0);
                        let root = initial.at(
                            Item::Node(self.program.whitespace.prepare(&node)?.root),
                            1,
                            1,
                        );
                        for (fold, _) in &mut reductions {
                            if !fold.satisfied() {
                                let items = apply_window(
                                    &mut fold.batch.window,
                                    root.evaluate(&fold.batch.query, &globals)?,
                                    false,
                                )?;
                                fold.accept_fixed(items)
                                    .map_err(|e| error(e.to_string(), "streamed aggregate"))?;
                            }
                        }
                    }
                }
                for (mut fold, separator) in reductions {
                    if !fold.satisfied() {
                        let tail = apply_window(&mut fold.batch.window, vec![], true)?;
                        fold.accept_fixed(tail)
                            .map_err(|e| error(e.to_string(), "streamed aggregate"))?;
                    }
                    if let Some(suffix) = fold.batch.suffix.take() {
                        fold.accept_fixed(initial.evaluate(&suffix, &globals)?)
                            .map_err(|e| error(e.to_string(), "streamed suffix"))?;
                    }
                    let final_query = fold
                        .finish()
                        .map_err(|e| error(e.to_string(), "streamed aggregate"))?;
                    let values = initial.evaluate(&final_query, &globals)?;
                    if let Some(AfterFold::Choose(yes, no)) = header {
                        let matches = crate::query::effective_boolean(&values)
                            .ok_or_else(|| error("FORG0006", "invalid condition"))?;
                        self.render_into(
                            Frame::Body(if matches { yes } else { no }, initial.clone()),
                            &globals,
                            &mut out,
                        )?;
                    } else if let Some(AfterFold::Dispatch(ref mode)) = header {
                        let size = values.len();
                        for (i, item) in values.into_iter().enumerate() {
                            let mut row = initial.at(item, i + 1, size);
                            row.mode = mode.clone();
                            self.render_into(Frame::Dispatch(row, None), &globals, &mut out)?;
                            drain(&mut out)?;
                        }
                    } else if let Some(AfterFold::ForEach(body)) = header {
                        let size = values.len();
                        for (i, item) in values.into_iter().enumerate() {
                            let row = initial.at(item, i + 1, size);
                            self.render_into(Frame::Body(body, row), &globals, &mut out)?;
                            drain(&mut out)?;
                        }
                    } else if let Some(AfterFold::Header(body, field)) = header {
                        let sep = separator
                            .map(|v| expand(v, &initial, &globals))
                            .transpose()?
                            .unwrap_or_else(|| " ".into());
                        let mut bound = globals.clone();
                        bound.header = Some((field, Self::simple_content(values, &sep)?.into()));
                        self.render_into(Frame::Body(body, initial.clone()), &bound, &mut out)?;
                    } else if let Some(sep) = separator {
                        out.text(&Self::simple_content(
                            values,
                            &expand(sep, &initial, &globals)?,
                        )?)?;
                    } else {
                        out.sequence(values)?;
                    }
                }
            }
            Input::Single(input) => {
                let mut batch = plan.select.unwrap();
                batch.resolve(test)?;
                if matches!(
                    plan.action,
                    Action::Header(..) | Action::Value(_) | Action::Copy(_) | Action::Sequence
                ) {
                    batch.stream_content();
                }
                let split = if plan.accumulators.is_empty() {
                    batch.split().expect("checked batch")
                } else {
                    crate::query::RecordSplit::fixed(2)
                };
                let crate::query::Batch {
                    query: select,
                    mut window,
                    prefix,
                    suffix,
                    ..
                } = batch;
                initialize(&mut window)?;
                let mut records =
                    Document::record_batches(input, split, plan.root.is_some()).map_err(invalid)?;
                if let Some((name, outer)) = plan.root {
                    let header = records
                        .next()
                        .ok_or_else(|| error("FODC0006", "missing root"))?
                        .map_err(invalid)?;
                    if !header
                        .name(1)
                        .is_some_and(|n| n.local == name.local && n.uri == name.uri)
                    {
                        // No selected root. Validate the complete stream, then
                        // emit only the wrappers belonging to the caller.
                        for doc in records {
                            doc.map_err(invalid)?;
                        }
                        let mut empty = start(outer, false)?;
                        for _ in 0..outer {
                            empty.end()?;
                        }
                        let result = empty.document()?;
                        if let Some(w) = writer {
                            result.write_xml(w).map_err(io_error)?;
                        }
                        return Ok(result);
                    }
                }
                let mut state = initial.clone();
                if let Action::Iterate(it) = &plan.action {
                    for b in &it.params {
                        let value = self.binding_value(b, &state, &globals, None)?;
                        Arc::make_mut(&mut state.locals).insert(b.name.clone(), value);
                    }
                }
                let mut carry = accumulators::Carry::default();
                let mut stopped = false;
                let mut position = 0;
                let mut content = construction::SimpleContent::default();
                let separator = match &plan.action {
                    Action::Header(_, _, Some(parts)) | Action::Value(parts) => {
                        expand(parts, &initial, &globals)?
                    }
                    Action::AttributeBody(c, _) => c
                        .separator
                        .as_ref()
                        .map(|p| expand(p, &initial, &globals))
                        .transpose()?
                        .unwrap_or_default(),
                    _ => " ".to_string(),
                };
                let mut grouping = match &plan.action {
                    Action::Group(group, ..) => {
                        Some(iteration::Grouper::new(group, &initial, &globals)?)
                    }
                    _ => None,
                };
                let mut deferred = Vec::new();
                let mut group_number = 0;
                let mut emit_group = |group: Group<'static>, out: &mut Output<'static>| {
                    group_number += 1;
                    let mut row = initial.at(group.members[0].clone(), group_number, group_number);
                    row.passed.group = Some(Arc::new(group));
                    let Action::Group(_, body, wait) = &plan.action else {
                        unreachable!()
                    };
                    if wait.is_some() {
                        deferred.push(row);
                        return Ok(());
                    }
                    self.render_into(Frame::Body(body, row), &globals, out)
                };
                enum Part {
                    Fixed,
                    Batch,
                    End,
                }
                let mut population = conditional::State::default();
                if let Action::Population(spec) = &plan.action {
                    population.begin(spec, &initial, &globals, &mut out, self)?;
                }
                let mut consume = |items: Sequence<'static>, part: Part| -> Result<bool> {
                    if stopped {
                        return Ok(true);
                    }
                    let items = if !matches!(part, Part::Fixed) {
                        apply_window(&mut window, items, matches!(part, Part::End))?
                    } else {
                        items
                    };
                    if matches!(plan.action, Action::Value(_) | Action::Header(..)) {
                        content.append(items, &separator)?;
                        if matches!(plan.action, Action::Value(_)) && !content.text.is_empty() {
                            out.text(&content.text)?;
                            content.text.clear();
                            drain(&mut out)?;
                        }
                        return Ok(false);
                    }
                    for item in items {
                        position += 1;
                        let mut row = state.at(item, position, position);
                        match &plan.action {
                            Action::Group(..) => {
                                if let Some(group) = grouping.as_mut().unwrap().push(
                                    row.item.unwrap(),
                                    position,
                                    position,
                                    &initial,
                                    &globals,
                                )? {
                                    emit_group(group, &mut out)?;
                                    drain(&mut out)?;
                                }
                                continue;
                            }
                            Action::Population(spec) => {
                                population.accept(spec, row, &initial, &globals, &mut out, self)?
                            }
                            Action::Gate(..)
                            | Action::Choose(..)
                            | Action::Inspect(..)
                            | Action::Fixed(_)
                            | Action::Merge(_)
                            | Action::Reduce(..) => unreachable!(),
                            Action::Sequence => out.sequence(vec![row.item.unwrap()])?,
                            Action::Copy(preserve) => {
                                out.append(vec![row.item.unwrap()], true, *preserve)?
                            }
                            Action::Value(_) | Action::Header(..) | Action::First(..) => {
                                unreachable!()
                            }
                            Action::AttributeBody(_, inner) => {
                                content
                                    .append(self.nested(inner, row, &globals, true)?, &separator)?;
                                continue;
                            }
                            Action::Body(body) => {
                                self.render_into(Frame::Body(body, row), &globals, &mut out)?
                            }
                            Action::Dispatch(mode) => {
                                row.mode = mode.clone();
                                self.render_into(Frame::Dispatch(row, None), &globals, &mut out)?;
                            }
                            Action::Iterate(it) => {
                                match self.render_control(
                                    Frame::Body(&it.body, row),
                                    &globals,
                                    &mut out,
                                    &it.params,
                                )? {
                                    Transfer::Break => stopped = true,
                                    Transfer::Next(v) => Arc::make_mut(&mut state.locals).extend(v),
                                    Transfer::Done => (),
                                }
                            }
                        }
                        drain(&mut out)?;
                        if stopped {
                            break;
                        }
                    }
                    Ok(stopped)
                };
                let mut done = if let Some(q) = prefix {
                    consume(initial.evaluate(&q, &globals)?, Part::Fixed)?
                } else {
                    false
                };
                for doc in records {
                    let doc = doc.map_err(invalid)?;
                    if done {
                        continue;
                    }
                    let source = Node::generated(doc, 0);
                    let view = self.program.whitespace.prepare(&source)?;
                    globals.start_record(&view.root, plan.accumulators, &carry);
                    let root = initial.at(Item::Node(view.root.clone()), 1, 1);
                    done = consume(root.evaluate(&select, &globals)?, Part::Batch)?;
                    globals.finish_record(&view.root, plan.accumulators, &mut carry)?;
                }
                if !done {
                    done = consume(vec![], Part::End)?;
                }
                if !done && let Some(q) = suffix {
                    consume(initial.evaluate(&q, &globals)?, Part::Fixed)?;
                }
                match &plan.action {
                    Action::Population(spec) => {
                        population.finish(spec, &initial, &globals, &mut out, self)?
                    }
                    Action::Header(body, field, _) => {
                        let mut bound = globals.clone();
                        bound.header = Some((field, content.text.into()));
                        self.render_into(Frame::Body(body, initial.clone()), &bound, &mut out)?;
                    }
                    Action::AttributeBody(c, _) => {
                        out.attribute(c.tag(&initial, &globals)?.name(), &content.text)?
                    }
                    _ => (),
                }
                if let Some(grouping) = grouping {
                    for group in grouping.finish() {
                        emit_group(group, &mut out)?;
                        drain(&mut out)?;
                    }
                }
                if let Action::Group(_, body, Some(sorts)) = &plan.action {
                    let size = deferred.len();
                    for row in &mut deferred {
                        row.size = size;
                    }
                    self.sort_rows(&mut deferred, sorts, &initial, &globals)?;
                    for row in deferred {
                        self.render_into(Frame::Body(body, row), &globals, &mut out)?;
                        drain(&mut out)?;
                    }
                }
                if !stopped && let Action::Iterate(it) = &plan.action {
                    self.render_into(Frame::Body(&it.completion, state), &globals, &mut out)?;
                }
            }
        }
        drain(&mut out)?;
        for _ in plan.wrappers {
            out.end()?;
        }
        let doc = out.document()?;
        if let Some(w) = writer {
            if closing.is_empty() {
                doc.write_xml(w).map_err(io_error)?;
            } else {
                w.write_all(&closing).map_err(io_error)?;
            }
        }
        Ok(doc)
    }
}
