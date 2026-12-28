//! Validate edits and prepare an immutable candidate before publication.
use super::{Document, DocumentBuilder, snapshot::Identity};
use crate::{
    BuildError, Name, NodeKind, NodeRef, SnapshotMetadata, ValueKind,
    import::{MAX_DEPTH, ncname, valid_chars},
};
use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
};

/// Why an edit batch could not be applied to its base document.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("empty edit batch")]
    Empty,
    #[error("stale base metadata")]
    Stale,
    #[error("missing or foreign node reference")]
    Missing,
    #[error("overlapping or conflicting edits")]
    Conflict,
    #[error("invalid target or sibling anchor")]
    InvalidTarget,
    #[error("edit would produce invalid XML")]
    InvalidXml,
    #[error("maximum XML depth exceeded")]
    Depth,
    #[error("generation or node ID exhausted")]
    Exhausted,
    #[error("cannot build edited document: {0:?}")]
    Build(BuildError),
}

impl From<BuildError> for Error {
    fn from(e: BuildError) -> Self {
        Self::Build(e)
    }
}

type Result<T> = std::result::Result<T, Error>;

/// A fresh subtree may come from another document or a copy of the base.
#[derive(Clone, Copy)]
pub enum New<'a> {
    Subtree(&'a Document, NodeRef),
    Attribute(Name<'a>, &'a str),
    Text(&'a str),
    Comment(&'a str),
    Instruction(&'a str, &'a str),
}

/// All targets and optional sibling anchors refer to the unmodified base.
#[derive(Clone, Copy)]
/// Insert and move append when `before` is absent. Replacement allocates
/// fresh IDs. Rename, value changes and moves preserve surviving IDs.
pub enum Edit<'a> {
    Rename(NodeRef, Name<'a>),
    Value(NodeRef, &'a str),
    Delete(NodeRef),
    Replace(NodeRef, New<'a>),
    Insert {
        parent: NodeRef,
        before: Option<NodeRef>,
        node: New<'a>,
    },
    Move {
        target: NodeRef,
        parent: NodeRef,
        before: Option<NodeRef>,
    },
}

#[derive(Clone, Copy)]
enum Item<'a> {
    Element(Name<'a>),
    Attribute(Name<'a>, &'a str),
    Text(&'a str),
    Comment(&'a str),
    Instruction(&'a str, &'a str),
}

impl<'a> Item<'a> {
    fn read(doc: &'a Document, p: usize) -> Result<Self> {
        let name = || doc.name(p).ok_or(Error::InvalidTarget);
        let value = || doc.value(p).ok_or(Error::InvalidTarget);
        Ok(match doc.table().records()[p].kind() {
            NodeKind::Document | NodeKind::Value(ValueKind::Namespace(_)) => {
                return Err(Error::InvalidTarget);
            }
            NodeKind::Element(_) => Self::Element(name()?),
            NodeKind::Value(ValueKind::Attribute(_)) => Self::Attribute(name()?, value()?),
            NodeKind::Value(ValueKind::Text) => Self::Text(value()?),
            NodeKind::Value(ValueKind::Comment) => Self::Comment(value()?),
            NodeKind::Value(ValueKind::ProcessingInstruction(_)) => {
                Self::Instruction(name()?.local, value()?)
            }
        })
    }
    fn validate(self) -> Result<()> {
        match self {
            Self::Element(n) => check_name(n, false)?,
            Self::Attribute(n, s) => {
                check_name(n, true)?;
                valid_chars(s).map_err(|_| Error::InvalidXml)?;
            }
            Self::Text(s) if s.is_empty() || valid_chars(s).is_err() => {
                return Err(Error::InvalidXml);
            }
            Self::Comment(s)
                if valid_chars(s).is_err()
                    || s.contains("--")
                    || s.ends_with('-')
                    || s.contains('\r') =>
            {
                return Err(Error::InvalidXml);
            }
            Self::Instruction(n, s)
                if n.len() > u32::MAX as usize
                    || !ncname(n)
                    || n.eq_ignore_ascii_case("xml")
                    || valid_chars(s).is_err()
                    || s.contains("?>")
                    || s.contains('\r')
                    || s.starts_with([' ', '\t', '\n']) =>
            {
                return Err(Error::InvalidXml);
            }
            _ => (),
        }
        Ok(())
    }
    fn attribute(self) -> bool {
        matches!(self, Self::Attribute(..))
    }
}

#[derive(Clone, Copy)]
enum Entry<'a> {
    Existing(usize),
    Fresh(New<'a>),
}

impl Entry<'_> {
    fn attribute(self, base: &Document) -> Result<bool> {
        match self {
            Self::Existing(p) => Ok(Item::read(base, p)?.attribute()),
            Self::Fresh(New::Subtree(doc, r)) => {
                Ok(Item::read(doc, doc.resolve(r).ok_or(Error::Missing)?)?.attribute())
            }
            Self::Fresh(New::Attribute(..)) => Ok(true),
            _ => Ok(false),
        }
    }
}

#[derive(Default)]
struct Plan<'a> {
    detached: HashSet<usize>,
    renamed: HashMap<usize, Name<'a>>,
    values: HashMap<usize, &'a str>,
    before: HashMap<usize, Vec<Entry<'a>>>,
    append: HashMap<(usize, bool), Vec<Entry<'a>>>,
}

impl<'a> Plan<'a> {
    fn validate(base: &Document, edits: &[Edit<'a>]) -> Result<Self> {
        let resolve = |r| base.resolve(r).ok_or(Error::Missing);
        let t = base.table();
        let mut plan = Self::default();
        // Mark disjoint intervals first so validation is independent of edit order.
        let mut removed = vec![None; t.records().len()];
        for &edit in edits {
            let (target, moved) = match edit {
                Edit::Move { target, .. } => (target, true),
                Edit::Delete(r) | Edit::Replace(r, _) => (r, false),
                _ => continue,
            };
            let pre = resolve(target)?;
            if pre == 0 {
                return Err(Error::InvalidTarget);
            }
            for slot in &mut removed[pre..pre + t.records()[pre].subtree_size() as usize] {
                if slot.replace(moved).is_some() {
                    return Err(Error::Conflict);
                }
            }
            plan.detached.insert(pre);
        }
        for &edit in edits {
            let (parent, before, entry) = match edit {
                Edit::Delete(_) => continue,
                Edit::Rename(r, name) => {
                    let p = resolve(r)?;
                    if removed[p] == Some(false) || plan.renamed.insert(p, name).is_some() {
                        return Err(Error::Conflict);
                    }
                    if !matches!(
                        Item::read(base, p)?,
                        Item::Element(_) | Item::Attribute(..) | Item::Instruction(..)
                    ) {
                        return Err(Error::InvalidTarget);
                    }
                    continue;
                }
                Edit::Value(r, value) => {
                    let p = resolve(r)?;
                    if removed[p] == Some(false) || plan.values.insert(p, value).is_some() {
                        return Err(Error::Conflict);
                    }
                    if !matches!(t.records()[p].kind(), NodeKind::Value(_)) {
                        return Err(Error::InvalidTarget);
                    }
                    continue;
                }
                Edit::Replace(r, node) => {
                    let p = resolve(r)?;
                    let entry = Entry::Fresh(node);
                    if entry.attribute(base)? != Item::read(base, p)?.attribute() {
                        return Err(Error::InvalidTarget);
                    }
                    plan.before.entry(p).or_default().push(entry);
                    continue;
                }
                Edit::Insert {
                    parent,
                    before,
                    node,
                } => (resolve(parent)?, before, Entry::Fresh(node)),
                Edit::Move {
                    parent,
                    before,
                    target,
                } => (resolve(parent)?, before, Entry::Existing(resolve(target)?)),
            };
            // Reject destinations in any detached subtree, including indirect cycles.
            if removed[parent].is_some() {
                return Err(Error::Conflict);
            }
            let attr = entry.attribute(base)?;
            if !matches!(t.records()[parent].kind(), NodeKind::Element(_)) && (parent != 0 || attr)
            {
                return Err(Error::InvalidTarget);
            }
            if let Some(anchor) = before {
                let p = resolve(anchor)?;
                if removed[p].is_some()
                    || t.parent(p) != Some(parent)
                    || Item::read(base, p)?.attribute() != attr
                {
                    return Err(Error::Conflict);
                }
                plan.before.entry(p).or_default().push(entry);
            } else {
                plan.append.entry((parent, attr)).or_default().push(entry);
            }
        }
        Ok(plan)
    }

    fn existing(&self, base: &'a Document, p: usize) -> Result<Item<'a>> {
        let name = self.renamed.get(&p).copied();
        let value = self.values.get(&p).copied();
        Ok(match Item::read(base, p)? {
            Item::Element(n) => Item::Element(name.unwrap_or(n)),
            Item::Attribute(n, s) => Item::Attribute(name.unwrap_or(n), value.unwrap_or(s)),
            Item::Instruction(n, s) => {
                if name.is_some_and(|q| !q.uri.is_empty() || !q.prefix.is_empty()) {
                    return Err(Error::InvalidXml);
                }
                Item::Instruction(name.map_or(n, |q| q.local), value.unwrap_or(s))
            }
            Item::Text(s) => Item::Text(value.unwrap_or(s)),
            Item::Comment(s) => Item::Comment(value.unwrap_or(s)),
        })
    }
}

// Walk one sibling at a time, keeping memory proportional to depth and
// pending edits. A copied subtree always reads the unmodified source.
enum Event<'a> {
    Visit(Entry<'a>),
    Copy(&'a Document, usize),
    Children {
        doc: &'a Document,
        parent: usize,
        next: usize,
        copy: bool,
    },
    End,
}

impl<'a> Plan<'a> {
    fn advance(
        &self,
        stack: &mut Vec<Event<'a>>,
        doc: &'a Document,
        parent: usize,
        next: usize,
        copy: bool,
    ) {
        let records = doc.table().records();
        let end = parent + records[parent].subtree_size() as usize;
        let first_child = parent + 1 + records[parent].attribute_count() as usize;
        let start = stack.len();
        if !copy
            && next == first_child
            && let Some(attrs) = self.append.get(&(parent, true))
        {
            stack.extend(attrs.iter().copied().map(Event::Visit));
        }
        if next == end {
            if !copy && let Some(children) = self.append.get(&(parent, false)) {
                stack.extend(children.iter().copied().map(Event::Visit));
            }
        } else {
            if copy {
                stack.push(Event::Copy(doc, next));
            } else {
                if let Some(entries) = self.before.get(&next) {
                    stack.extend(entries.iter().copied().map(Event::Visit));
                }
                if !self.detached.contains(&next) {
                    stack.push(Event::Visit(Entry::Existing(next)));
                }
            }
            stack.push(Event::Children {
                doc,
                parent,
                next: next + records[next].subtree_size() as usize,
                copy,
            });
        }
        stack[start..].reverse();
    }
}

fn check_name(n: Name<'_>, attribute: bool) -> Result<()> {
    if !ncname(n.local)
        || (!n.prefix.is_empty() && (!ncname(n.prefix) || n.uri.is_empty()))
        || n.prefix == "xmlns"
        || n.uri == "http://www.w3.org/2000/xmlns/"
        || (n.prefix == "xml") != (n.uri == "http://www.w3.org/XML/1998/namespace")
        || (attribute && n.prefix.is_empty() && (!n.uri.is_empty() || n.local == "xmlns"))
        || valid_chars(n.uri).is_err()
        || n.uri.chars().any(char::is_whitespace)
        || [n.local, n.uri, n.prefix]
            .iter()
            .any(|s| s.len() > u32::MAX as usize)
    {
        return Err(Error::InvalidXml);
    }
    Ok(())
}

struct Output<'a> {
    builder: DocumentBuilder,
    metadata: SnapshotMetadata,
    depth: usize,
    // Attributes always precede children, so only the latest start tag needs state.
    attributes: HashSet<(&'a str, &'a str)>,
    bindings: HashMap<&'a str, &'a str>,
    text: Option<(u64, Cow<'a, str>)>,
}

impl<'a> Output<'a> {
    fn flush_text(&mut self) -> Result<()> {
        if let Some((id, text)) = self.text.take() {
            let pre = self.builder.text(&text)?;
            self.builder.table.assign_id(pre, id);
        }
        Ok(())
    }

    fn emit(
        &mut self,
        item: Item<'a>,
        existing: Option<u64>,
        source: Option<(&'a Document, usize, bool)>,
    ) -> Result<()> {
        item.validate()?;
        let id = match existing {
            Some(id) => id,
            None => {
                let next = self.metadata.next_id;
                self.metadata.next_id = next.checked_add(1).ok_or(Error::Exhausted)?;
                next
            }
        };
        if let Item::Text(s) = item {
            if let Some((_, text)) = &mut self.text {
                if s.len() > u32::MAX as usize - text.len() {
                    return Err(Error::Build(BuildError::ValueTooLong));
                }
                text.to_mut().push_str(s);
            } else {
                self.text = Some((id, Cow::Borrowed(s)));
            }
            return Ok(());
        }
        self.flush_text()?;
        let pre = match item {
            Item::Element(n) => {
                self.depth += 1;
                if self.depth > MAX_DEPTH {
                    return Err(Error::Depth);
                }
                self.attributes.clear();
                self.bindings.clear();
                self.bindings.insert(n.prefix, n.uri);
                let pre = self.builder.start_element(n)?;
                if let Some((doc, p, _)) = source {
                    if !doc.inherits_namespaces(p) {
                        self.builder.isolate_namespaces(pre);
                    }
                    if doc.inherits_declarations_only(p) {
                        self.builder.inherit_declarations_only(pre);
                    }
                    for (prefix, uri) in doc.declarations(p) {
                        if prefix != n.prefix || uri == n.uri {
                            self.builder.declare(pre, prefix, uri)?;
                            self.bindings.insert(prefix, uri);
                        }
                    }
                }
                pre
            }
            Item::Attribute(n, s) => {
                if !self.attributes.insert((n.uri, n.local))
                    || (!n.prefix.is_empty()
                        && self
                            .bindings
                            .insert(n.prefix, n.uri)
                            .is_some_and(|old| old != n.uri))
                {
                    return Err(Error::InvalidXml);
                }
                self.builder.attribute(n, s)?
            }
            Item::Comment(s) => self.builder.comment(s)?,
            Item::Instruction(n, s) => self.builder.processing_instruction(n, s)?,
            Item::Text(_) => unreachable!(),
        };
        self.builder.table.assign_id(pre, id);
        Ok(())
    }

    fn finish(mut self) -> Result<Document> {
        self.flush_text()?;
        let table = self.builder.table.finish()?;
        let mut positions = HashMap::with_capacity(table.records().len());
        for (pre, record) in table.records().iter().enumerate() {
            if record.id() >= self.metadata.next_id
                || positions.insert(record.id(), pre as u32).is_some()
            {
                return Err(Error::Conflict);
            }
        }
        Ok(Document {
            tree_order: super::next_tree_order(),
            annotations: None,
            table,
            storage: self.builder.storage,
            identity: Identity {
                metadata: self.metadata,
                positions,
            },
        })
    }
}

/// Finish an XQuery rebuild in output order. Only surviving original
/// records carry a retained ID. Copies never inherit their source IDs.
pub(crate) fn finish_updates(
    mut builder: DocumentBuilder,
    mut meta: SnapshotMetadata,
    retained: Vec<(usize, u64)>,
) -> Result<Document> {
    meta.generation = meta.generation.checked_add(1).ok_or(Error::Exhausted)?;
    let mut retained = retained.into_iter().peekable();
    for pre in 1..builder.next_pre() {
        let id = if let Some((_, id)) = retained.next_if(|(p, _)| *p == pre) {
            id
        } else {
            let id = meta.next_id;
            meta.next_id = id.checked_add(1).ok_or(Error::Exhausted)?;
            id
        };
        builder.table.assign_id(pre, id);
    }
    if retained.next().is_some() {
        return Err(Error::Conflict);
    }
    let mut doc = builder.finish()?;
    if doc.identity.positions.len() != doc.table.records().len() {
        return Err(Error::Conflict);
    }
    doc.identity.metadata = meta;
    validate_tree(&doc)?;
    Ok(doc)
}

// Builder enforces a single document element, attribute placement and no
// top-level text. Check every record, including newly copied subtrees.
fn validate_tree(doc: &Document) -> Result<()> {
    let mut ends = Vec::new();
    let mut attributes = HashSet::new();
    let mut bindings = HashMap::new();
    for (pre, record) in doc.table.records().iter().enumerate().skip(1) {
        while ends.last() == Some(&pre) {
            ends.pop();
        }
        let item = Item::read(doc, pre)?;
        item.validate()?;
        match item {
            Item::Element(n) => {
                if ends.len() >= MAX_DEPTH {
                    return Err(Error::Depth);
                }
                ends.push(pre + record.subtree_size() as usize);
                attributes.clear();
                bindings.clear();
                bindings.insert(n.prefix, n.uri);
                for (prefix, uri) in doc.declarations(pre) {
                    if !super::valid_declaration(prefix, uri)
                        || bindings.insert(prefix, uri).is_some_and(|old| old != uri)
                    {
                        return Err(Error::InvalidXml);
                    }
                }
            }
            Item::Attribute(n, _)
                if !attributes.insert((n.uri, n.local))
                    || (!n.prefix.is_empty()
                        && bindings
                            .insert(n.prefix, n.uri)
                            .is_some_and(|old| old != n.uri)) =>
            {
                return Err(Error::InvalidXml);
            }
            _ => (),
        }
    }
    Ok(())
}

/// Prepare a candidate against the captured generation. The caller must still
/// recheck the live generation under the writer lock before publication.
pub(crate) fn rebuild(
    base: &Document,
    expected: SnapshotMetadata,
    edits: &[Edit<'_>],
) -> Result<Document> {
    if base.metadata() != expected {
        return Err(Error::Stale);
    }
    if edits.is_empty() {
        return Err(Error::Empty);
    }
    let plan = Plan::validate(base, edits)?;
    let mut out = Output {
        metadata: SnapshotMetadata {
            generation: expected.generation.checked_add(1).ok_or(Error::Exhausted)?,
            ..expected
        },
        builder: DocumentBuilder::default(),
        depth: 0,
        text: None,
        attributes: HashSet::new(),
        bindings: HashMap::new(),
    };
    let mut stack = vec![Event::Children {
        doc: base,
        parent: 0,
        next: 1,
        copy: false,
    }];
    while let Some(event) = stack.pop() {
        let (item, source) = match event {
            Event::Children {
                doc,
                parent,
                next,
                copy,
            } => {
                plan.advance(&mut stack, doc, parent, next, copy);
                continue;
            }
            Event::Copy(doc, p) => (Item::read(doc, p)?, Some((doc, p, true))),
            Event::End => {
                out.flush_text()?;
                out.builder.end_element()?;
                out.depth -= 1;
                continue;
            }
            Event::Visit(entry) => match entry {
                Entry::Existing(p) => (plan.existing(base, p)?, Some((base, p, false))),
                Entry::Fresh(New::Subtree(doc, r)) => {
                    let p = doc.resolve(r).ok_or(Error::Missing)?;
                    (Item::read(doc, p)?, Some((doc, p, true)))
                }
                Entry::Fresh(New::Attribute(n, s)) => (Item::Attribute(n, s), None),
                Entry::Fresh(New::Text(s)) => (Item::Text(s), None),
                Entry::Fresh(New::Comment(s)) => (Item::Comment(s), None),
                Entry::Fresh(New::Instruction(n, s)) => (Item::Instruction(n, s), None),
            },
        };
        let existing = source
            .filter(|(_, _, copy)| !*copy)
            .map(|(d, p, _)| d.table().records()[p].id());
        out.emit(item, existing, source)?;
        if let Item::Element(_) = item {
            let (doc, p, copy) = source.unwrap();
            stack.push(Event::End);
            stack.push(Event::Children {
                doc,
                parent: p,
                next: p + 1,
                copy,
            });
        }
    }
    let mut candidate = out.finish()?;
    if let Some(types) = &base.annotations {
        // Raw edits have no registry. Only carry forward unaffected annotations,
        // using stable IDs rather than the old snapshot's PRE coordinates.
        let mut changed = HashSet::new();
        let mut invalidate = |target| {
            let mut next = base.resolve(target);
            while let Some(p) = next {
                if !changed.insert(p) {
                    break;
                }
                next = base.table().parent(p);
            }
        };
        // Comments and processing instructions do not contribute to a
        // schema value, including when moved between typed elements.
        let trivia = |doc: &Document, r| {
            doc.resolve(r).is_some_and(|p| {
                matches!(
                    doc.table().records()[p].kind(),
                    NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_))
                )
            })
        };
        let new_trivia = |node| match node {
            New::Comment(_) | New::Instruction(..) => true,
            New::Subtree(doc, r) => trivia(doc, r),
            _ => false,
        };
        for &edit in edits {
            match edit {
                Edit::Insert { node, .. } if new_trivia(node) => continue,
                Edit::Replace(r, node) if trivia(base, r) && new_trivia(node) => continue,
                Edit::Delete(r)
                | Edit::Value(r, _)
                | Edit::Rename(r, _)
                | Edit::Move { target: r, .. }
                    if trivia(base, r) =>
                {
                    continue;
                }
                Edit::Delete(r) | Edit::Replace(r, _) | Edit::Value(r, _) | Edit::Rename(r, _) => {
                    invalidate(r)
                }
                Edit::Insert { parent, .. } => invalidate(parent),
                Edit::Move { target, parent, .. } => {
                    invalidate(target);
                    invalidate(parent);
                }
            }
        }
        // Moving or renaming an element can change namespace bindings below it.
        for &edit in edits {
            if let Edit::Move { target, .. } | Edit::Rename(target, _) = edit
                && let Some(p) = base.resolve(target)
            {
                changed.extend(p..p + base.table().records()[p].subtree_size() as usize);
            }
        }
        let mut retained = crate::schema::Validated::default();
        for &p in types.types.keys() {
            if !changed.contains(&p)
                && let Some(dest) = candidate.pre_by_id(base.table().records()[p].id())
            {
                retained.copy_range(types, p, dest, 1);
            }
        }
        if !retained.types.is_empty() {
            candidate.annotations = Some(retained.into());
        }
    }
    Ok(candidate)
}

#[cfg(test)]
mod tests;
