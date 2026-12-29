//! XQuery copy-modify-return and transform-with. Both passes build private XDM fragments.
//! Inserted nodes always come from the pre-modification snapshot.
use super::{Arc, BuildError, Content, CopyNamespaces, Document, DocumentBuilder, DynamicContext, Error, ErrorCode, HashMap, HashSet, Item, Name, Node, NodeKind, QName, Query, ValueKind, copy_subtree, copy_with_defaults, functions, parser};
use crate::query::{update, validation};
use crate::query::ErrorCode::{Unsupported, XQDY0025, XQDY0026, XQDY0027, XQDY0072, XUDY0014, XUDY0021, XUDY0023, XUDY0024, XUDY0029, XUDY0037, XUTY0013};
use NodeKind::{Document as Root, Element, Value};
use ValueKind::{Attribute, Comment, ProcessingInstruction, Text};
use update::{Action, Placement, Sink};

fn bind_copy<'a>(ctx: &mut DynamicContext<'a>, name: &Option<QName>, copy: Node<'a>) {
    if let Some(name) = name {
        ctx.bind(name.clone(), vec![Item::Node(copy)]);
    } else {
        ctx.set_focus(Item::Node(copy), 1, 1)
            .expect("singleton focus");
    }
}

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
            bind_copy(&mut ctx, name, copy.clone());
            roots.push(copy);
        }
        let sink = Arc::new(std::sync::Mutex::new(Sink::new(roots.clone())));
        let mut modify = ctx.clone();
        modify.updates = Some(sink.clone());
        self.eval(&t.modify, &modify, &mut vec![])?;
        let sink = sink.lock().unwrap_or_else(|e| e.into_inner());
        if !sink.puts.is_empty() {
            return Err(Error::new(
                &self.source,
                t.modify.offset,
                XUDY0037,
                "fn:put is not allowed in a transform",
            ));
        }
        if sink.roots.len() != roots.len() {
            return Err(Error::new(
                &self.source,
                t.modify.offset,
                XUDY0014,
                "update target is outside the copied trees",
            ));
        }
        let changes = Changes::compile(&sink).map_err(|code| {
            Error::new(
                &self.source,
                t.modify.offset,
                code,
                "invalid transform updates",
            )
        })?;
        for ((name, _), root) in t.bindings.iter().zip(roots) {
            let result = changes
                .apply(
                    &root,
                    self.declarations.revalidation,
                    &self.schemas,
                    &mut HashMap::new(),
                )
                .map_err(|code| {
                    Error::new(
                        &self.source,
                        t.modify.offset,
                        code,
                        "cannot apply transform updates",
                    )
                })?;
            bind_copy(&mut ctx, name, result);
        }
        Ok(ctx)
    }
}

fn build(_: BuildError) -> ErrorCode {
    XUDY0021
}

fn finish<'a>(b: DocumentBuilder, pre: usize, source: &Node<'_>) -> Result<Node<'a>, ErrorCode> {
    Ok(Node::generated(b.finish().map_err(build)?, pre).with_base(source.base().map(Arc::from)))
}

pub(in crate::query) fn copy_root<'a>(
    source: &Node<'_>,
    mode: CopyNamespaces,
) -> Result<Node<'a>, ErrorCode> {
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
                .attribute(
                    doc.name(p).ok_or(Unsupported)?,
                    doc.value(p).unwrap_or_default(),
                )
                .map_err(build)?;
            b.end_element().map_err(build)?;
            pre
        }
        Value(ValueKind::Namespace(_)) => b
            .namespace_node(
                doc.name(p).map_or("", |q| q.local),
                doc.value(p).unwrap_or_default(),
            )
            .map_err(build)?,
        Value(Text) => b.text(&source.string_value()).map_err(build)?,
        _ => {
            copy_subtree(&mut b, doc, p, mode).map_err(build)?;
            1
        }
    };
    finish(b, pre, source)
}

/// Compile against original identities, then emit the net effect once in
/// document order. Lists at a common insertion position retain query order.
#[derive(Default)]
struct Effects<'b, 'a> {
    name: Option<Name<'b>>,
    value: Option<&'b str>,
    attributes: Vec<(&'b Node<'a>, bool)>,
    inherit_rename: bool,
    namespaces: Vec<(String, String)>,
    restrict_children: bool,
    inserts: Vec<(Placement, &'b [Node<'a>], CopyNamespaces)>,
    replacement: Option<(&'b [Node<'a>], CopyNamespaces)>,
    delete: bool,
}

#[derive(Default)]
struct Changes<'b, 'a> {
    invalidated: HashSet<crate::NodeRef>,
    marked: HashSet<crate::NodeRef>,
    put_targets: HashSet<crate::NodeRef>,
    by_target: HashMap<crate::NodeRef, Effects<'b, 'a>>,
    empty: Effects<'b, 'a>,
}

type Retained = Vec<(usize, u64)>;

pub(in crate::query) fn apply_batch<'a>(
    sink: &Sink<'a>,
    document_count: usize,
) -> Result<update::UpdateResult<'a>, update::UpdateError> {
    let fail = |code| Error::new("", 0, code, "invalid pending update result");
    let changes = Changes::compile(sink).map_err(fail)?;
    let documents = apply_documents(sink, &changes, document_count)?;
    let mut put_positions = HashMap::new();
    let constructed = sink.roots[document_count..]
        .iter()
        .map(|root| changes.apply(root, sink.revalidation, &sink.schemas, &mut put_positions))
        .collect::<Result<Vec<_>, _>>()
        .map_err(fail)?;
    let mut puts = Vec::with_capacity(sink.puts.len());
    for put in &sink.puts {
        let n = &put.node;
        let node = if let Some(i) = sink
            .roots
            .iter()
            .position(|r| std::ptr::eq(r.document(), n.document()))
        {
            if let Some(doc) = documents.get(i).and_then(Option::as_ref)
                && let Some(pre) = doc.resolve(reference(n))
                && let Some(node) = Node::stored(doc, pre)
            {
                node
            } else if i >= document_count && n.pre() == n.root_pre() {
                constructed[i - document_count].clone()
            } else if i >= document_count
                && let Some(&pre) = put_positions.get(&reference(n))
            {
                constructed[i - document_count].at(pre)
            } else if i >= document_count || documents[i].is_some() {
                // A detached element has no stable
                // position in the rebuilt tree. Emit its own updated subtree.
                let mut b = DocumentBuilder::fragment();
                changes
                    .emit(
                        &n.detached_root(),
                        &mut b,
                        &mut Content::default(),
                        &mut vec![],
                    )
                    .map_err(fail)?;
                finish(b, usize::from(n.kind() != Root), n).map_err(fail)?
            } else {
                n.clone()
            }
        } else {
            n.clone()
        };
        let options = put.options.clone().map(|node| vec![Item::Node(node)]);
        let bytes = functions::serialize_put(&[Item::Node(node)], options.as_ref())
            .map_err(|(code, msg)| Error::new("", 0, code, msg))?;
        puts.push(update::PutOutput {
            uri: put.uri.clone(),
            bytes,
        });
    }
    Ok(update::UpdateResult {
        documents,
        constructed,
        puts,
    })
}

pub(in crate::query) fn apply_updates<'a>(
    sink: &Sink<'a>,
    base: &'a Document,
) -> Result<Document, update::UpdateError> {
    let fail = |code| Error::new("", 0, code, "invalid pending update result");
    let changes = Changes::compile(sink).map_err(fail)?;
    rebuild_document(sink, &changes, &sink.roots[0], base)
}

// Compile the complete list before rebuilding any tree. Cross-document
// insertions still read from the original snapshots held by the sink.
fn apply_documents(
    sink: &Sink<'_>,
    changes: &Changes<'_, '_>,
    document_count: usize,
) -> Result<Vec<Option<Document>>, update::UpdateError> {
    let touched: HashSet<_> = sink
        .entries
        .iter()
        .map(|entry| entry.target.database_uuid)
        .collect();
    sink.roots[..document_count]
        .iter()
        .map(|root| {
            let base = root.document();
            touched
                .contains(&base.metadata().database_uuid)
                .then(|| rebuild_document(sink, changes, root, base))
                .transpose()
        })
        .collect()
}

fn rebuild_document(
    sink: &Sink<'_>,
    changes: &Changes<'_, '_>,
    root: &Node<'_>,
    base: &Document,
) -> Result<Document, update::UpdateError> {
    let fail = |code| Error::new("", 0, code, "invalid pending update result");
    let mut b = DocumentBuilder::default();
    let mut retained = vec![];
    let mut content = Content::default();
    changes
        .emit(root, &mut b, &mut content, &mut retained)
        .map_err(fail)?;
    let mut doc = crate::storage::batch::finish_updates(b, base.metadata(), retained).map_err(
        |err| -> update::UpdateError {
            match err {
                crate::EditError::InvalidXml | crate::EditError::Build(_) => fail(XUDY0021).into(),
                other => other.into(),
            }
        },
    )?;
    if sink.revalidation == update::Revalidation::Skip || !changes.marked.contains(&reference(root))
    {
        if !content.annotations.types.is_empty() {
            doc.annotations = Some(content.annotations.into());
        }
    } else {
        let validate = |d: &Document| {
            sink.schemas
                .validate_as(
                    d,
                    None,
                    sink.revalidation == update::Revalidation::Lax,
                    true,
                )
                .map(|a| a.validated.unwrap_or_default())
                .map_err(|e| Error::new("", 0, XQDY0027, &e.to_string()))
        };
        let mut types = validate(&doc)?;
        if !types.defaults.is_empty() || !types.unavailable.is_empty() {
            // Materialize defaults without advancing the generation twice or reusing IDs.
            let mut b = DocumentBuilder::default();
            let mut ids = vec![];
            copy_with_defaults(
                &mut b,
                &doc,
                0,
                CopyNamespaces::default(),
                Some(&types),
                Some(&mut ids),
            )
            .map_err(|_| fail(XQDY0027))?;
            let mut meta = base.metadata();
            meta.next_id = doc.metadata().next_id;
            doc = crate::storage::batch::finish_updates(b, meta, ids)?;
            types = validate(&doc)?;
        }
        doc.annotations = Some(types);
    }
    Ok(doc)
}

impl<'b, 'a> Changes<'b, 'a> {
    fn compile(sink: &'b Sink<'a>) -> Result<Self, ErrorCode> {
        let mut changes = Self::default();
        changes.put_targets.extend(
            sink.puts
                .iter()
                .filter(|p| p.node.is_constructed() && p.node.pre() != p.node.root_pre())
                .map(|p| reference(&p.node)),
        );
        let mut affected = std::collections::BTreeMap::new();
        for (entry, &mode) in sink.entries.iter().zip(&sink.modes) {
            let (root, p) = sink.resolve(entry.target).ok_or(XUDY0021)?;
            let target = root.at(p);
            let parent = || {
                target
                    .document()
                    .table()
                    .parent(p)
                    .filter(|_| p != target.root_pre())
                    .map(|i| root.at(i))
            };
            // Only value-bearing edits remove types along the ancestor chain.
            let significant =
                |n: &Node<'_>| !matches!(n.kind(), Value(Comment | ProcessingInstruction(_)));
            let mut affected_node = match &entry.action {
                Action::Insert(_, nodes) if !nodes.iter().any(significant) => None,
                Action::Insert(Placement::Before | Placement::After, _) => parent(),
                Action::Insert(..) => Some(target.clone()),
                Action::ReplaceNode(nodes) if nodes.iter().any(significant) => parent(),
                _ if !significant(&target) => None,
                Action::Delete | Action::ReplaceNode(_) => parent(),
                _ => Some(target.clone()),
            };
            // Mark the entire tree for revalidation independently of how far
            // upd:removeType propagates. An untyped element ends propagation.
            if affected_node.is_some() {
                changes.marked.insert(reference(root));
            }
            while let Some(n) = affected_node {
                if matches!(n.kind(), Element(_)) && n.matches_annotation(n.pre(), "untyped", false)
                {
                    break;
                }
                if !changes.invalidated.insert(reference(&n)) || n.pre() == root.root_pre() {
                    break;
                }
                affected_node = n.document().table().parent(n.pre()).map(|i| root.at(i));
            }
            let effects = changes.by_target.entry(entry.target).or_default();
            match &entry.action {
                Action::Rename(n) => {
                    effects.name = Some(*n);
                    effects.inherit_rename = mode.inherit;
                }
                Action::RenameComputed { prefix, name } => {
                    effects.inherit_rename = mode.inherit;
                    effects.name = Some(Name {
                        prefix,
                        uri: &name.uri,
                        local: &name.local,
                    })
                }
                Action::ReplaceValue(s) => effects.value = Some(s),
                Action::Delete => effects.delete = true,
                Action::ReplaceNode(nodes) => effects.replacement = Some((nodes, mode)),
                Action::Insert(pos, nodes) => {
                    let split = nodes.partition_point(|n| matches!(n.kind(), Value(Attribute(_))));
                    if split < nodes.len() {
                        effects.inserts.push((*pos, &nodes[split..], mode));
                    }
                    if split > 0 {
                        let owner = if matches!(pos, Placement::Before | Placement::After) {
                            parent().ok_or(XUDY0029)?
                        } else {
                            target.clone()
                        };
                        let key = reference(&owner);
                        changes
                            .by_target
                            .entry(key)
                            .or_default()
                            .attributes
                            .extend(nodes[..split].iter().map(|node| (node, mode.inherit)));
                        affected.insert(owner.order_key(), owner);
                    }
                    continue;
                }
            }
            if let Some(name) = effects.name
                && (!crate::import::ncname(name.local)
                    || !crate::storage::valid_declaration(name.prefix, name.uri)
                    || matches!(target.kind(), Value(ProcessingInstruction(_)))
                        && (!name.uri.is_empty() || name.local.eq_ignore_ascii_case("xml"))
                    || matches!(target.kind(), Value(Attribute(_)))
                        && name.uri.is_empty()
                        && name.local == "xmlns")
            {
                return Err(XUDY0021);
            }
            if let Some(s) = effects.value {
                if crate::import::valid_chars(s).is_err() {
                    return Err(XUDY0021);
                }
                match target.kind() {
                    Value(Comment) if s.contains("--") || s.ends_with('-') => return Err(XQDY0072),
                    Value(ProcessingInstruction(_)) if s.contains("?>") => return Err(XQDY0026),
                    _ => (),
                }
            }
            let owner = match target.kind() {
                Value(Attribute(_)) => parent(),
                Element(_) if effects.name.is_some() => Some(target),
                _ => None,
            };
            if let Some(owner) = owner {
                affected.insert(owner.order_key(), owner);
            }
        }
        // Detached subtrees must also satisfy final attribute constraints.
        for owner in affected.values() {
            changes.validate_element(owner)?;
        }
        Ok(changes)
    }

    fn at(&self, n: &Node<'_>) -> &Effects<'b, 'a> {
        self.by_target.get(&reference(n)).unwrap_or(&self.empty)
    }

    fn validate_element(&mut self, n: &Node<'a>) -> Result<(), ErrorCode> {
        let d = n.document();
        let p = n.pre();
        let existing = functions::nodes::bindings(d, p);
        let mut added = HashMap::new();
        let mut names = HashSet::new();
        let mut binding =
            |name: Name<'_>, attribute: bool, inherit: bool| -> Result<(), ErrorCode> {
                if attribute && name.prefix.is_empty() {
                    return Ok(());
                }
                if existing
                    .get(name.prefix)
                    .is_some_and(|uri| *uri != name.uri)
                {
                    return Err(XUDY0023);
                }
                if !existing.contains_key(name.prefix) && !name.uri.is_empty() {
                    let (uri, propagate) = added
                        .entry(name.prefix.to_owned())
                        .or_insert_with(|| (name.uri.to_owned(), false));
                    if uri != name.uri {
                        return Err(XUDY0024);
                    }
                    *propagate |= inherit;
                }
                Ok(())
            };
        let effects = self.at(n);
        if let Some(name) = effects.name {
            binding(name, false, effects.inherit_rename)?;
        }
        let mut attr = |name: Name<'_>| -> Result<(), ErrorCode> {
            if !names.insert((name.uri.to_owned(), name.local.to_owned())) {
                return Err(XUDY0021);
            }
            Ok(())
        };
        for i in d.table().attributes(p).into_iter().flatten() {
            let a = self.at(&n.at(i));
            if let Some(name) = a.name {
                binding(name, true, a.inherit_rename)?;
            }
            if let Some((nodes, mode)) = a.replacement {
                for node in nodes {
                    let name = node.document().name(node.pre()).ok_or(Unsupported)?;
                    binding(name, true, mode.inherit)?;
                    attr(name)?;
                }
            } else if !a.delete {
                attr(a.name.or_else(|| d.name(i)).ok_or(Unsupported)?)?;
            }
        }
        for &(node, inherit) in &effects.attributes {
            let name = node.document().name(node.pre()).ok_or(Unsupported)?;
            binding(name, true, inherit)?;
            attr(name)?;
        }
        // Literal children inherit declarations, not bindings inferred from
        // names. Promote only the bindings introduced by inheriting updates.
        if !added.is_empty() {
            let effects = self.by_target.entry(reference(n)).or_default();
            for (prefix, (uri, inherit)) in added {
                if inherit {
                    effects.namespaces.push((prefix, uri));
                } else {
                    effects.restrict_children = true;
                }
            }
        }
        Ok(())
    }

    fn apply(
        &self,
        root: &Node<'a>,
        policy: update::Revalidation,
        schemas: &crate::schema::SchemaRegistry,
        put_positions: &mut HashMap<crate::NodeRef, usize>,
    ) -> Result<Node<'a>, ErrorCode> {
        if !self
            .by_target
            .keys()
            .any(|r| r.database_uuid == root.document().metadata().database_uuid)
        {
            return Ok(root.clone());
        }
        let mut b = DocumentBuilder::fragment();
        let attr = matches!(root.kind(), Value(Attribute(_)));
        if attr {
            b.start_element(Name::unqualified("owner")).map_err(build)?;
        }
        let mut content = Content::default();
        let mut retained = vec![];
        self.emit(root, &mut b, &mut content, &mut retained)?;
        if attr {
            b.end_element().map_err(build)?;
        }
        let node = content.annotations.attach(finish(b, root.pre(), root)?);
        let result = if policy != update::Revalidation::Skip
            && self.marked.contains(&reference(root))
            && matches!(node.kind(), Root | Element(_))
        {
            let mode = if policy == update::Revalidation::Strict {
                validation::Mode::Strict
            } else {
                validation::Mode::Lax
            };
            mode.evaluate(schemas, &[Item::Node(node.clone())])
                .map_err(|_| XQDY0027)?
        } else {
            node.clone()
        };
        if !retained.is_empty() {
            // Validation may add attributes and text or remove whitespace.
            // Element order is invariant, even when PRE positions change.
            fn elements<'n>(n: &'n Node<'_>) -> impl Iterator<Item = usize> + 'n {
                n.document()
                    .table()
                    .records()
                    .iter()
                    .enumerate()
                    .filter_map(|(pre, r)| matches!(r.kind(), Element(_)).then_some(pre))
            }
            let mut positions = elements(&node).zip(elements(&result));
            for (before, id) in retained {
                let (_, after) = positions.find(|&(pre, _)| pre == before).ok_or(XUDY0021)?;
                let mut key = reference(root);
                key.node_id = id;
                put_positions.insert(key, after);
            }
        }
        Ok(result)
    }

    fn emit(
        &self,
        n: &Node<'a>,
        b: &mut DocumentBuilder,
        parent: &mut Content,
        retained: &mut Retained,
    ) -> Result<(), ErrorCode> {
        let e = self.at(n);
        // Replacement detaches the original node. A subsequent delete
        // targets that detached node, never the replacement sequence.
        if n.pre() != n.root_pre()
            && let Some((nodes, mode)) = e.replacement
        {
            for node in nodes {
                append(parent, b, node, mode)?;
            }
            return Ok(());
        }
        let doc = n.document();
        let p = n.pre();
        if p != n.root_pre() && e.delete {
            return Ok(());
        }
        let name = e.name.or_else(|| doc.name(p));
        let text = || e.value.or_else(|| doc.value(p)).unwrap_or_default();
        if !matches!(n.kind(), Value(Text | Attribute(_))) {
            parent.flush(b).map_err(build)?;
            parent.has_child = true;
        }
        // Text is buffered until the next non-text child. Only the first
        // nonempty contributor to the run owns the resulting record.
        if (n.reference().is_some() || self.put_targets.contains(&reference(n)))
            && p != 0
            && (n.kind() != Value(Text) || (parent.text.is_empty() && !text().is_empty()))
        {
            retained.push((b.next_pre(), doc.table().records()[p].id()));
        }
        if let Some(types) = &n.types
            && types.types.contains_key(&p)
        {
            if !self.invalidated.contains(&reference(n)) {
                parent.annotations.copy_range(types, p, b.next_pre(), 1);
            } else if matches!(n.kind(), Element(_)) {
                parent.annotations.constructed_element(b.next_pre(), false);
            }
        }
        match n.kind() {
            Value(Attribute(_)) => attribute(parent, b, name.ok_or(Unsupported)?, text())?,
            Value(Text) if p == n.root_pre() => {
                b.text(text()).map_err(build)?;
            }
            Value(Text) => parent.text.push_str(text()),
            Value(Comment) => {
                b.comment(text()).map_err(build)?;
            }
            Value(ProcessingInstruction(_)) => {
                b.processing_instruction(name.ok_or(Unsupported)?.local, text())
                    .map_err(build)?;
            }
            Value(ValueKind::Namespace(_)) => {
                b.namespace_node(name.map_or("", |q| q.local), text())
                    .map_err(build)?;
            }
            Root | Element(_) => {
                let mut content = Content {
                    annotations: std::mem::take(&mut parent.annotations),
                    ..Default::default()
                };
                if let Some(name) = name {
                    let owner = b.start_element(name).map_err(build)?;
                    content.owner = owner;
                    content.prefixes.insert(name.prefix.into(), name.uri.into());
                    if !doc.inherits_namespaces(p) {
                        b.isolate_namespaces(owner);
                    }
                    if doc.inherits_declarations_only(p)
                        || (p != n.root_pre()
                            && doc
                                .table()
                                .parent(p)
                                .is_some_and(|parent| self.at(&n.at(parent)).restrict_children))
                    {
                        b.inherit_declarations_only(owner);
                    }
                    for (prefix, uri) in doc.declarations(p) {
                        if prefix == name.prefix && uri != name.uri {
                            if prefix.is_empty() && uri.is_empty() {
                                continue;
                            }
                            return Err(XUDY0023);
                        }
                        b.declare(owner, prefix, uri).map_err(build)?;
                        content.prefixes.insert(prefix.into(), uri.into());
                    }
                    for (prefix, uri) in &e.namespaces {
                        b.declare(owner, prefix, uri).map_err(build)?;
                        content.prefixes.insert(prefix.clone(), uri.clone());
                    }
                    for i in doc.table().attributes(p).into_iter().flatten() {
                        self.emit(&n.at(i), b, &mut content, retained)?;
                    }
                    for (attr, _) in &e.attributes {
                        append(&mut content, b, attr, CopyNamespaces::default())?;
                    }
                }
                // Replacing element content supersedes every child update,
                // including insertions, but preserves the updated attributes.
                if let Some(s) = e.value {
                    content.text.push_str(s);
                } else {
                    use Placement::{After, Before, First, Into, Last};
                    e.insert(First, &mut content, b)?;
                    for i in std::iter::successors(doc.table().first_child(p), |&i| {
                        doc.table().next_sibling(i)
                    }) {
                        let child = n.at(i);
                        let edits = self.at(&child);
                        edits.insert(Before, &mut content, b)?;
                        stacker::maybe_grow(
                            crate::query::STACK_RED_ZONE,
                            crate::query::STACK_GROW_SIZE,
                            || self.emit(&child, b, &mut content, retained),
                        )?;
                        edits.insert(After, &mut content, b)?;
                    }
                    e.insert(Into, &mut content, b)?;
                    e.insert(Last, &mut content, b)?;
                }
                content.flush(b).map_err(build)?;
                parent.annotations = content.annotations;
                if name.is_some() {
                    b.end_element().map_err(build)?;
                }
            }
        }
        Ok(())
    }
}

fn reference(n: &Node<'_>) -> crate::NodeRef {
    n.document()
        .node_ref(n.pre())
        .unwrap_or(crate::NodeRef {
            database_uuid: n.document().metadata().database_uuid,
            node_id: 0,
        })
}

impl Effects<'_, '_> {
    fn insert(
        &self,
        position: Placement,
        content: &mut Content,
        b: &mut DocumentBuilder,
    ) -> Result<(), ErrorCode> {
        for &(pos, nodes, mode) in &self.inserts {
            if pos == position {
                for node in nodes {
                    append(content, b, node, mode)?;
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
    content
        .attribute(b, name, value)
        .map_err(|e| if e == XQDY0025 { XUDY0021 } else { e })?;
    Ok(())
}
// upd:setToUntyped propagates from an untyped element to newly attached nodes.
fn preserve_inserted_types(content: &Content) -> bool {
    content.owner == 0 || content.annotations.types.contains_key(&content.owner)
}
fn append(
    content: &mut Content,
    b: &mut DocumentBuilder,
    node: &Node<'_>,
    mode: CopyNamespaces,
) -> Result<(), ErrorCode> {
    content
        .copy_node(b, node, mode, preserve_inserted_types(content))
        .map_err(|e| {
            if matches!(e, Unsupported | XQDY0025) {
                XUDY0021
            } else {
                e
            }
        })
}
