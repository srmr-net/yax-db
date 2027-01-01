//! Conservative checks for XSLT execution over independent child subtrees.
use super::{
    Expr, Kind, Query,
    parser::{Axis, Start, Test},
};

impl Query {
    pub(crate) fn selects_records(&self) -> bool {
        let Kind::Path(Start::Root | Start::Focus, steps) = &self.expr.kind else {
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
        let Kind::Path(_, steps) = &self.expr.kind else {
            unreachable!()
        };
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
                "xslt:accumulator-before"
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
