use super::*;
use patterns::Pattern;

#[derive(Debug, Default)]
pub(super) struct Rules {
    exact: HashMap<(bool, QName), Vec<Rule>>,
    general: Vec<Rule>,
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
    pattern: Pattern,
    priority: Decimal,
    body: usize,
}
impl Rules {
    pub fn add(&mut self, pattern: Pattern, priority: Decimal, body: usize) {
        let list = if let Some(key) = pattern.key() {
            self.exact.entry(key).or_default()
        } else {
            &mut self.general
        };
        list.push(Rule {
            pattern,
            priority,
            body,
        });
    }
    pub fn sole_document_rule(&self) -> Option<usize> {
        match self.general.as_slice() {
            [rule] if rule.pattern.document_only() => Some(rule.body),
            _ => None,
        }
    }
    pub fn select<'a>(
        &self,
        n: &Node<'a>,
        globals: &execute::Globals<'_, 'a>,
    ) -> Result<Option<usize>> {
        let exact = n.document().name(n.pre()).and_then(|name| {
            self.exact.get(&(
                matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_))),
                QName {
                    uri: name.uri.into(),
                    local: name.local.into(),
                },
            ))
        });
        let mut best: Option<&Rule> = None;
        let mut tied = false;
        for rule in exact.into_iter().flatten().chain(&self.general) {
            if best.is_some_and(|b| b.priority > rule.priority)
                || !rule.pattern.matches(n, globals)?
            {
                continue;
            }
            if let Some(b) = best
                && b.priority == rule.priority
            {
                tied |= b.body != rule.body;
                if b.body > rule.body {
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
        Ok(best.map(|r| r.body))
    }
}
