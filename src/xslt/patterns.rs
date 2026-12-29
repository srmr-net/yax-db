use super::*;

#[derive(Debug, Clone)]
pub(super) struct Pattern {
    anchored: bool,
    steps: Vec<Step>,
}
#[derive(Debug, Clone)]
struct Step {
    test: Test,
    filter: Option<Query>,
    descendant: bool,
}
#[derive(Debug, Clone)]
enum Test {
    Document,
    Child,
    Text,
    Comment,
    Pi,
    Name {
        attribute: bool,
        uri: Option<String>,
        local: Option<String>,
    },
}

// Split only outside predicates, string literals and URI-qualified names.
pub(super) fn split(s: &str, delimiter: char) -> Result<Vec<&str>> {
    let mut parts = Vec::new();
    let (mut start, mut depth, mut quote) = (0, 0, None);
    for (i, c) in s.char_indices() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            }
        } else {
            match c {
                '\'' | '"' => quote = Some(c),
                '[' | '(' | '{' => depth += 1,
                ']' | ')' | '}' => depth -= 1,
                _ if depth == 0 && c == delimiter => {
                    parts.push(s[start..i].trim());
                    start = i + c.len_utf8();
                }
                _ => (),
            }
            if depth < 0 {
                return Err(error("XTSE0340", s));
            }
        }
    }
    if depth != 0 || quote.is_some() {
        return Err(error("XTSE0340", s));
    }
    parts.push(s[start..].trim());
    Ok(parts)
}

impl Pattern {
    pub fn compile(sc: &StaticContext, default: &str, source: &str) -> Result<(Self, Decimal)> {
        let anchored = source.starts_with('/');
        let path = source
            .strip_prefix("//")
            .or_else(|| source.strip_prefix('/'))
            .unwrap_or(source);
        if source == "/" {
            return Ok((
                Self {
                    anchored: true,
                    steps: vec![],
                },
                Decimal::new(-5, 1),
            ));
        }
        let mut steps = Vec::new();
        let mut descendant = source.starts_with("//");
        let mut priority = Decimal::new(-5, 1);
        for part in split(path, '/')? {
            if part.is_empty() {
                if steps.is_empty() || descendant {
                    return Err(error("XTSE0340", source));
                }
                descendant = true;
                continue;
            }
            let base = part.split('[').next().unwrap().trim();
            let filter = (base != part).then(|| xpath(sc, part)).transpose()?;
            let attribute =
                base.starts_with('@') || base.starts_with("attribute::") || base == "attribute()";
            let name = base
                .strip_prefix('@')
                .or_else(|| base.strip_prefix("attribute::"))
                .or_else(|| base.strip_prefix("child::"))
                .unwrap_or(base);
            let test = match name {
                "document-node()" if !attribute => Test::Document,
                "node()" if !attribute => Test::Child,
                "text()" if !attribute => Test::Text,
                "comment()" if !attribute => Test::Comment,
                "processing-instruction()" if !attribute => Test::Pi,
                "*" | "element()" | "attribute()" | "node()" => Test::Name {
                    attribute,
                    uri: None,
                    local: None,
                },
                _ => {
                    let bad = || error("XTSE0340", part);
                    let (uri, local) = if let Some(local) = name.strip_prefix("*:") {
                        if !crate::import::ncname(local) {
                            return Err(bad());
                        }
                        priority = Decimal::new(-25, 2);
                        (None, Some(local.into()))
                    } else if let Some(prefix) = name.strip_suffix(":*") {
                        priority = Decimal::new(-25, 2);
                        (
                            Some(
                                sc.variable_name(&format!("{prefix}:x"))
                                    .map_err(|_| bad())?
                                    .uri,
                            ),
                            None,
                        )
                    } else {
                        let mut q = sc.variable_name(name).map_err(|_| bad())?;
                        if !attribute && !name.contains(':') && !name.starts_with("Q{") {
                            q.uri = default.into();
                        }
                        priority = Decimal::ZERO;
                        (Some(q.uri), Some(q.local))
                    };
                    Test::Name {
                        attribute,
                        uri,
                        local,
                    }
                }
            };
            steps.push(Step {
                test,
                filter,
                descendant,
            });
            descendant = false;
        }
        if descendant {
            return Err(error("XTSE0340", source));
        }
        if anchored || steps.len() > 1 || steps[0].filter.is_some() {
            priority = Decimal::new(5, 1);
        }
        Ok((Self { anchored, steps }, priority))
    }

    pub fn document_only(&self) -> bool {
        self.steps.is_empty()
    }
    pub fn key(&self) -> Option<(bool, QName)> {
        match &self.steps.last()?.test {
            Test::Name {
                attribute,
                uri: Some(uri),
                local: Some(local),
            } => Some((
                *attribute,
                QName {
                    uri: uri.clone(),
                    local: local.clone(),
                },
            )),
            _ => None,
        }
    }

    pub fn variables(&self) -> impl Iterator<Item = &QName> {
        self.steps
            .iter()
            .filter_map(|s| s.filter.as_ref())
            .flat_map(Query::external_names)
    }
    pub fn matches<'a>(&self, node: &Node<'a>, globals: &execute::Globals<'_, 'a>) -> Result<bool> {
        self.matches_in(node, globals, None)
    }
    pub fn matches_in<'a>(
        &self,
        node: &Node<'a>,
        globals: &execute::Globals<'_, 'a>,
        locals: Option<&HashMap<QName, Sequence<'a>>>,
    ) -> Result<bool> {
        if self.steps.is_empty() {
            return Ok(node.kind() == NodeKind::Document);
        }
        let mut work = vec![(self.steps.len() - 1, node.clone())];
        while let Some((i, n)) = work.pop() {
            let step = &self.steps[i];
            if !step.test.matches(&n) {
                continue;
            }
            let parent = |n: &Node<'_>| {
                (n.pre() != n.root_pre())
                    .then(|| n.document().table().parent(n.pre()))
                    .flatten()
            };
            if let Some(q) = &step.filter {
                let Some(p) = parent(&n) else { continue };
                if !globals
                    .evaluate(q, focus(&n.at(p), 1, 1, globals.scan), locals)?
                    .iter()
                    .any(|v| matches!(v,Item::Node(x) if x==&n))
                {
                    continue;
                }
            }
            if i == 0 && !self.anchored {
                return Ok(true);
            }
            let mut ancestor = parent(&n);
            while let Some(p) = ancestor {
                let a = n.at(p);
                if i > 0 {
                    work.push((i - 1, a.clone()));
                } else if a.kind() == NodeKind::Document {
                    return Ok(true);
                }
                if !step.descendant {
                    break;
                }
                ancestor = parent(&a);
            }
        }
        Ok(false)
    }
}
impl Test {
    fn matches(&self, n: &Node<'_>) -> bool {
        match (self, n.kind()) {
            (Self::Document, NodeKind::Document)
            | (Self::Text, NodeKind::Value(ValueKind::Text))
            | (Self::Comment, NodeKind::Value(ValueKind::Comment))
            | (Self::Pi, NodeKind::Value(ValueKind::ProcessingInstruction(_))) => true,
            (Self::Child, k) => !matches!(
                k,
                NodeKind::Document
                    | NodeKind::Value(ValueKind::Attribute(_) | ValueKind::Namespace(_))
            ),
            (
                Self::Name {
                    attribute,
                    uri,
                    local,
                },
                k,
            ) if matches!(
                (attribute, k),
                (true, NodeKind::Value(ValueKind::Attribute(_))) | (false, NodeKind::Element(_))
            ) =>
            {
                let name = n.document().name(n.pre()).unwrap();
                uri.as_ref().is_none_or(|u| u == name.uri)
                    && local.as_ref().is_none_or(|l| l == name.local)
            }
            _ => false,
        }
    }
}
