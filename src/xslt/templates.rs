use super::*;
use patterns::Pattern;

#[derive(Debug, Default)]
pub(super) struct Rules {
    pub streamable: bool,
    exact: HashMap<(bool, QName), Vec<Rule>>,
    general: Vec<Rule>,
    pub accumulators: AccumulatorNames,
    pub fail_ties: bool,
    pub policy: Policy,
}
#[derive(Debug, Default, Clone, Copy)]
pub(super) enum Policy {
    #[default]
    Text,
    ShallowSkip,
    ShallowCopy,
    DeepCopy,
    DeepSkip,
    Fail,
}
#[derive(Debug)]
struct Rule {
    branch: usize,
    precedence: Precedence,
    pattern: Pattern,
    priority: Decimal,
    body: usize,
}
#[derive(Debug, Clone, Copy)]
pub(super) struct Precedence {
    pub rank: usize,
    pub first: usize,
}
#[derive(Clone, Copy)]
pub(super) struct Current {
    branch: usize,
    precedence: Precedence,
    priority: Decimal,
    pub body: usize,
}
impl Current {
    fn order(self) -> (usize, Decimal, usize, usize) {
        (self.precedence.rank, self.priority, self.body, self.branch)
    }
}
impl Rule {
    fn current(&self) -> Current {
        Current {
            branch: self.branch,
            precedence: self.precedence,
            priority: self.priority,
            body: self.body,
        }
    }
}
impl Rules {
    pub fn add(
        &mut self,
        pattern: Pattern,
        priority: Decimal,
        body: usize,
        precedence: Precedence,
        branch: usize,
    ) {
        let list = if let Some(key) = pattern.key() {
            self.exact.entry(key).or_default()
        } else {
            &mut self.general
        };
        list.push(Rule {
            branch,
            precedence,
            pattern,
            priority,
            body,
        });
    }
    pub fn bodies(&self) -> impl Iterator<Item = usize> + '_ {
        self.exact
            .values()
            .flatten()
            .chain(&self.general)
            .map(|r| r.body)
    }
    pub fn record_rules(&self, mut check: impl FnMut(usize) -> bool) -> bool {
        self.exact
            .values()
            .flatten()
            .chain(&self.general)
            .all(|r| r.pattern.document_only() || r.pattern.record_local() && check(r.body))
    }
    pub fn root_element_rule(&self, name: &QName) -> Option<usize> {
        if !self.general.is_empty() || !self.accumulators.is_empty() {
            return None;
        }
        let [rule] = self.exact.get(&(false, name.clone()))?.as_slice() else {
            return None;
        };
        rule.pattern.single_element().then_some(rule.body)
    }
    pub fn sole_document_rule(&self) -> Option<usize> {
        match self.general.as_slice() {
            [rule] if rule.pattern.document_only() => Some(rule.body),
            _ => None,
        }
    }
    pub fn select<'a>(
        &self,
        item: &Item<'a>,
        globals: &execute::Globals<'_, 'a>,
        resume: Option<(Current, bool)>,
    ) -> Result<Option<Current>> {
        let exact = if let Item::Node(n) = item {
            n.document().name(n.pre()).and_then(|name| {
                self.exact.get(&(
                    matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_))),
                    QName {
                        uri: name.uri.into(),
                        local: name.local.into(),
                    },
                ))
            })
        } else {
            None
        };
        let mut best: Option<&Rule> = None;
        let mut tied = false;
        for rule in exact.into_iter().flatten().chain(&self.general) {
            if let Some((previous, imports)) = resume {
                if imports {
                    if !(previous.precedence.first..previous.precedence.rank)
                        .contains(&rule.precedence.rank)
                    {
                        continue;
                    }
                } else if rule.current().order() >= previous.order() {
                    continue;
                }
            }
            if best.is_some_and(|b| {
                (b.precedence.rank, b.priority) > (rule.precedence.rank, rule.priority)
            }) {
                continue;
            }
            // Dynamic XPath errors in a pattern are recoverable non-matches.
            match rule.pattern.matches(item, globals) {
                Ok(true) => (),
                Ok(false) => continue,
                Err(e)
                    if e.code.starts_with("FO")
                        || e.code.starts_with("XPTY")
                        || e.code.starts_with("XPDY") =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
            if let Some(b) = best
                && b.precedence.rank == rule.precedence.rank
                && b.priority == rule.priority
            {
                tied |= b.body != rule.body;
                if b.current().order() > rule.current().order() {
                    continue;
                }
            } else {
                tied = false;
            }
            best = Some(rule);
        }
        if tied && self.fail_ties {
            return Err(error("XTDE0540", "ambiguous template match"));
        }
        Ok(best.map(Rule::current))
    }
}
