use super::{Declaration, Document, HashMap, NamespaceConstraint, NodeKind, Notation, Particle, Process, QName, SchemaError, SchemaRegistry, Term, TypeDefinition, TypeId, Wildcard, XSD, derivation, identity, name, namespaces};
use crate::import::ncname;
use SchemaError::{Invalid, Unsupported};
use derivation::{EXTENSION, LIST, RESTRICTION, SUBSTITUTION, UNION, methods};
use std::sync::Arc;
type Result<T> = std::result::Result<T, SchemaError>;

#[derive(Clone, Copy)]
pub(super) struct Element<'a>(&'a Source, usize);
impl<'a> Element<'a> {
    pub(super) fn kind(self) -> Result<&'a str> {
        let n = self
            .0
            .doc
            .name(self.1)
            .ok_or_else(|| Invalid("expected XSD component".into()))?;
        if n.uri != XSD {
            return Err(Invalid(format!("expected XSD component, found {n:?}")));
        }
        Ok(n.local)
    }
    pub(super) fn attr(self, key: &str) -> Option<&'a str> {
        self.0.doc.table().attributes(self.1)?.find_map(|i| {
            let n = self.0.doc.name(i)?;
            if n.uri.is_empty() && n.local == key {
                self.0.doc.value(i)
            } else {
                None
            }
        })
    }
    pub(super) fn required(self, key: &str) -> Result<&'a str> {
        self.attr(key)
            .ok_or_else(|| Invalid(format!("missing {key} at node {}", self.1)))
    }
    fn boolean(self, key: &str) -> Result<bool> {
        match self.attr(key).unwrap_or("false") {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            _ => Err(Invalid(format!("invalid {key}"))),
        }
    }
    pub(super) fn children(self) -> impl Iterator<Item = Self> {
        let table = self.0.doc.table();
        std::iter::successors(table.first_child(self.1), move |&p| table.next_sibling(p))
            .filter(move |&p| matches!(table.records()[p].kind(), NodeKind::Element(_)))
            .map(move |p| Self(self.0, p))
            .filter(|c| c.kind().ok() != Some("annotation"))
    }
    pub(super) fn qname(self, s: &str) -> Result<QName> {
        let s = s.trim();
        let (prefix, local) = s.split_once(':').unwrap_or(("", s));
        if !ncname(local) || (s.contains(':') && !ncname(prefix)) {
            return Err(Invalid(format!("invalid QName {s}")));
        }
        if prefix == "xml" {
            return Ok(name("http://www.w3.org/XML/1998/namespace", local));
        }
        let uri = self
            .0
            .doc
            .namespace_scope(self.1)
            .find(|(p, _)| *p == prefix)
            .map(|(_, u)| u)
            .or_else(|| prefix.is_empty().then_some(""))
            .ok_or_else(|| Invalid(format!("unbound prefix {prefix}")))?;
        // Chameleon includes adopt the including namespace for component
        // references that would otherwise have no namespace.
        let uri = if uri.is_empty() && self.0.adopted {
            &self.0.target
        } else {
            uri
        };
        Ok(name(uri, local))
    }
}

fn qualified(form: &str) -> Result<bool> {
    match form {
        "qualified" => Ok(true),
        "unqualified" => Ok(false),
        _ => Err(Invalid(format!("invalid form {form}"))),
    }
}

#[derive(Debug, Default)]
struct SchemaDefaults {
    final_default: u8,
    block_default: u8,
    elements_qualified: bool,
    attributes_qualified: bool,
}
#[derive(Debug)]
pub(super) struct Source {
    pub(super) doc: Document,
    pub(super) target: String,
    adopted: bool,
    defaults: SchemaDefaults,
    pub(super) digest: String,
}
impl Source {
    pub(super) fn parse(xml: &str, adopt: Option<&str>) -> Result<Self> {
        use sha2::{Digest, Sha256};
        let mut source = Self {
            doc: Document::from_xml(xml)?,
            target: String::new(),
            adopted: false,
            defaults: SchemaDefaults::default(),
            digest: format!("{:x}", Sha256::digest(xml.as_bytes())),
        };
        let root = source.root()?;
        let target = root.attr("targetNamespace");
        if matches!(target, Some(XSD | "")) {
            return Err(Invalid("invalid target namespace".into()));
        }
        let defaults = SchemaDefaults {
            final_default: methods(
                root.attr("finalDefault"),
                EXTENSION | RESTRICTION | LIST | UNION,
                0,
            )?,
            block_default: methods(
                root.attr("blockDefault"),
                EXTENSION | RESTRICTION | SUBSTITUTION,
                0,
            )?,
            elements_qualified: qualified(
                root.attr("elementFormDefault").unwrap_or("unqualified"),
            )?,
            attributes_qualified: qualified(
                root.attr("attributeFormDefault").unwrap_or("unqualified"),
            )?,
        };
        let adopted = target.is_none() && adopt.is_some_and(|ns| !ns.is_empty());
        source.target = target.or(adopt).unwrap_or("").to_owned();
        source.adopted = adopted;
        source.defaults = defaults;
        Ok(source)
    }
    pub(super) fn root(&self) -> Result<Element<'_>> {
        let root = Element(self, 0)
            .children()
            .next()
            .ok_or_else(|| Invalid("missing schema".into()))?;
        if root.kind()? != "schema" {
            return Err(Invalid("expected xs:schema".into()));
        }
        Ok(root)
    }
}
impl<'d> Element<'d> {
    pub(super) fn key(self) -> (u64, usize) {
        (self.0.doc.tree_order, self.1)
    }
    pub(super) fn xml_base(self) -> Option<&'d str> {
        self.0.doc.table().attributes(self.1)?.find_map(|i| {
            let n = self.0.doc.name(i)?;
            (n.uri == "http://www.w3.org/XML/1998/namespace" && n.local == "base")
                .then(|| self.0.doc.value(i))
                .flatten()
        })
    }
}
mod redefine;
type Key = (u64, usize);
struct Compiler<'a> {
    original_bases: HashMap<Key, Key>,
    registry: &'a mut SchemaRegistry,
    ids: HashMap<(u64, usize), TypeId>,
    group_budget: std::cell::Cell<usize>,
}
const GROUP_EXPANSION_BUDGET: usize = 65536;
const MAX_GROUP_NESTING_DEPTH: usize = 64;

pub(super) fn compile(
    sources: &[Arc<Source>],
    dependencies: &HashMap<Key, usize>,
    registry: &mut SchemaRegistry,
) -> Result<()> {
    let start = registry.types.len();
    let plan = redefine::plan(sources, dependencies, registry)?;
    let mut c = Compiler {
        original_bases: plan.bases,
        ids: registry.group_types.clone(),
        registry,
        group_budget: std::cell::Cell::new(GROUP_EXPANSION_BUDGET),
    };
    let mut types = vec![];
    for source in sources {
        let root = source.root()?;
        let doc = &source.doc;
        c.registry.targets.insert(source.target.clone());
        // Reserve named and anonymous components before resolving forward references.
        let mut work = vec![root];

        while let Some(e) = work.pop() {
            if matches!(e.kind()?, "complexType" | "simpleType") {
                let global =
                    doc.table().parent(e.1) == Some(root.1) || plan.replacements.contains(&e.key());
                let public = global && !plan.hidden.contains(&e.key());
                let id = TypeId(c.registry.types.len());
                let mut def = TypeDefinition {
                    complex: e.kind()? == "complexType",
                    abstract_type: e.boolean("abstract")?,
                    exclusions: methods(
                        e.attr("final"),
                        if e.kind()? == "complexType" {
                            EXTENSION | RESTRICTION
                        } else {
                            RESTRICTION | LIST | UNION
                        },
                        source.defaults.final_default,
                    )?,
                    block: methods(
                        e.attr("block"),
                        EXTENSION | RESTRICTION,
                        source.defaults.block_default,
                    )?,
                    method: RESTRICTION,
                    ..Default::default()
                };
                if public {
                    let q = c.declared_name(e, true, false)?;
                    if c.registry.names.insert(q.clone(), id).is_some() {
                        return Err(Invalid(format!("duplicate type {q:?}")));
                    }
                    def.name = Some(q);
                } else if !global && e.attr("name").is_some() {
                    return Err(Invalid("named local type".into()));
                }
                if !public {
                    let mut key = format!("#anonymous:{}:{}", source.digest, e.1);
                    if source.adopted {
                        key.push(':');
                        key.push_str(&source.target);
                    }
                    def.anonymous_key = Some(key);
                }
                c.ids.insert(e.key(), id);
                c.registry.types.push(def);
                types.push((e, id));
            }
            if matches!(e.kind()?, "key" | "unique" | "keyref") {
                let q = c.declared_name(e, true, false)?;
                let constraint = identity::Constraint::compile(e)?;
                if c.registry.constraints.insert(q, constraint).is_some() {
                    return Err(Invalid("duplicate identity constraint".into()));
                }
            }
            work.extend(e.children());
        }
    }
    identity::check_references(&c.registry.constraints)?;
    let mut members = vec![];
    for source in sources {
        let root = source.root()?;
        for e in root.children().chain(
            root.children()
                .filter(|e| e.kind().ok() == Some("redefine"))
                .flat_map(Element::children),
        ) {
            if plan.hidden.contains(&e.key()) {
                continue;
            }
            match e.kind()? {
                "complexType" | "simpleType" => (),
                kind @ ("group" | "attributeGroup") => {
                    let key = (kind == "attributeGroup", c.declared_name(e, true, false)?);
                    if c.registry
                        .groups
                        .insert(key, (source.clone(), e.1))
                        .is_some()
                    {
                        return Err(Invalid("duplicate schema group".into()));
                    }
                }
                "import" | "include" | "redefine" => (),
                "notation" => {
                    let q = c.declared_name(e, true, false)?;
                    let notation = Notation {
                        public: e.required("public")?.into(),
                        system: e.attr("system").map(String::from),
                    };
                    if c.registry.notations.insert(q, notation).is_some() {
                        return Err(Invalid("duplicate notation".into()));
                    }
                }
                "element" | "attribute" => {
                    let attr = e.kind()? == "attribute";
                    let d = c.declaration(e, true, attr)?;
                    if !attr && let Some(head) = e.attr("substitutionGroup") {
                        members.push((
                            d.name.clone(),
                            e.qname(head)?,
                            e.attr("type").is_none()
                                && !e
                                    .children()
                                    .any(|c| matches!(c.kind(), Ok("simpleType" | "complexType"))),
                        ));
                    }
                    let globals = if attr {
                        &mut c.registry.attributes
                    } else {
                        &mut c.registry.elements
                    };
                    if globals.insert(d.name.clone(), d).is_some() {
                        return Err(Invalid("duplicate declaration".into()));
                    }
                }
                other => return Err(Unsupported(other.into())),
            }
        }
    }
    // Group definitions can be referenced by subsequently loaded schemas.
    let owners: std::collections::HashSet<_> = c
        .registry
        .groups
        .values()
        .chain(c.registry.original_groups.values())
        .map(|(s, _)| s.doc.tree_order)
        .collect();
    c.registry.group_types.extend(
        c.ids
            .iter()
            .filter(|((doc, _), _)| owners.contains(doc))
            .map(|(&k, &v)| (k, v)),
    );
    for (member, head, _) in &members {
        if !c.registry.elements.contains_key(head) {
            return Err(Invalid("unknown substitution head".into()));
        }
        c.registry
            .substitutions
            .insert(member.clone(), head.clone());
    }
    for (member, head, inherit) in &members {
        let mut q = head;
        let mut inherited = c.registry.elements[q].type_id;
        for _ in 0..=members.len() {
            if q == member {
                return Err(Invalid("cyclic substitution group".into()));
            }
            let Some(parent) = c.registry.substitutions.get(q) else {
                break;
            };
            if inherited == c.registry.names[&name(XSD, "anyType")] {
                inherited = c.registry.elements[parent].type_id
            }
            q = parent;
        }
        if *inherit
            && let Some(decl) = c.registry.elements.get_mut(member)
        {
            decl.type_id = inherited;
        }
    }
    for (e, id) in types {
        let def = c.definition(e, id)?;
        c.registry.types[id.0] = def;
    }
    // Containment may recurse, but type derivation must be acyclic.
    let mut state = vec![0; c.registry.types.len()];
    for i in start..state.len() {
        let mut stack = vec![(TypeId(i), false)];
        while let Some((id, exit)) = stack.pop() {
            if exit {
                state[id.0] = 2;
                continue;
            }
            match state[id.0] {
                2 => continue,
                1 => return Err(Invalid("cyclic type derivation".into())),
                _ => state[id.0] = 1,
            }
            stack.push((id, true));
            let t = &c.registry.types[id.0];
            stack.extend(
                t.base
                    .iter()
                    .chain(&t.inline_value)
                    .chain(&t.list_item)
                    .chain(&t.union_members)
                    .map(|&dep| (dep, false)),
            );
        }
    }
    c.registry.check_derivations(start)?;
    for (replacement, original, restriction) in plan.groups {
        c.check_group_redefinition(replacement, original, restriction)?;
    }
    for (member, head, _) in members {
        if !c.registry.permitted(
            c.registry.elements[&member].type_id,
            c.registry.elements[&head].type_id,
            c.registry.elements[&head].exclusions,
        ) {
            return Err(Invalid("incompatible substitution member".into()));
        }
    }
    Ok(())
}

impl Compiler<'_> {
    fn declared_name(&self, e: Element, global: bool, attr: bool) -> Result<QName> {
        let local = e.required("name")?.trim();
        if !ncname(local) {
            return Err(Invalid(format!("invalid name {local}")));
        }
        let default = if attr {
            e.0.defaults.attributes_qualified
        } else {
            e.0.defaults.elements_qualified
        };
        let qualified = global
            || e.attr("form")
                .map(qualified)
                .transpose()?
                .unwrap_or(default);
        Ok(name(if qualified { &e.0.target } else { "" }, local))
    }
    fn resolve(&self, e: Element, value: &str) -> Result<TypeId> {
        if let Some(key) = self.original_bases.get(&e.key()) {
            return Ok(self.ids[key]);
        }
        let q = e.qname(value)?;
        self.registry
            .names
            .get(&q)
            .copied()
            .ok_or_else(|| Invalid(format!("unknown type {q:?}")))
    }
    fn declaration(&self, e: Element, global: bool, attr: bool) -> Result<Declaration> {
        let required = match e.attr("use") {
            None => false,
            Some("required") if attr && !global => true,
            Some("optional" | "prohibited") if attr && !global => false,
            Some(v) => return Err(Unsupported(format!("use={v}"))),
        };
        if let Some(reference) = e.attr("ref") {
            if global
                || e.attr("name").is_some()
                || e.attr("type").is_some()
                || e.children().next().is_some()
            {
                return Err(Invalid("invalid declaration reference".into()));
            }
            let q = e.qname(reference)?;
            if attr && q.uri == "http://www.w3.org/XML/1998/namespace" && q.local == "id" {
                return Ok(Declaration {
                    reference: true,
                    required,
                    prohibited: e.attr("use") == Some("prohibited"),
                    name: q,
                    type_id: self.registry.names[&name(XSD, "ID")],
                    abstract_decl: false,
                    block: 0,
                    exclusions: 0,
                    default: None,
                    fixed: None,
                    nillable: false,
                    namespaces: Default::default(),
                    constraints: vec![],
                });
            }
            let globals = if attr {
                &self.registry.attributes
            } else {
                &self.registry.elements
            };
            let mut d = globals
                .get(&q)
                .ok_or_else(|| Invalid(format!("unknown declaration {q:?}")))?
                .clone();
            d.required = required;
            d.prohibited = e.attr("use") == Some("prohibited");
            d.reference = true;
            if attr && (e.attr("fixed").is_some() || e.attr("default").is_some()) {
                if d.fixed.is_some() && e.attr("fixed") != d.fixed.as_deref() {
                    return Err(Invalid("conflicting fixed attribute".into()));
                }
                d.fixed = e.attr("fixed").map(String::from);
                d.default = e.attr("default").map(String::from);
                d.namespaces = namespaces(&e.0.doc, e.1);
            }
            if required && d.default.is_some() {
                return Err(Invalid("required attribute with default".into()));
            }
            return Ok(d);
        }
        let mut children = e.children().peekable();
        let mut constraints = vec![];
        let inline =
            children.next_if(|child| matches!(child.kind(), Ok("simpleType" | "complexType")));
        for child in children {
            if attr || !matches!(child.kind()?, "key" | "unique" | "keyref") {
                return Err(Invalid("invalid declaration child".into()));
            }
            constraints.push(self.declared_name(child, true, false)?);
        }
        let type_id = match (e.attr("type"), inline) {
            (Some(v), None) => self.resolve(e, v)?,
            (None, Some(child)) => *self
                .ids
                .get(&child.key())
                .ok_or_else(|| Unsupported("declaration child".into()))?,
            (None, None) => {
                self.registry.names[&name(XSD, if attr { "anySimpleType" } else { "anyType" })]
            }
            _ => return Err(Invalid("conflicting type declarations".into())),
        };
        if attr && self.registry.types[type_id.0].complex {
            return Err(Invalid("complex attribute type".into()));
        }
        let default = e.attr("default").map(String::from);
        let fixed = e.attr("fixed").map(String::from);
        if default.is_some() && (fixed.is_some() || required) {
            return Err(Invalid("conflicting value constraints".into()));
        }
        Ok(Declaration {
            abstract_decl: e.boolean("abstract")?,
            prohibited: e.attr("use") == Some("prohibited"),
            block: methods(
                e.attr("block"),
                EXTENSION | RESTRICTION | SUBSTITUTION,
                e.0.defaults.block_default,
            )?,
            exclusions: methods(
                e.attr("final"),
                EXTENSION | RESTRICTION,
                e.0.defaults.final_default,
            )?,
            constraints,
            reference: false,
            name: self.declared_name(e, global, attr)?,
            type_id,
            required,
            nillable: e.boolean("nillable")?,
            default,
            fixed,
            namespaces: namespaces(&e.0.doc, e.1),
        })
    }
    fn facet(def: &mut TypeDefinition, facet: Element) -> Result<()> {
        let k = facet.kind()?;
        if !matches!(
            k,
            "minInclusive"
                | "maxInclusive"
                | "minExclusive"
                | "maxExclusive"
                | "length"
                | "minLength"
                | "maxLength"
                | "pattern"
                | "enumeration"
                | "whiteSpace"
                | "totalDigits"
                | "fractionDigits"
        ) {
            return Err(Unsupported(k.into()));
        }
        if matches!(k, "enumeration" | "pattern") && facet.attr("fixed").is_some() {
            return Err(Invalid("fixed flag on repeatable facet".into()));
        }
        let v = facet.required("value")?;
        match k {
            "pattern" => {
                regexml::Regex::xsd(v, "").map_err(|_| Invalid(format!("invalid pattern {v}")))?;
            }
            "whiteSpace" if !matches!(v, "preserve" | "replace" | "collapse") => {
                return Err(Invalid("invalid whiteSpace".into()));
            }
            "length" | "minLength" | "maxLength" | "totalDigits" | "fractionDigits" => {
                let n = v
                    .parse::<usize>()
                    .map_err(|_| Invalid(format!("invalid {k}")))?;
                if k == "totalDigits" && n == 0 {
                    return Err(Invalid("zero totalDigits".into()));
                }
            }
            _ => (),
        }
        if facet.boolean("fixed")? {
            def.fixed_facets.insert(k.into());
        }
        def.facet_namespaces.push(namespaces(&facet.0.doc, facet.1));
        def.facets.push((k.into(), v.into()));
        Ok(())
    }
    fn definition(&self, e: Element, id: TypeId) -> Result<TypeDefinition> {
        let mut def = self.registry.types[id.0].clone();
        let mut children = e.children();
        if !def.complex {
            let r = children
                .next()
                .ok_or_else(|| Invalid("missing simple type derivation".into()))?;
            if children.next().is_some() {
                return Err(Invalid("multiple simple type derivations".into()));
            }
            let simple = |id: TypeId| {
                if self.registry.types[id.0].complex {
                    Err(Invalid("complex type in simple derivation".into()))
                } else {
                    Ok(id)
                }
            };
            let inline = |child: Element| {
                let id = self
                    .ids
                    .get(&child.key())
                    .ok_or_else(|| Invalid("expected inline simple type".into()))?;
                simple(*id)
            };
            def.base = self.registry.type_id(XSD, "anySimpleType");
            match r.kind()? {
                "list" => {
                    def.method = LIST;
                    let mut items = r.children();
                    def.list_item = Some(match (r.attr("itemType"), items.next()) {
                        (Some(q), None) => simple(self.resolve(r, q)?)?,
                        (None, Some(child)) if items.next().is_none() => inline(child)?,
                        _ => return Err(Invalid("expected one list item type".into())),
                    });
                    return Ok(def);
                }
                "union" => {
                    def.method = UNION;
                    for q in r.attr("memberTypes").unwrap_or("").split_whitespace() {
                        def.union_members.push(simple(self.resolve(r, q)?)?);
                    }
                    for child in r.children() {
                        def.union_members.push(inline(child)?);
                    }
                    if def.union_members.is_empty() {
                        return Err(Invalid("empty union".into()));
                    }
                    return Ok(def);
                }
                "restriction" => (),
                other => return Err(Unsupported(other.into())),
            }
            let mut facets = r.children();
            let base = if let Some(q) = r.attr("base") {
                simple(self.resolve(r, q)?)?
            } else {
                inline(
                    facets
                        .next()
                        .ok_or_else(|| Invalid("missing restriction base".into()))?,
                )?
            };
            def.base = Some(base);
            for facet in facets {
                Self::facet(&mut def, facet)?;
            }
            return Ok(def);
        }
        def.mixed = e.boolean("mixed")?;
        def.base = self.registry.type_id(XSD, "anyType");
        let mut body = e;
        if let Some(wrapper) = children.next()
            && matches!(wrapper.kind()?, "simpleContent" | "complexContent")
        {
            def.simple_content = wrapper.kind()? == "simpleContent";
            let mut derivations = wrapper.children();
            body = derivations
                .next()
                .ok_or_else(|| Invalid("missing derivation".into()))?;
            if children.next().is_some() || derivations.next().is_some() {
                return Err(Invalid("multiple content definitions".into()));
            }
            match body.kind()? {
                "extension" => def.method = EXTENSION,
                "restriction" => def.restrict_content = wrapper.kind()? == "complexContent",
                other => return Err(Unsupported(other.into())),
            }
            if wrapper.attr("mixed").is_some() {
                def.mixed = wrapper.boolean("mixed")?;
            }
            let base = self.resolve(body, body.required("base")?)?;
            if wrapper.kind()? == "complexContent" && !self.registry.types[base.0].complex {
                return Err(Invalid("simple base for complex content".into()));
            }
            def.base = Some(base);
        }
        let simple_restriction = body.kind()? == "restriction" && !def.restrict_content;
        self.compile_body(body, simple_restriction, def)
    }
    fn compile_body(
        &self,
        body: Element,
        simple_restriction: bool,
        mut def: TypeDefinition,
    ) -> Result<TypeDefinition> {
        let mut work: Vec<_> = body.children().map(|c| (c, 0)).collect();
        work.reverse();
        while let Some((child, depth)) = work.pop() {
            if depth > MAX_GROUP_NESTING_DEPTH {
                return Err(Invalid("attribute group nesting limit".into()));
            }
            match child.kind()? {
                "simpleType"
                    if simple_restriction
                        && depth == 0
                        && def.inline_value.is_none()
                        && def.facets.is_empty()
                        && def.attributes.is_empty() =>
                {
                    def.inline_value = Some(self.ids[&child.key()]);
                }
                "attribute" => {
                    let a = self.declaration(child, false, true)?;
                    if def.attributes.iter().any(|d| d.name == a.name) {
                        return Err(Invalid("duplicate attribute".into()));
                    }
                    def.attributes.push(a);
                }
                "attributeGroup" => {
                    let group = self.group(child, true)?;
                    let children: Vec<_> = group.children().map(|c| (c, depth + 1)).collect();
                    work.extend(children.into_iter().rev());
                }
                "anyAttribute" if def.attribute_wildcard.is_none() => {
                    def.attribute_wildcard = Some(self.wildcard(child)?)
                }
                "sequence" | "choice" | "all" | "group" if def.content.is_none() => {
                    def.content = Some(self.particle(child, 0)?)
                }
                _ if simple_restriction && depth == 0 => Self::facet(&mut def, child)?,
                other => return Err(Unsupported(other.into())),
            }
        }
        Ok(def)
    }
    fn group(&self, e: Element<'_>, attr: bool) -> Result<Element<'_>> {
        // A shallow DAG can still expand exponentially.
        let remaining = self
            .group_budget
            .get()
            .checked_sub(1)
            .ok_or_else(|| Unsupported("schema group expansion limit".into()))?;
        self.group_budget.set(remaining);
        let q = e.qname(e.required("ref")?)?;
        let (source, pre) = self
            .registry
            .original_groups
            .get(&e.key())
            .or_else(|| self.registry.groups.get(&(attr, q)))
            .ok_or_else(|| Invalid("unknown schema group".into()))?;
        Ok(Element(source, *pre))
    }
    fn wildcard(&self, e: Element) -> Result<Wildcard> {
        let process = match e.attr("processContents").unwrap_or("strict") {
            "strict" => Process::Strict,
            "lax" => Process::Lax,
            "skip" => Process::Skip,
            _ => return Err(Invalid("invalid processContents".into())),
        };
        let namespaces = match e.attr("namespace").unwrap_or("##any").trim() {
            "##any" => NamespaceConstraint::Any,
            "##other" => NamespaceConstraint::Other(e.0.target.clone()),
            "" => return Err(Invalid("empty namespace constraint".into())),
            list => NamespaceConstraint::OneOf(
                list.split_whitespace()
                    .map(|s| match s {
                        "##targetNamespace" => Ok(e.0.target.clone()),
                        "##local" => Ok(String::new()),
                        s if s.starts_with("##") => {
                            Err(Invalid("invalid wildcard namespace".into()))
                        }
                        _ => Ok(s.to_owned()),
                    })
                    .collect::<Result<_>>()?,
            ),
        };
        Ok(Wildcard {
            process,
            namespaces,
        })
    }
    fn particle(&self, e: Element, depth: usize) -> Result<Particle> {
        if depth >= MAX_GROUP_NESTING_DEPTH {
            return Err(Unsupported("nested model group depth".into()));
        }
        let count = |key| {
            e.attr(key)
                .unwrap_or("1")
                .parse::<usize>()
                .map_err(|_| Invalid(format!("invalid {key}")))
        };
        let min = count("minOccurs")?;
        let max = if e.attr("maxOccurs") == Some("unbounded") {
            None
        } else {
            Some(count("maxOccurs")?)
        };
        if max.is_some_and(|m| m < min) {
            return Err(Invalid("inconsistent occurrence bounds".into()));
        }
        let term = match e.kind()? {
            "element" => Term::Element(self.declaration(e, false, false)?),
            "any" => Term::Any(self.wildcard(e)?),
            "group" => {
                let group = self.group(e, false)?;
                let mut children = group.children();
                let part = children
                    .next()
                    .ok_or_else(|| Invalid("missing model group".into()))?;
                if children.next().is_some()
                    || !matches!(part.kind()?, "sequence" | "choice" | "all")
                {
                    return Err(Invalid("invalid model group".into()));
                }
                Term::Sequence(vec![self.particle(part, depth + 1)?])
            }
            k @ ("sequence" | "choice" | "all") => {
                let parts: Vec<Particle> = e
                    .children()
                    .map(|c| self.particle(c, depth + 1))
                    .collect::<Result<_>>()?;
                if k == "all"
                    && (max != Some(1)
                        || depth > 1
                        || parts.iter().any(|p| {
                            !matches!(p.term, Term::Element(_)) || p.max.is_none_or(|n| n > 1)
                        }))
                {
                    return Err(Invalid("invalid all group".into()));
                }
                match k {
                    "sequence" => Term::Sequence(parts),
                    "choice" => Term::Choice(parts),
                    _ => Term::All(parts),
                }
            }
            other => return Err(Unsupported(other.into())),
        };
        Ok(Particle { min, max, term })
    }
}

pub(crate) fn target_namespace(xml: &str) -> Result<String> {
    Ok(Source::parse(xml, None)?.target)
}
