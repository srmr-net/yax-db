//! XDM items and the materialized sequence type returned by Query::evaluate.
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
    BigInteger(super::BigInt),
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
    pub(crate) restrictions: std::sync::Arc<[String]>,
    pub(super) lexical: String,
    pub(super) primitive: Option<Box<Atomic>>,
}
impl Atomic {
    /// XML Schema local type name, including derived types.
    pub fn type_name(&self) -> &str {
        match self {
            Self::String(_) => "string",
            Self::UntypedAtomic(_) => "untypedAtomic",
            Self::Integer(_) | Self::BigInteger(_) => "integer",
            Self::Decimal(_) => "decimal",
            Self::Double(_) => "double",
            Self::Boolean(_) => "boolean",
            Self::QName(_) => "QName",
            Self::Schema(s) => &s.name,
        }
    }
    pub(super) fn matches_type(&self, target: &str) -> bool {
        super::types::subtype(self.type_name(), target)
            || matches!(self,Self::Schema(s) if s.restrictions.iter().any(|x|x==target))
    }
    pub(crate) fn restricted(self, names: std::sync::Arc<[String]>) -> Self {
        let mut atom = if matches!(self, Self::Schema(_)) {
            self
        } else {
            let name = self.type_name().to_owned();
            super::schema::derived(&name, self.string_value(), Some(self))
        };
        if let Self::Schema(s) = &mut atom {
            s.restrictions = names;
        }
        atom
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
        const ZERO_F64: f64 = 0.0;
        const SCIENTIFIC_MIN: f64 = 1e-6;
        const SCIENTIFIC_MAX: f64 = 1e6;
        match self {
            Self::String(s) | Self::UntypedAtomic(s) => s.clone(),
            Self::Integer(n) => n.to_string(),
            Self::BigInteger(n) => n.to_string(),
            Self::Decimal(n) => n.normalize().to_string(),
            Self::Boolean(b) => b.to_string(),
            Self::Double(n) if n.is_infinite() => {
                if n.is_sign_negative() { "-INF" } else { "INF" }.into()
            }
            Self::Double(n)
                if n.is_finite()
                    && *n != ZERO_F64
                    && !(SCIENTIFIC_MIN..SCIENTIFIC_MAX).contains(&n.abs()) =>
            {
                let fmt = format!("{n:E}");
                if let Some((m, e)) = fmt.split_once('E') {
                    format!("{m}{}E{e}", if m.contains('.') { "" } else { ".0" })
                } else {
                    fmt
                }
            }
            Self::Double(n) => n.to_string(),
            Self::Schema(s) => s.lexical.clone(),
            Self::QName(n) => n.local.clone(),
        }
    }
}

// qual:api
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

#[derive(Debug, Clone)]
enum Tree<'a> {
    Borrowed(&'a Document),
    Resolved(std::sync::Arc<Document>, std::sync::Arc<str>),
    // A function result must outlive the evaluation that created it.
    Generated(std::sync::Arc<Document>, Option<std::sync::Arc<str>>),
}

/// Identity is local to a particular live tree, even across identical snapshots.
#[derive(Clone, Debug)]
pub struct Node<'a> {
    tree: Tree<'a>,
    pub(super) types: Option<std::sync::Arc<crate::schema::Validated>>,
    pre: usize,
    stored: bool,
    root: usize,
}
impl PartialEq for Node<'_> {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self.document(), other.document())
            && self.pre == other.pre
            && self.stored == other.stored
    }
}
impl Eq for Node<'_> {}
impl<'a> Node<'a> {
    pub(crate) fn with_types(mut self, types: std::sync::Arc<crate::schema::Validated>) -> Self {
        self.types = Some(types);
        self
    }
    pub(super) fn matches_annotation(&self, pre: usize, ty: &str, attr: bool) -> bool {
        if let Some(t) = &self.types
            && let Some(names) = t.types.get(&pre)
        {
            return names.iter().any(|s| {
                s == ty || ty == "numeric" && matches!(s.as_str(), "decimal" | "float" | "double")
            });
        }
        if attr {
            matches!(
                ty,
                "untypedAtomic" | "anyAtomicType" | "anySimpleType" | "anyType"
            )
        } else {
            matches!(ty, "untyped" | "anyType")
        }
    }
    pub(super) fn nilled(&self) -> bool {
        self.types
            .as_ref()
            .is_some_and(|t| t.nil.contains(&self.pre))
    }
    pub(super) fn typed_values(&self) -> Option<&[Atomic]> {
        self.types
            .as_ref()?
            .values
            .get(&self.pre)
            .map(Vec::as_slice)
    }
    pub fn stored(doc: &'a Document, pre: usize) -> Option<Self> {
        doc.table().records().get(pre)?;
        Some(Self {
            types: doc.annotations.clone(),
            tree: Tree::Borrowed(doc),
            pre,
            stored: true,
            root: 0,
        })
    }
    pub(super) fn resolved(doc: Document, uri: &str) -> Self {
        Self {
            types: doc.annotations.clone(),
            tree: Tree::Resolved(doc.into(), uri.into()),
            pre: 0,
            root: 0,
            stored: false,
        }
    }
    pub(super) fn resolved_uri(&self) -> Option<&str> {
        match &self.tree {
            Tree::Resolved(_, uri) => Some(uri),
            _ => None,
        }
    }
    pub(super) fn generated(doc: Document, pre: usize) -> Self {
        Self {
            types: None,
            tree: Tree::Generated(std::sync::Arc::new(doc), None),
            pre,
            root: pre,
            stored: false,
        }
    }
    pub(super) fn with_base(mut self, base: Option<std::sync::Arc<str>>) -> Self {
        if let Tree::Generated(_, slot) = &mut self.tree {
            *slot = base
        }
        self
    }
    pub(super) fn base(&self) -> Option<&str> {
        match &self.tree {
            Tree::Resolved(_, uri) => Some(uri),
            Tree::Generated(_, base) => base.as_deref(),
            _ => None,
        }
    }
    pub(super) fn order_key(&self) -> (u64, usize) {
        (self.document().tree_order, self.pre)
    }
    pub(super) fn is_constructed(&self) -> bool {
        matches!(self.tree, Tree::Generated(..))
    }
    pub(super) fn detached_root(&self) -> Self {
        Self {
            root: self.pre,
            ..self.clone()
        }
    }
    pub(super) fn root_pre(&self) -> usize {
        self.root
    }
    pub fn pre(&self) -> usize {
        self.pre
    }
    pub fn reference(&self) -> Option<NodeRef> {
        if self.stored {
            self.document().node_ref(self.pre)
        } else {
            None
        }
    }
    /// Write a standalone XML fragment, including inherited namespaces.
    pub fn write_xml(&self, out: impl std::io::Write) -> std::io::Result<()> {
        self.document().write_subtree(self.pre, out)
    }
    pub fn kind(&self) -> NodeKind {
        self.document().table().records()[self.pre].kind()
    }
    pub(super) fn borrowed(&self) -> Option<&'a Document> {
        match self.tree {
            Tree::Borrowed(doc) => Some(doc),
            Tree::Generated(..) | Tree::Resolved(..) => None,
        }
    }
    pub(super) fn document(&self) -> &Document {
        match &self.tree {
            Tree::Borrowed(doc) => doc,
            Tree::Generated(doc, _) | Tree::Resolved(doc, _) => doc,
        }
    }
    pub(super) fn at(&self, pre: usize) -> Self {
        Self {
            pre,
            ..self.clone()
        }
    }
    pub fn string_value(&self) -> String {
        if self.kind() == NodeKind::Value(ValueKind::Text) {
            let records = self.document().table().records();
            return std::iter::successors(Some(self.pre), |&p| {
                self.document().table().next_sibling(p)
            })
            .take_while(|&p| records[p].kind() == self.kind())
            .filter_map(|p| self.document().value(p))
            .collect();
        }
        if let Some(v) = self.document().value(self.pre) {
            return v.into();
        }
        self.document()
            .table()
            .descendants(self.pre)
            .into_iter()
            .flatten()
            .filter(|&i| {
                self.document().table().records()[i].kind() == NodeKind::Value(ValueKind::Text)
            })
            .filter_map(|i| self.document().value(i))
            .collect()
    }
}

pub type Sequence<'a> = Vec<Item<'a>>;
#[derive(Debug, Clone, PartialEq)]
pub enum Item<'a> {
    Function(super::FunctionItem<'a>),
    Node(Node<'a>),
    Atomic(Atomic),
}
impl Item<'_> {
    /// Render an item for the string API. Function items use EQName#arity
    /// for display only. XPath fn:string raises FOTY0014 for functions.
    pub fn string_value(&self) -> String {
        match self {
            Self::Function(f) => f.name().map_or_else(
                || format!("(anonymous-function)#{}", f.arity()),
                |n| format!("Q{{{}}}{}#{}", n.uri, n.local, f.arity()),
            ),
            Self::Node(n) => n.string_value(),
            Self::Atomic(a) => a.string_value(),
        }
    }
    /// Atomize a node, including empty and list-valued typed values.
    pub fn atomized_values(&self) -> Result<Vec<Atomic>, super::ErrorCode> {
        if let Self::Node(n) = self
            && let Some(values) = n.typed_values()
        {
            return Ok(values.to_vec());
        }
        self.atomize().map(|a| vec![a])
    }
    /// Atomize a singleton. Use atomized_values for list or nilled nodes.
    pub fn atomize(&self) -> Result<Atomic, super::ErrorCode> {
        Ok(match self {
            Self::Function(_) => return Err(super::ErrorCode::FOTY0013),
            Self::Atomic(a) => a.clone(),
            Self::Node(n)
                if n.types
                    .as_ref()
                    .is_some_and(|t| t.unavailable.contains(&n.pre)) =>
            {
                return Err(super::ErrorCode::FOTY0012);
            }
            Self::Node(n) if let Some(values) = n.typed_values() => match values {
                [v] => v.clone(),
                _ => return Err(super::ErrorCode::XPTY0004),
            },
            Self::Node(n) => match n.kind() {
                NodeKind::Value(
                    ValueKind::Namespace(_)
                    | ValueKind::Comment
                    | ValueKind::ProcessingInstruction(_),
                ) => Atomic::String(n.string_value()),
                _ => Atomic::UntypedAtomic(n.string_value()),
            },
        })
    }
}
