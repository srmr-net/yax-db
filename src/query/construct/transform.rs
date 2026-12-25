//! XQuery copy-modify-return. Both passes build private XDM fragments.
//! Inserted nodes always come from the pre-modification snapshot.
use super::*;
use NodeKind::{Document as Root, Element, Value};
use ValueKind::{Attribute, Comment, ProcessingInstruction, Text};
use update::{Action, Placement, Sink};

impl Query {
    pub(in crate::query) fn transform_context<'a>(
        &self,
        t: &parser::Transform,
        mut ctx: DynamicContext<'a>,
    ) -> Result<DynamicContext<'a>, Error> {
        let mut roots = vec![];
        for (name, source) in &t.bindings {
            let mut items = self.stream(source, &ctx, &mut vec![])?;
            let node = match (items.next().transpose()?, items.next().transpose()?) {
                (Some(Item::Node(n)), None) => n,
                _ => {
                    return Err(Error::new(
                        &self.source,
                        source.offset,
                        XUTY0013,
                        "copy requires exactly one node",
                    ));
                }
            };
            let copy = copy_root(&node, self.copy_namespaces).map_err(|code| {
                Error::new(&self.source, source.offset, code, "cannot copy node")
            })?;
            ctx.bind(name.clone(), vec![Item::Node(copy.clone())]);
            roots.push(copy);
        }
        let sink = Arc::new(std::sync::Mutex::new(Sink::new(roots.clone())));
        let mut modify = ctx.clone();
        modify.updates = Some(sink.clone());
        self.eval(&t.modify, &modify, &mut vec![])?;
        let entries = std::mem::take(&mut sink.lock().unwrap().entries);
        let mut changes = Changes::default();
        for entry in &entries {
            changes
                .by_target
                .entry(entry.target)
                .or_default()
                .push(&entry.action);
        }
        for ((name, _), root) in t.bindings.iter().zip(roots) {
            let result = changes.apply(&root, self.copy_namespaces).map_err(|code| {
                Error::new(
                    &self.source,
                    t.modify.offset,
                    code,
                    "cannot apply transform updates",
                )
            })?;
            ctx.bind(name.clone(), vec![Item::Node(result)]);
        }
        Ok(ctx)
    }
}

fn build(_: BuildError) -> ErrorCode {
    Unsupported
}

fn finish<'a>(b: DocumentBuilder, pre: usize, source: &Node<'_>) -> Result<Node<'a>, ErrorCode> {
    Ok(Node::generated(b.finish().map_err(build)?, pre).with_base(source.base().map(Arc::from)))
}

fn copy_root<'a>(source: &Node<'_>, mode: CopyNamespaces) -> Result<Node<'a>, ErrorCode> {
    let mut b = DocumentBuilder::fragment();
    let doc = source.document();
    let p = source.pre();
    let pre = match source.kind() {
        Root => {
            let mut content = Content::default();
            content.copy(&mut b, source, mode)?;
            content.flush(&mut b).map_err(build)?;
            0
        }
        Value(Attribute(_)) => {
            b.start_element(Name::unqualified("owner")).map_err(build)?;
            let pre = b
                .attribute(doc.name(p).unwrap(), doc.value(p).unwrap())
                .map_err(build)?;
            b.end_element().map_err(build)?;
            pre
        }
        Value(ValueKind::Namespace(_)) => b
            .namespace_node(doc.name(p).map_or("", |q| q.local), doc.value(p).unwrap())
            .map_err(build)?,
        Value(Text) => b.text(&source.string_value()).map_err(build)?,
        _ => {
            copy_subtree(&mut b, doc, p, mode).map_err(build)?;
            1
        }
    };
    finish(b, pre, source)
}

#[derive(Default)]
struct Changes<'b, 'a> {
    by_target: HashMap<crate::NodeRef, Vec<&'b Action<'a>>>,
}

fn renamed<'a>(actions: &[&'a Action<'_>]) -> Option<Name<'a>> {
    actions.iter().find_map(|action| match action {
        Action::RenameComputed { prefix, name } => Some(Name {
            prefix,
            local: &name.local,
            uri: &name.uri,
        }),
        Action::Rename(name) => Some(*name),
        _ => None,
    })
}

impl<'b, 'a> Changes<'b, 'a> {
    fn at(&self, node: &Node<'_>) -> &[&'b Action<'a>] {
        self.by_target
            .get(&node.document().node_ref(node.pre()).unwrap())
            .map_or(&[], Vec::as_slice)
    }

    fn apply(&self, root: &Node<'a>, mode: CopyNamespaces) -> Result<Node<'a>, ErrorCode> {
        if self.by_target.is_empty() {
            return Ok(root.clone());
        }
        let mut b = DocumentBuilder::fragment();
        let mut content = Content::default();
        let attr = matches!(root.kind(), Value(Attribute(_)));
        if attr {
            b.start_element(Name::unqualified("owner")).map_err(build)?;
        }
        self.emit(root, &mut b, &mut content, mode)?;
        content.flush(&mut b).map_err(build)?;
        if attr {
            b.end_element().map_err(build)?;
        }
        finish(b, root.pre(), root)
    }

    fn emit(
        &self,
        n: &Node<'a>,
        b: &mut DocumentBuilder,
        parent: &mut Content,
        mode: CopyNamespaces,
    ) -> Result<(), ErrorCode> {
        let actions = self.at(n);
        if n.pre() != n.root_pre() && actions.iter().any(|a| matches!(a, Action::Delete)) {
            return Ok(());
        }
        if let Some(nodes) = actions.iter().find_map(|a| {
            if let Action::ReplaceNode(nodes) = a {
                Some(nodes)
            } else {
                None
            }
        }) {
            for node in nodes {
                append(parent, b, node, mode)?;
            }
            return Ok(());
        }
        let doc = n.document();
        let p = n.pre();
        let name = renamed(actions).or_else(|| doc.name(p));
        let value = actions.iter().find_map(|a| {
            if let Action::ReplaceValue(s) = a {
                Some(s.as_str())
            } else {
                None
            }
        });
        let text = || value.or_else(|| doc.value(p)).unwrap_or_default();
        match n.kind() {
            Value(Attribute(_)) => {
                attribute(parent, b, name.unwrap(), text())?;
            }
            Value(Text) if n.root_pre() == p => {
                b.text(text()).map_err(build)?;
            }
            Value(Text) => parent.text.push_str(text()),
            Value(Comment) | Value(ProcessingInstruction(_)) => {
                parent.flush(b).map_err(build)?;
                if let Some(name) = name {
                    b.processing_instruction(name.local, text())
                        .map_err(build)?;
                } else {
                    b.comment(text()).map_err(build)?;
                }
                parent.has_child = true;
            }
            Value(ValueKind::Namespace(_)) => {
                b.namespace_node(name.map_or("", |q| q.local), text())
                    .map_err(build)?;
            }
            Root | Element(_) => {
                parent.flush(b).map_err(build)?;
                parent.has_child = true;
                let mut content = Content::default();
                if let Some(name) = name {
                    let owner = b.start_element(name).map_err(build)?;
                    content.owner = owner;
                    content.prefixes.insert(name.prefix.into(), name.uri.into());
                    if !doc.inherits_namespaces(p) {
                        b.isolate_namespaces(owner);
                    }
                    if doc.inherits_declarations_only(p) {
                        b.inherit_declarations_only(owner);
                    }
                    for (prefix, uri) in doc.declarations(p) {
                        if prefix == name.prefix && uri != name.uri {
                            return Err(XUDY0023);
                        }
                        b.declare(owner, prefix, uri).map_err(build)?;
                        content.prefixes.insert(prefix.into(), uri.into());
                    }
                    for i in doc.table().attributes(p).unwrap() {
                        self.emit(&n.at(i), b, &mut content, mode)?;
                    }
                }
                let children = || {
                    std::iter::successors(doc.table().first_child(p), |&i| {
                        doc.table().next_sibling(i)
                    })
                };
                // Attributes from any insertion position belong to the parent,
                // before its child sequence. Validate the final expanded names.
                let insert = |content: &mut Content,
                              b: &mut DocumentBuilder,
                              at: &Node<'a>,
                              positions: &[Placement],
                              attrs: bool|
                 -> Result<(), ErrorCode> {
                    for action in self.at(at) {
                        if let Action::Insert(pos, nodes) = action
                            && positions.contains(pos)
                        {
                            for node in nodes {
                                if matches!(node.kind(), Value(Attribute(_))) == attrs {
                                    append(content, b, node, mode)?;
                                }
                            }
                        }
                    }
                    Ok(())
                };
                use Placement::*;
                insert(&mut content, b, n, &[First, Into, Last], true)?;
                for i in children() {
                    insert(&mut content, b, &n.at(i), &[Before, After], true)?;
                }
                if let Some(s) = value {
                    content.text.push_str(s);
                } else {
                    insert(&mut content, b, n, &[First], false)?;
                    for i in children() {
                        let child = n.at(i);
                        insert(&mut content, b, &child, &[Before], false)?;
                        stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                            self.emit(&child, b, &mut content, mode)
                        })?;
                        insert(&mut content, b, &child, &[After], false)?;
                    }
                    insert(&mut content, b, n, &[Into], false)?;
                    insert(&mut content, b, n, &[Last], false)?;
                }
                content.flush(b).map_err(build)?;
                if name.is_some() {
                    b.end_element().map_err(build)?;
                }
            }
        }
        Ok(())
    }
}

fn attribute(
    content: &mut Content,
    b: &mut DocumentBuilder,
    name: Name<'_>,
    value: &str,
) -> Result<(), ErrorCode> {
    if !name.prefix.is_empty()
        && content
            .prefixes
            .get(name.prefix)
            .is_some_and(|uri| uri != name.uri)
    {
        return Err(XUDY0023);
    }
    content
        .attribute(b, name, value)
        .map_err(|e| if e == XQDY0025 { XUDY0021 } else { e })?;
    Ok(())
}
fn append(
    content: &mut Content,
    b: &mut DocumentBuilder,
    node: &Node<'_>,
    mode: CopyNamespaces,
) -> Result<(), ErrorCode> {
    if matches!(node.kind(), Value(Attribute(_))) {
        attribute(
            content,
            b,
            node.document().name(node.pre()).unwrap(),
            &node.string_value(),
        )
    } else {
        content.copy(b, node, mode)
    }
}
