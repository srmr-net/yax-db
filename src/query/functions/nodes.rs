//! Functions over stored and transient trees.
use super::{Atomic, DynamicContext, Item, QName, Result, Sequence, TYPE, library, resolve_uri, schema, strings};
use crate::query::{Bindings, FN, Node, types};
use crate::query::ErrorCode::{FOCA0002, FODC0001, FONS0004, FORG0001, XPDY0002};
use crate::Document;
use crate::{NodeKind, ValueKind};
use library::text_type;
use std::collections::{BTreeMap, HashSet};
const XML: &str = "http://www.w3.org/XML/1998/namespace";

fn ancestors(d: &Document, p: usize) -> impl Iterator<Item = usize> + '_ {
    std::iter::successors(Some(p), move |&i| d.table().parent(i))
}
fn attribute<'d>(d: &'d Document, p: usize, local: &str) -> Option<&'d str> {
    let a = d
        .table()
        .attributes(p)?
        .find(|&i| d.name(i).is_some_and(|q| q.uri == XML && q.local == local))?;
    d.value(a)
}
pub(in crate::query) fn bindings(d: &Document, p: usize) -> BTreeMap<&str, &str> {
    let mut map = BTreeMap::from([("xml", XML)]);
    for (prefix, uri) in d.namespace_scope(p) {
        map.entry(prefix).or_insert(uri);
    }
    map.retain(|_, v| !v.is_empty());
    map
}
fn path(d: &Document, p: usize, root: usize) -> String {
    use NodeKind::{Document, Element, Value};
    use ValueKind::{Attribute, Comment, Namespace, ProcessingInstruction, Text};
    let table = d.table();
    let mut parts = vec![];
    for i in ancestors(d, p).take_while(|i| *i != root) {
        let kind = table.records()[i].kind();
        let name = d.name(i);
        let mut step = match kind {
            Element(_) => {
                let Some(q) = name else { break };
                format!("Q{{{}}}{}", q.uri, q.local)
            }
            Value(Attribute(_)) => {
                let Some(q) = name else { break };
                if q.uri.is_empty() {
                    format!("@{}", q.local)
                } else {
                    format!("@Q{{{}}}{}", q.uri, q.local)
                }
            }
            Value(ProcessingInstruction(_)) => {
                let Some(q) = name else { break };
                format!("processing-instruction({})", q.local)
            }
            Value(Comment) => "comment()".into(),
            Value(Text) => "text()".into(),
            Document | Value(Namespace(_)) => break,
        };
        if !matches!(kind, Value(Attribute(_)))
            && let Some(parent) = table.parent(i)
        {
            let pos = std::iter::successors(table.first_child(parent), |&j| table.next_sibling(j))
                .take_while(|&j| j < i)
                .filter(|&j| table.records()[j].kind() == kind)
                .count()
                + 1;
            step.push_str(&format!("[{pos}]"));
        }
        parts.push(step);
    }
    parts.reverse();
    if root == 0 {
        format!("/{}", parts.join("/"))
    } else {
        parts.insert(0, format!("Q{{{FN}}}root()"));
        parts.join("/")
    }
}
fn extremes<'a>(items: Sequence<'a>, outer: bool) -> Sequence<'a> {
    let mut nodes: Vec<_> = items
        .into_iter()
        .filter_map(|i| if let Item::Node(n) = i { Some(n) } else { None })
        .collect();
    nodes.sort_by_key(Node::order_key);
    nodes.dedup();
    let mut out = Vec::new();
    let mut iter = nodes.into_iter().peekable();
    let mut covered = None;
    while let Some(node) = iter.next() {
        let (doc, p) = node.order_key();
        let end = p + node.document().table().records()[p].subtree_size() as usize;
        if outer {
            if covered.is_some_and(|(d, e)| doc == d && p < e) {
                continue;
            }
            covered = Some((doc, end));
        } else if iter
            .peek()
            .is_some_and(|n| n.order_key().0 == doc && n.pre() < end)
        {
            continue;
        }
        out.push(Item::Node(node));
    }
    out
}

pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    use Atomic::{Boolean, String as Str};
    if matches!(name, "innermost" | "outermost") {
        return Ok(extremes(input, name == "outermost"));
    }
    let second = matches!(
        name,
        "id" | "idref" | "element-with-id" | "lang" | "resolve-QName" | "namespace-uri-for-prefix"
    );
    let node = if second {
        if let Some(arg) = args.first() {
            arg.first()
        } else {
            Some(
                &ctx.focus
                    .as_ref()
                    .ok_or((XPDY0002, "missing context item"))?
                    .0,
            )
        }
    } else {
        input.first()
    };
    let n = match node {
        Some(Item::Node(n)) => n,
        Some(_) => return Err(TYPE),
        None => {
            return Ok(match name {
                "name" | "local-name" | "generate-id" => vec![Item::Atomic(Str(String::new()))],
                "namespace-uri" => vec![Item::Atomic(text_type("anyURI", String::new()))],
                "has-children" => vec![Item::Atomic(Boolean(false))],
                _ => vec![],
            });
        }
    };
    let d = n.document();
    let p = n.pre();
    let q = d.name(p);
    let lexical = || {
        q.map_or_else(String::new, |q| {
            if q.prefix.is_empty() {
                q.local.to_owned()
            } else {
                format!("{}:{}", q.prefix, q.local)
            }
        })
    };
    let value = match name {
        "node-name" => {
            let Some(q) = q else { return Ok(vec![]) };
            schema::derived(
                "QName",
                lexical(),
                Some(Atomic::QName(QName {
                    uri: q.uri.into(),
                    local: q.local.into(),
                })),
            )
        }
        "local-name" => Str(q.map_or("", |q| q.local).into()),
        "name" => Str(lexical()),
        "namespace-uri" => text_type("anyURI", q.map_or("", |q| q.uri).into()),
        "root" => return Ok(vec![Item::Node(n.at(n.root_pre()))]),
        "has-children" => Boolean(d.table().first_child(p).is_some()),
        "nilled" if matches!(n.kind(), NodeKind::Element(_)) => Boolean(n.nilled()),
        "nilled" => return Ok(vec![]),
        "document-uri" => {
            if p != 0 {
                return Ok(vec![]);
            }
            let Some(uri) = n.resolved_uri().or_else(|| {
                ctx.resources
                    .documents
                    .iter()
                    .filter(|(_, doc)| std::ptr::eq(doc.document(), d))
                    .map(|(u, _)| u.as_str())
                    .min()
            }) else {
                return Ok(vec![]);
            };
            text_type("anyURI", uri.to_owned())
        }
        // A detached leaf has no parent from which to inherit a base URI.
        // The owner of a computed attribute is only a storage detail.
        "base-uri"
            if matches!(n.kind(), NodeKind::Value(_))
                && (p == n.root_pre()
                    || matches!(n.kind(), NodeKind::Value(ValueKind::Namespace(_)))) =>
        {
            return Ok(vec![]);
        }
        "base-uri" => {
            let mut base = ctx
                .resources
                .documents
                .iter()
                .filter(|(_, doc)| std::ptr::eq(doc.document(), d))
                .map(|(u, _)| u.clone())
                .min()
                .or_else(|| {
                    match n.borrowed() {
                        Some(_) => ctx.base_uri.as_deref(),
                        None => n.base(),
                    }
                    .map(str::to_owned)
                });
            for uri in ancestors(d, p)
                .filter_map(|i| attribute(d, i, "base"))
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                // A malformed percent escape is a lexical error, independent
                // of whether a relative URI has a usable base.
                const PERCENT_ESCAPE_LEN: usize = 3;
                if uri.match_indices('%').any(|(i, _)| {
                    !uri.as_bytes()
                        .get(i + 1..i + PERCENT_ESCAPE_LEN)
                        .is_some_and(|pair| pair.iter().all(u8::is_ascii_hexdigit))
                }) {
                    return Err((FORG0001, "invalid percent escape in xml:base"));
                }
                base = resolve_uri(uri, base.as_deref()).ok();
            }
            let Some(base) = base else { return Ok(vec![]) };
            text_type("anyURI", base)
        }
        "generate-id" => {
            use std::hash::{Hash, Hasher};
            let mut h = std::hash::DefaultHasher::new();
            n.order_key().hash(&mut h);
            Str(format!("n{:x}", h.finish()))
        }
        "path" => Str(path(d, p, n.root_pre())),
        "in-scope-prefixes" => {
            return Ok(bindings(d, p)
                .into_keys()
                .map(|p| Item::Atomic(Str(p.into())))
                .collect());
        }
        "namespace-uri-for-prefix" => {
            let map = bindings(d, p);
            let Some(uri) = map.get(strings::string(&input)?.as_str()) else {
                return Ok(vec![]);
            };
            text_type("anyURI", (*uri).into())
        }
        "resolve-QName" => {
            if input.is_empty() {
                return Ok(vec![]);
            }
            let ns = bindings(d, p)
                .into_iter()
                .map(|(p, u)| (p.to_owned(), u.to_owned()))
                .collect();
            return types::cast(
                input,
                "QName",
                false,
                &Bindings {
                    prefixes: ns,
                    ..Default::default()
                },
            )
            .map_err(|c| {
                (
                    if c == FONS0004 { FONS0004 } else { FOCA0002 },
                    "invalid QName",
                )
            });
        }
        "lang" => {
            let lang = strings::string(&input)?.to_ascii_lowercase();
            Boolean(
                ancestors(d, p)
                    .take_while(|&i| i >= n.root_pre())
                    .find_map(|i| attribute(d, i, "lang"))
                    .is_some_and(|actual| {
                        let actual = actual.to_ascii_lowercase();
                        actual == lang
                            || actual
                                .strip_prefix(&lang)
                                .is_some_and(|suffix| suffix.starts_with('-'))
                    }),
            )
        }
        "id" | "element-with-id" | "idref" if n.root_pre() != 0 => {
            return Err((FODC0001, "ID lookup requires a document root"));
        }
        "id" | "element-with-id" | "idref" => {
            let ids: HashSet<_> = input
                .iter()
                .flat_map(|v| {
                    v.string_value()
                        .split_ascii_whitespace()
                        .map(str::to_owned)
                        .collect::<Vec<_>>()
                })
                .collect();
            let mut hits = std::collections::BTreeSet::new();
            if name != "idref" {
                for i in d.table().descendants(0).into_iter().flatten() {
                    if attribute(d, i, "id").is_some_and(|id| {
                        ids.contains(id.trim()) && crate::import::ncname(id.trim())
                    }) {
                        hits.insert(i);
                    }
                }
            }
            if let Some(types) = &n.types {
                for (&pre, values) in types.values.iter().chain(&types.stripped_ids) {
                    let target = if name == "idref" { "IDREF" } else { "ID" };
                    if name != "idref" && values.len() != 1 {
                        continue;
                    }
                    // is-idrefs belongs to the whole node, including mixed lists.
                    if !values.iter().any(|v| v.type_name() == target)
                        || !values.iter().any(|v| ids.contains(&v.string_value()))
                    {
                        continue;
                    }
                    let attr = matches!(
                        d.table().records()[pre].kind(),
                        NodeKind::Value(ValueKind::Attribute(_))
                    );
                    if name == "element-with-id" || name == "id" && attr {
                        if let Some(parent) = d.table().parent(pre)
                            && matches!(d.table().records()[parent].kind(), NodeKind::Element(_))
                        {
                            hits.insert(parent);
                        }
                    } else {
                        hits.insert(pre);
                    }
                }
            }
            return Ok(hits.into_iter().map(|i| Item::Node(n.at(i))).collect());
        }
        _ => return Err(TYPE),
    };
    Ok(vec![Item::Atomic(value)])
}
