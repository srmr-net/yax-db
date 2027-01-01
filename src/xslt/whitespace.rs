//! XSLT source-tree whitespace rules. Stylesheet text and result trees are
//! handled separately by the compiler and sequence constructor.
use super::*;

#[derive(Debug, Clone, Copy)]
struct Rule {
    rank: usize,
    order: usize,
    strip: bool,
}

#[derive(Debug, Default, Clone)]
pub(super) struct Rules {
    any: Option<Rule>,
    namespace: HashMap<String, Rule>,
    local: HashMap<String, Rule>,
    exact: HashMap<String, HashMap<String, Rule>>,
    order: usize,
    strips: bool,
}

impl Rules {
    pub fn declare(
        &mut self,
        elements: &str,
        strip: bool,
        rank: usize,
        sc: &StaticContext,
        default: &str,
    ) -> Result<()> {
        for token in elements.split_ascii_whitespace() {
            let invalid = || error("XTSE0020", token);
            let resolve = |name: &str| {
                sc.variable_name(name).map_err(|code| {
                    if code == crate::query::ErrorCode::XPST0081 {
                        error("XTSE0280", token)
                    } else {
                        invalid()
                    }
                })
            };
            self.order += 1;
            self.strips |= strip;
            let rule = Rule {
                rank,
                order: self.order,
                strip,
            };
            let previous = if token == "*" {
                self.any.replace(rule)
            } else if let Some(local) = token.strip_prefix("*:") {
                if !crate::import::ncname(local) {
                    return Err(invalid());
                }
                self.local.insert(local.into(), rule)
            } else if let Some(prefix) = token.strip_suffix(":*") {
                if !crate::import::ncname(prefix) {
                    return Err(invalid());
                }
                self.namespace
                    .insert(resolve(&format!("{prefix}:_"))?.uri, rule)
            } else if token.starts_with("Q{") && token.ends_with("}*") {
                let uri = resolve(&format!("{}_", &token[..token.len() - 1]))?.uri;
                self.namespace.insert(uri, rule)
            } else {
                let mut name = resolve(token)?;
                if !token.contains(':') && !token.starts_with("Q{") {
                    name.uri = default.into();
                }
                self.exact
                    .entry(name.uri)
                    .or_default()
                    .insert(name.local, rule)
            };
            // Modules are visited from lowest to highest import precedence.
            if previous.is_some_and(|r| r.rank == rank && r.strip != strip) {
                return Err(error("XTSE0270", token));
            }
        }
        Ok(())
    }

    fn strips(&self, name: Name<'_>) -> bool {
        let exact = self.exact.get(name.uri).and_then(|m| m.get(name.local));
        [
            (self.any.as_ref(), 0),
            (self.namespace.get(name.uri), 1),
            (self.local.get(name.local), 1),
            (exact, 2),
        ]
        .into_iter()
        .filter_map(|(r, priority)| r.map(|r| (r, priority)))
        .max_by_key(|(r, priority)| (r.rank, *priority, r.order))
        .is_some_and(|(r, _)| r.strip)
    }

    pub fn prepare<'a>(&self, input: &Node<'a>) -> Result<View<'a>> {
        let original = input.at(input.root_pre());
        let mut removed = Vec::new();
        let types = input.types.as_deref();
        if self.strips || types.is_some_and(|t| !t.unavailable.is_empty()) {
            let doc = input.document();
            let records = doc.table().records();
            let start = original.pre();
            let end = start + records[start].subtree_size() as usize;
            // Element end, inherited xml:space, and the direct text-child policy.
            let mut stack: Vec<(usize, bool, bool)> = Vec::new();
            for (pre, record) in records.iter().enumerate().take(end).skip(start) {
                while stack.last().is_some_and(|s| s.0 <= pre) {
                    stack.pop();
                }
                match record.kind() {
                    NodeKind::Element(_) => {
                        let mut preserve = stack.last().is_some_and(|s| s.1);
                        for a in doc.table().attributes(pre).unwrap() {
                            let name = doc.name(a).unwrap();
                            if name.uri == "http://www.w3.org/XML/1998/namespace"
                                && name.local == "space"
                            {
                                match doc.value(a) {
                                    Some("preserve") => preserve = true,
                                    Some("default") => preserve = false,
                                    _ => (),
                                }
                                break;
                            }
                        }
                        let strip = types.is_some_and(|t| t.unavailable.contains(&pre))
                            || (!preserve
                                && !types.is_some_and(|t| t.values.contains_key(&pre))
                                && self.strips(doc.name(pre).unwrap()));
                        stack.push((pre + record.subtree_size() as usize, preserve, strip));
                    }
                    NodeKind::Value(ValueKind::Text)
                        if stack.last().is_some_and(|s| s.2)
                            && doc
                                .value(pre)
                                .unwrap()
                                .bytes()
                                .all(|c| matches!(c, b' ' | b'\t' | b'\r' | b'\n')) =>
                    {
                        removed.push(pre)
                    }
                    _ => (),
                }
            }
        }
        let root = if removed.is_empty() {
            original.clone()
        } else {
            original.without_text(&removed)?
        };
        Ok(View {
            original,
            root,
            removed,
        })
    }
}

// The initial selection and global context can point into the same source.
// Both must use the same filtered node identities, even when their PREs shift.
pub(super) struct View<'a> {
    original: Node<'a>,
    pub root: Node<'a>,
    removed: Vec<usize>,
}
impl<'a> View<'a> {
    pub fn contains(&self, n: &Node<'a>) -> bool {
        self.original == n.at(n.root_pre())
    }
    pub fn select(&self, n: Node<'a>) -> Option<Node<'a>> {
        if self.removed.is_empty() {
            return Some(n);
        }
        match self.removed.binary_search(&n.pre()) {
            Ok(_) => None,
            Err(count) => Some(
                self.root
                    .at(self.root.pre() + (n.pre() - self.original.pre()) - count),
            ),
        }
    }
}
