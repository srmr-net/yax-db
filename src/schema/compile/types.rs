//! XSD declaration, facet, simple/complex type, group, and particle compilation.
use super::{
    Compiler, Declaration, Element, EXTENSION, Invalid, LIST, MAX_GROUP_NESTING_DEPTH, Particle,
    RESTRICTION, Result, SUBSTITUTION, Term, TypeDefinition, TypeId, UNION, Unsupported, XSD,
    declared_name, methods, name, namespaces, wildcard,
};

impl Compiler<'_> {
    pub(super) fn resolve(&self, e: Element, value: &str) -> Result<TypeId> {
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
    pub(super) fn declaration(&self, e: Element, global: bool, attr: bool) -> Result<Declaration> {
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
            constraints.push(declared_name(child, true, false)?);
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
            name: declared_name(e, global, attr)?,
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
    pub(super) fn definition(&self, e: Element, id: TypeId) -> Result<TypeDefinition> {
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
    pub(super) fn compile_body(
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
                    def.attribute_wildcard = Some(wildcard(child)?)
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
    pub(super) fn particle(&self, e: Element, depth: usize) -> Result<Particle> {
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
            "any" => Term::Any(wildcard(e)?),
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

