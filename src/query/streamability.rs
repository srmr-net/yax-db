//! Conservative checks for XSLT execution over independent child subtrees.
use super::{
    Expr, Kind, Query,
    parser::{Axis, Start, Test},
};

impl Query {
    fn stream_path(&self) -> Option<&[super::parser::Step]> {
        let Kind::Path(start, steps) = &self.expr.kind else {
            return None;
        };
        if let Start::Input(e) = start
            && !matches!(e.kind, Kind::Context)
        {
            return None;
        }
        Some(steps)
    }

    pub(crate) fn selects_records(&self) -> bool {
        let Some(steps) = self.stream_path() else {
            return false;
        };
        // Only the second step is split across records. Numeric or
        // positional predicates there would observe a different sequence.
        steps.len() >= 2
            && steps.iter().enumerate().all(|(i, step)| {
                if i >= 2 {
                    return matches!(
                        step.axis,
                        Axis::Child
                            | Axis::Descendant
                            | Axis::DescendantOrSelf
                            | Axis::SelfNode
                            | Axis::Attribute
                    ) && step.predicates.iter().all(local);
                }
                step.axis == Axis::Child
                    && !step.deep
                    && matches!(
                        step.test,
                        Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
                    )
                    && (step.predicates.is_empty()
                        || i == 1 && step.predicates.iter().all(record_filter))
            })
    }

    /// The deepest safe split is the last child element before a step
    /// that needs its parent's complete subtree or a predicate on an ancestor.
    pub(crate) fn record_depth(&self) -> usize {
        let steps = self.stream_path().unwrap();
        let mut depth = 0;
        for step in steps {
            if step.axis != Axis::Child
                || step.deep
                || !matches!(
                    step.test,
                    Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
                )
                || !step.predicates.iter().all(record_filter)
            {
                break;
            }
            depth += 1;
            if !step.predicates.is_empty() {
                break;
            }
        }
        depth
    }

    // Restrict accumulator actions to scalar folds. In particular a
    // sequence of prior context nodes could retain the entire input.
    pub(crate) fn scalar_fold(&self) -> bool {
        match &self.expr.kind {
            Kind::Literal(_) => true,
            Kind::Binary(op, a, b) => {
                matches!(op.as_str(), "+" | "-" | "*" | "div" | "idiv" | "mod")
                    && local(a)
                    && local(b)
            }
            Kind::Call(n, args) => {
                matches!(
                    n.as_str(),
                    "count" | "sum" | "number" | "string" | "boolean" | "concat"
                ) && args.iter().all(local)
            }
            _ => false,
        }
    }

    pub(crate) fn constant_initializer(&self) -> bool {
        matches!(self.expr.kind, Kind::Literal(_))
            || matches!(&self.expr.kind,Kind::Sequence(v) if v.is_empty())
    }

    pub(crate) fn record_local(&self) -> bool {
        local(&self.expr)
    }
}

fn record_filter(expr: &Expr) -> bool {
    let boolean_or_nodes = match &expr.kind {
        Kind::Path(Start::Focus, _) => true,
        Kind::Binary(op, _, _) => matches!(
            op.as_str(),
            "=" | "!="
                | "<"
                | ">"
                | "<="
                | ">="
                | "eq"
                | "ne"
                | "lt"
                | "gt"
                | "le"
                | "ge"
                | "and"
                | "or"
        ),
        Kind::Call(n, _) => matches!(
            n.as_str(),
            "empty" | "exists" | "boolean" | "not" | "true" | "false"
        ),
        _ => false,
    };
    boolean_or_nodes && local(expr) && !uses_position(expr)
}

fn uses_position(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Call(n, args) => n == "position" || args.iter().any(uses_position),
        Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => uses_position(e),
        Kind::Binary(_, l, r) => uses_position(l) || uses_position(r),
        Kind::Sequence(v) => v.iter().any(uses_position),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => [condition, then_branch, else_branch]
            .iter()
            .any(|e| uses_position(e)),
        Kind::Context | Kind::Literal(_) | Kind::Path(Start::Focus, _) => false,
        _ => true,
    }
}

fn local(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Context | Kind::Variable(_) | Kind::Literal(_) => true,
        Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => local(e),
        Kind::Binary(_, l, r) => local(l) && local(r),
        Kind::Sequence(v) => v.iter().all(local),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => local(condition) && local(then_branch) && local(else_branch),
        Kind::Path(Start::Focus, steps) => steps.iter().all(|s| {
            matches!(
                s.axis,
                Axis::Child
                    | Axis::SelfNode
                    | Axis::Attribute
                    | Axis::Descendant
                    | Axis::DescendantOrSelf
            ) && s.predicates.iter().all(local)
        }),
        Kind::Call(name, args) => {
            matches!(
                name.as_str(),
                "snapshot"
                    | "copy-of"
                    | "xslt:accumulator-before"
                    | "xslt:accumulator-after"
                    | "position"
                    | "current"
                    | "current-merge-key"
                    | "current-merge-group"
                    | "current-group"
                    | "current-grouping-key"
                    | "name"
                    | "local-name"
                    | "namespace-uri"
                    | "string"
                    | "concat"
                    | "string-join"
                    | "string-length"
                    | "normalize-space"
                    | "lower-case"
                    | "upper-case"
                    | "count"
                    | "sum"
                    | "data"
                    | "boolean"
                    | "exists"
                    | "empty"
                    | "not"
                    | "true"
                    | "false"
                    | "number"
                    | "error"
            ) && args.iter().all(local)
        }
        _ => false,
    }
}

// Reuse the XPath aggregate implementation so promotion, collation and
// empty input semantics are identical to normal XPath evaluation.
pub(crate) struct Reduction<'s> {
    pub(crate) select: Query,
    value: Fold<'s>,
}
enum Fold<'s> {
    Count(super::BigInt),
    Exists(bool, bool),
    Numeric(super::functions::Aggregate<'s>),
}
impl Query {
    pub(crate) fn reduction(&self) -> Option<Reduction<'_>> {
        let Kind::Call(name, args) = &self.expr.kind else {
            return None;
        };
        let [arg] = args.as_slice() else {
            return None;
        };
        let select = Query {
            expr: std::sync::Arc::new(arg.clone()),
            ..self.clone()
        };
        let value = match name.as_str() {
            "count" => Fold::Count(super::BigInt::ZERO),
            "exists" | "empty" => Fold::Exists(name == "empty", false),
            "sum" | "min" | "max" | "avg" => Fold::Numeric(
                super::functions::Aggregate::new(
                    name,
                    &[],
                    &super::DynamicContext::default(),
                    &self.collation,
                )
                .ok()?,
            ),
            _ => return None,
        };
        let fold = Reduction { select, value };
        (fold.events() || fold.select.selects_records()).then_some(fold)
    }
}
impl Reduction<'_> {
    pub(crate) fn events(&self) -> bool {
        !matches!(self.value, Fold::Numeric(_))
            && self.select.stream_path().is_some_and(|steps| {
                !steps.is_empty()
                    && steps.iter().all(|s| {
                        s.predicates.is_empty()
                            && matches!(s.axis, Axis::Child | Axis::Descendant)
                            && matches!(
                                s.test,
                                Test::Name(_) | Test::Wildcard { .. } | Test::Element(_, None, _)
                            )
                    })
            })
    }
    pub(crate) fn start_element(&mut self, path: &[super::QName]) {
        if self.satisfied() {
            return;
        }
        let steps = self.select.stream_path().unwrap();
        // A frontier of reachable depths avoids double-counting a node
        // matched via several descendant paths.
        let mut matches = vec![false; path.len() + 1];
        matches[0] = true;
        for step in steps {
            let deep = step.deep || step.axis == Axis::Descendant;
            let mut prev = matches[0];
            matches[0] = false;
            for (i, q) in path.iter().enumerate() {
                let prior = matches[i + 1];
                matches[i + 1] = prev
                    && match &step.test {
                        Test::Name(n) | Test::Element(Some(n), _, _) => q == n,
                        Test::Wildcard { uri, local } => {
                            uri.as_ref().is_none_or(|u| *u == q.uri)
                                && local.as_ref().is_none_or(|n| *n == q.local)
                        }
                        Test::Element(None, _, _) => true,
                        _ => false,
                    };
                prev = prior || deep && prev;
            }
        }
        if matches[path.len()] {
            match &mut self.value {
                Fold::Count(n) => *n += 1,
                Fold::Exists(_, v) => *v = true,
                _ => unreachable!(),
            }
        }
    }

    pub(crate) fn satisfied(&self) -> bool {
        matches!(self.value, Fold::Exists(_, true))
    }
    pub(crate) fn accept(&mut self, items: super::Sequence<'_>) -> Result<(), super::ErrorCode> {
        match &mut self.value {
            Fold::Count(n) => *n += items.len(),
            Fold::Exists(_, found) => *found |= !items.is_empty(),
            Fold::Numeric(state) => {
                for item in items {
                    for a in item.atomized_values()? {
                        state.push(&super::Item::Atomic(a)).map_err(|e| e.0)?;
                    }
                }
            }
        }
        Ok(())
    }
    pub(crate) fn finish(self) -> Result<Option<super::Atomic>, super::ErrorCode> {
        match self.value {
            Fold::Count(n) => Ok(Some(super::Atomic::from_integer(n))),
            Fold::Exists(invert, found) => Ok(Some(super::Atomic::Boolean(invert != found))),
            Fold::Numeric(state) => state.finish(&[]).map_err(|e| e.0),
        }
    }
}

// Static classifications are separate from the physical reader plan.
// A grounded result (for example count(child::*)) may still consume input.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Posture {
    Grounded,
    Striding,
    Crawling,
    Climbing,
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Sweep {
    Motionless,
    Consuming,
    FreeRanging,
}
#[derive(Clone, Copy, Debug)]
pub(crate) struct Usage {
    pub posture: Posture,
    pub sweep: Sweep,
}
impl Usage {
    pub const GROUNDED: Self = Self {
        posture: Posture::Grounded,
        sweep: Sweep::Motionless,
    };
    pub const CONSUMING: Self = Self {
        posture: Posture::Grounded,
        sweep: Sweep::Consuming,
    };
    pub const FREE: Self = Self {
        posture: Posture::Grounded,
        sweep: Sweep::FreeRanging,
    };
    pub fn then(self, next: Self) -> Self {
        use Sweep::*;
        let sweep = match (self.sweep, next.sweep) {
            (Motionless, s) | (s, Motionless) => s,
            _ => FreeRanging,
        };
        Self {
            posture: next.posture,
            sweep,
        }
    }
    pub fn absorb(self) -> Self {
        match self.posture {
            Posture::Grounded => self,
            Posture::Climbing => Self::FREE,
            _ => Self {
                posture: Posture::Grounded,
                sweep: if self.sweep == Sweep::FreeRanging {
                    Sweep::FreeRanging
                } else {
                    Sweep::Consuming
                },
            },
        }
    }
}
impl Query {
    pub(crate) fn stream_usage(&self) -> Option<Usage> {
        usage(&self.expr)
    }
}
fn usage(expr: &Expr) -> Option<Usage> {
    use Posture::*;
    use Sweep::*;
    let focus = Usage {
        posture: Striding,
        sweep: Motionless,
    };
    let operands = |args: &[Expr]| {
        args.iter()
            .try_fold(Usage::GROUNDED, |a, e| Some(a.then(usage(e)?.absorb())))
    };
    Some(match &expr.kind {
        Kind::Literal(_) => Usage::GROUNDED,
        Kind::Context => focus,
        Kind::Path(start, steps) => {
            let mut value = match start {
                Start::Input(e) => usage(e)?,
                Start::Root | Start::Focus => focus,
            };
            for s in steps {
                if value.posture == Grounded {
                    break;
                }
                if s.deep {
                    value = Usage {
                        posture: Crawling,
                        sweep: Consuming,
                    };
                }
                match s.axis {
                    Axis::SelfNode => (),
                    Axis::Attribute => value.posture = Grounded,
                    Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf => {
                        value.posture = Climbing
                    }
                    Axis::Child | Axis::Descendant | Axis::DescendantOrSelf => {
                        if value.posture == Climbing {
                            return Some(Usage::FREE);
                        }
                        if s.axis != Axis::Child {
                            value.posture = Crawling;
                        }
                        value.sweep = Consuming;
                    }
                    _ => return Some(Usage::FREE),
                }
                for pred in &s.predicates {
                    if value.posture != Grounded && usage(pred)?.sweep != Motionless {
                        return Some(Usage::FREE);
                    }
                }
            }
            value
        }
        Kind::Unary(_, e) | Kind::Constructor(_, e) => usage(e)?.absorb(),
        Kind::Binary(op, _, _)
            if matches!(op.as_str(), "union" | "|" | "intersect" | "except" | "!") =>
        {
            return None;
        }
        Kind::Binary(_, a, b) => usage(a)?.absorb().then(usage(b)?.absorb()),
        Kind::Sequence(args) => operands(args)?,
        Kind::Call(n, args) => {
            let first = || args.first().map_or(Some(focus), usage);
            match n.as_str() {
                "name" | "local-name" | "namespace-uri" | "count" | "exists" | "empty"
                | "boolean" | "not" => Usage {
                    posture: Grounded,
                    sweep: first()?.sweep,
                },
                "position" | "true" | "false" | "xslt:accumulator-before" => Usage::GROUNDED,
                "xslt:accumulator-after" => Usage::GROUNDED,
                "snapshot" | "copy-of" | "data" | "string" | "number" | "string-length"
                | "normalize-space" => first()?.absorb(),
                "avg" | "min" | "max" | "sum" | "concat" | "string-join" | "upper-case"
                | "lower-case" => operands(args)?,
                _ => return None,
            }
        }
        _ => return None,
    })
}
