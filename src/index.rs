use crate::{Document, NodeKind, ValueKind};

use std::{collections::HashMap, sync::OnceLock};

#[derive(Debug, Default)]
struct Attributes<'a> {
    positions: Vec<u32>,
    values: OnceLock<HashMap<&'a str, Hits>>,
}

// Unique identifiers need no separate allocation for their posting list.
#[derive(Debug)]
enum Hits {
    One(u32),
    Many(Vec<u32>),
}

impl Hits {
    fn push(&mut self, pre: u32) {
        match self {
            Self::One(first) => *self = Self::Many(vec![*first, pre]),
            Self::Many(list) => list.push(pre),
        }
    }

    fn positions(&self) -> &[u32] {
        match self {
            Self::One(pre) => std::slice::from_ref(pre),
            Self::Many(list) => list,
        }
    }
}

/// Element names and attribute names occupy separate lookup domains.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NameKind {
    Element,
    Attribute,
}

impl NameKind {
    fn key(self, id: u32) -> NodeKind {
        match self {
            Self::Element => NodeKind::Element(id),
            Self::Attribute => NodeKind::Value(ValueKind::Attribute(id)),
        }
    }
}

/// An optional in-memory index of preorder positions for one immutable document.
/// Keys use expanded names, so different prefixes for the same URI match.
#[derive(Debug)]
pub struct NameIndex<'a> {
    doc: &'a Document,
    elements: Vec<Vec<u32>>,
    attributes: Vec<Attributes<'a>>,
}

impl Document {
    /// Build once and reuse across lookups. Dropping the index releases its storage.
    pub fn name_index(&self) -> NameIndex<'_> {
        let mut index = NameIndex {
            doc: self,
            elements: Vec::new(),
            attributes: Vec::new(),
        };
        for (pre, node) in self.table().records().iter().enumerate() {
            // Name IDs are dense and one-based. PRE fits in a u32.
            match node.kind() {
                NodeKind::Element(id) => slot(&mut index.elements, id).push(pre as u32),
                NodeKind::Value(ValueKind::Attribute(id)) => {
                    slot(&mut index.attributes, id).positions.push(pre as u32)
                }
                _ => {}
            }
        }
        index
    }

    // qual:api
    /// Find matching preorder positions without allocating an index.
    pub fn scan_name(
        &self,
        kind: NameKind,
        uri: &str,
        local: &str,
    ) -> impl Iterator<Item = usize> + '_ {
        let records = self.table().records();
        self.names()
            .lookup(uri, local)
            .into_iter()
            .flat_map(move |id| {
                let target = kind.key(id);
                records
                    .iter()
                    .enumerate()
                    .filter_map(move |(pre, node)| (node.kind() == target).then_some(pre))
            })
    }
}

fn slot<T: Default>(lists: &mut Vec<T>, id: u32) -> &mut T {
    if lists.len() < id as usize {
        lists.resize_with(id as usize, T::default);
    }
    &mut lists[id as usize - 1]
}

impl NameIndex<'_> {
    /// Iterate matches in document order without copying the stored positions.
    pub fn lookup(
        &self,
        kind: NameKind,
        uri: &str,
        local: &str,
    ) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.lookup_positions(kind, uri, local)
            .iter()
            .map(|&pre| pre as usize)
    }
    pub(crate) fn lookup_positions(&self, kind: NameKind, uri: &str, local: &str) -> &[u32] {
        self.doc
            .names()
            .lookup(uri, local)
            .and_then(|id| match kind {
                NameKind::Element => self.elements.get(id as usize - 1),
                NameKind::Attribute => self.attributes.get(id as usize - 1).map(|a| &a.positions),
            })
            .map_or(&[][..], Vec::as_slice)
    }

    /// Return attribute positions in document order for an exact UTF-8 value.
    /// The first lookup per expanded name builds a map borrowing the document's
    /// inline and external strings. Subsequent lookups reuse that map.
    pub fn lookup_attribute_value(
        &self,
        uri: &str,
        local: &str,
        value: &str,
    ) -> impl ExactSizeIterator<Item = usize> + '_ {
        self.lookup_attribute_value_positions(uri, local, value)
            .iter()
            .map(|&pre| pre as usize)
    }
    pub(crate) fn lookup_attribute_value_positions(
        &self,
        uri: &str,
        local: &str,
        value: &str,
    ) -> &[u32] {
        self.doc
            .names()
            .lookup(uri, local)
            .and_then(|id| self.attributes.get(id as usize - 1))
            .and_then(|attrs| {
                let values = attrs.values.get_or_init(|| {
                    let mut map = HashMap::<&str, Hits>::new();
                    for &pre in &attrs.positions {
                        let Some(text) = self.doc.value(pre as usize) else {
                            continue;
                        };
                        map.entry(text)
                            .and_modify(|hits| hits.push(pre))
                            .or_insert(Hits::One(pre));
                    }
                    map
                });
                values.get(value)
            })
            .map_or(&[][..], Hits::positions)
    }
}

#[cfg(test)]
impl NameIndex<'_> {
    pub(crate) fn has_value_index(&self, uri: &str, local: &str) -> bool {
        self.doc
            .names()
            .lookup(uri, local)
            .and_then(|id| self.attributes.get(id as usize - 1))
            .is_some_and(|attrs| attrs.values.get().is_some())
    }
}
