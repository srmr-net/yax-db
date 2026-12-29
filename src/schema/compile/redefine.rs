//! Bind redefinition self-references before reserving public component names.
use super::{Arc, Compiler, Element, HashMap, Invalid, Key, Result, SchemaRegistry, Source, TypeDefinition, name};
use std::collections::HashSet;

#[derive(Default)]
pub(super) struct Plan<'a> {
    pub hidden: HashSet<Key>,
    pub replacements: HashSet<Key>,
    pub bases: HashMap<Key, Key>,
    pub groups: Vec<(Element<'a>, Element<'a>, bool)>,
}

// Only the referenced schema and its same-namespace dependencies can
// provide the original. A nested replacement shadows its own predecessor.
fn original<'a>(
    sources: &'a [Arc<Source>],
    edges: &HashMap<Key, usize>,
    directive: Element,
    replacement: Element,
) -> Result<(usize, Element<'a>)> {
    let key = replacement.required("name")?.trim();
    let kind = replacement.kind()?;
    let mut pending = vec![*edges.get(&directive.key()).ok_or_else(|| {
        Invalid("redefinition requires original and replacement in one load".into())
    })?];
    let mut seen = HashSet::new();
    let mut found = None;
    while let Some(index) = pending.pop() {
        if !seen.insert(index) {
            continue;
        }
        let root = sources[index].root()?;
        for e in root.children() {
            let candidate = match e.kind()? {
                "include" | "redefine" => {
                    let nested = e.children().find(|c| {
                        c.kind().ok() == Some(kind) && c.attr("name").map(str::trim) == Some(key)
                    });
                    if let Some(nested) = nested {
                        nested
                    } else {
                        if let Some(&next) = edges.get(&e.key()) {
                            pending.push(next)
                        }
                        continue;
                    }
                }
                k if k == kind && e.attr("name").map(str::trim) == Some(key) => e,
                _ => continue,
            };
            if found.replace((index, candidate)).is_some() {
                return Err(Invalid(format!("ambiguous original {kind} {key}")));
            }
        }
    }
    found.ok_or_else(|| Invalid(format!("missing original {kind} {key}")))
}

pub(super) fn plan<'a>(
    sources: &'a [Arc<Source>],
    edges: &HashMap<Key, usize>,
    registry: &mut SchemaRegistry,
) -> Result<Plan<'a>> {
    let mut plan = Plan::default();
    for (owner, source) in sources.iter().enumerate() {
        for directive in source
            .root()?
            .children()
            .filter(|e| e.kind().ok() == Some("redefine"))
        {
            // A replacement can hide a cycle during component lookup. Check
            // reachability independently, allowing ordinary include cycles.
            if directive.children().next().is_some() {
                let mut pending: Vec<_> =
                    edges.get(&directive.key()).copied().into_iter().collect();
                let mut seen = HashSet::new();
                while let Some(index) = pending.pop() {
                    if index == owner {
                        return Err(Invalid("cyclic redefinition".into()));
                    }
                    if seen.insert(index) {
                        pending.extend(
                            sources[index]
                                .root()?
                                .children()
                                .filter_map(|e| edges.get(&e.key()).copied()),
                        );
                    }
                }
            }
            for e in directive.children() {
                let kind = e.kind()?;
                if !matches!(
                    kind,
                    "simpleType" | "complexType" | "group" | "attributeGroup"
                ) {
                    return Err(Invalid(format!("cannot redefine {kind}")));
                }
                let q = name(&source.target, e.required("name")?.trim());
                let (index, old) = original(sources, edges, directive, e)?;
                if !plan.hidden.insert(old.key()) {
                    return Err(Invalid(format!("multiple replacements for {q:?}")));
                }
                plan.replacements.insert(e.key());
                if matches!(kind, "simpleType" | "complexType") {
                    let first = |node: Element<'a>| {
                        node.children()
                            .next()
                            .ok_or_else(|| Invalid("missing redefinition derivation".into()))
                    };
                    let mut body = first(e)?;
                    if kind == "complexType" {
                        if !matches!(body.kind()?, "simpleContent" | "complexContent") {
                            return Err(Invalid("expected content derivation".into()));
                        }
                        body = first(body)?;
                    }
                    if !(body.kind()? == "restriction"
                        || kind == "complexType" && body.kind()? == "extension")
                        || body.qname(body.required("base")?)? != q
                    {
                        return Err(Invalid(format!("redefined type must derive from {q:?}")));
                    }
                    plan.bases.insert(body.key(), old.key());
                } else {
                    let mut pending: Vec<_> = e.children().collect();
                    let mut restriction = true;
                    while let Some(child) = pending.pop() {
                        pending.extend(child.children());
                        if child.kind()? != kind || child.qname(child.required("ref")?)? != q {
                            continue;
                        }
                        if !restriction
                            || ["minOccurs", "maxOccurs"]
                                .iter()
                                .any(|k| child.attr(k).is_some_and(|v| v.parse::<usize>() != Ok(1)))
                        {
                            return Err(Invalid(format!(
                                "invalid redefinition self-reference {q:?}"
                            )));
                        }
                        restriction = false;
                        registry
                            .original_groups
                            .insert(child.key(), (sources[index].clone(), old.1));
                    }
                    plan.groups.push((e, old, restriction));
                }
            }
        }
    }
    Ok(plan)
}

impl Compiler<'_> {
    // With no self-reference the replacement must restrict the original.
    // Check even unreferenced groups, which are otherwise expanded lazily.
    pub(super) fn check_group_redefinition(
        &self,
        new: Element,
        old: Element,
        restriction: bool,
    ) -> Result<()> {
        let valid = if new.kind()? == "group" {
            let model = |e: Element| {
                let mut children = e.children();
                let part = children
                    .next()
                    .ok_or_else(|| Invalid("empty model group".into()))?;
                if children.next().is_some()
                    || !matches!(part.kind()?, "sequence" | "choice" | "all")
                {
                    return Err(Invalid("invalid model group".into()));
                }
                self.particle(part, 0)
            };
            let a = model(new)?;
            let b = model(old)?;
            !restriction || self.registry.restricts(&a, &b)
        } else {
            let attributes = |e: Element| {
                for child in e.children() {
                    if !matches!(
                        child.kind()?,
                        "attribute" | "attributeGroup" | "anyAttribute"
                    ) {
                        return Err(Invalid("invalid attribute group".into()));
                    }
                }
                self.compile_body(e, false, TypeDefinition::default())
            };
            let a = attributes(new)?;
            let b = attributes(old)?;
            !restriction
                || (b
                    .attributes
                    .iter()
                    .filter(|d| d.required)
                    .all(|d| a.attributes.iter().any(|x| x.name == d.name && x.required))
                    && a.attributes.iter().filter(|x| !x.prohibited).all(|x| {
                        if let Some(y) = b.attributes.iter().find(|y| y.name == x.name) {
                            !y.prohibited && self.registry.compatible(x, y)
                        } else {
                            b.attribute_wildcard
                                .as_ref()
                                .is_some_and(|w| w.accepts(&x.name.uri))
                        }
                    })
                    && a.attribute_wildcard
                        .as_ref()
                        .is_none_or(|x| b.attribute_wildcard.as_ref().is_some_and(|y| x.subset(y))))
        };
        if valid {
            Ok(())
        } else {
            Err(Invalid("invalid group restriction".into()))
        }
    }
}
