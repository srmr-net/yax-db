use super::{Declaration, Document, HashMap, NamespaceConstraint, NodeKind, Notation, Particle, Process, QName, SchemaError, SchemaRegistry, Term, TypeDefinition, TypeId, Wildcard, XSD, derivation, identity, name, namespaces};
use crate::import::ncname;
use SchemaError::{Invalid, Unsupported};
use derivation::{EXTENSION, LIST, RESTRICTION, SUBSTITUTION, UNION, methods};
use std::sync::Arc;
type Result<T> = std::result::Result<T, SchemaError>;

mod redefine;
mod source;
mod types;
pub(super) use source::{Element, Source};
pub(crate) use source::target_namespace;
use source::qualified;

type Key = (u64, usize);
struct Compiler<'a> {
    pub(super) original_bases: HashMap<Key, Key>,
    pub(super) registry: &'a mut SchemaRegistry,
    pub(super) ids: HashMap<(u64, usize), TypeId>,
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
                    let q = declared_name(e, true, false)?;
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
                let q = declared_name(e, true, false)?;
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
                    let key = (kind == "attributeGroup", declared_name(e, true, false)?);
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
                    let q = declared_name(e, true, false)?;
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

pub(super) fn declared_name(e: Element, global: bool, attr: bool) -> Result<QName> {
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

pub(super) fn wildcard(e: Element) -> Result<Wildcard> {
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
                    s if s.starts_with("##") => Err(Invalid("invalid wildcard namespace".into())),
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
