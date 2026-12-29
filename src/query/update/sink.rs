//! Pending update sink, conflict tracking, and commit/publication orchestration.
use super::{
    Arc, CopyNamespaces, Document, DynamicContext, Element, Error, ErrorCode, Item, Node, NodeRef,
    PendingUpdate, PendingUpdateList, Result, Root, Sequence, SnapshotMetadata, UpdateError,
    UpdateResult, construct, default_schemas, functions,
};
use crate::query::ErrorCode::{FOUP0001, FOUP0002, Unsupported, XPTY0004, XUDY0031, XUST0001};

#[derive(Debug)]
pub(in crate::query) struct Put<'a> {
    pub node: Node<'a>,
    pub uri: String,
    pub options: Option<Node<'a>>,
}

pub(in crate::query) fn put<'a>(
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

pub(in crate::query) struct Checkpoint {
    puts: usize,
    put_start: usize,
    entries: usize,
    roots: usize,
    conflicts: std::collections::HashSet<(NodeRef, ErrorCode)>,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(in crate::query) enum Revalidation {
    #[default]
    Skip,
    Strict,
    Lax,
}

#[derive(Debug)]
pub(in crate::query) struct Sink<'a> {
    pub(in crate::query) revalidation: Revalidation,
    pub(in crate::query) schemas: Arc<crate::schema::SchemaRegistry>,
    pub(in crate::query) puts: Vec<Put<'a>>,
    put_start: usize,
    pub(in crate::query) roots: Vec<Node<'a>>,
    // In-memory batches can register private trees after the bound documents.
    pub(super) constructed: Option<std::collections::HashMap<uuid::Uuid, usize>>,
    pub(in crate::query) modes: Vec<CopyNamespaces>,
    pub(in crate::query) entries: Vec<PendingUpdate<'a>>,
    conflicts: std::collections::HashSet<(NodeRef, ErrorCode)>,
}

impl<'a> Sink<'a> {
    pub(in crate::query) fn new(roots: Vec<Node<'a>>) -> Self {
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
    pub(super) fn documents(documents: &[&'a Document]) -> Result<Self> {
        let mut sink = Self::new(Vec::with_capacity(documents.len()));
        let mut identities = std::collections::HashSet::new();

        for doc in documents {
            if !identities.insert(doc.metadata().database_uuid) {
                return Err(UpdateError::SnapshotMismatch);
            }
            sink.roots
                .push(Node::stored(doc, 0).ok_or(UpdateError::SnapshotMismatch)?);
        }
        Ok(sink)
    }

    // A protected expression has its own conflict domain. Its successful
    // updates merge into the enclosing list outside this try's handler.
    pub(in crate::query) fn checkpoint(&mut self) -> Checkpoint {
        Checkpoint {
            puts: self.puts.len(),
            put_start: std::mem::replace(&mut self.put_start, self.puts.len()),
            entries: self.entries.len(),
            roots: self.roots.len(),
            conflicts: std::mem::take(&mut self.conflicts),
        }
    }
    pub(in crate::query) fn finish_try(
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
    pub(super) fn register_target(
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
    pub(in crate::query) fn resolve(&self, target: NodeRef) -> Option<(&Node<'a>, usize)> {
        let root = if let Some(index) = &self.constructed {
            &self.roots[*index.get(&target.database_uuid)?]
        } else {
            self.roots
                .iter()
                .find(|r| r.document().metadata().database_uuid == target.database_uuid)?
        };
        Some((root, root.document().resolve(target)?))
    }
    pub(super) fn push(&mut self, update: PendingUpdate<'a>, mode: CopyNamespaces) -> Result<()> {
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
pub(super) fn conflict(code: ErrorCode) -> UpdateError {
    Error::new("", 0, code, "duplicate update on the same target").into()
}

