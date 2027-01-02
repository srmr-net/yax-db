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
    singleton: Option<Query>,
    descendant: bool,
}
#[derive(Debug, Clone)]
enum Test {
    Key(Box<Query>),
    Alternatives(Vec<Test>),
    Item,
    Typed(std::sync::Arc<BindingType>),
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
        let mut context = sc.clone();
        context.xslt_pattern = true;
        let sc = &context;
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
            if steps.is_empty()
                && !anchored
                && part
                    .strip_prefix("key")
                    .is_some_and(|s| s.trim_start().starts_with('('))
            {
                let query = xpath(sc, part)?;
                if !query.key_pattern_head() {
                    return Err(error("XTSE0340", part));
                }
                steps.push(Step {
                    test: Test::Key(Box::new(query)),
                    filter: None,
                    singleton: None,
                    descendant: false,
                });
                priority = Decimal::new(5, 1);
                continue;
            }
            // A path step can be a parenthesized union of simple node tests.
            if !steps.is_empty()
                && let Some(group) = part.strip_prefix('(').and_then(|s| s.strip_suffix(')'))
            {
                let mut tests = Vec::new();
                for branch in split(group, '|')? {
                    let (pattern, _) = Self::compile(sc, default, branch)?;
                    let [step] = pattern.steps.as_slice() else {
                        return Err(error("XTSE0340", part));
                    };
                    if pattern.anchored
                        || step.filter.is_some()
                        || matches!(step.test, Test::Key(_) | Test::Item)
                    {
                        return Err(error("XTSE0340", part));
                    }
                    tests.push(step.test.clone());
                }
                steps.push(Step {
                    test: Test::Alternatives(tests),
                    filter: None,
                    singleton: None,
                    descendant,
                });
                descendant = false;
                continue;
            }
            let base = part.split('[').next().unwrap().trim();
            if base.starts_with('(') || (base == "." && (part != source || anchored)) {
                return Err(error("XTSE0340", part));
            }
            let filter = (base != part && base != ".")
                .then(|| xpath(sc, part))
                .transpose()?;
            let singleton = (base != part)
                .then(|| xpath(sc, &format!(".{}", &part[base.len()..])))
                .transpose()?;
            let attribute =
                base.starts_with('@') || base.starts_with("attribute::") || base == "attribute()";
            let name = base
                .strip_prefix('@')
                .or_else(|| base.strip_prefix("attribute::"))
                .or_else(|| base.strip_prefix("child::"))
                .unwrap_or(base);
            let test = match name {
                "." if !anchored && steps.is_empty() => Test::Item,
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
                _ if name.split_once('(').is_some_and(|(kind, _)| {
                    matches!(
                        kind.trim(),
                        "element"
                            | "attribute"
                            | "schema-element"
                            | "schema-attribute"
                            | "processing-instruction"
                            | "document-node"
                    )
                }) =>
                {
                    let test = BindingType::compile(sc, name).map_err(|e| {
                        if e.code == crate::query::ErrorCode::XPST0003 {
                            error("XTSE0340", part)
                        } else {
                            query_error(e, Some(name))
                        }
                    })?;
                    priority = kind_priority(name)?;
                    Test::Typed(test.into())
                }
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
                singleton,
                descendant,
            });
            descendant = false;
        }
        if descendant {
            return Err(error("XTSE0340", source));
        }
        if anchored || steps.len() > 1 || steps[0].singleton.is_some() {
            priority = Decimal::new(5, 1);
        }
        Ok((Self { anchored, steps }, priority))
    }

    pub fn group_local(&self) -> bool {
        self.record_local()
            || matches!(self.steps.as_slice(), [step]
            if !matches!(step.test, Test::Key(_) | Test::Alternatives(_))
            && step.singleton.as_ref().is_some_and(Query::group_pattern))
    }

    pub fn record_local(&self) -> bool {
        self.steps.iter().all(|s| {
            s.filter.is_none()
                && s.singleton.is_none()
                && !matches!(s.test, Test::Key(_) | Test::Alternatives(_))
        })
    }
    pub fn single_element(&self) -> bool {
        self.steps.len() == 1 && self.record_local() && matches!(self.key(), Some((false, _)))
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
            .filter_map(|s| match &s.test {
                Test::Key(q) => Some(q.as_ref()),
                _ => s.filter.as_ref().or(s.singleton.as_ref()),
            })
            .flat_map(Query::external_names)
    }
    pub fn matches<'a>(&self, item: &Item<'a>, globals: &execute::Globals<'_, 'a>) -> Result<bool> {
        if let Item::Node(node) = item {
            return self.matches_in(node, globals, None);
        }
        let [
            Step {
                test: Test::Item,
                singleton,
                ..
            },
        ] = self.steps.as_slice()
        else {
            return Ok(false);
        };
        let Some(query) = singleton else {
            return Ok(true);
        };
        let mut ctx = DynamicContext::default();
        ctx.set_focus(item.clone(), 1, 1)
            .map_err(|e| error("XPTY0004", e))?;
        ctx.current = Some(item.clone());
        Ok(!globals.evaluate(query, ctx, None)?.is_empty())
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
            if let Test::Key(q) = &step.test {
                let mut ctx = focus(&n, 1, 1, globals.scan);
                ctx.current = Some(Item::Node(node.clone()));
                if globals
                    .evaluate(q, ctx, locals)?
                    .iter()
                    .any(|v| matches!(v,Item::Node(x) if x==&n))
                {
                    return Ok(true);
                }
                continue;
            }
            if !step.test.matches(&n) {
                continue;
            }
            let parent = |n: &Node<'_>| {
                (n.pre() != n.root_pre())
                    .then(|| n.document().table().parent(n.pre()))
                    .flatten()
            };
            let pattern_focus = |context: &Node<'a>| {
                let mut ctx = focus(context, 1, 1, globals.scan);
                ctx.current = Some(Item::Node(node.clone()));
                ctx
            };
            if let (Some(q), Some(p)) = (&step.filter, parent(&n)) {
                if !globals
                    .evaluate(q, pattern_focus(&n.at(p)), locals)?
                    .iter()
                    .any(|v| matches!(v,Item::Node(x) if x==&n))
                {
                    continue;
                }
            } else if let Some(q) = &step.singleton
                && globals.evaluate(q, pattern_focus(&n), locals)?.is_empty()
            {
                continue;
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
            (Self::Alternatives(tests), _) => tests.iter().any(|test| test.matches(n)),
            (Self::Item, _) => true,
            (Self::Typed(test), _) => test.matches_node(n),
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

// A document test inherits its contained element test's priority.
fn kind_priority(name: &str) -> Result<Decimal> {
    let (kind, args) = name
        .split_once('(')
        .ok_or_else(|| error("XTSE0340", name))?;
    let args = args
        .trim_end_matches(char::is_whitespace)
        .strip_suffix(')')
        .ok_or_else(|| error("XTSE0340", name))?
        .trim();
    if args.is_empty() {
        return Ok(Decimal::new(-5, 1));
    }
    if kind.trim() == "document-node" {
        return kind_priority(args);
    }
    let fields = split(args, ',')?;
    Ok(
        if kind.trim().starts_with("schema-") || (fields.len() == 2 && fields[0] != "*") {
            Decimal::new(25, 2)
        } else if fields == ["*"] {
            Decimal::new(-5, 1)
        } else {
            Decimal::ZERO
        },
    )
}
