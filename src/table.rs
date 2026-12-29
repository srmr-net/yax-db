use crate::{Node32, NodeKind, Value, ValueKind};

/// Immutable preorder records for one document. Positions are zero-based.
#[derive(Debug)]
pub struct NodeTable(Backing);

#[derive(Debug)]
enum Backing {
    Owned(Vec<Node32>),
    Mapped(crate::storage::snapshot::Mapping),
}

impl NodeTable {
    pub fn records(&self) -> &[Node32] {
        match &self.0 {
            Backing::Owned(nodes) => nodes,
            Backing::Mapped(map) => map.records(),
        }
    }

    pub(crate) fn owned(nodes: Vec<Node32>) -> Self {
        Self(Backing::Owned(nodes))
    }

    pub(crate) fn mapped(map: crate::storage::snapshot::Mapping) -> Self {
        Self(Backing::Mapped(map))
    }

    pub(crate) fn mapped_blobs(&self) -> Option<&[u8]> {
        match &self.0 {
            Backing::Owned(_) => None,
            Backing::Mapped(map) => Some(map.blobs()),
        }
    }

    pub fn parent(&self, pre: usize) -> Option<usize> {
        let dist = self.records().get(pre)?.parent_distance();
        if dist == 0 {
            return None;
        }
        pre.checked_sub(dist as usize)
    }

    fn end(&self, pre: usize) -> Option<usize> {
        Some(pre + self.records().get(pre)?.subtree_size() as usize)
    }

    pub fn attributes(&self, pre: usize) -> Option<std::ops::Range<usize>> {
        let count = self.records().get(pre)?.attribute_count() as usize;
        Some(pre + 1..pre + 1 + count)
    }

    pub fn first_child(&self, pre: usize) -> Option<usize> {
        let child = self.attributes(pre)?.end;
        (child < self.end(pre)?).then_some(child)
    }

    /// Skip the whole subtree. Attributes have no siblings on the child axis.
    pub fn next_sibling(&self, pre: usize) -> Option<usize> {
        let parent = self.parent(pre)?;
        if self.attributes(parent)?.contains(&pre) {
            return None;
        }
        let next = self.end(pre)?;
        (next < self.end(parent)?).then_some(next)
    }

    /// Descendants in document order, excluding attributes at every depth.
    pub fn descendants(&self, pre: usize) -> Option<impl Iterator<Item = usize> + '_> {
        let end = self.end(pre)?;
        Some((pre + 1..end).filter(|&i| {
            !matches!(
                self.records()[i].kind(),
                NodeKind::Value(ValueKind::Attribute(_))
            )
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuildError {
    MissingRoot,
    MultipleRoots,
    UnexpectedEnd,
    UnclosedElement,
    MisplacedAttribute,
    TopLevelText,
    TooManyAttributes,
    TableFull,
    InlineTooLong,
    InvalidName,
    TooManyNames,
    TooManyNamespaces,
    ValueTooLong,
    BlobFull,
}

/// Append records in XML event order. IDs initially equal preorder positions.
/// The importer is responsible for XML names and attribute uniqueness.
#[derive(Debug)]
pub struct TableBuilder {
    nodes: Vec<Node32>,
    open: Vec<usize>,
    has_root: bool,
    pub(crate) fragment: bool,
}

impl Default for TableBuilder {
    fn default() -> Self {
        Self {
            nodes: vec![Node32::document()],
            open: vec![0],
            has_root: false,
            fragment: false,
        }
    }
}

impl TableBuilder {
    pub(crate) fn next_pre(&self) -> usize {
        self.nodes.len()
    }

    pub(crate) fn assign_id(&mut self, pre: usize, id: u64) {
        self.nodes[pre].set_id(id);
    }

    fn position(&self) -> Result<(usize, usize), BuildError> {
        let pre = self.nodes.len();
        if pre >= u32::MAX as usize {
            return Err(BuildError::TableFull);
        }
        let &parent = self.open.last().ok_or(BuildError::UnexpectedEnd)?;
        Ok((pre, parent))
    }

    pub fn start_element(&mut self, name_id: u32, namespace_id: u16) -> Result<usize, BuildError> {
        let (pre, parent) = self.position()?;
        if parent == 0 && self.has_root && !self.fragment {
            return Err(BuildError::MultipleRoots);
        }
        self.has_root = true;
        self.nodes.push(Node32::element(
            pre as u64,
            (pre - parent) as u32,
            name_id,
            namespace_id,
        ));
        self.open.push(pre);
        Ok(pre)
    }

    pub fn push_value(&mut self, kind: ValueKind, value: Value<'_>) -> Result<usize, BuildError> {
        let (pre, parent) = self.position()?;
        let node = Node32::new(pre as u64, (pre - parent) as u32, kind, value)
            .ok_or(BuildError::InlineTooLong)?;
        match kind {
            ValueKind::Namespace(_) if !self.fragment || parent != 0 => {
                return Err(BuildError::InvalidName);
            }
            ValueKind::Attribute(_) => {
                let count = self.nodes[parent].attribute_count();
                if parent == 0 || pre - parent != 1 + count as usize {
                    return Err(BuildError::MisplacedAttribute);
                }
                self.nodes[parent].set_attribute_count(
                    count.checked_add(1).ok_or(BuildError::TooManyAttributes)?,
                );
            }
            ValueKind::Text if parent == 0 && !self.fragment => {
                return Err(BuildError::TopLevelText);
            }
            _ => {}
        }
        self.nodes.push(node);
        Ok(pre)
    }

    pub fn end_element(&mut self) -> Result<(), BuildError> {
        if self.open.len() <= 1 {
            return Err(BuildError::UnexpectedEnd);
        }
        let Some(pre) = self.open.pop() else {
            return Err(BuildError::UnexpectedEnd);
        };
        let size = self.nodes.len() - pre;
        self.nodes[pre].set_size(size as u32);
        Ok(())
    }

    pub fn finish(mut self) -> Result<NodeTable, BuildError> {
        if !self.has_root && !self.fragment {
            return Err(BuildError::MissingRoot);
        }
        if self.open.len() != 1 {
            return Err(BuildError::UnclosedElement);
        }
        let size = self.nodes.len();
        self.nodes[0].set_size(size as u32);
        Ok(NodeTable::owned(self.nodes))
    }
}
