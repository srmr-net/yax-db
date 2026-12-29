//! XML Schema component registry and declaration-based type annotations.
//! Compile and validate a subset of XML Schema.
mod derivation;
mod identity;
mod validate;
mod value;
pub use validate::ValidationError;
mod builtin;
mod compile;
mod compose;
use crate::{Document, NodeKind, NodeRef, ValueKind, query::QName};
pub(crate) use builtin::atomic_parent;
pub(crate) use compile::target_namespace;
use std::collections::HashMap;

pub const XSD: &str = "http://www.w3.org/2001/XMLSchema";

fn name(uri: &str, local: &str) -> QName {
    QName {
        uri: uri.into(),
        local: local.into(),
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SchemaError {
    #[error("cannot parse XML Schema: {0}")]
    Xml(#[from] crate::ImportError),
    #[error("invalid schema: {0}")]
    Invalid(String),
    #[error("unsupported schema component: {0}")]
    Unsupported(String),
}

/// Registry-local handle. Anonymous types also have an ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TypeId(usize);

#[derive(Debug, Clone)]
pub struct Declaration {
    pub(crate) reference: bool,
    constraints: Vec<QName>,
    prohibited: bool,
    abstract_decl: bool,
    block: u8,
    exclusions: u8,
    pub name: QName,
    pub type_id: TypeId,
    pub required: bool,
    pub nillable: bool,
    pub default: Option<String>,
    pub fixed: Option<String>,
    pub(crate) namespaces: HashMap<String, String>,
}

#[derive(Debug, Clone)]
pub struct Particle {
    pub min: usize,
    /// None means unbounded.
    pub max: Option<usize>,
    pub term: Term,
}

#[derive(Debug, Clone)]
pub enum Term {
    Any(Wildcard),
    Element(Declaration),
    Sequence(Vec<Particle>),
    Choice(Vec<Particle>),
    All(Vec<Particle>),
}

#[derive(Debug, Clone, Default)]
pub struct TypeDefinition {
    pub name: Option<QName>,
    pub base: Option<TypeId>,
    anonymous_key: Option<String>,
    pub complex: bool,
    pub mixed: bool,
    pub list_item: Option<TypeId>,
    pub union_members: Vec<TypeId>,
    pub facets: Vec<(String, String)>,
    pub(crate) facet_namespaces: Vec<HashMap<String, String>>,
    pub content: Option<Particle>,
    pub attributes: Vec<Declaration>,
    pub(crate) attribute_wildcard: Option<Wildcard>,
    pub(crate) restrict_content: bool,
    method: u8,
    exclusions: u8,
    block: u8,
    abstract_type: bool,
    simple_content: bool,
    inline_value: Option<TypeId>,
    fixed_facets: std::collections::HashSet<String>,
}

// qual:api
#[derive(Debug, Clone)]
pub struct Notation {
    pub public: String,
    pub system: Option<String>,
}

#[derive(Debug, Clone)]
pub struct SchemaRegistry {
    pub(crate) targets: std::collections::HashSet<String>,
    groups: HashMap<(bool, QName), (std::sync::Arc<compile::Source>, usize)>,
    group_types: HashMap<(u64, usize), TypeId>,
    original_groups: HashMap<(u64, usize), (std::sync::Arc<compile::Source>, usize)>,
    locations: HashMap<(String, String), String>,
    notations: HashMap<QName, Notation>,
    constraints: HashMap<QName, identity::Constraint>,
    types: Vec<TypeDefinition>,
    names: HashMap<QName, TypeId>,
    elements: HashMap<QName, Declaration>,
    pub(crate) substitutions: HashMap<QName, QName>,
    attributes: HashMap<QName, Declaration>,
}

impl Default for SchemaRegistry {
    fn default() -> Self {
        let mut r = Self {
            targets: Default::default(),
            groups: HashMap::new(),
            group_types: HashMap::new(),
            original_groups: HashMap::new(),
            locations: HashMap::new(),
            notations: HashMap::new(),
            constraints: HashMap::new(),
            types: vec![],
            names: HashMap::new(),
            elements: HashMap::new(),
            substitutions: HashMap::new(),
            attributes: HashMap::new(),
        };
        let builtins = "anyType anySimpleType anyAtomicType untypedAtomic string boolean decimal float double duration dateTime time date gYearMonth gYear gMonthDay gDay gMonth hexBinary base64Binary anyURI QName NOTATION normalizedString token language Name NCName ID IDREF ENTITY NMTOKEN NMTOKENS IDREFS ENTITIES integer nonPositiveInteger negativeInteger long int short byte nonNegativeInteger unsignedLong unsignedInt unsignedShort unsignedByte positiveInteger dateTimeStamp dayTimeDuration yearMonthDuration";
        for local in builtins.split_whitespace() {
            let q = name(XSD, local);
            r.names.insert(q.clone(), TypeId(r.types.len()));
            r.types.push(TypeDefinition {
                name: Some(q),
                complex: local == "anyType",
                ..Default::default()
            });
        }
        for local in builtins.split_whitespace().skip(1) {
            let parent = match local {
                "anySimpleType" => "anyType",
                "anyAtomicType" | "NMTOKENS" | "IDREFS" | "ENTITIES" => "anySimpleType",
                _ => match atomic_parent(local) {
                    None | Some("numeric") => "anyAtomicType",
                    Some(p) => p,
                },
            };
            let id = r.names[&name(XSD, local)];
            r.types[id.0].base = Some(r.names[&name(XSD, parent)]);
        }
        for (list, item) in [
            ("NMTOKENS", "NMTOKEN"),
            ("IDREFS", "IDREF"),
            ("ENTITIES", "ENTITY"),
        ] {
            let id = r.names[&name(XSD, list)];
            r.types[id.0].list_item = r.type_id(XSD, item);
        }
        r
    }
}

impl SchemaRegistry {
    /// Compile one schema atomically. References can use previously loaded
    /// namespaces. No external resources are fetched.
    pub fn load_xsd(&mut self, xml: &str) -> Result<(), SchemaError> {
        self.load_schema(xml, None)
    }
    // qual:api
    /// Check the catalog's expected target namespace before publishing any components.
    pub fn load_xsd_for_namespace(&mut self, xml: &str, uri: &str) -> Result<(), SchemaError> {
        self.load_schema(xml, Some(uri))
    }
    fn load_schema(&mut self, xml: &str, expected: Option<&str>) -> Result<(), SchemaError> {
        self.load_sources(
            vec![(String::new(), xml.into(), expected.map(str::to_owned))],
            &[],
            |_| None,
        )
    }

    pub fn type_id(&self, uri: &str, local: &str) -> Option<TypeId> {
        self.names.get(&name(uri, local)).copied()
    }
    pub fn definition(&self, id: TypeId) -> Option<&TypeDefinition> {
        self.types.get(id.0)
    }
    // qual:api
    pub fn notation(&self, uri: &str, local: &str) -> Option<&Notation> {
        self.notations.get(&name(uri, local))
    }
    pub fn element(&self, uri: &str, local: &str) -> Option<&Declaration> {
        self.elements.get(&name(uri, local))
    }
    pub fn attribute(&self, uri: &str, local: &str) -> Option<&Declaration> {
        self.attributes.get(&name(uri, local))
    }
    pub fn derives_from(&self, mut id: TypeId, base: TypeId) -> bool {
        while let Some(t) = self.definition(id) {
            if id == base {
                return true;
            }
            let Some(parent) = t.base else { break };
            id = parent;
        }
        false
    }

    // qual:api
    /// Infer declared types by expanded name and parent type. Missing or
    /// ambiguous declarations remain untyped. No validity claim is made.
    pub fn annotate<'a>(&'a self, doc: &'a Document) -> Annotations<'a> {
        let mut result = Annotations {
            registry: self,
            doc,
            types: HashMap::new(),
            validated: None,
        };
        for (pre, node) in doc.table().records().iter().enumerate() {
            let attr = match node.kind() {
                NodeKind::Element(_) => false,
                NodeKind::Value(ValueKind::Attribute(_)) => true,
                _ => continue,
            };
            let Some(n) = doc.name(pre) else { continue };
            let q = name(n.uri, n.local);
            let Some(parent) = doc.table().parent(pre) else {
                continue;
            };
            let id = if parent == 0 && !attr {
                self.elements.get(&q).map(|d| d.type_id)
            } else {
                result
                    .type_id(parent)
                    .and_then(|id| self.member(id, &q, attr))
            };
            if let Some(id) = id {
                result.types.insert(pre, id);
            }
        }
        result
    }

    fn member(&self, mut id: TypeId, q: &QName, attr: bool) -> Option<TypeId> {
        let mut found = None;
        loop {
            let t = self.definition(id)?;
            if attr {
                if let Some(a) = t.attributes.iter().find(|a| a.name == *q) {
                    return (!a.prohibited).then_some(a.type_id);
                }
            } else {
                let mut stack: Vec<_> = t.content.iter().collect();
                while let Some(p) = stack.pop() {
                    match &p.term {
                        Term::Element(d) if d.name == *q => {
                            if found.is_some_and(|f| f != d.type_id) {
                                return None;
                            }
                            found = Some(d.type_id);
                        }
                        Term::Element(_) | Term::Any(_) => (),
                        Term::Sequence(v) | Term::Choice(v) | Term::All(v) => stack.extend(v),
                    }
                }
            }
            if !attr && t.restrict_content {
                return found;
            }
            let Some(base) = t.base else { return found };
            id = base;
        }
    }
}

/// Sparse side table bound to exactly one immutable document and registry.
#[derive(Debug)]
pub struct Annotations<'a> {
    registry: &'a SchemaRegistry,
    pub(crate) doc: &'a Document,
    types: HashMap<usize, TypeId>,
    pub(crate) validated: Option<std::sync::Arc<Validated>>,
}
impl<'a> Annotations<'a> {
    pub fn type_id(&self, pre: usize) -> Option<TypeId> {
        self.types.get(&pre).copied()
    }
    pub fn node_type(&self, node: NodeRef) -> Option<&'a TypeDefinition> {
        self.registry
            .definition(self.type_id(self.doc.resolve(node)?)?)
    }
}

fn namespaces(doc: &Document, pre: usize) -> HashMap<String, String> {
    let mut ns = HashMap::from([("xml".into(), "http://www.w3.org/XML/1998/namespace".into())]);
    for (p, u) in doc.namespace_scope(pre) {
        ns.entry(p.into()).or_insert_with(|| u.into());
    }
    ns
}

#[derive(Debug, Default)]
pub(crate) struct Validated {
    pub values: HashMap<usize, Vec<crate::query::Atomic>>,
    pub defaults: HashMap<usize, Defaults>,
    pub nil: std::collections::HashSet<usize>,
    pub empty_content: std::collections::HashSet<usize>,
    pub unavailable: std::collections::HashSet<usize>,
    pub types: HashMap<usize, std::sync::Arc<[String]>>,
}
pub(crate) fn type_key(q: &QName) -> String {
    if q.uri == XSD {
        q.local.clone()
    } else {
        format!("Q{{{}}}{}", q.uri, q.local)
    }
}
impl<'a> Annotations<'a> {
    // qual:api
    /// Return a query node only for a successfully validated snapshot.
    pub fn validated_node(&self, pre: usize) -> Option<crate::query::Node<'a>> {
        let types = self.validated.clone()?;
        Some(crate::query::Node::stored(self.doc, pre)?.with_types(types))
    }
}
impl SchemaRegistry {
    pub(crate) fn annotation_key(&self, id: TypeId) -> String {
        self.types[id.0]
            .name
            .as_ref()
            .map(type_key)
            .unwrap_or_else(|| {
                self.types[id.0]
                    .anonymous_key
                    .clone()
                    .expect("anonymous component key")
            })
    }
}

#[derive(Debug, Default)]
pub(crate) struct Defaults {
    pub attributes: Vec<(QName, String)>,
    pub text: Option<String>,
}

impl SchemaRegistry {
    /// Install the local schema for XML results of XPath functions.
    pub fn load_function_schema(&mut self) -> Result<(), SchemaError> {
        self.load_xsd(include_str!("schema/functions.xsd"))
    }
    pub(crate) fn functions() -> &'static Self {
        static REGISTRY: std::sync::OnceLock<SchemaRegistry> = std::sync::OnceLock::new();
        REGISTRY.get_or_init(|| {
            let mut r = Self::default();
            r.load_function_schema().expect("embedded function schema");
            r
        })
    }
}

impl SchemaRegistry {
    pub(crate) fn substitutes(&self, member: &QName, head: &QName) -> bool {
        let mut next = self.substitutions.get(member);
        while let Some(q) = next {
            if q == head {
                let decl = &self.elements[head];
                return decl.block & derivation::SUBSTITUTION == 0
                    && self.permitted(self.elements[member].type_id, decl.type_id, decl.block);
            }
            next = self.substitutions.get(q)
        }
        false
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Process {
    Strict,
    Lax,
    Skip,
}
#[derive(Clone, Debug)]
pub struct Wildcard {
    namespaces: NamespaceConstraint,
    process: Process,
}
#[derive(Clone, Debug)]
enum NamespaceConstraint {
    Any,
    Other(String),
    OneOf(Vec<String>),
}
impl Wildcard {
    fn accepts(&self, uri: &str) -> bool {
        match &self.namespaces {
            NamespaceConstraint::Any => true,
            NamespaceConstraint::Other(target) => !uri.is_empty() && target != uri,
            NamespaceConstraint::OneOf(uris) => uris.iter().any(|u| u == uri),
        }
    }
}
