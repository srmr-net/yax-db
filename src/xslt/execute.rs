use super::*;
use templates::Policy;

#[derive(Clone)]
struct Focus<'a> {
    node: Option<Node<'a>>,
    pos: usize,
    size: usize,
    mode: Mode,
    depth: usize,
}
enum Frame<'s, 'a> {
    Dispatch(Focus<'a>),
    Body(&'s [Instruction], Focus<'a>),
    End,
}
fn string(q: &Query, ctx: &DynamicContext<'_>, separator: &str) -> Result<String> {
    let mut values = vec![];
    for item in evaluate(q, ctx)? {
        for value in item
            .atomized_values()
            .map_err(|e| error("FOTY0013", e.to_string()))?
        {
            values.push(value.string_value());
        }
    }
    Ok(values.join(separator))
}
fn expand(parts: &[Segment], ctx: &DynamicContext<'_>) -> Result<String> {
    let mut value = String::new();
    for part in parts {
        match part {
            Segment::Text(t) => value.push_str(t),
            Segment::Expression(q) => value.push_str(&string(q, ctx, " ")?),
        }
    }
    Ok(value)
}
fn select_children<'a>(n: &Node<'a>) -> Vec<Node<'a>> {
    children(n.document(), n.pre()).map(|i| n.at(i)).collect()
}
fn apply<'a>(stack: &mut Vec<Frame<'_, 'a>>, nodes: Vec<Node<'a>>, mode: &Mode, depth: usize) {
    let size = nodes.len();
    for (i, node) in nodes.into_iter().enumerate().rev() {
        stack.push(Frame::Dispatch(Focus {
            node: Some(node),
            pos: i + 1,
            size,
            mode: mode.clone(),
            depth,
        }));
    }
}
fn flush(builder: &mut DocumentBuilder, text: &mut String) -> Result<()> {
    if !text.is_empty() {
        builder.text(text)?;
        text.clear();
    }
    Ok(())
}

impl Executable {
    /// Apply the initial mode or named template without copying the input tree.
    pub fn transform(&self, source: Node<'_>, options: Options) -> Result<Document> {
        self.transform_optional(Some(source), options)
    }

    /// Check for a named entry point without invoking it.
    pub fn has_template(&self, name: &QName) -> bool {
        self.named.contains_key(name)
    }

    /// Run with an absent context item when invoking a source-free named template.
    pub fn transform_optional(
        &self,
        source: Option<Node<'_>>,
        options: Options,
    ) -> Result<Document> {
        let mode = if options.unnamed_mode {
            None
        } else {
            options.initial_mode.or_else(|| self.default_mode.clone())
        };
        if !self.modes.contains_key(&mode) {
            return Err(error("XTDE0045", "unknown initial mode"));
        }
        let initial = Focus {
            node: source,
            pos: 1,
            size: 1,
            mode,
            depth: 0,
        };
        let mut stack = vec![if let Some(name) = options.initial_template {
            let id = self
                .named
                .get(&name)
                .ok_or_else(|| error("XTDE0040", name.local))?;
            Frame::Body(&self.bodies[*id], initial)
        } else {
            if initial.node.is_none() {
                return Err(error("XTDE0044", "missing initial match selection"));
            }
            Frame::Dispatch(initial)
        }];
        let mut builder = DocumentBuilder::fragment();
        let mut text = String::new();
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::End => {
                    flush(&mut builder, &mut text)?;
                    builder.end_element()?;
                }
                Frame::Dispatch(f) => {
                    if f.depth > 4096 {
                        return Err(unsupported("template depth limit"));
                    }
                    let node = f.node.as_ref().expect("dispatch requires a selected node");
                    let rules = self.modes.get(&f.mode).unwrap_or(&self.all_modes);
                    if let Some(id) = rules.select(node, options.scan)? {
                        stack.push(Frame::Body(&self.bodies[id], f));
                        continue;
                    }
                    match (rules.policy, node.kind()) {
                        (Policy::Fail, _) => return Err(error("XTDE0555", "no matching template")),
                        (Policy::DeepSkip, _) => (),
                        (Policy::ShallowSkip, NodeKind::Element(_)) => {
                            let mut nodes: Vec<_> = node
                                .document()
                                .table()
                                .attributes(node.pre())
                                .unwrap()
                                .map(|i| node.at(i))
                                .collect();
                            nodes.extend(select_children(node));
                            apply(&mut stack, nodes, &f.mode, f.depth + 1)
                        }
                        (_, NodeKind::Document | NodeKind::Element(_)) => {
                            apply(&mut stack, select_children(node), &f.mode, f.depth + 1)
                        }
                        (
                            Policy::Text,
                            NodeKind::Value(ValueKind::Text | ValueKind::Attribute(_)),
                        ) => text.push_str(&node.string_value()),
                        _ => (),
                    }
                }
                Frame::Body(body, mut f) => {
                    let Some((ins, rest)) = body.split_first() else {
                        continue;
                    };
                    if !rest.is_empty() {
                        stack.push(Frame::Body(rest, f.clone()));
                    }
                    let ctx = if let Some(node) = &f.node {
                        focus(node, f.pos, f.size, options.scan)
                    } else {
                        let mut ctx = DynamicContext::default();
                        ctx.use_indexes(!options.scan);
                        ctx
                    };
                    match ins {
                        Instruction::Text(s) => text.push_str(s),
                        Instruction::Value(q, sep) => {
                            text.push_str(&string(q, &ctx, &expand(sep, &ctx)?)?)
                        }
                        Instruction::Call(name) => {
                            f.depth += 1;
                            if f.depth > 4096 {
                                return Err(unsupported("template depth limit"));
                            }
                            stack.push(Frame::Body(&self.bodies[self.named[name]], f));
                        }
                        Instruction::Apply(q, mode) => {
                            let nodes = match q {
                                None => select_children(
                                    f.node
                                        .as_ref()
                                        .ok_or_else(|| error("XTTE0510", "no context node"))?,
                                ),
                                Some(q) => evaluate(q, &ctx)?
                                    .into_iter()
                                    .map(|item| match item {
                                        Item::Node(n) => Ok(n),
                                        _ => Err(unsupported("apply-templates on non-node items")),
                                    })
                                    .collect::<Result<Vec<_>>>()?,
                            };
                            apply(
                                &mut stack,
                                nodes,
                                mode.as_ref().unwrap_or(&f.mode),
                                f.depth + 1,
                            );
                        }
                        Instruction::Literal(tag, attrs, body) => {
                            flush(&mut builder, &mut text)?;
                            builder.start_element(tag.name())?;
                            for (name, parts) in attrs {
                                builder.attribute(name.name(), &expand(parts, &ctx)?)?;
                            }
                            stack.push(Frame::End);
                            stack.push(Frame::Body(body, f));
                        }
                    }
                }
            }
        }
        flush(&mut builder, &mut text)?;
        Ok(builder.finish()?)
    }
}
