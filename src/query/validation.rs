//! Schema imports use only sources supplied by the host.
use super::{Arc, Bindings, CopyNamespaces, Document, ErrorCode, FN, StaticContext, XS, construct, functions, operators, schema, types};
use super::ErrorCode::{FORG0001, XPTY0004, XQDY0027, XQDY0061, XQDY0084, XQTY0030};
use crate::query::{Atomic, Item, Node, QName};
use crate::{
    NodeKind, ValueKind,
    schema::{SchemaRegistry, TypeId},
};

impl StaticContext {
    pub(super) fn import_schema(&mut self, uri: &str, hints: &[String]) -> Result<(), String> {
        if self.schemas.targets.contains(uri) || uri == XS {
            return Ok(());
        }
        if uri == FN && hints.is_empty() {
            return Arc::make_mut(&mut self.schemas)
                .load_function_schema()
                .map_err(|e| e.to_string());
        }
        let mut sources = vec![];
        if hints.is_empty() {
            sources.extend(
                self.schema_sources
                    .iter()
                    .filter(|(_, (ns, _))| ns == uri)
                    .map(|(loc, (_, xml))| (loc.clone(), xml.clone(), Some(uri.to_owned()))),
            );
        } else {
            for hint in hints {
                let location = functions::resolve_uri(hint, self.base_uri.as_deref())
                    .map_err(|_| "invalid schema location or missing base URI")?;
                if sources.iter().any(|(loc, _, _)| loc == &location) {
                    continue;
                }
                let source = if let Some((_, source)) = self.schema_sources.get(&location) {
                    source.clone()
                } else if let Some(resolve) = &self.schema_resolver
                    && let Ok(xml) = resolve(&location)
                {
                    Arc::from(xml)
                } else {
                    continue;
                };
                sources.push((location, source, Some(uri.to_owned())));
            }
        }
        if sources.is_empty() {
            return Err(format!("no schema registered for {uri}"));
        }
        let registered: Vec<_> = self
            .schema_sources
            .iter()
            .map(|(loc, (ns, _))| (loc.clone(), ns.clone()))
            .collect();
        Arc::make_mut(&mut self.schemas)
            .load_sources(sources, &registered, |location| {
                self.schema_sources
                    .get(location)
                    .map(|(_, xml)| xml.to_string())
                    .or_else(|| self.schema_resolver.as_ref()?(location).ok())
            })
            .map_err(|e| e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Mode {
    Strict,
    Lax,
    Type(TypeId),
    Untyped,
}
impl Mode {
    pub(super) fn evaluate<'a>(
        self,
        registry: &SchemaRegistry,
        input: &[Item<'a>],
    ) -> Result<Node<'a>, (ErrorCode, String)> {
        self.validate_node(registry, input, false)
    }
    pub(crate) fn validate_node<'a>(
        self,
        registry: &SchemaRegistry,
        input: &[Item<'a>],
        xslt: bool,
    ) -> Result<Node<'a>, (ErrorCode, String)> {
        let bad = || (XQTY0030, "validate requires one element or document".into());
        let [Item::Node(n)] = input else {
            return Err(bad());
        };
        if !matches!(n.kind(), NodeKind::Document | NodeKind::Element(_)) {
            return Err(bad());
        }
        let node = construct::copy_root(n, CopyNamespaces::default())
            .map_err(|_| (XQDY0027, "cannot copy validation operand".into()))?;
        let doc = node.document();
        let table = doc.table();
        let mut roots = std::iter::successors(table.first_child(0), |&i| table.next_sibling(i))
            .filter(|&i| {
                !matches!(
                    table.records()[i].kind(),
                    NodeKind::Value(ValueKind::Comment | ValueKind::ProcessingInstruction(_))
                )
            });
        let malformed = || (XQDY0061, "validation requires one document element".into());
        let root = roots.next().ok_or_else(malformed)?;
        if roots.next().is_some() || !matches!(table.records()[root].kind(), NodeKind::Element(_)) {
            return Err(malformed());
        }
        let name = doc.name(root).ok_or_else(malformed)?;
        if self == Mode::Untyped {
            return Ok(node);
        }
        if self == Mode::Strict && registry.element(name.uri, name.local).is_none() {
            return Err((XQDY0084, "missing global element declaration".into()));
        }
        let explicit = if let Mode::Type(id) = self {
            Some(id)
        } else {
            None
        };
        if explicit.is_some()
            && explicit == registry.type_id(XS, "untypedAtomic")
            && std::iter::successors(table.first_child(root), |&p| table.next_sibling(p))
                .any(|p| matches!(table.records()[p].kind(), NodeKind::Element(_)))
        {
            return Err((
                XPTY0004,
                "xs:untypedAtomic does not allow element children".into(),
            ));
        }
        let validate = |doc: &Document| {
            let document = n.kind() == NodeKind::Document;
            let lax = self == Mode::Lax;
            registry
                .validate_tree(doc, explicit, lax, document, xslt && !document)
                .map(|a| a.validated.unwrap_or_default())
                .map_err(|e| {
                    // Retry a failed document without ID and IDREF checks to distinguish
                    // document-level constraints from invalid element content.
                    let code = if xslt && document
                        && registry.validate_tree(doc, explicit, lax, true, true).is_ok()
                    {
                        ErrorCode::XTTE1555
                    } else {
                        XQDY0027
                    };
                    (code, e.to_string())
                })
        };
        let types = validate(doc)?;
        if !types.defaults.is_empty() || !types.unavailable.is_empty() {
            let mut b = crate::DocumentBuilder::fragment();
            let fail = |_| (XQDY0027, "cannot apply schema defaults".into());
            construct::copy_with_defaults(
                &mut b,
                (doc, 0),
                CopyNamespaces::default(),
                Some(&types),
                None,
            )
            .map_err(fail)?;
            let updated = b.finish().map_err(fail)?;
            let types = validate(&updated)?;
            return Ok(Node::generated(updated, node.pre())
                .with_base(node.base().map(Arc::from))
                .with_types(types));
        }
        Ok(node.with_types(types))
    }
}

impl SchemaRegistry {
    pub(super) fn by_key(&self, key: &str) -> Option<TypeId> {
        let (uri, local) = key.strip_prefix("Q{")?.split_once('}')?;
        self.type_id(uri, local)
    }
    pub(super) fn constructor(&self, q: &QName) -> bool {
        q.uri != XS
            && self
                .type_id(&q.uri, &q.local)
                .is_some_and(|id| self.definition(id).is_some_and(|d| !d.complex))
    }
    fn base_kind(&self, mut id: TypeId) -> TypeId {
        loop {
            let Some(d) = self.definition(id) else {
                return id;
            };
            if d.name.as_ref().is_some_and(|q| q.uri == XS)
                || d.list_item.is_some()
                || !d.union_members.is_empty()
            {
                return id;
            }
            let Some(base) = d.base else { return id };
            id = base;
        }
    }
    pub(super) fn atomic_members(&self, id: TypeId, out: &mut Vec<String>) -> bool {
        let mut pending = vec![id];
        let mut seen = std::collections::HashSet::new();
        while let Some(member) = pending.pop() {
            if !seen.insert(member) {
                continue;
            }
            let base = self.base_kind(member);
            let Some(d) = self.definition(base) else {
                return false;
            };
            if d.list_item.is_some() {
                return false;
            }
            if d.union_members.is_empty() {
                out.push(self.annotation_key(member))
            } else if base != member {
                return false;
            } else {
                pending.extend(d.union_members.iter().rev())
            }
        }
        true
    }
    pub(crate) fn namespace_sensitive(&self, key: &str) -> bool {
        if let Some(id) = self.by_key(key) {
            matches!(
                self.annotation_key(self.base_kind(id)).as_str(),
                "QName" | "NOTATION"
            )
        } else {
            matches!(key, "QName" | "NOTATION")
        }
    }
    pub(super) fn constructor_signature(self: &Arc<Self>, q: &QName) -> types::Signature {
        use types::{
            ItemType,
            Occurrence::{Many, Optional},
            SequenceType,
        };
        let result = if let Some(id) = self.type_id(&q.uri, &q.local)
            && let base = self.base_kind(id)
            && let Some(kind) = self.definition(base)
        {
            let mut members = vec![];
            let (item, occurs) = if let Some(item) = kind.list_item {
                (item, Many)
            } else if !kind.union_members.is_empty() {
                (base, Optional)
            } else {
                (id, Optional)
            };
            if self.atomic_members(item, &mut members) {
                SequenceType::Items(
                    ItemType::Schema(self.annotation_key(item), members, self.clone()),
                    occurs,
                )
            } else {
                SequenceType::Items(ItemType::Atomic("anyAtomicType".into()), Many)
            }
        } else {
            SequenceType::Items(ItemType::Atomic("anyAtomicType".into()), Many)
        };
        types::Signature {
            category: types::Category::Simple,
            params: vec![SequenceType::Items(
                ItemType::Atomic("anyAtomicType".into()),
                Optional,
            )],
            result,
        }
    }
}
impl Bindings {
    const MAX_CAST_DEPTH: usize = 64;

    pub(super) fn construct(&self, key: &str, input: Atomic) -> Result<Vec<Atomic>, ErrorCode> {
        let Some(id) = self.schemas.by_key(key) else {
            return schema::construct(key, input, self).map_err(ErrorCode::from);
        };
        self.cast_simple(id, input, 0)
    }
    fn cast_simple(
        &self,
        id: TypeId,
        input: Atomic,
        depth: usize,
    ) -> Result<Vec<Atomic>, ErrorCode> {
        if depth > Self::MAX_CAST_DEPTH {
            return Err(FORG0001);
        }
        let reg = &self.schemas;
        if super::types::matches_atomic(&input, &reg.annotation_key(id)) {
            return Ok(vec![input]);
        }
        let base = reg.base_kind(id);
        let d = reg.definition(base).ok_or(FORG0001)?;
        let parse = |s: &str| reg.simple_values(id, s, self).map_err(|_| FORG0001);
        if matches!(
            input.primitive(),
            Atomic::String(_) | Atomic::UntypedAtomic(_)
        ) && input.type_name() != "anyURI"
        {
            return parse(&input.string_value());
        }
        if d.list_item.is_some() {
            return Err(XPTY0004);
        }
        if !d.union_members.is_empty() {
            for &m in &d.union_members {
                if super::types::matches_atomic(&input, &reg.annotation_key(m)) && id == base {
                    return Ok(vec![input]);
                }
            }
            for &m in &d.union_members {
                if let Ok(values) = self.cast_simple(m, input.clone(), depth + 1) {
                    if base == id {
                        return Ok(values);
                    }
                    if let [value] = values.as_slice() {
                        return parse(&value.string_value());
                    }
                }
            }
            return Err(FORG0001);
        }
        let kind = reg.annotation_key(base);
        let converted = schema::construct(&kind, input, self)?;
        if base == id {
            return Ok(converted);
        }
        let [value] = converted.as_slice() else {
            return Err(XPTY0004);
        };
        let mut lexical = value.string_value();
        match (kind.as_str(), value.primitive()) {
            ("decimal", _) if !lexical.contains('.') => lexical.push_str(".0"),
            ("float" | "double", Atomic::Double(n)) if n.is_finite() => {
                let repr = format!("{n:E}");
                if let Some((mantissa, exp)) = repr.split_once('E') {
                    lexical = format!(
                        "{mantissa}{}E{exp}",
                        if mantissa.contains('.') { "" } else { ".0" }
                    );
                }
            }
            _ => (),
        }
        parse(&lexical)
    }
}

pub(super) fn function_result(node: Node<'_>) -> Result<Node<'_>, operators::Fault> {
    let types = SchemaRegistry::functions()
        .validate(node.document())
        .map_err(|_| (XQDY0027, "invalid function result"))?
        .validated
        .unwrap_or_default();
    Ok(node.with_types(types))
}

impl<'a> crate::schema::Annotations<'a> {
    // qual:api
    /// Return a query node only for a successfully validated snapshot.
    pub fn validated_node(&self, pre: usize) -> Option<Node<'a>> {
        let types = self.validated.clone()?;
        Some(Node::stored(self.doc, pre)?.with_types(types))
    }

    /// Build a fresh instance only when schema defaults or ignorable
    /// whitespace change the document. Validate the new PRE positions before use.
    pub fn materialized_document(&self) -> Result<Option<Document>, crate::BuildError> {
        let Some(types) = self.validated.as_deref() else {
            return Ok(None);
        };
        let doc = self.doc;
        if types.defaults.is_empty()
            && !types.unavailable.iter().any(|&p| {
                std::iter::successors(doc.table().first_child(p), |&i| doc.table().next_sibling(i))
                    .any(|i| doc.table().records()[i].kind() == NodeKind::Value(ValueKind::Text))
            })
        {
            return Ok(None);
        }
        let mut b = crate::DocumentBuilder::default();
        construct::copy_with_defaults(
            &mut b,
            (doc, 0),
            CopyNamespaces::default(),
            Some(types),
            None,
        )?;
        b.finish().map(Some)
    }
}

impl SchemaRegistry {
    // qual:api
    /// Validate an instance and return an owned, persistently typed snapshot.
    /// A materialized tree (defaults or whitespace changes) gets a fresh identity.
    /// The input document is never changed.
    pub fn validated_document(
        &self,
        input: &Document,
    ) -> Result<Document, crate::schema::ValidationError> {
        let annotations = self.validate(input)?;
        let materialized =
            annotations
                .materialized_document()
                .map_err(|e| crate::schema::ValidationError {
                    pre: 0,
                    message: format!("cannot materialize schema values: {e:?}"),
                })?;
        let (mut doc, types) = if let Some(doc) = materialized {
            let types = self.validate(&doc)?.validated;
            (doc, types)
        } else {
            (input.detached_snapshot(), annotations.validated)
        };
        doc.annotations = types;
        Ok(doc)
    }
}
