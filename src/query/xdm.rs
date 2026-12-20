//! Ordered, materialized sequences for the initial XDM subset.
use crate::{Document, NodeKind, NodeRef, ValueKind};
pub use rust_decimal::Decimal;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct QName {
    pub uri: String,
    pub local: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Atomic {
    String(String),
    UntypedAtomic(String),
    Integer(i64),
    Decimal(Decimal),
    Double(f64),
    Boolean(bool),
    QName(QName),
    /// Schema values retain their dynamic type and canonical lexical form.
    Schema(SchemaValue),
}

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaValue {
    pub(super) name: String,
    pub(super) lexical: String,
    pub(super) primitive: Option<Box<Atomic>>,
}
impl Atomic {
    /// XML Schema local type name, including derived types.
    pub fn type_name(&self) -> &str {
        match self {
            Self::String(_) => "string",
            Self::UntypedAtomic(_) => "untypedAtomic",
            Self::Integer(_) => "integer",
            Self::Decimal(_) => "decimal",
            Self::Double(_) => "double",
            Self::Boolean(_) => "boolean",
            Self::QName(_) => "QName",
            Self::Schema(s) => &s.name,
        }
    }
    pub fn primitive(&self) -> &Self {
        if let Self::Schema(s) = self
            && let Some(value) = s.primitive.as_deref()
        {
            return value;
        }
        self
    }
    pub(super) fn into_primitive(self) -> Self {
        match self {
            Self::Schema(SchemaValue {
                primitive: Some(v), ..
            }) => *v,
            other => other,
        }
    }

    pub fn string_value(&self) -> String {
        match self {
            Self::String(s) | Self::UntypedAtomic(s) => s.clone(),
            Self::Integer(n) => n.to_string(),
            Self::Decimal(n) => n.normalize().to_string(),
            Self::Boolean(b) => b.to_string(),
            Self::Double(n) if n.is_infinite() => {
                if n.is_sign_negative() { "-INF" } else { "INF" }.into()
            }
            Self::Double(n) if n.is_finite() && *n != 0.0 && !(1e-6..1e6).contains(&n.abs()) => {
                let fmt = format!("{n:E}");
                let (m, e) = fmt.split_once('E').unwrap();
                format!("{m}{}E{e}", if m.contains('.') { "" } else { ".0" })
            }
            Self::Double(n) => n.to_string(),
            Self::Schema(s) => s.lexical.clone(),
            Self::QName(n) => n.local.clone(),
        }
    }
}

/// A transient tree owns its records and never exposes persistent references.
pub struct ConstructedTree(Document);
impl ConstructedTree {
    pub fn new(doc: Document) -> Self {
        Self(doc)
    }
    pub fn node(&self, pre: usize) -> Option<Node<'_>> {
        Some(Node {
            stored: false,
            ..Node::stored(&self.0, pre)?
        })
    }
}

/// Identity is local to a particular live tree, even across identical snapshots.
#[derive(Clone, Copy, Debug)]
pub struct Node<'a> {
    doc: &'a Document,
    pre: usize,
    stored: bool,
}
impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.doc, other.doc) && self.pre == other.pre && self.stored == other.stored
    }
}
impl Eq for Node<'_> {}
impl<'a> Node<'a> {
    pub fn stored(doc: &'a Document, pre: usize) -> Option<Self> {
        doc.table().records().get(pre)?;
        Some(Self {
            doc,
            pre,
            stored: true,
        })
    }
    pub(super) fn order_key(self) -> (*const Document, usize) {
        (self.doc, self.pre)
    }
    pub fn pre(self) -> usize {
        self.pre
    }
    pub fn reference(self) -> Option<NodeRef> {
        if self.stored {
            self.doc.node_ref(self.pre)
        } else {
            None
        }
    }
    pub fn kind(self) -> NodeKind {
        self.doc.table().records()[self.pre].kind()
    }
    pub(super) fn document(self) -> &'a Document {
        self.doc
    }
    pub(super) fn at(self, pre: usize) -> Self {
        Self { pre, ..self }
    }
    pub fn string_value(self) -> String {
        if self.kind() == NodeKind::Value(ValueKind::Text) {
            let records = self.doc.table().records();
            return std::iter::successors(Some(self.pre), |&p| self.doc.table().next_sibling(p))
                .take_while(|&p| records[p].kind() == self.kind())
                .filter_map(|p| self.doc.value(p))
                .collect();
        }
        if let Some(v) = self.doc.value(self.pre) {
            return v.into();
        }
        self.doc
            .table()
            .descendants(self.pre)
            .unwrap()
            .filter(|&i| self.doc.table().records()[i].kind() == NodeKind::Value(ValueKind::Text))
            .filter_map(|i| self.doc.value(i))
            .collect()
    }
}

pub type Sequence<'a> = Vec<Item<'a>>;
#[derive(Debug, Clone, PartialEq)]
pub enum Item<'a> {
    Node(Node<'a>),
    Atomic(Atomic),
}
impl Item<'_> {
    pub fn string_value(&self) -> String {
        match self {
            Self::Node(n) => n.string_value(),
            Self::Atomic(a) => a.string_value(),
        }
    }
    pub fn atomize(&self) -> Atomic {
        match self {
            Self::Atomic(a) => a.clone(),
            Self::Node(n) => match n.kind() {
                NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_)) => {
                    Atomic::String(n.string_value())
                }
                _ => Atomic::UntypedAtomic(n.string_value()),
            },
        }
    }
}
