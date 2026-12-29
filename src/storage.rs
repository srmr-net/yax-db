use crate::{BuildError, Node32, NodeKind, NodeTable, TableBuilder, Value, ValueKind};
use std::{collections::HashMap, sync::Arc};

/// A resolved XML name. Empty strings denote no namespace or no prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Name<'a> {
    pub uri: &'a str,
    pub local: &'a str,
    pub prefix: &'a str,
}

impl<'a> Name<'a> {
    pub fn unqualified(local: &'a str) -> Self {
        Self {
            uri: "",
            local,
            prefix: "",
        }
    }
}

#[derive(Debug, Default, Clone)]
struct Namespace {
    id: u16,
    locals: HashMap<Arc<str>, u32>,
}

/// Expanded names are keyed by URI and local name. Zero is reserved for
/// unnamed nodes and namespace zero represents the empty URI.
#[derive(Debug, Default, Clone)]
pub struct NameDictionary {
    namespaces: HashMap<Arc<str>, Namespace>,
    names: Vec<(Arc<str>, Arc<str>)>,
    namespace_count: u16,
}

impl NameDictionary {
    pub fn lookup(&self, uri: &str, local: &str) -> Option<u32> {
        self.namespaces.get(uri)?.locals.get(local).copied()
    }

    pub fn resolve(&self, id: u32) -> Option<(&str, &str)> {
        let (uri, local) = self.names.get(id.checked_sub(1)? as usize)?;
        Some((uri, local))
    }

    /// Returns (name ID, namespace ID). Both are local to this dictionary.
    pub fn intern(&mut self, uri: &str, local: &str) -> Result<(u32, u16), BuildError> {
        if local.is_empty() {
            return Err(BuildError::InvalidName);
        }
        if let Some(ns) = self.namespaces.get(uri)
            && let Some(&id) = ns.locals.get(local)
        {
            return Ok((id, ns.id));
        }
        let id = u32::try_from(self.names.len())
            .ok()
            .and_then(|v| v.checked_add(1))
            .ok_or(BuildError::TooManyNames)?;
        let uri = if let Some((key, _)) = self.namespaces.get_key_value(uri) {
            Arc::clone(key)
        } else {
            let ns_id = if uri.is_empty() {
                0
            } else {
                self.namespace_count = self
                    .namespace_count
                    .checked_add(1)
                    .ok_or(BuildError::TooManyNamespaces)?;
                self.namespace_count
            };
            let key: Arc<str> = uri.into();
            self.namespaces.insert(
                key.clone(),
                Namespace {
                    id: ns_id,
                    ..Default::default()
                },
            );
            key
        };
        let ns = self.namespaces.entry(uri.clone()).or_default();
        let local: Arc<str> = local.into();
        ns.locals.insert(local.clone(), id);
        self.names.push((uri, local));
        Ok((id, ns.id))
    }
}

/// Append-only UTF-8 buffer. Offsets and lengths count bytes.
#[derive(Debug, Default, Clone)]
pub struct BlobStore(String);

impl BlobStore {
    pub fn append(&mut self, text: &str) -> Result<(u64, u32), BuildError> {
        let len = u32::try_from(text.len()).map_err(|_| BuildError::ValueTooLong)?;
        let offset = self.0.len() as u64;
        self.0
            .try_reserve(text.len())
            .map_err(|_| BuildError::BlobFull)?;
        self.0.push_str(text);
        Ok((offset, len))
    }

    /// Rejects overflow, out-of-bounds spans and split UTF-8 code points.
    pub fn get(&self, offset: u64, byte_len: u32) -> Option<&str> {
        let start = usize::try_from(offset).ok()?;
        self.0.get(start..start.checked_add(byte_len as usize)?)
    }
}

#[derive(Debug, Default, Clone)]
struct Storage {
    // XDM copies can have a parent without inheriting its namespaces.
    namespace_boundaries: std::collections::HashSet<usize>,
    // Literal children and stripped subtree copies see their parent's
    // declarations, but not prefixes inferred solely from its own names.
    declarations_only: std::collections::HashSet<usize>,
    declarations: std::collections::BTreeMap<usize, std::collections::BTreeMap<String, String>>,
    names: NameDictionary,
    prefixes: HashMap<usize, Arc<str>>,
    blobs: BlobStore,
}

/// Owns the dictionaries and external values referenced by one node table.
#[derive(Debug)]
pub struct Document {
    // Process-local creation order, independent of persistent IDs and addresses.
    pub(crate) tree_order: u64,
    // Snapshot-local validated types, stored independently of the node records.
    pub(crate) annotations: Option<Arc<crate::schema::Validated>>,
    identity: snapshot::Identity,
    table: NodeTable,
    storage: Storage,
}

fn next_tree_order() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl Document {
    pub(crate) fn detached_snapshot(&self) -> Self {
        let mut storage = self.storage.clone();
        if let Some(bytes) = self.table.mapped_blobs() {
            storage.blobs =
                BlobStore(String::from_utf8(bytes.to_vec()).expect("validated UTF-8 blobs"));
        }
        Self {
            tree_order: next_tree_order(),
            annotations: self.annotations.clone(),
            identity: self.identity.clone(),
            table: NodeTable::owned(self.table.records().to_vec()),
            storage,
        }
    }

    pub fn table(&self) -> &NodeTable {
        &self.table
    }
    pub(crate) fn inherits_namespaces(&self, pre: usize) -> bool {
        !self.storage.namespace_boundaries.contains(&pre)
    }
    pub(crate) fn inherits_declarations_only(&self, pre: usize) -> bool {
        self.storage.declarations_only.contains(&pre)
    }
    // Closest binding first, including bindings required by expanded names
    // even when a copy discarded the original XML declarations.
    pub(crate) fn namespace_scope(&self, pre: usize) -> impl Iterator<Item = (&str, &str)> {
        self.namespace_scope_with_names(pre, true)
    }
    pub(crate) fn namespace_scope_with_names(
        &self,
        pre: usize,
        own_names: bool,
    ) -> impl Iterator<Item = (&str, &str)> {
        std::iter::successors(Some((pre, own_names)), move |&(i, _)| {
            if !self.inherits_namespaces(i) {
                return None;
            }
            Some((self.table().parent(i)?, !self.inherits_declarations_only(i)))
        })
        .filter(move |&(i, _)| matches!(self.table().records()[i].kind(), NodeKind::Element(_)))
        .flat_map(move |(el, include_names)| {
            let end = if include_names {
                self.table().attributes(el).map_or(el, |r| r.end)
            } else {
                el
            };
            let names = (el..end).filter_map(move |i| {
                let name = self.name(i)?;
                (i == el || !name.prefix.is_empty()).then_some((name.prefix, name.uri))
            });
            self.declarations(el).chain(names)
        })
    }
    pub(crate) fn declarations(&self, pre: usize) -> impl Iterator<Item = (&str, &str)> {
        self.storage
            .declarations
            .get(&pre)
            .into_iter()
            .flatten()
            .map(|(k, v)| (k.as_str(), v.as_str()))
    }
    pub fn names(&self) -> &NameDictionary {
        &self.storage.names
    }

    pub fn name(&self, pre: usize) -> Option<Name<'_>> {
        let id = match self.table.records().get(pre)?.kind() {
            NodeKind::Element(id)
            | NodeKind::Value(
                ValueKind::Namespace(id)
                | ValueKind::Attribute(id)
                | ValueKind::ProcessingInstruction(id),
            ) => id,
            _ => return None,
        };
        let (uri, local) = self.names().resolve(id)?;
        let prefix = self.storage.prefixes.get(&pre).map_or("", AsRef::as_ref);
        Some(Name { uri, local, prefix })
    }

    fn blob_bytes(&self) -> &[u8] {
        self.table
            .mapped_blobs()
            .unwrap_or(self.storage.blobs.0.as_bytes())
    }

    pub fn value(&self, pre: usize) -> Option<&str> {
        match self.table.records().get(pre)?.value()? {
            Value::Inline(s) => Some(s),
            Value::External { offset, byte_len } => {
                let start = usize::try_from(offset).ok()?;
                let end = start.checked_add(byte_len as usize)?;
                std::str::from_utf8(self.blob_bytes().get(start..end)?).ok()
            }
        }
    }
}

/// Accepts resolved names in XML event order. The importer validates XML
/// syntax and namespace bindings before passing names to this builder.
#[derive(Debug, Default)]
pub struct DocumentBuilder {
    table: TableBuilder,
    storage: Storage,
    prefixes: std::collections::HashSet<Arc<str>>,
}

pub(crate) fn valid_declaration(prefix: &str, uri: &str) -> bool {
    (prefix.is_empty() || (crate::import::ncname(prefix) && !uri.is_empty()))
        && prefix != "xmlns"
        && uri != "http://www.w3.org/2000/xmlns/"
        && (prefix == "xml") == (uri == "http://www.w3.org/XML/1998/namespace")
        && crate::import::valid_chars(uri).is_ok()
}
impl DocumentBuilder {
    pub(crate) fn next_pre(&self) -> usize {
        self.table.next_pre()
    }

    pub(crate) fn fragment() -> Self {
        let mut builder = Self::default();
        builder.table.fragment = true;
        builder
    }
    fn intern(&mut self, name: Name<'_>) -> Result<(u32, u16), BuildError> {
        if name.uri.is_empty() && !name.prefix.is_empty() {
            return Err(BuildError::InvalidName);
        }
        self.storage.names.intern(name.uri, name.local)
    }

    fn remember_prefix(&mut self, pre: usize, prefix: &str) {
        if !prefix.is_empty() {
            let shared = self.prefixes.get(prefix).cloned().unwrap_or_else(|| {
                let key: Arc<str> = prefix.into();
                self.prefixes.insert(key.clone());
                key
            });
            self.storage.prefixes.insert(pre, shared);
        }
    }

    // Namespace fixup may change a QName's prefix without changing its expanded name.
    pub(crate) fn replace_prefix(&mut self, pre: usize, old: &str, new: &str) {
        if self.storage.prefixes.get(&pre).map_or("", AsRef::as_ref) == old {
            self.remember_prefix(pre, new);
        }
    }

    pub(crate) fn inherit_declarations_only(&mut self, pre: usize) {
        self.storage.declarations.entry(pre).or_default();
        self.storage.declarations_only.insert(pre);
    }

    pub(crate) fn isolate_namespaces(&mut self, pre: usize) {
        self.storage.declarations.entry(pre).or_default();
        self.storage.namespace_boundaries.insert(pre);
    }

    pub(crate) fn declare(
        &mut self,
        pre: usize,
        prefix: &str,
        uri: &str,
    ) -> Result<(), BuildError> {
        if !valid_declaration(prefix, uri)
            || self
                .storage
                .declarations
                .entry(pre)
                .or_default()
                .insert(prefix.into(), uri.into())
                .is_some()
        {
            return Err(BuildError::InvalidName);
        }
        Ok(())
    }
    pub fn start_element(&mut self, name: Name<'_>) -> Result<usize, BuildError> {
        let (id, ns) = self.intern(name)?;
        let pre = self.table.start_element(id, ns)?;
        self.remember_prefix(pre, name.prefix);
        Ok(pre)
    }

    pub fn attribute(&mut self, name: Name<'_>, text: &str) -> Result<usize, BuildError> {
        let (id, _) = self.intern(name)?;
        // Apply XML ID normalization to imported and constructed attributes alike.
        let normalized;
        let text = if name.local == "id" && name.uri == "http://www.w3.org/XML/1998/namespace" {
            normalized = text.split_ascii_whitespace().collect::<Vec<_>>().join(" ");
            &normalized
        } else {
            text
        };
        let pre = self.push(ValueKind::Attribute(id), text)?;
        self.remember_prefix(pre, name.prefix);
        Ok(pre)
    }

    pub fn processing_instruction(
        &mut self,
        target: &str,
        data: &str,
    ) -> Result<usize, BuildError> {
        let (id, _) = self.intern(Name::unqualified(target))?;
        self.push(ValueKind::ProcessingInstruction(id), data)
    }

    pub(crate) fn namespace_node(&mut self, prefix: &str, uri: &str) -> Result<usize, BuildError> {
        let id = if prefix.is_empty() {
            0
        } else {
            self.intern(Name::unqualified(prefix))?.0
        };
        self.push(ValueKind::Namespace(id), uri)
    }

    pub fn text(&mut self, text: &str) -> Result<usize, BuildError> {
        self.push(ValueKind::Text, text)
    }

    pub fn comment(&mut self, text: &str) -> Result<usize, BuildError> {
        self.push(ValueKind::Comment, text)
    }

    fn push(&mut self, kind: ValueKind, text: &str) -> Result<usize, BuildError> {
        if text.len() <= Node32::INLINE_CAPACITY {
            return self.table.push_value(kind, Value::Inline(text));
        }
        let (offset, byte_len) = self.storage.blobs.append(text)?;
        let result = self
            .table
            .push_value(kind, Value::External { offset, byte_len });
        if result.is_err() {
            self.storage.blobs.0.truncate(offset as usize);
        }
        result
    }

    pub fn end_element(&mut self) -> Result<(), BuildError> {
        self.table.end_element()
    }

    pub fn finish(self) -> Result<Document, BuildError> {
        let table = self.table.finish()?;
        Ok(Document {
            tree_order: next_tree_order(),
            annotations: None,
            identity: snapshot::Identity::new(&table),
            table,
            storage: self.storage,
        })
    }
}
pub(crate) mod snapshot;

pub(crate) mod batch;
