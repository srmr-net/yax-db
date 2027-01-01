use super::*;
use std::io::{BufRead, Write};

fn io_error(e: std::io::Error) -> Error {
    error("SERE0008", e.to_string())
}

enum Input<R> {
    Single(R),
    Merge(HashMap<String, R>),
}

enum Action<'s> {
    Reduce(Vec<(crate::query::Reduction<'s>, bool)>),
    Merge(&'s Merge),
    Sequence,
    Copy(bool),
    Value(&'s [Segment]),
    Body(&'s [Instruction]),
    Dispatch(Mode),
    Iterate(&'s Iteration),
    Adjacent(&'s Query, &'s Collation, bool, &'s [Instruction]),
}

struct Plan<'s> {
    wrappers: Vec<&'s Instruction>,
    select: Option<crate::query::Batch>,
    action: Action<'s>,
    mode: Mode,
    accumulators: &'s AccumulatorNames,
}

fn literal_body(body: &[Instruction]) -> bool {
    let fixed = |segments: &[Segment]| segments.iter().all(|s| matches!(s, Segment::Text(_)));
    body.iter().all(|ins| match ins {
        Instruction::Text(parts) => fixed(parts),
        Instruction::Literal(_, attrs, body, opts) => {
            opts.sets.is_empty() && attrs.iter().all(|(_, v)| fixed(v)) && literal_body(body)
        }
        _ => false,
    })
}

fn local(body: &[Instruction]) -> bool {
    local_in(body, None)
}

fn local_in(body: &[Instruction], dispatch: Option<&Mode>) -> bool {
    let local = |body: &[Instruction]| local_in(body, dispatch);
    let binding = |b: &Binding| match &b.init {
        Initializer::Select(q) => q.record_local(),
        Initializer::Body(body) => local(body),
        _ => true,
    };
    let parts = |v: &[Segment]| {
        v.iter().all(|s| match s {
            Segment::Text(_) => true,
            Segment::Expression(q) => q.record_local(),
        })
    };
    body.iter().all(|ins| match ins {
        Instruction::Apply(select, target, args, sorts) => {
            dispatch.is_some_and(|mode| target.as_ref().is_none_or(|m| m == mode))
                && select.as_ref().is_none_or(Query::record_local)
                && args.is_empty()
                && sorts.is_empty()
        }
        Instruction::Bind(b) => binding(b),
        Instruction::Break(b) => local(b),
        Instruction::NextIteration(args) => args.iter().all(binding),
        Instruction::ForEach(q, sorts, inner) => {
            sorts.is_empty() && q.record_local() && local(inner)
        }
        Instruction::Build(c) => {
            c.select.as_ref().is_none_or(Query::record_local)
                && parts(&c.name)
                && [&c.namespace, &c.separator]
                    .into_iter()
                    .flatten()
                    .all(|v| parts(v))
                && local(&c.body)
        }
        Instruction::Text(v) => parts(v),
        Instruction::Value(q, v) => q.record_local() && parts(v),
        Instruction::Fork(b)
        | Instruction::Block(b)
        | Instruction::Conditional(b)
        | Instruction::OnEmpty(b)
        | Instruction::OnNonEmpty(b)
        | Instruction::WherePopulated(b) => local(b),
        Instruction::Sequence(q) => q.record_local(),
        Instruction::Choose(branches, other) => {
            branches.iter().all(|(q, b)| q.record_local() && local(b)) && local(other)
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
        if !self.program.sets.is_empty() || !self.program.keys.is_empty() {
            return None;
        }
        if !self.program.globals.iter().all(|b| match &b.init {
            Initializer::Constant(_) | Initializer::Empty => true,
            Initializer::Select(q) => q.constant_initializer(),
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
        let mut requested = source_uri;
        loop {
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
            let [ins @ Instruction::Literal(_, attrs, inner, settings)] = body else {
                break;
            };
            if !matches!(
                settings.validation,
                Validation::Preserve | Validation::Strip
            ) {
                return None;
            }
            if attrs
                .iter()
                .any(|(_, v)| v.iter().any(|p| matches!(p, Segment::Expression(_))))
            {
                return None;
            }
            wrappers.push(ins);
            body = inner;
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
                wrappers,
                select: None,
                mode,
                action: Action::Merge(m),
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
            let reductions = prongs
                .iter()
                .map(|prong| {
                    let prong = match prong {
                        Instruction::Block(body) if body.len() == 1 => &body[0],
                        p => p,
                    };
                    match prong {
                        Instruction::Sequence(q) => Some((q.reduction()?, false)),
                        Instruction::Build(c) if matches!(c.kind, Constructor::CopyOf) => {
                            Some((c.select.as_ref()?.reduction()?, false))
                        }
                        Instruction::Value(q, sep)
                            if sep.iter().all(|s| matches!(s, Segment::Text(_))) =>
                        {
                            Some((q.reduction()?, true))
                        }
                        _ => None,
                    }
                })
                .collect::<Option<Vec<_>>>()?;
            if !reductions.iter().all(|(r, _)| r.events())
                && !reductions.iter().all(|(r, _)| r.depth().is_some())
            {
                return None;
            }
            return Some(Plan {
                wrappers,
                select: None,
                mode,
                action: Action::Reduce(reductions),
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
            [Instruction::Group(select, group, sorts, body)] if sorts.is_empty() && local(body) => {
                let Grouping::Key {
                    query,
                    adjacent: true,
                    composite,
                    collation: None,
                    default,
                } = group.as_ref()
                else {
                    return None;
                };
                if !query.record_local() {
                    return None;
                }
                (select, Action::Adjacent(query, default, *composite, body))
            }
            _ => return None,
        };
        if !names.is_empty() && matches!(action, Action::Adjacent(..) | Action::Iterate(..)) {
            return None;
        }
        Some(Plan {
            accumulators: names,
            wrappers,
            action,
            select: Some(select.batch()?),
            mode,
        })
    }

    /// Whether transform_reader can process independent records or adjacent groups incrementally.
    pub fn streams_input(&self, options: &Options) -> bool {
        self.record_plan(options).is_some()
    }

    /// Literal host resource for an eligible named source-document entry.
    pub fn stream_source_uri(&self, options: &Options) -> Option<&str> {
        let id = self.program.named.get(options.initial_template.as_ref()?)?;
        let mut body = self.program.bodies[*id].as_slice();
        while let [Instruction::Literal(_, _, inner, _)] = body {
            body = inner;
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
        let definition = self.program.outputs.principal.clone();
        if !tree.unwrap_or_else(|| definition.build_tree()) {
            return Err(unsupported("raw streaming result"));
        }
        let plan = self
            .plan(&options, uri, false)
            .ok_or_else(|| unsupported("no incremental input plan"))?;
        let doc = self.read_plan(Input::Single(input), options, plan, None)?;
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
        self.read_plan(Input::Merge(inputs), options, plan, Some(&mut writer))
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
        self.read_plan(Input::Single(input), options, plan, Some(&mut writer))
            .map(drop)
    }

    /// Transform encoded XML from a buffered reader. Eligible selections
    /// retain one record or adjacent group plus lookahead. Other stylesheets use a complete source tree.
    /// The principal result document is always retained.
    pub fn transform_reader(&self, input: impl BufRead, options: Options) -> Result<Document> {
        let invalid = |e: crate::ImportError| error("FODC0006", e.to_string());
        let Some(plan) = self.record_plan(&options) else {
            let doc = Document::from_reader(input).map_err(invalid)?;
            return self.transform(Node::stored(&doc, 0).unwrap(), options);
        };
        self.read_plan(Input::Single(input), options, plan, None)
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
            self.read_plan(Input::Single(input), options, plan, Some(&mut writer))?;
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
        plan: Plan<'_>,
        mut writer: Option<&mut dyn Write>,
    ) -> Result<Document> {
        let invalid = |e: crate::ImportError| error("FODC0006", e.to_string());
        let initial = Focus {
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
            HashMap::new(),
            options.scan,
            options.enable_assertions,
            options.disable_evaluation,
            Default::default(),
        )?;
        let start = || -> Result<Output<'static>> {
            let mut out = Output::new(false);
            for wrapper in &plan.wrappers {
                let Instruction::Literal(tag, attrs, _, options) = wrapper else {
                    unreachable!()
                };
                out.stripping |= options.validation == Validation::Strip;
                out.start(tag.name(), options)?;
                for (name, parts) in attrs {
                    out.attribute(name.name(), &expand(parts, &initial, &globals)?)?;
                }
            }
            Ok(out)
        };
        let mut out = start()?;
        let mut closing = Vec::new();
        let depth = plan.wrappers.len();
        let mut drain = |out: &mut Output<'static>| -> Result<()> {
            let Some(w) = writer.as_deref_mut() else {
                return Ok(());
            };
            if !out.batch_ready() {
                return Ok(());
            }
            let atomic = out.atomic_run();
            let mut batch = std::mem::replace(out, start()?);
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
            Input::Single(input) if matches!(plan.action, Action::Reduce(_)) => {
                let Action::Reduce(mut reductions) = plan.action else {
                    unreachable!()
                };
                for (fold, _) in &mut reductions {
                    if let Some(prefix) = fold.prefix.take() {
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
                        .map(|(r, _)| r.depth().unwrap())
                        .min()
                        .unwrap();
                    for doc in Document::records_from(input, split).map_err(invalid)? {
                        let node = Node::generated(doc.map_err(invalid)?, 0);
                        let root = initial.at(
                            Item::Node(self.program.whitespace.prepare(&node)?.root),
                            1,
                            1,
                        );
                        for (fold, _) in &mut reductions {
                            if !fold.satisfied() {
                                fold.accept(root.evaluate(&fold.select, &globals)?)
                                    .map_err(|e| error(e.to_string(), "streamed aggregate"))?;
                            }
                        }
                    }
                }
                for (mut fold, text) in reductions {
                    if let Some(suffix) = fold.suffix.take() {
                        fold.accept_fixed(initial.evaluate(&suffix, &globals)?)
                            .map_err(|e| error(e.to_string(), "streamed suffix"))?;
                    }
                    let final_query = fold
                        .finish()
                        .map_err(|e| error(e.to_string(), "streamed aggregate"))?;
                    let values = initial.evaluate(&final_query, &globals)?;
                    if text {
                        for value in values {
                            out.text(&value.string_value())?;
                        }
                    } else {
                        out.sequence(values)?;
                    }
                }
            }
            Input::Single(input) => {
                let crate::query::Batch {
                    query: select,
                    mut window,
                    prefix,
                    suffix,
                } = plan.select.unwrap();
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
                let mut previous_text = false;
                let mut first = true;
                let mut pending: Option<Group<'_>> = None;
                let mut group_number = 0;
                let mut emit_group = |group: Group<'static>, out: &mut Output<'static>| {
                    group_number += 1;
                    let mut row = initial.at(group.members[0].clone(), group_number, group_number);
                    row.passed.group = Some(Arc::new(group));
                    let Action::Adjacent(_, _, _, body) = &plan.action else {
                        unreachable!()
                    };
                    self.render_into(Frame::Body(body, row), &globals, out)
                };
                let mut consume = |items: Sequence<'static>, batch: bool| -> Result<bool> {
                    if stopped {
                        return Ok(true);
                    }
                    for item in items {
                        if batch && window.as_mut().is_some_and(|w| !w.keep()) {
                            continue;
                        }
                        position += 1;
                        let mut row = state.at(item, position, position);
                        match &plan.action {
                            Action::Adjacent(query, col, composite, _) => {
                                let key = iteration::atomize(row.evaluate(query, &globals)?)?;
                                if !*composite && key.len() != 1 {
                                    return Err(error(
                                        "XTTE1100",
                                        "group-adjacent requires one key",
                                    ));
                                }
                                if let Some(group) = &pending
                                    && !iteration::same(group.key.as_ref().unwrap(), &key, col)?
                                {
                                    emit_group(pending.take().unwrap(), &mut out)?;
                                    drain(&mut out)?;
                                }
                                pending
                                    .get_or_insert_with(|| Group {
                                        key: Some(key),
                                        members: vec![],
                                    })
                                    .members
                                    .push(row.item.unwrap());
                                continue;
                            }
                            Action::Merge(_) | Action::Reduce(_) => unreachable!(),
                            Action::Sequence => out.sequence(vec![row.item.unwrap()])?,
                            Action::Copy(preserve) => {
                                out.append(vec![row.item.unwrap()], true, *preserve)?
                            }
                            Action::Value(sep) => {
                                let item = row.item.unwrap();
                                let text = matches!(&item,Item::Node(n) if matches!(n.kind(),NodeKind::Value(ValueKind::Text)));
                                if text && item.string_value().is_empty() {
                                    continue;
                                }
                                for v in item
                                    .atomized_values()
                                    .map_err(|c| error(c.to_string(), "stream atomization"))?
                                {
                                    if !first && !(text && previous_text) {
                                        out.text(&expand(sep, &initial, &globals)?)?;
                                    }
                                    out.text(&v.string_value())?;
                                    previous_text = text;
                                    first = false;
                                }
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
                    consume(initial.evaluate(&q, &globals)?, false)?
                } else {
                    false
                };
                let split = if plan.accumulators.is_empty() {
                    select.record_depth()
                } else {
                    2
                };
                for doc in Document::records_from(input, split).map_err(invalid)? {
                    let doc = doc.map_err(invalid)?;
                    if done {
                        continue;
                    }
                    let source = Node::generated(doc, 0);
                    let view = self.program.whitespace.prepare(&source)?;
                    globals.start_record(&view.root, plan.accumulators, &carry);
                    let root = initial.at(Item::Node(view.root.clone()), 1, 1);
                    done = consume(root.evaluate(&select, &globals)?, true)?;
                    globals.finish_record(&view.root, plan.accumulators, &mut carry)?;
                }
                if !done && let Some(q) = suffix {
                    consume(initial.evaluate(&q, &globals)?, false)?;
                }
                if let Some(group) = pending {
                    emit_group(group, &mut out)?;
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
