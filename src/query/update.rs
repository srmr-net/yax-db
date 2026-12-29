//! XQuery Update planning, private candidate construction and explicit atomic publication.
use super::{Arc, CopyNamespaces, Document, DynamicContext, Error, ErrorCode, Expr, Kind, Query, construct, default_schemas, functions, parser, parser::control::Control};
use super::ErrorCode::{FOUP0001, FOUP0002, Unsupported, XPTY0004, XQDY0026, XQDY0072, XQTY0105, XUDY0009, XUDY0015, XUDY0016, XUDY0017, XUDY0027, XUDY0029, XUDY0030, XUDY0031, XUST0001, XUST0002, XUST0028, XUTY0004, XUTY0005, XUTY0006, XUTY0007, XUTY0008, XUTY0010, XUTY0011, XUTY0012, XUTY0022};
use crate::query::{Item, Node, QName, Sequence};
use crate::{Name, NodeKind, NodeRef, SnapshotMetadata, ValueKind};
use NodeKind::{Document as Root, Element, Value};
use ValueKind::{Attribute, Namespace, ProcessingInstruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionClass {
    Simple,
    Vacuous,
    Updating,
}

impl Query {
    /// Static classification, independent of the values in the dynamic context.
    pub fn expression_class(&self) -> ExpressionClass {
        if self.declarations.updating {
            ExpressionClass::Updating
        } else if vacuous(&self.expr) {
            ExpressionClass::Vacuous
        } else {
            ExpressionClass::Simple
        }
    }
}

fn vacuous(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Sequence(parts) => parts.iter().all(vacuous),
        Kind::Call(name, _) => name == "error",
        Kind::If {
            then_branch,
            else_branch,
            ..
        } => vacuous(then_branch) && vacuous(else_branch),
        Kind::Transform(t) => vacuous(&t.result),
        Kind::Let(_, _, body) | Kind::For(_, _, body) => vacuous(body),
        Kind::Flwor(_, body) => vacuous(body),
        Kind::Control(control) => match control.as_ref() {
            Control::Switch(_, cases, last) => {
                vacuous(last) && cases.iter().all(|(_, body)| vacuous(body))
            }
            Control::Typeswitch(_, cases, last) => {
                vacuous(&last.body) && cases.iter().all(|case| vacuous(&case.body))
            }
            Control::Try(body, catches) => {
                vacuous(body) && catches.iter().all(|(_, body)| vacuous(body))
            }
        },
        _ => false,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Into,
    First,
    Last,
    Before,
    After,
}

/// Already evaluated operands. Insert and replacement content is a flat
/// sequence of nodes, before copying and namespace fixup.
#[derive(Debug, Clone)]
pub enum Action<'a> {
    Delete,
    Rename(Name<'a>),
    RenameComputed { prefix: String, name: QName },
    ReplaceValue(String),
    ReplaceNode(Vec<Node<'a>>),
    Insert(Placement, Vec<Node<'a>>),
}

#[derive(Debug, Clone)]
pub struct PendingUpdate<'a> {
    pub target: NodeRef,
    pub action: Action<'a>,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Storage(#[from] crate::EditError),
    #[error(transparent)]
    Query(#[from] Error),
    #[error("target is not a stored node in the selected snapshot")]
    InvalidTarget,
    #[error(
        "fn:put requires an explicit output destination. Use apply_updates_with_puts or apply_with_puts"
    )]
    PutDestinationRequired,
    #[error("pending updates belong to another snapshot")]
    SnapshotMismatch,
    #[error("incompatible revalidation modes or schema contexts")]
    RevalidationMismatch,
}

type Result<T> = std::result::Result<T, UpdateError>;

// qual:api
/// Programmatic planning interface for precomputed actions.
#[derive(Debug, Clone)]
pub enum UpdateExpr<'a> {
    Value(Query),
    Apply(Query, Action<'a>),
    Sequence(Vec<Self>),
}

impl<'a> UpdateExpr<'a> {
    /// Strict updating mode permits vacuous expressions alongside updates.
    pub fn expression_class(&self) -> Result<ExpressionClass> {
        use ExpressionClass::{Simple, Updating, Vacuous};
        match self {
            Self::Value(q) => Ok(q.expression_class()),
            Self::Apply(q, _) if q.expression_class() == Updating => {
                Err(Error::new(&q.source, q.expr.offset, XUST0001, "updating selector").into())
            }
            Self::Apply(..) => Ok(Updating),
            Self::Sequence(parts) => {
                let mut class = Vacuous;
                for part in parts {
                    class = match (class, part.expression_class()?) {
                        (Simple, Updating) | (Updating, Simple) => {
                            return Err(Error::new(
                                "",
                                0,
                                XUST0001,
                                "cannot mix values and updates",
                            )
                            .into());
                        }
                        (previous, Vacuous) => previous,
                        (_, next) => next,
                    };
                }
                Ok(class)
            }
        }
    }

    /// Evaluate against the document root, preserving caller bindings and resources.
    pub fn plan(
        &self,
        base: &'a Document,
        context: &DynamicContext<'a>,
    ) -> Result<PendingUpdateList<'a>> {
        if self.expression_class()? == ExpressionClass::Simple {
            return Err(Error::new(
                "",
                0,
                XUST0002,
                "expected an updating or vacuous expression",
            )
            .into());
        }
        let mut context = context.clone();
        context
            .set_focus(Item::Node(update_focus(base, &context)), 1, 1)
            .expect("singleton focus");
        let mut list = PendingUpdateList::new(base);
        list.sink.roots[0] = update_focus(base, &context);
        self.collect(&context, &mut list)?;
        Ok(list)
    }

    fn collect(
        &self,
        context: &DynamicContext<'a>,
        list: &mut PendingUpdateList<'a>,
    ) -> Result<()> {
        match self {
            Self::Sequence(parts) => {
                for part in parts {
                    part.collect(context, list)?;
                }
            }
            Self::Value(q) => {
                if q.declarations.updating {
                    list.merge(q.plan_updates(list.base, context)?)?;
                } else {
                    q.evaluate(context)?;
                }
            }
            Self::Apply(q, action) => {
                let items = q.evaluate(context)?;
                let fail =
                    |code| Error::new(&q.source, q.expr.offset, code, "invalid update target");
                if !matches!(action, Action::Delete) && items.len() != 1 {
                    return Err(fail(if items.is_empty() {
                        XUDY0027
                    } else {
                        action.target_error()
                    })
                    .into());
                }
                for item in items {
                    let Item::Node(node) = item else {
                        return Err(fail(action.target_error()).into());
                    };
                    if !std::ptr::eq(node.document(), list.base) {
                        return Err(UpdateError::InvalidTarget);
                    }
                    let target = node.reference().ok_or(UpdateError::InvalidTarget)?;
                    list.push(PendingUpdate {
                        target,
                        action: action.clone(),
                    })
                    .map_err(|e| match e {
                        UpdateError::Query(err) => {
                            Error::new(&q.source, q.expr.offset, err.code, &err.message).into()
                        }
                        other => other,
                    })?;
                }
            }
        }
        Ok(())
    }
}

impl Action<'_> {
    fn target_error(&self) -> ErrorCode {
        match self {
            Self::Delete => XUTY0007,
            Self::Rename(_) | Self::RenameComputed { .. } => XUTY0012,
            Self::ReplaceValue(_) | Self::ReplaceNode(_) => XUTY0008,
            Self::Insert(Placement::Before | Placement::After, _) => XUTY0006,
            Self::Insert(..) => XUTY0005,
        }
    }

    fn validate(
        &self,
        kind: NodeKind,
        parent: Option<NodeKind>,
    ) -> std::result::Result<(), ErrorCode> {
        let attribute = |node: &Node<'_>| matches!(node.kind(), Value(Attribute(_)));
        let child = |node: &Node<'_>| {
            matches!(
                node.kind(),
                Element(_) | Value(ValueKind::Text | ValueKind::Comment | ProcessingInstruction(_))
            )
        };
        match self {
            Self::Delete => (),
            Self::Rename(_) | Self::RenameComputed { .. }
                if matches!(
                    kind,
                    Element(_) | Value(Attribute(_) | ProcessingInstruction(_))
                ) => {}
            Self::ReplaceValue(_) if !matches!(kind, Root | Value(Namespace(_))) => (),
            Self::ReplaceNode(nodes) if !matches!(kind, Root | Value(Namespace(_))) => {
                if parent.is_none() {
                    return Err(XUDY0009);
                }
                if matches!(kind, Value(Attribute(_))) {
                    if !nodes.iter().all(attribute) {
                        return Err(XUTY0011);
                    }
                } else if !nodes.iter().all(child) {
                    return Err(XUTY0010);
                }
            }
            Self::Insert(position, nodes) => {
                let destination = match position {
                    Placement::Before | Placement::After => {
                        if matches!(kind, Root | Value(Attribute(_) | Namespace(_))) {
                            return Err(XUTY0006);
                        }
                        parent.ok_or(XUDY0029)?
                    }
                    _ if matches!(kind, Root | Element(_)) => kind,
                    _ => return Err(XUTY0005),
                };
                if destination == Root && nodes.iter().any(attribute) {
                    return Err(
                        if matches!(position, Placement::Before | Placement::After) {
                            XUDY0030
                        } else {
                            XUTY0022
                        },
                    );
                }
                for node in nodes.iter().skip_while(|n| attribute(n)) {
                    if attribute(node) {
                        return Err(XUTY0004);
                    }
                    if !child(node) {
                        return Err(XUTY0010);
                    }
                }
            }
            _ => return Err(self.target_error()),
        }
        Ok(())
    }

    fn conflict(&self) -> Option<ErrorCode> {
        match self {
            Self::Rename(_) | Self::RenameComputed { .. } => Some(XUDY0015),
            Self::ReplaceNode(_) => Some(XUDY0016),
            Self::ReplaceValue(_) => Some(XUDY0017),
            _ => None,
        }
    }
}

/// Ordered primitives plus a per-target index of mutually exclusive operations.
#[derive(Debug)]
pub struct PendingUpdateList<'a> {
    base: &'a Document,
    sink: Sink<'a>,
}

// qual:api
/// A serialized write request. The host decides which URIs to publish.
#[derive(Debug)]
pub struct PutOutput {
    pub uri: String,
    pub bytes: Vec<u8>,
}

/// In-memory results of a validated update batch, before any external I/O.
pub struct UpdateResult<'a> {
    pub documents: Vec<Option<Document>>,
    pub constructed: Vec<Node<'a>>,
    pub puts: Vec<PutOutput>,
}

#[derive(Debug)]
pub(super) struct Put<'a> {
    pub node: Node<'a>,
    pub uri: String,
    pub options: Option<Node<'a>>,
}

pub(super) fn put<'a>(
    ctx: &DynamicContext<'a>,
    mut args: Vec<Sequence<'a>>,
    base: Option<&str>,
) -> std::result::Result<(), (ErrorCode, &'static str)> {
    let options = match args.get_mut(2).and_then(Vec::pop) {
        Some(Item::Node(node)) => Some(node),
        Some(_) => return Err((XPTY0004, "expected serialization parameters")),
        None => None,
    };
    let [Item::Node(node)] = args[0].as_slice() else {
        return Err((XPTY0004, "expected one node"));
    };
    if !matches!(node.kind(), Root | Element(_)) {
        return Err((FOUP0001, "fn:put requires a document or element"));
    }
    let uri = functions::resolve_uri(&args[1][0].string_value(), base)
        .map_err(|_| (FOUP0002, "invalid fn:put URI"))?;
    let mut sink = ctx
        .updates
        .as_ref()
        .ok_or((XUST0001, "missing update context"))?
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if sink.puts[sink.put_start..].iter().any(|p| p.uri == uri) {
        return Err((XUDY0031, "duplicate fn:put URI"));
    }
    sink.puts.push(Put {
        node: node.clone(),
        uri,
        options,
    });
    Ok(())
}

pub(super) struct Checkpoint {
    puts: usize,
    put_start: usize,
    entries: usize,
    roots: usize,
    conflicts: std::collections::HashSet<(NodeRef, ErrorCode)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum Revalidation {
    #[default]
    Skip,
    Strict,
    Lax,
}

#[derive(Debug)]
pub(super) struct Sink<'a> {
    pub(super) revalidation: Revalidation,
    pub(super) schemas: Arc<crate::schema::SchemaRegistry>,
    pub(super) puts: Vec<Put<'a>>,
    put_start: usize,
    pub(super) roots: Vec<Node<'a>>,
    // In-memory batches can register private trees after the bound documents.
    constructed: Option<std::collections::HashMap<uuid::Uuid, usize>>,
    pub(super) modes: Vec<CopyNamespaces>,
    pub(super) entries: Vec<PendingUpdate<'a>>,
    conflicts: std::collections::HashSet<(NodeRef, ErrorCode)>,
}

impl<'a> Sink<'a> {
    pub(super) fn new(roots: Vec<Node<'a>>) -> Self {
        Self {
            roots,
            revalidation: Revalidation::Skip,
            schemas: default_schemas(),
            constructed: None,
            puts: vec![],
            put_start: 0,
            modes: vec![],
            entries: vec![],
            conflicts: Default::default(),
        }
    }
    fn documents(documents: &[&'a Document]) -> Result<Self> {
        let mut sink = Self::new(Vec::with_capacity(documents.len()));
        let mut identities = std::collections::HashSet::new();

        for doc in documents {
            if !identities.insert(doc.metadata().database_uuid) {
                return Err(UpdateError::SnapshotMismatch);
            }
            sink.roots
                .push(Node::stored(doc, 0).expect("document root"));
        }
        Ok(sink)
    }

    // A protected expression has its own conflict domain. Its successful
    // updates merge into the enclosing list outside this try's handler.
    pub(super) fn checkpoint(&mut self) -> Checkpoint {
        Checkpoint {
            puts: self.puts.len(),
            put_start: std::mem::replace(&mut self.put_start, self.puts.len()),
            entries: self.entries.len(),
            roots: self.roots.len(),
            conflicts: std::mem::take(&mut self.conflicts),
        }
    }
    pub(super) fn finish_try(
        &mut self,
        checkpoint: Checkpoint,
        success: bool,
    ) -> std::result::Result<(), ErrorCode> {
        let inner = std::mem::replace(&mut self.conflicts, checkpoint.conflicts);
        self.put_start = checkpoint.put_start;
        if success {
            if self.puts[checkpoint.puts..].iter().any(|p| {
                self.puts[self.put_start..checkpoint.puts]
                    .iter()
                    .any(|old| old.uri == p.uri)
            }) {
                return Err(XUDY0031);
            }
            for entry in &self.entries[checkpoint.entries..] {
                if let Some(code) = entry.action.conflict()
                    && self.conflicts.contains(&(entry.target, code))
                {
                    return Err(code);
                }
            }
            self.conflicts.extend(inner);
        } else {
            for root in self.roots.drain(checkpoint.roots..) {
                if let Some(index) = &mut self.constructed {
                    index.remove(&root.document().metadata().database_uuid);
                }
            }
            self.puts.truncate(checkpoint.puts);
            self.modes.truncate(checkpoint.entries);
            self.entries.truncate(checkpoint.entries);
        }
        Ok(())
    }
    // A FLWOR may construct a separate tree for every tuple. Index these
    // roots by identity while retaining first-target order in the vector.
    fn register_target(
        &mut self,
        node: &Node<'a>,
        target: NodeRef,
    ) -> std::result::Result<(), ErrorCode> {
        if let Some(types) = &node.types
            && let Some(root) = self
                .roots
                .iter_mut()
                .find(|r| std::ptr::eq(r.document(), node.document()))
        {
            root.types = Some(types.clone());
        }
        if let Some(index) = &mut self.constructed {
            let i = match index.entry(target.database_uuid) {
                std::collections::hash_map::Entry::Occupied(e) => *e.get(),
                std::collections::hash_map::Entry::Vacant(e) if node.is_constructed() => {
                    let i = self.roots.len();
                    self.roots.push(node.at(node.root_pre()));
                    e.insert(i);
                    i
                }
                _ => return Err(Unsupported),
            };
            if !std::ptr::eq(self.roots[i].document(), node.document()) {
                return Err(Unsupported);
            }
        } else if !self
            .roots
            .iter()
            .any(|r| std::ptr::eq(r.document(), node.document()))
        {
            if !self.roots.first().is_some_and(|r| r.is_constructed()) {
                return Err(Unsupported);
            }
            // A modify clause checks ownership after evaluating its entire
            // body. A failed try branch may discard this target first.
            self.roots.push(node.at(node.root_pre()));
        }
        Ok(())
    }
    pub(super) fn resolve(&self, target: NodeRef) -> Option<(&Node<'a>, usize)> {
        let root = if let Some(index) = &self.constructed {
            &self.roots[*index.get(&target.database_uuid)?]
        } else {
            self.roots
                .iter()
                .find(|r| r.document().metadata().database_uuid == target.database_uuid)?
        };
        Some((root, root.document().resolve(target)?))
    }
    fn push(&mut self, update: PendingUpdate<'a>, mode: CopyNamespaces) -> Result<()> {
        let (root, pre) = self
            .resolve(update.target)
            .ok_or(UpdateError::InvalidTarget)?;
        let table = root.document().table();
        let kind = |p: usize| table.records()[p].kind();
        let parent = table.parent(pre).filter(|_| pre != root.pre()).map(kind);
        update
            .action
            .validate(kind(pre), parent)
            .map_err(|code| Error::new("", 0, code, "invalid update operand"))?;
        if let Some(code) = update.action.conflict()
            && !self.conflicts.insert((update.target, code))
        {
            return Err(conflict(code));
        }
        self.modes.push(mode);
        self.entries.push(update);
        Ok(())
    }
}
impl<'a> PendingUpdateList<'a> {
    pub fn new(base: &'a Document) -> Self {
        Self {
            base,
            sink: Sink::new(vec![Node::stored(base, 0).expect("document root")]),
        }
    }
    pub fn snapshot(&self) -> SnapshotMetadata {
        self.base.metadata()
    }
    pub fn entries(&self) -> &[PendingUpdate<'a>] {
        &self.sink.entries
    }
    pub fn push(&mut self, update: PendingUpdate<'a>) -> Result<()> {
        self.sink.push(update, CopyNamespaces::default())
    }
    // qual:api
    /// Inspect resolved destinations without performing any writes.
    pub fn put_uris(&self) -> impl Iterator<Item = &str> {
        self.sink.puts.iter().map(|p| p.uri.as_str())
    }

    // qual:api
    /// Stage candidate documents and serialized outputs without external I/O.
    pub fn apply_with_puts(&self) -> Result<UpdateResult<'a>> {
        construct::apply_batch(&self.sink, 1)
    }
    /// Build a validated in-memory candidate. The base and any on-disk
    /// snapshot remain unchanged. An empty list preserves the generation.
    pub fn apply(&self) -> Result<Document> {
        if !self.sink.puts.is_empty() {
            return Err(UpdateError::PutDestinationRequired);
        }
        if self.entries().is_empty() {
            let mut snapshot = self.base.detached_snapshot();
            snapshot.annotations = self.sink.roots[0].types.clone();
            return Ok(snapshot);
        }
        construct::apply_updates(&self.sink, self.base)
    }
    /// Publish this plan against its exact captured snapshot. The exclusive
    /// writer rechecks identity, generation, allocation state and digest.
    /// An empty plan checks the base without advancing its generation.
    /// On conflict, reopen and replan. Check [crate::CommitError::outcome_unknown]
    /// before retrying an I/O failure.
    pub fn commit(
        &self,
        path: impl AsRef<std::path::Path>,
    ) -> std::result::Result<Document, crate::CommitError> {
        if !self.sink.puts.is_empty() {
            return Err(crate::CommitError::Update(Box::new(
                UpdateError::PutDestinationRequired,
            )));
        }
        self.base.commit_with(path.as_ref(), |_| {
            if self.entries().is_empty() {
                return Ok(None);
            }
            self.apply()
                .map(Some)
                .map_err(|error| crate::CommitError::Update(Box::new(error)))
        })
    }

    /// Preflight the complete incoming list before changing either index or entries.
    pub fn merge(&mut self, other: Self) -> Result<()> {
        if !std::ptr::eq(self.base, other.base) {
            return Err(UpdateError::SnapshotMismatch);
        }
        for entry in &other.sink.entries {
            if let Some(code) = entry.action.conflict()
                && self.sink.conflicts.contains(&(entry.target, code))
            {
                return Err(conflict(code));
            }
        }
        if other
            .sink
            .puts
            .iter()
            .any(|p| self.sink.puts.iter().any(|old| old.uri == p.uri))
        {
            return Err(Error::new("", 0, XUDY0031, "duplicate fn:put URI").into());
        }
        if self.entries().is_empty() {
            self.sink.revalidation = other.sink.revalidation;
            self.sink.schemas = other.sink.schemas.clone();
        } else if !other.entries().is_empty()
            && (self.sink.revalidation != other.sink.revalidation
                || self.sink.revalidation != Revalidation::Skip
                    && !Arc::ptr_eq(&self.sink.schemas, &other.sink.schemas))
        {
            return Err(UpdateError::RevalidationMismatch);
        }
        if self.sink.roots[0].types.is_none() {
            self.sink.roots[0].types = other.sink.roots[0].types.clone();
        }
        self.sink.puts.extend(other.sink.puts);
        self.sink.conflicts.extend(other.sink.conflicts);
        self.sink.entries.extend(other.sink.entries);
        self.sink.modes.extend(other.sink.modes);
        Ok(())
    }
}
fn conflict(code: ErrorCode) -> UpdateError {
    Error::new("", 0, code, "duplicate update on the same target").into()
}

#[derive(Debug, Clone)]
pub(super) enum Primitive {
    Delete(Expr),
    Rename(Expr, Expr),
    Replace(Expr, Expr, bool),
    Insert(Expr, Placement, Expr),
}

/// Check all independent update scopes after forward and imported calls resolve.
pub(super) fn classify(
    d: &mut parser::Declarations,
    main: &Expr,
    source: &str,
) -> std::result::Result<(), Error> {
    let mut pending = std::mem::take(&mut d.updates);
    pending.extend(&d.updating_calls);
    let mut invalid_body = None;
    for transform in d.transforms.drain(..) {
        let body = &transform.modify;
        if check_positions(body, source, &mut pending)? == ExpressionClass::Simple {
            invalid_body = Some(body.offset);
        }
    }
    for f in d.inlines.drain(..) {
        let class = check_positions(&f.body, source, &mut pending)?;
        match (f.updating.get(), class) {
            (Some(false), ExpressionClass::Updating) => {
                return Err(Error::new(
                    source,
                    f.body.offset,
                    XUST0001,
                    "updating body in a simple inline function",
                ));
            }
            (Some(true), ExpressionClass::Simple) => invalid_body = Some(f.body.offset),
            (None, ExpressionClass::Updating) if f.result.is_some() => {
                return Err(Error::new(
                    source,
                    f.body.offset,
                    XUST0028,
                    "updating function cannot declare a return type",
                ));
            }
            _ => {
                f.updating
                    .get_or_init(|| class == ExpressionClass::Updating);
            }
        }
    }
    let mut functions: Vec<_> = d.functions.values().filter(|f| f.is_updating()).collect();
    functions.sort_unstable_by_key(|f| f.body.offset);
    for f in functions {
        if check_positions(&f.body, source, &mut pending)? == ExpressionClass::Simple {
            invalid_body = Some(invalid_body.map_or(f.body.offset, |p| p.min(f.body.offset)));
        }
    }
    if !pending.is_empty() {
        d.updating = check_positions(main, source, &mut pending)? == ExpressionClass::Updating;
    }
    if let Some(offset) = pending.first() {
        return Err(Error::new(
            source,
            *offset,
            XUST0001,
            "update in a simple expression",
        ));
    }
    if let Some(offset) = invalid_body {
        return Err(Error::new(
            source,
            offset,
            XUST0002,
            "expected an updating or vacuous expression",
        ));
    }
    Ok(())
}

// Each parsed update must be reachable through result positions only. An
// update hidden in an operand, constructor, declaration or predicate leaves
// an unmatched entry in the parser's list.
fn check_positions(
    expr: &Expr,
    source: &str,
    pending: &mut std::collections::BTreeSet<usize>,
) -> std::result::Result<ExpressionClass, Error> {
    use ExpressionClass::{Simple, Updating, Vacuous};
    let mut class = Vacuous;
    let mut add = |part: &Expr| -> std::result::Result<(), Error> {
        let next = check_positions(part, source, pending)?;
        if matches!((class, next), (Simple, Updating) | (Updating, Simple)) {
            return Err(Error::new(
                source,
                part.offset,
                XUST0001,
                "cannot mix values and updates",
            ));
        }
        if next != Vacuous {
            class = next;
        }
        Ok(())
    };
    match &expr.kind {
        Kind::Invoke(target, _) => {
            return Ok(
                if matches!(target.kind, Kind::Reference(..)) && pending.remove(&target.offset) {
                    Updating
                } else {
                    Simple
                },
            );
        }
        Kind::UpdatingInvoke(offset, ..) | Kind::Update(offset, _) => {
            pending.remove(offset);
            return Ok(Updating);
        }
        Kind::Sequence(parts) => {
            for part in parts {
                add(part)?;
            }
        }
        Kind::If {
            then_branch,
            else_branch,
            ..
        } => {
            add(then_branch)?;
            add(else_branch)?;
        }
        Kind::Transform(t) => add(&t.result)?,
        Kind::Let(_, _, body) | Kind::For(_, _, body) => add(body)?,
        Kind::Flwor(_, body) => add(body)?,
        Kind::Control(control) => match control.as_ref() {
            Control::Switch(_, cases, last) => {
                for (_, body) in cases {
                    add(body)?;
                }
                add(last)?;
            }
            Control::Typeswitch(_, cases, last) => {
                for case in cases {
                    add(&case.body)?;
                }
                add(&last.body)?;
            }
            Control::Try(body, catches) => {
                add(body)?;
                for (_, handler) in catches {
                    add(handler)?;
                }
            }
        },
        _ => return Ok(if vacuous(expr) { Vacuous } else { Simple }),
    }
    Ok(class)
}

impl Query {
    /// Evaluate an updating XQuery without changing the supplied document.
    pub fn plan_updates<'a>(
        &self,
        base: &'a Document,
        context: &DynamicContext<'a>,
    ) -> Result<PendingUpdateList<'a>> {
        let mut context = context.clone();
        context
            .set_focus(Item::Node(update_focus(base, &context)), 1, 1)
            .expect("singleton focus");
        let sink = Sink::new(vec![update_focus(base, &context)]);
        let sink = self.evaluate_updates(context, sink)?;
        Ok(PendingUpdateList { base, sink })
    }

    // qual:api
    /// Apply one update list to independently bound documents in memory.
    /// The caller supplies focus and variable bindings in `context`. Each
    /// document must have a distinct database UUID. Results follow input
    /// order, with `None` for untouched documents. No files are published.
    pub fn apply_document_updates<'a>(
        &self,
        documents: &[&'a Document],
        context: &DynamicContext<'a>,
    ) -> Result<Vec<Option<Document>>> {
        let sink = self.evaluate_updates(context.clone(), Sink::documents(documents)?)?;
        if !sink.puts.is_empty() {
            return Err(UpdateError::PutDestinationRequired);
        }
        Ok(construct::apply_batch(&sink, documents.len())?.documents)
    }

    // qual:api
    /// Evaluate one update snapshot and stage all fn:put outputs in memory.
    /// Constructed targets are returned separately from mutable documents.
    pub fn apply_updates_with_puts<'a>(
        &self,
        documents: &[&'a Document],
        context: &DynamicContext<'a>,
    ) -> Result<UpdateResult<'a>> {
        let mut sink = Sink::documents(documents)?;
        sink.constructed = Some(
            documents
                .iter()
                .enumerate()
                .map(|(i, d)| (d.metadata().database_uuid, i))
                .collect(),
        );
        let sink = self.evaluate_updates(context.clone(), sink)?;
        construct::apply_batch(&sink, documents.len())
    }

    // qual:api
    /// Evaluate an updating or vacuous query without supplying a database.
    /// Only constructed nodes can be targets. Return the rebuilt roots once
    /// each, in first-target order, after validating the entire update list.
    /// These roots are host results. The XQuery result sequence is empty.
    pub fn apply_constructed_updates<'a>(
        &self,
        context: &DynamicContext<'a>,
    ) -> Result<Vec<Node<'a>>> {
        let mut sink = Sink::new(vec![]);
        sink.constructed = Some(Default::default());
        let sink = self.evaluate_updates(context.clone(), sink)?;
        if !sink.puts.is_empty() {
            return Err(UpdateError::PutDestinationRequired);
        }
        Ok(construct::apply_batch(&sink, 0)?.constructed)
    }

    fn evaluate_updates<'a>(
        &self,
        mut context: DynamicContext<'a>,
        sink: Sink<'a>,
    ) -> Result<Sink<'a>> {
        if self.expression_class() == ExpressionClass::Simple {
            return Err(Error::new(
                &self.source,
                self.expr.offset,
                XUST0002,
                "expected an updating or vacuous expression",
            )
            .into());
        }
        let mut sink = sink;
        sink.revalidation = self.declarations.revalidation;
        sink.schemas = self.schemas.clone();
        let sink = Arc::new(std::sync::Mutex::new(sink));
        context.updates = Some(sink.clone());
        self.evaluate(&context)?;
        let mut list = sink.lock().unwrap_or_else(|e| e.into_inner());
        Ok(std::mem::replace(&mut *list, Sink::new(vec![])))
    }

    pub(super) fn collect_update<'a>(
        &self,
        op: &Primitive,
        ctx: &DynamicContext<'a>,
    ) -> std::result::Result<(), Error> {
        use Primitive::{Delete, Insert, Rename, Replace};
        let (target, code) = match op {
            Delete(e) => (e, XUTY0007),
            Rename(e, _) => (e, XUTY0012),
            Replace(e, ..) => (e, XUTY0008),
            Insert(_, Placement::Before | Placement::After, e) => (e, XUTY0006),
            Insert(_, _, e) => (e, XUTY0005),
        };
        let fail = |code, msg| Error::new(&self.source, target.offset, code, msg);
        let sink = ctx
            .updates
            .as_ref()
            .ok_or_else(|| fail(XUST0001, "missing update context"))?;

        let mut insert = if let Insert(source, position, _) = op {
            Some(Action::Insert(*position, self.update_content(source, ctx)?))
        } else {
            None
        };
        let items = self.eval(target, ctx, &mut vec![])?;
        if !matches!(op, Delete(_)) && items.len() != 1 {
            return Err(fail(
                if items.is_empty() { XUDY0027 } else { code },
                "expected one update target",
            ));
        }
        for item in items {
            let Item::Node(node) = item else {
                return Err(fail(code, "expected a node"));
            };
            let kind = node.kind();
            let action = match op {
                Delete(_) => Action::Delete,
                Insert(..) => insert
                    .take()
                    .ok_or_else(|| fail(code, "expected one update target"))?,
                Rename(_, name) => {
                    if !matches!(
                        kind,
                        Element(_) | Value(Attribute(_) | ProcessingInstruction(_))
                    ) {
                        return Err(fail(code, "invalid rename target"));
                    }
                    let (prefix, name) = self.constructor_name(
                        name,
                        ctx,
                        matches!(kind, Value(Attribute(_))),
                        matches!(kind, Value(ProcessingInstruction(_))),
                    )?;
                    Action::RenameComputed { prefix, name }
                }
                Replace(_, source, true) => {
                    let value = self.simple_content(source, ctx)?.unwrap_or_default();
                    match kind {
                        Value(ValueKind::Comment)
                            if value.contains("--") || value.ends_with('-') =>
                        {
                            return Err(fail(XQDY0072, "invalid comment content"));
                        }
                        Value(ProcessingInstruction(_)) if value.contains("?>") => {
                            return Err(fail(XQDY0026, "invalid instruction content"));
                        }
                        _ => (),
                    }
                    Action::ReplaceValue(value)
                }
                Replace(_, source, false) => Action::ReplaceNode(self.update_content(source, ctx)?),
            };
            let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
            let reference = node
                .document()
                .node_ref(node.pre())
                .ok_or_else(|| fail(Unsupported, "missing target"))?;
            sink.register_target(&node, reference)
                .map_err(|code| fail(code, "update target is outside the allowed trees"))?;
            sink.push(
                PendingUpdate {
                    target: reference,
                    action,
                },
                self.copy_namespaces,
            )
            .map_err(|e| match e {
                UpdateError::Query(e) => {
                    Error::new(&self.source, target.offset, e.code, &e.message)
                }
                _ => fail(Unsupported, "invalid snapshot target"),
            })?;
        }
        Ok(())
    }

    fn update_content<'a>(
        &self,
        expr: &Expr,
        ctx: &DynamicContext<'a>,
    ) -> std::result::Result<Vec<Node<'a>>, Error> {
        let mut nodes = vec![];
        let mut text = String::new();
        let mut atomic = false;
        let flush =
            |text: &mut String, nodes: &mut Vec<Node<'a>>| -> std::result::Result<(), Error> {
                if !text.is_empty() {
                    let mut b = crate::DocumentBuilder::fragment();
                    let doc = b.text(text).and_then(|_| b.finish()).map_err(|_| {
                        Error::new(&self.source, expr.offset, XPTY0004, "invalid text content")
                    })?;
                    nodes.push(Node::generated(doc, 1));
                    text.clear();
                }
                Ok(())
            };
        for item in self.stream(expr, ctx, &mut vec![])?.expanded() {
            match item? {
                Item::Atomic(a) => {
                    if atomic {
                        text.push(' ');
                    }
                    text.push_str(&a.string_value());
                    atomic = true;
                }
                Item::Node(n) => {
                    atomic = false;
                    let mut append = |mut node: Node<'a>| -> std::result::Result<(), Error> {
                        if self.declarations.strip_types {
                            node.types = None;
                        }
                        if node.kind() == Value(ValueKind::Text) {
                            text.push_str(&node.string_value());
                        } else {
                            flush(&mut text, &mut nodes)?;
                            nodes.push(node);
                        }
                        Ok(())
                    };
                    if n.kind() == Root {
                        let table = n.document().table();
                        for p in std::iter::successors(table.first_child(n.pre()), |&p| {
                            table.next_sibling(p)
                        }) {
                            append(n.at(p))?;
                        }
                    } else {
                        append(n)?;
                    }
                }
                Item::Function(_) => {
                    return Err(Error::new(
                        &self.source,
                        expr.offset,
                        XQTY0105,
                        "function in update content",
                    ));
                }
            }
        }
        flush(&mut text, &mut nodes)?;
        Ok(nodes)
    }
}

fn update_focus<'a>(doc: &'a Document, context: &DynamicContext<'a>) -> Node<'a> {
    if let Some((Item::Node(n), ..)) = &context.focus
        && std::ptr::eq(doc, n.document())
    {
        return n.at(0);
    }
    Node::stored(doc, 0).expect("document root")
}
