//! Construct transient XDM nodes directly in the node table. Never interpret
//! the string value of an enclosed expression as XML markup.
use super::{Arc, CopyNamespaces, Document, DynamicContext, Error, ErrorCode, Expr, HashMap, Locals, Query, STACK_GROW_SIZE, STACK_RED_ZONE, functions, parser, types};
use super::ErrorCode::{Unsupported, XPTY0004, XQDY0025, XQDY0026, XQDY0041, XQDY0044, XQDY0064, XQDY0072, XQDY0074, XQDY0096, XQDY0101, XQDY0102, XQTY0024, XQTY0086, XQTY0105};
use crate::query::{Atomic, Item, Node, QName, Sequence};
mod transform;
use crate::schema::Validated;
use crate::{BuildError, DocumentBuilder, Name, NodeKind, ValueKind};
use parser::direct::{Constructor, Part, declaration, resolve};
use std::collections::HashSet;

impl Validated {
    // Construction copies a complete subtree in preorder, without inserting defaults.
    pub(crate) fn copy_range(&mut self, from: &Self, root: usize, dest: usize, count: usize) {
        for i in 0..count {
            let src = root + i;
            let target = dest + i;
            if let Some(ids) = from.stripped_ids.get(&src) {
                self.stripped_ids.insert(target, ids.clone());
            }
            if let Some(names) = from.types.get(&src) {
                self.types.insert(target, names.clone());
            }
            if let Some(values) = from.values.get(&src) {
                self.values.insert(target, values.clone());
            }
            if from.unavailable.contains(&src) {
                self.unavailable.insert(target);
            }
            if from.empty_content.contains(&src) {
                self.empty_content.insert(target);
            }
            if from.nil.contains(&src) {
                self.nil.insert(target);
            }
        }
    }
    pub(crate) fn constructed_element(&mut self, pre: usize, strip: bool) {
        if !strip {
            static ANY: std::sync::OnceLock<Arc<[String]>> = std::sync::OnceLock::new();
            self.types.insert(
                pre,
                ANY.get_or_init(|| vec!["anyType".into()].into()).clone(),
            );
        }
    }
    fn attach<'a>(self, node: Node<'a>) -> Node<'a> {
        if self.types.is_empty() && self.stripped_ids.is_empty() {
            node
        } else {
            node.with_types(self.into())
        }
    }
}
pub(super) use transform::{apply_batch, apply_updates, copy_root};

impl Query {
    pub(super) fn construct<'a>(
        &self,
        part: &Constructor,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Result<Sequence<'a>, Error> {
        let mut builder = DocumentBuilder::fragment();
        let mut annotations = Validated::default();
        stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
            self.emit(part, &ctx.capture(locals), &mut builder, &mut annotations)
        })?;
        let doc = builder.finish().map_err(|_| {
            Error::new(
                &self.source,
                0,
                Unsupported,
                "cannot finish constructed tree",
            )
        })?;
        Ok(vec![Item::Node(annotations.attach(
            Node::generated(doc, 1).with_base(ctx.base_uri.clone()),
        ))])
    }

    fn insert_content(
        &self,
        expr: &Expr,
        ctx: &DynamicContext<'_>,
        b: &mut DocumentBuilder,
        content: &mut Content,
        document: bool,
    ) -> Result<(), Error> {
        let mut atomic = false;
        for item in self.stream(expr, ctx, &mut vec![])?.expanded() {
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
                    if document
                        && matches!(
                            n.kind(),
                            NodeKind::Value(ValueKind::Attribute(_) | ValueKind::Namespace(_))
                        )
                    {
                        return Err(Error::new(
                            &self.source,
                            expr.offset,
                            XPTY0004,
                            "attribute or namespace in document content",
                        ));
                    }
                    content
                        .copy_node(b, &n, self.copy_namespaces, !self.declarations.strip_types)
                        .map_err(|code| {
                            Error::new(
                                &self.source,
                                expr.offset,
                                code,
                                "cannot insert node into constructor",
                            )
                        })?;
                }
                Item::Function(_) => {
                    return Err(Error::new(
                        &self.source,
                        expr.offset,
                        XQTY0105,
                        "function in constructor content",
                    ));
                }
            }
        }
        Ok(())
    }

    // Keep an empty sequence distinct from a single empty string for text {}.
    pub(super) fn simple_content(
        &self,
        expr: &Expr,
        ctx: &DynamicContext<'_>,
    ) -> Result<Option<String>, Error> {
        let mut text = None;
        for item in self.stream(expr, ctx, &mut vec![])?.atomizing() {
            let value = item?.atomize().map_err(|code| {
                Error::new(
                    &self.source,
                    expr.offset,
                    code,
                    "cannot atomize constructor content",
                )
            })?;
            if let Some(s) = &mut text {
                String::push(s, ' ');
            }
            text.get_or_insert_with(String::new)
                .push_str(&value.string_value());
        }
        Ok(text)
    }

    fn emit(
        &self,
        part: &Constructor,
        ctx: &DynamicContext<'_>,
        b: &mut DocumentBuilder,
        annotations: &mut Validated,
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
                _ => {
                    return Err(Error::new(
                        &self.source,
                        0,
                        Unsupported,
                        "cannot construct XML node",
                    ));
                }
            };
            return result.map(|_| ()).map_err(|_| {
                Error::new(&self.source, 0, Unsupported, "cannot construct XML node")
            });
        };
        let fail = |code, msg| Error::new(&self.source, *offset, code, msg);
        let build = |_: BuildError| fail(Unsupported, "constructed tree exceeds storage limits");
        let mut q = self.clone();
        q.namespaces = namespaces.clone();
        let element = resolve(name, false, namespaces)
            .ok_or_else(|| fail(Unsupported, "invalid element name"))?;
        let pre = b.start_element(element).map_err(build)?;
        annotations.constructed_element(pre, self.declarations.strip_types);
        if pre != 1 {
            b.inherit_declarations_only(pre);
        }
        let mut content = Content {
            annotations: std::mem::take(annotations),
            owner: pre,
            ..Default::default()
        };
        content
            .prefixes
            .insert(element.prefix.into(), element.uri.into());
        for (name, value) in attrs {
            let mut text = String::new();
            for p in value {
                match p {
                    Part::Text(s) => text.push_str(s),
                    Part::Hole(expr) => {
                        if let Some(value) = q.simple_content(expr, ctx)? {
                            text.push_str(&value);
                        }
                    }
                    _ => return Err(fail(Unsupported, "unexpected attribute part")),
                }
            }
            if let Some(prefix) = declaration(name) {
                b.declare(pre, prefix, &text).map_err(build)?;
                content.declared.insert(prefix.into());
                content.prefixes.insert(prefix.into(), text);
            } else {
                let attr = resolve(name, true, namespaces)
                    .ok_or_else(|| fail(Unsupported, "invalid attribute name"))?;
                content
                    .attribute(b, attr, &text)
                    .map_err(|code| fail(code, "invalid constructed attribute"))?;
            }
        }
        for part in children {
            match part {
                Part::Text(s) => content.text.push_str(s),
                Part::Hole(expr) => {
                    q.insert_content(expr, ctx, b, &mut content, false)?;
                }
                _ => {
                    content.flush(b).map_err(build)?;
                    content.has_child = true;
                    stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                        q.emit(part, ctx, b, &mut content.annotations)
                    })?;
                }
            }
        }
        content.flush(b).map_err(build)?;
        *annotations = content.annotations;
        b.end_element().map_err(build)
    }
}

#[derive(Default)]
struct Content {
    annotations: Validated,
    owner: usize,
    declared: HashSet<String>,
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

    fn namespace(
        &mut self,
        b: &mut DocumentBuilder,
        prefix: &str,
        uri: &str,
    ) -> Result<(), ErrorCode> {
        if self.has_child || !self.text.is_empty() {
            return Err(XQTY0024);
        }
        if self.declared.contains(prefix) {
            return if self.prefixes[prefix] == uri {
                Ok(())
            } else {
                Err(XQDY0102)
            };
        }
        if let Some(old) = self.prefixes.get(prefix)
            && old != uri
        {
            // Explicit namespace nodes win over inferred QName prefixes. An
            // unqualified element cannot acquire a prefix for the empty URI.
            if old.is_empty() {
                return Err(XQDY0102);
            }
            let mut idx = 1usize;
            let fresh = loop {
                let candidate = format!("ns{idx}");
                if !self.prefixes.contains_key(&candidate) {
                    break candidate;
                }
                idx += 1;
            };
            let last = if prefix.is_empty() {
                self.owner
            } else {
                self.owner + self.attributes.len()
            };
            for pre in self.owner..=last {
                b.replace_prefix(pre, prefix, &fresh);
            }
            self.prefixes.insert(fresh, old.clone());
        }
        b.declare(self.owner, prefix, uri).map_err(|_| XQDY0101)?;
        self.prefixes.insert(prefix.into(), uri.into());
        self.declared.insert(prefix.into());
        Ok(())
    }

    fn attribute(
        &mut self,
        b: &mut DocumentBuilder,
        name: Name<'_>,
        value: &str,
    ) -> Result<usize, ErrorCode> {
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
        b.attribute(
            Name {
                prefix: &prefix,
                ..name
            },
            value,
        )
        .map_err(|_| Unsupported)
    }

    fn copy(
        &mut self,
        b: &mut DocumentBuilder,
        n: &Node<'_>,
        mode: CopyNamespaces,
    ) -> Result<(), ErrorCode> {
        self.copy_node(b, n, mode, false)
    }
    fn copy_node(
        &mut self,
        b: &mut DocumentBuilder,
        n: &Node<'_>,
        mode: CopyNamespaces,
        preserve: bool,
    ) -> Result<(), ErrorCode> {
        let d = n.document();
        let p = n.pre();
        let build = |_: BuildError| Unsupported;
        if preserve
            && let Some(t) = &n.types
            && (matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_))) || !mode.preserve)
            && (p..p + d.table().records()[p].subtree_size() as usize).any(|i| {
                t.values
                    .get(&i)
                    .is_some_and(|vs| vs.iter().any(|v| matches!(v.primitive(), Atomic::QName(_))))
            })
        {
            return Err(XQTY0086);
        }
        match n.kind() {
            NodeKind::Document => {
                for child in
                    std::iter::successors(d.table().first_child(p), |&i| d.table().next_sibling(i))
                {
                    // Adjacent stored text records together form one XDM text node.
                    if d.table().records()[child].kind() == NodeKind::Value(ValueKind::Text) {
                        self.text.push_str(d.value(child).unwrap_or_default());
                    } else {
                        self.copy_node(b, &n.at(child), mode, preserve)?;
                    }
                }
            }
            NodeKind::Value(ValueKind::Namespace(_)) => {
                self.namespace(
                    b,
                    d.name(p).map_or("", |q| q.local),
                    d.value(p).unwrap_or_default(),
                )?;
            }
            NodeKind::Value(ValueKind::Attribute(_)) => {
                let dest = self.attribute(
                    b,
                    d.name(p).ok_or(Unsupported)?,
                    d.value(p).unwrap_or_default(),
                )?;
                if preserve && let Some(types) = &n.types {
                    self.annotations.copy_range(types, p, dest, 1);
                }
            }
            NodeKind::Value(ValueKind::Text) => self.text.push_str(&n.string_value()),
            _ => {
                self.flush(b).map_err(build)?;
                self.has_child = true;
                let dest = b.next_pre();
                copy_subtree(b, d, p, mode).map_err(build)?;
                if preserve && let Some(types) = &n.types {
                    self.annotations
                        .copy_range(types, p, dest, b.next_pre() - dest);
                }
            }
        }
        Ok(())
    }
}

// Stored input depth is independent of the query nesting limit. Copy its
// preorder interval iteratively. Names always retain their required bindings.
fn copy_subtree(
    b: &mut DocumentBuilder,
    d: &Document,
    root: usize,
    mode: CopyNamespaces,
) -> Result<(), BuildError> {
    copy_with_defaults(b, (d, root), mode, None, None)
}

pub(super) fn copy_with_defaults(
    b: &mut DocumentBuilder,
    (d, root): (&Document, usize),
    mode: CopyNamespaces,
    defaults: Option<&crate::schema::Validated>,
    retained: Option<&mut Vec<(usize, u64)>>,
) -> Result<(), BuildError> {
    copy_records(b, (d, root), mode, defaults, retained, &[])
}

impl<'a> Node<'a> {
    // Copy a source tree once. The sorted omissions are text leaves, so
    // each retained interval has a constant shift in preorder positions.
    pub(crate) fn without_text(&self, omitted: &[usize]) -> Result<Self, BuildError> {
        let root = self.root_pre();
        let doc = self.document();
        let mut builder = DocumentBuilder::fragment();
        let first = if root == 0 { 0 } else { builder.next_pre() };
        copy_records(
            &mut builder,
            (doc, root),
            CopyNamespaces::default(),
            None,
            None,
            omitted,
        )?;
        let mut result =
            Node::generated(builder.finish()?, first).with_base(self.base().map(Into::into));
        if let Some(types) = &self.types {
            let mut mapped = Validated::default();
            let end = root + doc.table().records()[root].subtree_size() as usize;
            let (mut start, mut dest) = (root, first);
            for stop in omitted.iter().copied().chain(std::iter::once(end)) {
                mapped.copy_range(types, start, dest, stop - start);
                dest += stop - start;
                start = stop + 1;
            }
            result = result.with_types(mapped.into());
        }
        Ok(result)
    }
}

fn copy_records(
    b: &mut DocumentBuilder,
    (d, root): (&Document, usize),
    mode: CopyNamespaces,
    defaults: Option<&crate::schema::Validated>,
    mut retained: Option<&mut Vec<(usize, u64)>>,
    mut omitted: &[usize],
) -> Result<(), BuildError> {
    let records = d.table().records();
    let mut ends = vec![];
    for (i, record) in records
        .iter()
        .enumerate()
        .skip(root)
        .take(records[root].subtree_size() as usize)
    {
        let dest = b.next_pre();
        match record.kind() {
            NodeKind::Element(_) => {
                let pre = b.start_element(d.name(i).ok_or(BuildError::InvalidName)?)?;
                // Preserve boundaries inside a previously copied subtree. At
                // its new root only the receiving query controls inheritance.
                let inherit = if i == root || !mode.preserve {
                    mode.inherit
                } else {
                    d.inherits_namespaces(i)
                };
                if !inherit {
                    b.isolate_namespaces(pre);
                }
                if i != root && (!mode.preserve || d.inherits_declarations_only(i)) {
                    b.inherit_declarations_only(pre);
                }
                if mode.preserve && i == root {
                    // Copy inherited and explicit declarations. Names on
                    // the root supply their own bindings without promoting
                    // those bindings to declarations on literal children.
                    let mut visible = functions::nodes::bindings(d, i);
                    for (prefix, uri) in d.namespace_scope_with_names(i, false) {
                        if prefix != "xml" && visible.remove(prefix) == Some(uri) {
                            b.declare(pre, prefix, uri)?;
                        }
                    }
                } else if mode.preserve {
                    for (prefix, uri) in d.declarations(i) {
                        b.declare(pre, prefix, uri)?;
                    }
                }
                if let Some(extra) = defaults.and_then(|types| types.defaults.get(&i)) {
                    let scope = functions::nodes::bindings(d, i);
                    let mut generated = 0;
                    for (q, text) in &extra.attributes {
                        let prefix = if q.uri.is_empty() {
                            String::new()
                        } else if let Some((&p, _)) =
                            scope.iter().find(|(p, u)| !p.is_empty() && **u == q.uri)
                        {
                            p.to_string()
                        } else {
                            let p = loop {
                                generated += 1;
                                let p = format!("xsd{generated}");
                                if !scope.contains_key(p.as_str()) {
                                    break p;
                                }
                            };
                            b.declare(pre, &p, &q.uri)?;
                            p
                        };
                        b.attribute(
                            Name {
                                uri: &q.uri,
                                local: &q.local,
                                prefix: &prefix,
                            },
                            text,
                        )?;
                    }
                }
                ends.push(i + record.subtree_size() as usize);
            }
            NodeKind::Value(kind) => {
                let text = d.value(i).unwrap_or_default();
                match kind {
                    ValueKind::Namespace(_) => return Err(BuildError::InvalidName),
                    ValueKind::Attribute(_) => {
                        b.attribute(d.name(i).ok_or(BuildError::InvalidName)?, text)?
                    }
                    ValueKind::Text if omitted.first() == Some(&i) => {
                        omitted = &omitted[1..];
                        b.next_pre()
                    }
                    ValueKind::Text
                        if defaults.is_some_and(|v| {
                            d.table()
                                .parent(i)
                                .is_some_and(|p| v.unavailable.contains(&p))
                        }) =>
                    {
                        b.next_pre()
                    }
                    ValueKind::Text => b.text(text)?,
                    ValueKind::Comment => b.comment(text)?,
                    ValueKind::ProcessingInstruction(_) => {
                        b.processing_instruction(d.name(i).ok_or(BuildError::InvalidName)?.local, text)?
                    }
                };
            }
            NodeKind::Document => (),
        }
        if let Some(ids) = retained.as_deref_mut()
            && b.next_pre() > dest
        {
            ids.push((dest, record.id()));
        }
        if let Some(types) = defaults {
            // Text follows all explicit and schema-supplied attributes.
            let owner = match record.kind() {
                NodeKind::Element(_) => Some(i),
                NodeKind::Value(ValueKind::Attribute(_)) => d.table().parent(i),
                _ => None,
            };
            if let Some(p) = owner
                && d.table().attributes(p).is_some_and(|r| r.end == i + 1)
                && let Some(text) = types.defaults.get(&p).and_then(|d| d.text.as_ref())
            {
                b.text(text)?;
            }
        }
        while ends.last() == Some(&(i + 1)) {
            ends.pop();
            b.end_element()?;
        }
    }
    Ok(())
}

impl Query {
    pub(super) fn constructor_name(
        &self,
        expr: &Expr,
        ctx: &DynamicContext<'_>,
        attr: bool,
        pi: bool,
    ) -> Result<(String, QName), Error> {
        let fail = |code, msg| Error::new(&self.source, expr.offset, code, msg);
        let mut items = self.stream(expr, ctx, &mut vec![])?.atomizing();
        let Some(item) = items.next().transpose()? else {
            return Err(fail(XPTY0004, "empty constructor name"));
        };
        if items.next().transpose()?.is_some() {
            return Err(fail(XPTY0004, "multiple constructor names"));
        }
        let a = item
            .atomize()
            .map_err(|code| fail(code, "cannot atomize name"))?;
        let lexical = a.string_value();
        let (mut prefix, q) = if let Atomic::QName(q) = a.primitive()
            && !pi
        {
            (
                lexical.split_once(':').map_or("", |p| p.0).to_owned(),
                q.clone(),
            )
        } else {
            if !types::subtype(a.type_name(), "string") && !matches!(a, Atomic::UntypedAtomic(_)) {
                return Err(fail(XPTY0004, "expected string or QName"));
            }
            let name = lexical.trim_matches([' ', '\t', '\n', '\r']);
            if pi {
                if !crate::import::ncname(name) {
                    return Err(fail(XQDY0041, "invalid processing instruction target"));
                }
                if name.eq_ignore_ascii_case("xml") {
                    return Err(fail(XQDY0064, "reserved processing instruction target"));
                }
                return Ok((
                    String::new(),
                    QName {
                        local: name.into(),
                        uri: String::new(),
                    },
                ));
            }
            if let Some((uri, local)) = name.strip_prefix("Q{").and_then(|s| s.split_once('}')) {
                if uri.contains('{') || !crate::import::ncname(local) {
                    return Err(fail(XQDY0074, "invalid URI-qualified name"));
                }
                (
                    String::new(),
                    QName {
                        uri: uri.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
                        local: local.into(),
                    },
                )
            } else {
                if let Some((p, _)) = name.split_once(':')
                    && !crate::import::ncname(p)
                {
                    return Err(fail(XQDY0074, "invalid QName prefix"));
                }
                let n = resolve(name, attr, &self.namespaces)
                    .ok_or_else(|| fail(XQDY0074, "unknown name prefix"))?;
                if !crate::import::ncname(n.local) {
                    return Err(fail(XQDY0074, "invalid local name"));
                }
                (
                    n.prefix.to_owned(),
                    QName {
                        uri: n.uri.into(),
                        local: n.local.into(),
                    },
                )
            }
        };
        if attr && prefix.is_empty() && q.uri == "http://www.w3.org/XML/1998/namespace" {
            prefix = "xml".into();
        }
        if !crate::storage::valid_declaration(&prefix, &q.uri)
            || (attr && q.uri.is_empty() && q.local == "xmlns")
        {
            return Err(fail(
                if attr { XQDY0044 } else { XQDY0096 },
                "reserved constructor name",
            ));
        }
        if attr && !q.uri.is_empty() && prefix.is_empty() {
            prefix = "ns1".into();
        }
        Ok((prefix, q))
    }

    pub(super) fn computed<'a>(
        &self,
        c: &parser::Computed,
        offset: usize,
        ctx: &DynamicContext<'a>,
    ) -> Result<Sequence<'a>, Error> {
        use parser::Computed::{Attribute, Comment, Document, Element, Namespace, Pi, Text};
        let fail = |code, msg| Error::new(&self.source, offset, code, msg);
        let build = |_: BuildError| fail(Unsupported, "cannot build computed node");
        let mut b = DocumentBuilder::fragment();
        let mut content = Content::default();
        let pre = match c {
            Element(expr, body, _) | Attribute(expr, body) => {
                let attr = matches!(c, Attribute(..));
                let (prefix, q) = self.constructor_name(expr, ctx, attr, false)?;
                let name = Name {
                    prefix: &prefix,
                    local: &q.local,
                    uri: &q.uri,
                };
                let root = if attr {
                    // The table stores attributes under elements. Expose only the attribute.
                    b.start_element(Name::unqualified("owner")).map_err(build)?;
                    let text = self.simple_content(body, ctx)?.unwrap_or_default();
                    content
                        .attribute(&mut b, name, &text)
                        .map_err(|code| fail(code, "invalid attribute"))?
                } else {
                    let pre = b.start_element(name).map_err(build)?;
                    content.owner = pre;
                    content
                        .annotations
                        .constructed_element(pre, self.declarations.strip_types);
                    content.prefixes.insert(prefix, q.uri);
                    self.insert_content(body, ctx, &mut b, &mut content, false)?;
                    content.flush(&mut b).map_err(build)?;
                    // Enclosing direct tags contribute bindings unless this
                    // element already uses or explicitly declares the prefix.
                    if let Element(_, _, bindings) = c {
                        for (prefix, uri) in bindings {
                            if !content.prefixes.contains_key(prefix) {
                                b.declare(pre, prefix, uri).map_err(build)?;
                            }
                        }
                    }
                    pre
                };
                b.end_element().map_err(build)?;
                root
            }
            Namespace(expr, body) => {
                let mut items = self.stream(expr, ctx, &mut vec![])?.atomizing();
                let prefix = if let Some(item) = items.next().transpose()? {
                    let a = item
                        .atomize()
                        .map_err(|code| fail(code, "cannot atomize namespace prefix"))?;
                    if items.next().transpose()?.is_some()
                        || !(types::subtype(a.type_name(), "string")
                            || matches!(a, Atomic::UntypedAtomic(_)))
                    {
                        return Err(fail(
                            XPTY0004,
                            "expected zero or one namespace prefix string",
                        ));
                    }
                    a.string_value()
                } else {
                    String::new()
                };
                if !prefix.is_empty() && !crate::import::ncname(&prefix) {
                    return Err(fail(XQDY0074, "invalid namespace prefix"));
                }
                let uri = self.simple_content(body, ctx)?.unwrap_or_default();
                if uri.is_empty() || !crate::storage::valid_declaration(&prefix, &uri) {
                    return Err(fail(XQDY0101, "invalid namespace binding"));
                }
                b.namespace_node(&prefix, &uri).map_err(build)?
            }
            Document(body) => {
                self.insert_content(body, ctx, &mut b, &mut content, true)?;
                content.flush(&mut b).map_err(build)?;
                0
            }
            Text(body) => {
                let Some(text) = self.simple_content(body, ctx)? else {
                    return Ok(vec![]);
                };
                b.text(&text).map_err(build)?
            }
            Comment(body) => {
                let text = self.simple_content(body, ctx)?.unwrap_or_default();
                if text.contains("--") || text.ends_with('-') {
                    return Err(fail(XQDY0072, "invalid comment content"));
                }
                b.comment(&text).map_err(build)?
            }
            Pi(expr, body) => {
                let (_, name) = self.constructor_name(expr, ctx, false, true)?;
                let text = self.simple_content(body, ctx)?.unwrap_or_default();
                if text.contains("?>") {
                    return Err(fail(XQDY0026, "invalid processing instruction content"));
                }
                b.processing_instruction(
                    &name.local,
                    text.trim_start_matches([' ', '\t', '\n', '\r']),
                )
                .map_err(build)?
            }
        };
        Ok(vec![Item::Node(content.annotations.attach(
            Node::generated(b.finish().map_err(build)?, pre).with_base(ctx.base_uri.clone()),
        ))])
    }
}
