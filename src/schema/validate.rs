//! Validate a document without changing its nodes or publishing partial types.
use super::{Annotations, Declaration, Document, HashMap, NodeKind, Particle, Process, QName, SchemaRegistry, Term, TypeId, Validated, ValueKind, XSD, derivation, identity, name, namespaces, value};
use crate::atomic::{Atomic, schema_value};

const XSI: &str = "http://www.w3.org/2001/XMLSchema-instance";

#[derive(Debug, thiserror::Error)]
#[error("XML Schema validation failed at PRE {pre}: {message}")]
pub struct ValidationError {
    pub pre: usize,
    pub message: String,
}
pub(super) fn error(pre: usize, message: impl Into<String>) -> ValidationError {
    ValidationError {
        pre,
        message: message.into(),
    }
}
type Result<T> = std::result::Result<T, ValidationError>;

fn expanded(doc: &Document, pre: usize) -> QName {
    doc.name(pre)
        .map_or_else(|| name("", ""), |n| name(n.uri, n.local))
}
fn children(doc: &Document, pre: usize) -> impl Iterator<Item = usize> + '_ {
    let t = doc.table();
    std::iter::successors(t.first_child(pre), move |&p| t.next_sibling(p))
}

// One cursor per element. XSD requires deterministic particle attribution.
// A failed optional branch rolls back both its cursor and its declarations.
struct Model<'a> {
    registry: &'a SchemaRegistry,
    input: Vec<(usize, QName)>,
    wildcard: &'a Declaration,
    matched: Vec<Option<&'a Declaration>>,
}
impl<'a> Model<'a> {
    fn particle(&mut self, p: &'a Particle) -> bool {
        let start = self.matched.len();
        let mut count = 0;
        while p.max.is_none_or(|max| count < max) {
            let pos = self.matched.len();
            if !self.term(&p.term) {
                self.matched.truncate(pos);
                break;
            }
            // A nullable group satisfies any remaining minimum without
            // advancing. Never spin on an unbounded empty sequence.
            if pos == self.matched.len() {
                return true;
            }
            count += 1;
        }
        if count < p.min {
            self.matched.truncate(start);
            false
        } else {
            true
        }
    }
    fn term(&mut self, t: &'a Term) -> bool {
        match t {
            Term::Element(d) => {
                let Some((_, q)) = self.input.get(self.matched.len()) else {
                    return false;
                };
                if *q == d.name {
                    self.matched.push(Some(d));
                    return true;
                }
                if d.reference && self.registry.substitutes(q, &d.name) {
                    self.matched.push(Some(&self.registry.elements[q]));
                    return true;
                }
                false
            }
            Term::Any(w) => {
                let Some((_, q)) = self.input.get(self.matched.len()) else {
                    return false;
                };
                if !w.accepts(&q.uri) {
                    return false;
                }
                let declaration = match (w.process, self.registry.elements.get(q)) {
                    (Process::Skip, _) => None,
                    (_, Some(d)) => Some(d),
                    (Process::Strict, None) => return false,
                    (Process::Lax, None) => Some(self.wildcard),
                };
                self.matched.push(declaration);
                true
            }
            Term::Sequence(parts) => parts.iter().all(|p| self.particle(p)),
            Term::Choice(parts) => {
                let start = self.matched.len();
                let mut nullable = false;
                for p in parts {
                    if self.particle(p) {
                        if self.matched.len() > start {
                            return true;
                        }
                        nullable = true;
                    }
                }
                nullable
            }
            Term::All(parts) => {
                let mut seen = vec![false; parts.len()];
                loop {
                    let pos = self.matched.len();
                    let Some(i) = parts.iter().enumerate().position(|(i, p)| {
                        !seen[i] && self.particle(p) && self.matched.len() > pos
                    }) else {
                        break;
                    };
                    seen[i] = true;
                }
                parts.iter().enumerate().all(|(i, p)| seen[i] || p.min == 0)
            }
        }
    }
}

#[derive(Default)]
struct Identities {
    deferred: bool,
    ids: std::collections::HashSet<String>,
    references: Vec<(usize, String)>,
}
impl Identities {
    fn record(&mut self, pre: usize, value: &value::Value) -> Result<()> {
        if self.deferred { return Ok(()); }
        for item in &value.items {
            match item.type_name() {
                "ID" if !self.ids.insert(item.string_value()) => {
                    return Err(error(pre, "duplicate xs:ID"));
                }
                "IDREF" => self.references.push((pre, item.string_value())),
                _ => (),
            }
        }
        Ok(())
    }
    fn finish(self) -> Result<()> {
        for (pre, id) in self.references {
            if !self.ids.contains(&id) {
                return Err(error(pre, format!("unresolved xs:IDREF {id:?}")));
            }
        }
        Ok(())
    }
}

impl SchemaRegistry {
    /// Strictly check a document against a registered global root declaration.
    /// Returns snapshot-local annotations only if every check succeeds.
    pub fn validate<'a>(&'a self, doc: &'a Document) -> Result<Annotations<'a>> {
        self.validate_as(doc, None, false, true)
    }
    // qual:api
    /// Validate known declarations and xsi:type, leaving unknown elements untyped.
    pub fn validate_lax<'a>(&'a self, doc: &'a Document) -> Result<Annotations<'a>> {
        self.validate_as(doc, None, true, true)
    }
    pub(crate) fn validate_as<'a>(
        &'a self,
        doc: &'a Document,
        explicit: Option<TypeId>,
        lax: bool,
        document_scope: bool,
    ) -> Result<Annotations<'a>> {
        self.validate_tree(doc, explicit, lax, document_scope, false)
    }

    // XSLT checks document-wide constraints only at a document validation boundary.
    pub(crate) fn validate_tree<'a>(
        &'a self,
        doc: &'a Document,
        explicit: Option<TypeId>,
        lax: bool,
        document_scope: bool,
        defer_constraints: bool,
    ) -> Result<Annotations<'a>> {
        let mut data = Validated::default();
        let mut result = Annotations {
            validated: None,
            registry: self,
            doc,
            types: HashMap::new(),
        };
        let root = children(doc, 0)
            .find(|&i| matches!(doc.table().records()[i].kind(), NodeKind::Element(_)))
            .ok_or_else(|| error(0, "missing root element"))?;
        let q = expanded(doc, root);
        let fallback = Declaration {
            constraints: vec![],
            abstract_decl: false,
            block: 0,
            exclusions: 0,
            prohibited: false,
            reference: false,
            name: q.clone(),
            type_id: explicit.unwrap_or(self.names[&name(XSD, "anyType")]),
            required: false,
            nillable: true,
            default: None,
            fixed: None,
            namespaces: Default::default(),
        };
        let wildcard = Declaration {
            type_id: self.names[&name(XSD, "anyType")],
            ..fallback.clone()
        };
        let decl = if explicit.is_some() {
            &fallback
        } else if let Some(d) = self.elements.get(&q) {
            d
        } else if lax {
            &fallback
        } else {
            return Err(error(root, format!("undeclared root {q:?}")));
        };
        let mut identities = Identities { deferred: defer_constraints, ..Default::default() };
        let mut scopes = vec![];
        let mut virtual_attributes = HashMap::new();
        let mut pending = vec![(root, decl)];
        while let Some((pre, d)) = pending.pop() {
            if !d.constraints.is_empty() {
                scopes.push((pre, d.constraints.as_slice()));
            }
            let ns = namespaces(doc, pre);
            if d.abstract_decl {
                return Err(error(pre, "abstract element declaration"));
            }
            let mut id = d.type_id;
            let mut nil = false;
            let mut attrs = HashMap::new();
            for a in doc.table().attributes(pre).into_iter().flatten() {
                let q = expanded(doc, a);
                let text = doc.value(a).unwrap_or_default();
                if q.uri != XSI {
                    attrs.insert(q, a);
                    continue;
                }
                match q.local.as_str() {
                    "nil" => {
                        if !d.nillable {
                            return Err(error(a, "element is not nillable"));
                        }
                        let Some(Atomic::Boolean(b)) = schema_value("boolean", text, &ns) else {
                            return Err(error(a, "invalid xsi:nil"));
                        };
                        nil = b;
                        data.values.insert(a, vec![Atomic::Boolean(b)]);
                        result.types.insert(a, self.names[&name(XSD, "boolean")]);
                    }
                    "type" => {
                        let value = schema_value("QName", text, &ns)
                            .ok_or_else(|| error(a, "invalid xsi:type"))?;
                        let Atomic::QName(q) = value.primitive() else {
                            return Err(error(a, "invalid xsi:type"));
                        };
                        id = *self
                            .names
                            .get(q)
                            .ok_or_else(|| error(a, "unknown xsi:type"))?;
                        let blocked = d.block | self.types[d.type_id.0].block;
                        if !(self.permitted(id, d.type_id, blocked)
                            || (blocked & derivation::RESTRICTION == 0
                                && !self.types[d.type_id.0].union_members.is_empty()
                                && self.simple_subtype(id, d.type_id)))
                        {
                            return Err(error(a, "unrelated xsi:type"));
                        }
                        data.values.insert(a, vec![value]);
                        result.types.insert(a, self.names[&name(XSD, "QName")]);
                    }
                    "schemaLocation" | "noNamespaceSchemaLocation" => (),
                    _ => return Err(error(a, "unexpected xsi attribute")),
                }
            }
            if self.types[id.0].abstract_type {
                return Err(error(pre, "abstract type requires a concrete xsi:type"));
            }
            let any = self.names[&name(XSD, "anyType")];
            if !((lax && std::ptr::eq(d, &fallback) || std::ptr::eq(d, &wildcard)) && id == any) {
                result.types.insert(pre, id);
            }
            let mut chain = Vec::new();
            let mut current = id;
            while current != any && self.types[current.0].complex {
                let t = &self.types[current.0];
                chain.push(t);
                let Some(base) = t.base else { break };
                current = base;
            }
            let mut seen_attrs = std::collections::HashSet::new();
            for t in &chain {
                for attr in &t.attributes {
                    if !seen_attrs.insert(&attr.name) {
                        continue;
                    }
                    if attr.prohibited {
                        if let Some(&a) = attrs.get(&attr.name) {
                            return Err(error(a, "prohibited attribute"));
                        }
                        continue;
                    }
                    if let Some(a) = attrs.remove(&attr.name) {
                        let val = doc.value(a).unwrap_or_default();
                        let value = self
                            .check_value(attr, attr.type_id, val, &ns, false)
                            .map_err(|m| error(a, m))?;
                        identities.record(a, &value)?;
                        data.values.insert(a, value.items);
                        result.types.insert(a, attr.type_id);
                    } else if attr.required {
                        return Err(error(
                            pre,
                            format!("missing required attribute {:?}", attr.name),
                        ));
                    } else if let Some(s) = attr.fixed.as_ref().or(attr.default.as_ref()) {
                        let value = self
                            .value(attr.type_id, s, &attr.namespaces)
                            .map_err(|m| error(pre, m))?;
                        identities.record(pre, &value)?;
                        if !self.constraints.is_empty() {
                            virtual_attributes
                                .entry(pre)
                                .or_insert_with(Vec::new)
                                .push((attr.name.clone(), value.items));
                        }
                        data.defaults
                            .entry(pre)
                            .or_default()
                            .attributes
                            .push((attr.name.clone(), s.clone()));
                    }
                }
            }
            let wildcard_depth = chain
                .iter()
                .position(|t| t.method == derivation::RESTRICTION)
                .map_or(chain.len(), |i| i + 1);
            // Report undeclared attributes in document order.
            for a in doc.table().attributes(pre).into_iter().flatten() {
                let q = expanded(doc, a);
                if !attrs.contains_key(&q) {
                    continue;
                }
                if q.uri == "http://www.w3.org/XML/1998/namespace" && q.local == "id" {
                    let id = self.names[&name(XSD, "ID")];
                    let value = self
                        .value(id, doc.value(a).unwrap_or_default(), &ns)
                        .map_err(|m| error(a, m))?;
                    identities.record(a, &value)?;
                    data.values.insert(a, value.items);
                    result.types.insert(a, id);
                    continue;
                }
                let mode = chain
                    .iter()
                    .take(wildcard_depth)
                    .filter_map(|t| t.attribute_wildcard.as_ref())
                    .find(|w| w.accepts(&q.uri))
                    .map(|w| w.process);
                if mode == Some(Process::Skip) {
                    continue;
                }
                if (id != any && mode.is_none())
                    || (mode == Some(Process::Strict) && !self.attributes.contains_key(&q))
                {
                    return Err(error(a, format!("undeclared attribute {q:?}")));
                }
                if let Some(ad) = self.attributes.get(&q) {
                    let val = doc.value(a).unwrap_or_default();
                    let value = self
                        .check_value(ad, ad.type_id, val, &ns, false)
                        .map_err(|m| error(a, m))?;
                    identities.record(a, &value)?;
                    data.values.insert(a, value.items);
                    result.types.insert(a, ad.type_id);
                }
            }
            if let Some(i) = chain.iter().position(|t| t.restrict_content) {
                chain.truncate(i + 1);
            }
            let mut text = String::new();
            let mut model = Model {
                registry: self,
                wildcard: &wildcard,
                input: Vec::new(),
                matched: Vec::new(),
            };
            for i in children(doc, pre) {
                match doc.table().records()[i].kind() {
                    NodeKind::Value(ValueKind::Text) => {
                        text.push_str(doc.value(i).unwrap_or_default())
                    }
                    NodeKind::Element(_) => model.input.push((i, expanded(doc, i))),
                    _ => (),
                }
            }
            if nil {
                data.nil.insert(pre);
                // Element-only complex content has no typed value even when nilled.
                if current == any
                    && chain.iter().any(|t| t.content.is_some())
                    && !chain.iter().any(|t| t.mixed)
                {
                    data.unavailable.insert(pre);
                } else {
                    data.values.insert(pre, vec![]);
                }
                if d.fixed.is_some() || !text.is_empty() || !model.input.is_empty() {
                    return Err(error(
                        pre,
                        "nilled element must be empty and have no fixed value",
                    ));
                }
                continue;
            }
            if id == any {
                pending.extend(
                    model
                        .input
                        .iter()
                        .rev()
                        .map(|(i, q)| (*i, self.elements.get(q).unwrap_or(&wildcard))),
                );
            } else if current != any || self.types[id.0].simple_content {
                if !model.input.is_empty() {
                    return Err(error(pre, "element inside simple content"));
                }
                let value = self
                    .check_value(d, id, &text, &ns, true)
                    .map_err(|m| error(pre, m))?;
                identities.record(pre, &value)?;
                if text.is_empty()
                    && let Some(v) = d.fixed.as_ref().or(d.default.as_ref())
                    && !v.is_empty()
                {
                    data.defaults.entry(pre).or_default().text = Some(v.clone());
                }
                data.values.insert(pre, value.items);
            } else {
                if !chain.iter().any(|t| t.mixed) {
                    if chain.iter().all(|t| t.content.as_ref().is_none_or(|p|p.max==Some(0)||matches!(&p.term,Term::Sequence(parts)|Term::All(parts) if parts.is_empty()))) {
                        data.empty_content.insert(pre);
                    }
                    data.unavailable.insert(pre);
                }
                if !chain.iter().any(|t| t.mixed)
                    && !text.trim_matches([' ', '\t', '\r', '\n']).is_empty()
                {
                    return Err(error(pre, "text in element-only content"));
                }
                for p in chain.iter().rev().filter_map(|t| t.content.as_ref()) {
                    if !model.particle(p) {
                        return Err(error(pre, "children do not satisfy content model"));
                    }
                }
                if let Some((i, q)) = model.input.get(model.matched.len()) {
                    return Err(error(*i, format!("unexpected child {q:?}")));
                }
                pending.extend(
                    model
                        .input
                        .into_iter()
                        .zip(model.matched)
                        .rev()
                        .filter_map(|((i, _), decl)| decl.map(|d| (i, d))),
                );
            }
        }
        // Standalone elements may reference IDs outside the validation subtree.
        if document_scope {
            identities.finish()?;
        }
        let mut ancestry = HashMap::new();
        for (&pre, &id) in &result.types {
            let names = ancestry.entry(id).or_insert_with(|| {
                let mut names = vec![];
                let mut current = Some(id);
                while let Some(i) = current {
                    let def = &self.types[i.0];
                    names.push(self.annotation_key(i));
                    current = def.base;
                }
                std::sync::Arc::<[String]>::from(names)
            });
            data.types.insert(pre, names.clone());
        }
        // A document-level retry defers ID/IDREF checks only. Keys, unique
        // constraints and keyrefs belong to their declaring elements.
        if document_scope || !defer_constraints {
            identity::validate(doc, &data, &self.constraints, &scopes, &virtual_attributes)?;
        }
        result.validated = Some(data.into());
        Ok(result)
    }

    fn check_value(
        &self,
        d: &Declaration,
        id: TypeId,
        text: &str,
        ns: &HashMap<String, String>,
        element: bool,
    ) -> std::result::Result<value::Value, String> {
        let (text, ns) = if element
            && text.is_empty()
            && let Some(v) = d.fixed.as_ref().or(d.default.as_ref())
        {
            (v.as_str(), &d.namespaces)
        } else {
            (text, ns)
        };
        let value = self.value(id, text, ns)?;
        if let Some(fixed) = &d.fixed
            && !value.equal(&self.value(id, fixed, &d.namespaces)?)
        {
            return Err("fixed value mismatch".into());
        }
        Ok(value)
    }
}

impl SchemaRegistry {
    pub(crate) fn validate_attribute(
        &self,
        pre: usize,
        name: crate::Name<'_>,
        text: &str,
        explicit: Option<TypeId>,
        lax: bool,
    ) -> std::result::Result<Validated, String> {
        let mut data = Validated::default();
        let ns = HashMap::new();
        let (id, value) = if let Some(id) = explicit {
            if self.types[id.0].complex {
                return Err("attribute requires a simple type".into());
            }
            (id, self.value(id, text, &ns)?)
        } else if let Some(d) = self.attribute(name.uri, name.local) {
            (d.type_id, self.check_value(d, d.type_id, text, &ns, false)?)
        } else if lax {
            return Ok(data);
        } else {
            return Err(format!("no declaration for attribute {}", name.local));
        };
        let names: Vec<_> = std::iter::successors(Some(id), |i| self.types[i.0].base)
            .map(|i| self.annotation_key(i))
            .collect();
        data.types.insert(pre, names.into());
        data.values.insert(pre, value.items);
        Ok(data)
    }
}
