//! Construct transient XDM nodes directly in the node table. Never interpret
//! the string value of an enclosed expression as XML markup.
use super::*;
use crate::{BuildError, DocumentBuilder, Name, NodeKind, ValueKind};
use parser::direct::{Constructor, Part, declaration, resolve};
use std::collections::HashSet;

impl Query {
    pub(super) fn construct<'a>(
        &self,
        part: &Constructor,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Result<Sequence<'a>, Error> {
        let mut builder = DocumentBuilder::fragment();
        stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
            self.emit(part, &ctx.capture(locals), &mut builder)
        })?;
        let doc = builder.finish().map_err(|_| {
            Error::new(
                &self.source,
                0,
                Unsupported,
                "cannot finish constructed tree",
            )
        })?;
        Ok(vec![Item::Node(
            Node::generated(doc, 1).with_base(ctx.base_uri.clone()),
        )])
    }

    fn emit(
        &self,
        part: &Constructor,
        ctx: &DynamicContext<'_>,
        b: &mut DocumentBuilder,
    ) -> Result<(), Error> {
        let Part::Element {
            offset,
            name,
            attrs,
            children,
            namespaces,
        } = part
        else {
            let result = match part {
                Part::Comment(s) => b.comment(s),
                Part::Pi(n, s) => b.processing_instruction(n, s),
                _ => unreachable!(),
            };
            return result.map(|_| ()).map_err(|_| {
                Error::new(&self.source, 0, Unsupported, "cannot construct XML node")
            });
        };
        let fail = |code, msg| Error::new(&self.source, *offset, code, msg);
        let build = |_: BuildError| fail(Unsupported, "constructed tree exceeds storage limits");
        let mut q = self.clone();
        q.namespaces = namespaces.clone();
        let element = resolve(name, false, namespaces).unwrap();
        let pre = b.start_element(element).map_err(build)?;
        let mut content = Content::default();
        content
            .prefixes
            .insert(element.prefix.into(), element.uri.into());
        for (name, value) in attrs {
            let mut text = String::new();
            for p in value {
                match p {
                    Part::Text(s) => text.push_str(s),
                    Part::Hole(expr) => {
                        let mut first = true;
                        for item in q.stream(expr, ctx, &mut vec![])?.expanded() {
                            if !first {
                                text.push(' ');
                            }
                            first = false;
                            let a = item?.atomize().map_err(|code| {
                                Error::new(
                                    &self.source,
                                    expr.offset,
                                    code,
                                    "cannot atomize attribute content",
                                )
                            })?;
                            text.push_str(&a.string_value());
                        }
                    }
                    _ => unreachable!(),
                }
            }
            if let Some(prefix) = declaration(name) {
                b.declare(pre, prefix, &text).map_err(build)?;
                content.prefixes.insert(prefix.into(), text);
            } else {
                let attr = resolve(name, true, namespaces).unwrap();
                content
                    .attribute(b, attr, &text)
                    .map_err(|code| fail(code, "invalid constructed attribute"))?;
            }
        }
        for part in children {
            match part {
                Part::Text(s) => content.text.push_str(s),
                Part::Hole(expr) => {
                    let mut atomic = false;
                    for item in q.stream(expr, ctx, &mut vec![])?.expanded() {
                        match item? {
                            Item::Atomic(a) => {
                                if atomic {
                                    content.text.push(' ');
                                }
                                content.text.push_str(&a.string_value());
                                atomic = true;
                            }
                            Item::Node(n) => {
                                atomic = false;
                                content.copy(b, &n).map_err(|code| {
                                    Error::new(
                                        &self.source,
                                        expr.offset,
                                        code,
                                        "cannot insert node into element",
                                    )
                                })?;
                            }
                            Item::Function(_) => {
                                return Err(Error::new(
                                    &self.source,
                                    expr.offset,
                                    XQTY0105,
                                    "function in element content",
                                ));
                            }
                        }
                    }
                }
                _ => {
                    content.flush(b).map_err(build)?;
                    content.has_child = true;
                    stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || q.emit(part, ctx, b))?;
                }
            }
        }
        content.flush(b).map_err(build)?;
        b.end_element().map_err(build)
    }
}

#[derive(Default)]
struct Content {
    text: String,
    has_child: bool,
    attributes: HashSet<(String, String)>,
    prefixes: HashMap<String, String>,
}
impl Content {
    fn flush(&mut self, b: &mut DocumentBuilder) -> Result<(), BuildError> {
        if !self.text.is_empty() {
            b.text(&self.text)?;
            self.text.clear();
            self.has_child = true;
        }
        Ok(())
    }

    fn attribute(
        &mut self,
        b: &mut DocumentBuilder,
        name: Name<'_>,
        value: &str,
    ) -> Result<(), ErrorCode> {
        if self.has_child || !self.text.is_empty() {
            return Err(XQTY0024);
        }
        if !self.attributes.insert((name.uri.into(), name.local.into())) {
            return Err(XQDY0025);
        }
        let mut prefix = name.prefix.to_owned();
        if !name.uri.is_empty() {
            let mut i = 0;
            while prefix.is_empty()
                || self
                    .prefixes
                    .get(&prefix)
                    .is_some_and(|uri| uri != name.uri)
            {
                i += 1;
                prefix = format!("ns{i}");
            }
            self.prefixes.insert(prefix.clone(), name.uri.into());
        }
        let value = if name.uri == "http://www.w3.org/XML/1998/namespace" && name.local == "id" {
            value.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
        } else {
            value.into()
        };
        b.attribute(
            Name {
                prefix: &prefix,
                ..name
            },
            &value,
        )
        .map_err(|_| Unsupported)?;
        Ok(())
    }

    fn copy(&mut self, b: &mut DocumentBuilder, n: &Node<'_>) -> Result<(), ErrorCode> {
        let d = n.document();
        let p = n.pre();
        let build = |_: BuildError| Unsupported;
        match n.kind() {
            NodeKind::Document => {
                for child in
                    std::iter::successors(d.table().first_child(p), |&i| d.table().next_sibling(i))
                {
                    // Adjacent stored text records together form one XDM text node.
                    if d.table().records()[child].kind() == NodeKind::Value(ValueKind::Text) {
                        self.text.push_str(d.value(child).unwrap());
                    } else {
                        self.copy(b, &n.at(child))?;
                    }
                }
            }
            NodeKind::Value(ValueKind::Attribute(_)) => {
                self.attribute(b, d.name(p).unwrap(), d.value(p).unwrap())?
            }
            NodeKind::Value(ValueKind::Text) => self.text.push_str(&n.string_value()),
            _ => {
                self.flush(b).map_err(build)?;
                self.has_child = true;
                copy_subtree(b, d, p).map_err(build)?;
            }
        }
        Ok(())
    }
}

// Stored input depth is independent of the query nesting limit. Copy its
// preorder interval iteratively, preserving inherited bindings at the root.
fn copy_subtree(b: &mut DocumentBuilder, d: &Document, root: usize) -> Result<(), BuildError> {
    let records = d.table().records();
    let mut ends = vec![];
    for (i, record) in records
        .iter()
        .enumerate()
        .skip(root)
        .take(records[root].subtree_size() as usize)
    {
        match record.kind() {
            NodeKind::Element(_) => {
                let pre = b.start_element(d.name(i).unwrap())?;
                if i == root {
                    for (prefix, uri) in functions::nodes::bindings(d, i) {
                        if prefix != "xml" {
                            b.declare(pre, prefix, uri)?;
                        }
                    }
                } else {
                    for (prefix, uri) in d.declarations(i) {
                        b.declare(pre, prefix, uri)?;
                    }
                }
                ends.push(i + record.subtree_size() as usize);
            }
            NodeKind::Value(kind) => {
                let text = d.value(i).unwrap();
                match kind {
                    ValueKind::Attribute(_) => b.attribute(d.name(i).unwrap(), text)?,
                    ValueKind::Text => b.text(text)?,
                    ValueKind::Comment => b.comment(text)?,
                    ValueKind::ProcessingInstruction(_) => {
                        b.processing_instruction(d.name(i).unwrap().local, text)?
                    }
                };
            }
            NodeKind::Document => unreachable!(),
        }
        while ends.last() == Some(&(i + 1)) {
            ends.pop();
            b.end_element()?;
        }
    }
    Ok(())
}
