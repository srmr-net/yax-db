use super::*;
use std::io::BufRead;

struct Plan<'s> {
    wrappers: Vec<&'s Instruction>,
    select: &'s Query,
    adjacent: Option<(&'s Query, &'s Collation, bool)>,
    body: &'s [Instruction],
}

fn local(body: &[Instruction]) -> bool {
    let parts = |v: &[Segment]| {
        v.iter().all(|s| match s {
            Segment::Text(_) => true,
            Segment::Expression(q) => q.record_local(),
        })
    };
    body.iter().all(|ins| match ins {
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
        Instruction::Block(b)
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
        // Keys span the document and set bodies can access ancestors.
        if !self.program.accumulators.is_empty()
            || !self.program.sets.is_empty()
            || !self.program.keys.is_empty()
        {
            return None;
        }
        if options.initial_template.is_some()
            || !self.program.globals.is_empty()
            || self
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
        let id = self.program.modes.get(&mode)?.sole_document_rule()?;
        let mut body = self.program.bodies[id].as_slice();
        let mut wrappers = vec![];
        while let [ins @ Instruction::Literal(_, attrs, inner, settings)] = body {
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
        let (select, sorts, body, adjacent) = match body {
            [Instruction::ForEach(select, sorts, body)] => (select, sorts, body, None),
            [Instruction::Group(select, group, sorts, body)] => {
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
                (select, sorts, body, Some((query, default, *composite)))
            }
            _ => return None,
        };
        (sorts.is_empty() && select.selects_records() && local(body)).then_some(Plan {
            wrappers,
            adjacent,
            select,
            body,
        })
    }

    /// Whether transform_reader can process independent records or adjacent groups incrementally.
    pub fn streams_input(&self, options: &Options) -> bool {
        self.record_plan(options).is_some()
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
        let initial = Focus {
            current: None,
            locals: Default::default(),
            passed: Default::default(),
            item: None,
            pos: 1,
            size: 1,
            mode: None,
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
        let mut position = 0;
        let mut pending: Option<Group<'_>> = None;
        let mut group_number = 0;
        let mut emit_group = |group: Group<'static>, out: &mut Output<'static>| {
            group_number += 1;
            let mut row = initial.at(group.members[0].clone(), group_number, group_number);
            row.passed.group = Some(Arc::new(group));
            self.render_into(Frame::Body(plan.body, row), &globals, out)
        };
        let mut result = Ok(());
        let mut consume = |doc| -> Result<()> {
            let source = Node::generated(doc, 0);
            let view = self.program.whitespace.prepare(&source)?;
            let root = initial.at(Item::Node(view.root), 1, 1);
            for item in root.evaluate(plan.select, &globals)? {
                position += 1;
                let row = initial.at(item, position, position);
                if let Some((query, col, composite)) = plan.adjacent {
                    let key = iteration::atomize(row.evaluate(query, &globals)?)?;
                    if !composite && key.len() != 1 {
                        return Err(error("XTTE1100", "group-adjacent requires one key"));
                    }
                    if let Some(group) = &pending
                        && !iteration::same(group.key.as_ref().unwrap(), &key, col)?
                    {
                        emit_group(pending.take().unwrap(), &mut out)?;
                    }
                    pending
                        .get_or_insert_with(|| Group {
                            key: Some(key),
                            members: vec![],
                        })
                        .members
                        .push(row.item.unwrap());
                } else {
                    self.render_into(Frame::Body(plan.body, row), &globals, &mut out)?;
                }
            }
            Ok(())
        };
        Document::read_records(input, &mut |doc| {
            result = consume(doc);
            result.is_ok()
        })
        .map_err(invalid)?;
        result?;
        if let Some(group) = pending {
            emit_group(group, &mut out)?;
        }
        for _ in plan.wrappers {
            out.end()?;
        }
        out.document()
    }
}
