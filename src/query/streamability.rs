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
        steps.len() == 2
            && steps.iter().all(|step| {
                step.axis == Axis::Child
                    && !step.deep
                    && step.predicates.is_empty()
                    && matches!(
                        step.test,
                        Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
                    )
            })
    }

    pub(crate) fn record_local(&self) -> bool {
        local(&self.expr)
    }
}

fn local(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Context | Kind::Literal(_) => true,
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
                "position"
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
