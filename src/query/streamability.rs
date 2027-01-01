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
    Roaming,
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
        posture: Posture::Roaming,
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
impl super::BindingType {
    pub(crate) fn atomizes(&self) -> bool {
        use super::types::{ItemType, SequenceType};
        matches!(
            self.0,
            SequenceType::Items(ItemType::Atomic(_) | ItemType::Schema(..), _)
        )
    }
}

// A missing signature is distinct from an untyped (item()*) parameter.
type Atomizes<'a> = dyn Fn(&super::QName, usize, usize) -> Option<bool> + 'a;

impl Query {
    pub(crate) fn stream_usage(&self, atomizes: &Atomizes<'_>) -> Option<Usage> {
        let result = usage(&self.expr, &[], false, atomizes)?;
        Some(if result.sweep == Sweep::FreeRanging {
            Usage::FREE
        } else {
            result
        })
    }
}
// Bindings outside XPath are grounded by the stylesheet checker. A local
// range variable, however, may designate the current streamed item.
fn usage(
    expr: &Expr,
    bindings: &[(&super::QName, Posture)],
    nested: bool,
    atomizes: &Atomizes<'_>,
) -> Option<Usage> {
    let classify = |e: &Expr| usage(e, bindings, nested, atomizes);
    use Posture::*;
    use Sweep::*;
    let focus = Usage {
        posture: Striding,
        sweep: Motionless,
    };
    let operands = |args: &[Expr]| {
        args.iter()
            .try_fold(Usage::GROUNDED, |a, e| Some(a.then(classify(e)?.absorb())))
    };
    Some(match &expr.kind {
        Kind::Literal(_) | Kind::Reference(..) => Usage::GROUNDED,
        Kind::Variable(n) => Usage {
            posture: bindings
                .iter()
                .rev()
                .find(|(name, _)| *name == n)
                .map_or(Grounded, |(_, p)| *p),
            sweep: Motionless,
        },
        Kind::Context => focus,
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => {
            let test = classify(condition)?;
            let a = classify(then_branch)?;
            let b = classify(else_branch)?;
            test.then(alternative(a, b))
        }
        Kind::Let(name, init, body) => {
            let init = classify(init)?;
            if init.posture != Grounded {
                return Some(Usage::FREE);
            }
            let mut scope = bindings.to_vec();
            scope.push((name, Grounded));
            init.then(usage(body, &scope, nested, atomizes)?)
        }
        Kind::For(binding, input, body) | Kind::Quantified(_, binding, input, body) => {
            let input = classify(input)?;
            let mut scope = bindings.to_vec();
            scope.push((&binding.name, input.posture));
            if let Some(pos) = &binding.position {
                scope.push((pos, Grounded));
            }
            let result = usage(body, &scope, nested, atomizes)?;
            if result.sweep != Motionless {
                return Some(Usage::FREE);
            }
            if matches!(expr.kind, Kind::Quantified(..)) {
                input.then(Usage::GROUNDED)
            } else {
                input.then(result)
            }
        }
        Kind::Type(op, e) => {
            let value = classify(e)?;
            match op {
                super::types::Operator::Cast { .. } => value.absorb(),
                super::types::Operator::Instance(_) => value.then(Usage::GROUNDED),
                _ => value,
            }
        }
        Kind::Filter(base, tests) => {
            let base = classify(base)?;
            if base.posture != Grounded {
                for test in tests {
                    if usage(test, bindings, true, atomizes)?.sweep != Motionless {
                        return Some(Usage::FREE);
                    }
                }
            }
            base
        }
        Kind::Path(start, steps) => {
            let mut value = match start {
                Start::Input(e) => classify(e)?,
                Start::Root if nested => Usage {
                    posture: Climbing,
                    sweep: Motionless,
                },
                Start::Root | Start::Focus => focus,
            };
            for s in steps {
                if value.posture == Grounded || value.sweep == FreeRanging {
                    break;
                }
                if s.deep {
                    if value.posture == Climbing {
                        return Some(Usage::FREE);
                    }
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
                // Leaf nodes have no descendants, even on a descendant axis.
                let leaf = matches!(s.test, Test::Text | Test::Comment | Test::Pi(_));
                if leaf && value.posture == Crawling {
                    value.posture = Striding;
                }
                for pred in &s.predicates {
                    if leaf && leaf_predicate(pred) {
                        continue;
                    }
                    if value.posture != Grounded
                        && usage(pred, bindings, true, atomizes)?.sweep != Motionless
                    {
                        return Some(Usage::FREE);
                    }
                }
            }
            value
        }
        Kind::Unary(_, e) | Kind::Constructor(_, e) => classify(e)?.absorb(),
        Kind::ComputedStep { input, step, .. } | Kind::Binary(_, input, step)
            if matches!(&expr.kind, Kind::ComputedStep { .. })
                || matches!(&expr.kind,Kind::Binary(op,..) if op=="!") =>
        {
            let left = classify(input)?;
            if left.posture == Grounded || left.sweep == FreeRanging {
                return Some(left);
            }
            let right = usage(step, bindings, true, atomizes)?;
            if right.sweep == FreeRanging || (right.sweep == Consuming && left.posture != Striding)
            {
                return Some(Usage::FREE);
            }
            Usage {
                posture: if right.posture == Striding {
                    left.posture
                } else {
                    right.posture
                },
                sweep: if right.sweep == Consuming {
                    Consuming
                } else {
                    left.sweep
                },
            }
        }
        Kind::Binary(op, a, b) if matches!(op.as_str(), "union" | "|" | "intersect" | "except") => {
            let left = classify(a)?;
            let right = classify(b)?;
            let mut combined = alternative(left, right);
            if matches!(
                (left.posture, right.posture),
                (Climbing, Striding | Crawling) | (Striding | Crawling, Climbing)
            ) {
                return Some(Usage::FREE);
            }
            if combined.posture == Striding
                && matches!(op.as_str(), "union" | "|")
                && left.posture == right.posture
                && !same_path_depth(a, b)
            {
                combined.posture = Crawling;
            }
            combined
        }
        Kind::Binary(op, a, b) if matches!(op.as_str(), "and" | "or" | "is" | "<<" | ">>") => {
            classify(a)?.then(classify(b)?).then(Usage::GROUNDED)
        }
        Kind::Binary(_, a, b) => classify(a)?.absorb().then(classify(b)?.absorb()),
        Kind::Sequence(args) => {
            let mut combined = Usage::GROUNDED;
            for item in args {
                let next = classify(item)?;
                let posture = alternative(combined, next).posture;
                combined = combined.then(next);
                combined.posture = posture;
            }
            combined
        }
        Kind::Array(items, _) => grounded_members(items.iter(), classify)?,
        Kind::Map(entries) => {
            // Each entry is an independent fork. Its key is atomized, while
            // the value must be safe to retain after the stream advances.
            let mut combined = Usage::GROUNDED;
            for (key, value) in entries {
                let value = classify(value)?;
                if value.posture != Grounded {
                    return Some(Usage::FREE);
                }
                combined = alternative(combined, classify(key)?.absorb().then(value));
            }
            combined
        }
        Kind::Lookup(source, key) => {
            let value = classify(source)?;
            if value.posture != Grounded {
                return Some(Usage::FREE);
            }
            if let Some(key) = key {
                value.then(classify(key)?.absorb())
            } else {
                value
            }
        }
        Kind::Invoke(target, args) => {
            let mut value = classify(target)?;
            if value.posture != Grounded {
                return None;
            }
            for (index, arg) in args.iter().enumerate() {
                let Some(arg) = arg else { continue };
                let mut argument = classify(arg)?;
                if argument.posture != Grounded {
                    let Kind::Reference(name, arity) = &target.kind else {
                        return None;
                    };
                    if !atomizes(name, *arity, index)? {
                        return Some(Usage::FREE);
                    }
                    argument = argument.absorb();
                }
                value = value.then(argument);
            }
            value
        }
        Kind::Call(n, args) => {
            let first = || args.first().map_or(Some(focus), classify);
            match n.as_str() {
                // Inspection observes node identity or metadata without reading descendants.
                "name" | "local-name" | "namespace-uri" | "node-name" | "base-uri"
                | "document-uri" | "generate-id" | "nilled" | "path" | "count" | "exists"
                | "empty" | "boolean" | "not" | "has-children" | "in-scope-prefixes" => {
                    first()?.then(Usage::GROUNDED)
                }
                "position"
                | "true"
                | "false"
                | "current-date"
                | "current-time"
                | "current-dateTime"
                | "implicit-timezone"
                | "current-grouping-key"
                | "current-merge-key"
                | "static-base-uri"
                | "default-collation" => Usage::GROUNDED,
                "lang" => {
                    let language = classify(args.first()?)?.absorb();
                    let node = args.get(1).map_or(Some(focus), classify)?;
                    language.then(node).then(Usage::GROUNDED)
                }
                "last" => Usage::FREE,
                "current" => {
                    if nested {
                        Usage {
                            posture: Climbing,
                            sweep: Motionless,
                        }
                    } else {
                        focus
                    }
                }
                "current-group" | "current-merge-group" => focus,
                "root" => {
                    let mut value = first()?;
                    if value.posture != Grounded && (nested || !args.is_empty()) {
                        value.posture = Climbing;
                    }
                    value
                }
                "xslt:accumulator-before" | "xslt:accumulator-after" => operands(args)?,
                "snapshot" | "copy-of" | "data" | "string" | "number" | "string-length"
                | "normalize-space" => first()?.absorb(),
                // These functions transmit nodes, including their stream dependencies.
                "head" | "tail" | "exactly-one" | "zero-or-one" | "one-or-more" | "subsequence"
                | "remove" | "unordered" | "trace" | "outermost" => {
                    let mut value = first()?;
                    let other = operands(&args[1..])?;
                    value.sweep = value.then(other).sweep;
                    if n == "outermost" && value.posture == Crawling {
                        value.posture = Striding;
                    }
                    value
                }
                "insert-before" => {
                    let [a, index, b] = args.as_slice() else {
                        return None;
                    };
                    let a = classify(a)?;
                    let b = classify(b)?;
                    let mut result = a.then(classify(index)?.absorb()).then(b);
                    result.posture = alternative(a, b).posture;
                    result
                }
                "reverse" | "innermost" => {
                    let value = first()?;
                    if value.posture == Grounded {
                        value
                    } else {
                        Usage::FREE
                    }
                }
                "avg"
                | "min"
                | "max"
                | "sum"
                | "concat"
                | "string-join"
                | "upper-case"
                | "lower-case"
                | "deep-equal"
                | "index-of"
                | "distinct-values"
                | "codepoints-to-string"
                | "string-to-codepoints"
                | "starts-with"
                | "ends-with"
                | "contains"
                | "substring"
                | "substring-before"
                | "substring-after"
                | "translate"
                | "normalize-unicode"
                | "compare"
                | "codepoint-equal"
                | "matches"
                | "replace"
                | "tokenize"
                | "analyze-string"
                | "abs"
                | "round"
                | "round-half-to-even"
                | "ceiling"
                | "floor"
                | "format-number"
                | "format-integer"
                | "format-date"
                | "format-time"
                | "format-dateTime"
                | "xml-to-json"
                | "json-to-xml"
                | "parse-json"
                | "parse-xml"
                | "serialize"
                | "resolve-uri"
                | "encode-for-uri"
                | "iri-to-uri"
                | "escape-html-uri"
                | "system-property"
                | "function-available"
                | "element-available"
                | "type-available"
                | "namespace-uri-from-QName"
                | "local-name-from-QName"
                | "prefix-from-QName"
                | "QName"
                | "error"
                | "doc"
                | "doc-available"
                | "unparsed-text"
                | "unparsed-text-lines"
                | "unparsed-text-available"
                | "xslt:unparsed-entity-uri"
                | "xslt:unparsed-entity-public-id"
                | "xslt:system-property"
                | "xslt:element-available"
                | "xslt:function-available"
                | "xslt:type-available"
                | "xslt:key"
                | "array:size"
                | "array:get"
                | "array:flatten"
                | "map:size"
                | "map:get"
                | "map:contains"
                | "map:keys"
                | "map:merge"
                | "map:remove"
                | "year-from-date"
                | "month-from-date"
                | "day-from-date"
                | "year-from-dateTime"
                | "month-from-dateTime"
                | "day-from-dateTime" => operands(args)?,
                "map:entry" | "map:put" | "array:append" | "array:put" => {
                    let (value, prefix) = args.split_last()?;
                    let value = classify(value)?;
                    if value.posture != Grounded {
                        return Some(Usage::FREE);
                    }
                    operands(prefix)?.then(value)
                }
                _ => return None,
            }
        }
        _ => return None,
    })
}

fn same_path_depth(a: &Expr, b: &Expr) -> bool {
    let depth = |expr: &Expr| {
        let Kind::Path(start, steps) = &expr.kind else {
            return None;
        };
        if matches!(start, Start::Input(_))
            || !steps
                .iter()
                .all(|s| !s.deep && matches!(s.axis, Axis::Child | Axis::SelfNode))
        {
            return None;
        }
        Some((
            matches!(start, Start::Root),
            steps.iter().filter(|s| s.axis == Axis::Child).count(),
        ))
    };
    depth(a).is_some_and(|d| Some(d) == depth(b))
}

// The string value of a text, comment or PI node is already available
// at the event. Keep navigation and focus-size tests on the normal path.
fn leaf_predicate(e: &Expr) -> bool {
    match &e.kind {
        Kind::Context | Kind::Literal(_) => true,
        Kind::Path(Start::Focus, steps) => steps
            .iter()
            .all(|s| s.axis == Axis::SelfNode && s.predicates.is_empty()),
        Kind::Binary(_, a, b) => leaf_predicate(a) && leaf_predicate(b),
        Kind::Unary(_, e) | Kind::Constructor(_, e) => leaf_predicate(e),
        Kind::Call(n, args) => {
            matches!(
                n.as_str(),
                "string" | "data" | "number" | "matches" | "normalize-space" | "string-length"
            ) && args.iter().all(leaf_predicate)
        }
        _ => false,
    }
}

fn grounded_members<'a>(
    items: impl Iterator<Item = &'a Expr>,
    classify: impl Fn(&Expr) -> Option<Usage>,
) -> Option<Usage> {
    let mut result = Usage::GROUNDED;
    for item in items {
        let member = classify(item)?;
        if member.posture != Posture::Grounded {
            return Some(Usage::FREE);
        }
        result = result.then(member);
    }
    Some(result)
}

// Mutually exclusive branches can each consume the same input.
fn alternative(a: Usage, b: Usage) -> Usage {
    use Posture::*;
    use Sweep::*;
    let posture = match (a.posture, b.posture) {
        (Roaming, _) | (_, Roaming) => Roaming,
        (Grounded, p) | (p, Grounded) => p,
        (Climbing, _) | (_, Climbing) => Climbing,
        (Crawling, _) | (_, Crawling) => Crawling,
        _ => Striding,
    };
    let sweep = match (a.sweep, b.sweep) {
        (FreeRanging, _) | (_, FreeRanging) => FreeRanging,
        (Consuming, _) | (_, Consuming) => Consuming,
        _ => Motionless,
    };
    Usage { posture, sweep }
}

#[cfg(test)]
mod tests {
    use super::{Posture::*, Query, Sweep::*};

    #[test]
    fn xpath_streamability() {
        for (source, posture, sweep) in [
            ("if (@a) then a else b", Striding, Consuming),
            ("if (a) then b else ()", Roaming, FreeRanging),
            ("count((a | b))", Grounded, Consuming),
            ("outermost(//a)", Striding, Consuming),
            ("//a/text()[. = 'ok']", Striding, Consuming),
            ("a | b", Striding, Consuming),
            ("a | b/c", Crawling, Consuming),
            ("map{'a': string(a), 'b': string(b)}", Grounded, Consuming),
            (
                "let $m := map{'x': count(a)} return $m('x')",
                Grounded,
                Consuming,
            ),
            ("array:size([data(a)])", Grounded, Consuming),
            ("(a)[@id]", Striding, Consuming),
            ("(a)[last()]", Roaming, FreeRanging),
            ("a ! string(.)", Grounded, Consuming),
            ("//a ! string(.)", Roaming, FreeRanging),
            ("subsequence(a, 1, 3)", Striding, Consuming),
            ("reverse(a)", Roaming, FreeRanging),
            ("reverse((1, 2))", Grounded, Motionless),
            ("[data(a), @id]", Grounded, Consuming),
            ("map{'key': a}", Roaming, FreeRanging),
            ("let $x := count(a) return $x + 1", Grounded, Consuming),
            ("for $x in a return $x/@id", Grounded, Consuming),
            ("a instance of node()*", Grounded, Consuming),
            ("string(../@id)", Grounded, Motionless),
            ("count(../a)", Roaming, FreeRanging),
        ] {
            let u = Query::xpath(source)
                .unwrap()
                .stream_usage(&|_, _, _| None)
                .unwrap_or_else(|| panic!("{source}"));
            assert_eq!((u.posture, u.sweep), (posture, sweep), "{source}");
        }
    }
}
