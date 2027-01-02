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

    pub(crate) fn disjoint_union(&self) -> bool {
        disjoint_union(&self.expr)
    }

    pub(crate) fn root_element_name(&self) -> Option<&super::QName> {
        let [step] = self.stream_path()? else {
            return None;
        };
        let Test::Name(name) = &step.test else {
            return None;
        };
        (step.axis == Axis::Child && !step.deep && step.predicates.is_empty()).then_some(name)
    }

    // Fuse an exact root template's relative selection with its caller.
    pub(crate) fn under_root(&self, root: &Query) -> Option<Query> {
        if let Kind::ComputedStep {
            input,
            step,
            intermediate: false,
        } = &self.expr.kind
            && matches!(&step.kind,Kind::Call(n,args) if n=="copy-of" && (args.is_empty() || matches!(args.as_slice(),[e] if matches!(e.kind,Kind::Context))))
        {
            let joined = self.part(input).under_root(root)?;
            let mut expr = (*self.expr).clone();
            if let Kind::ComputedStep { input, .. } = &mut expr.kind {
                **input = (*joined.expr).clone();
            }
            return Some(self.part(&expr));
        }
        if let Kind::Call(n, args) = &self.expr.kind
            && n == "copy-of"
            && args.len() == 1
        {
            let joined = self.part(&args[0]).under_root(root)?;
            let mut expr = (*self.expr).clone();
            expr.kind = Kind::Call(n.clone(), vec![(*joined.expr).clone()]);
            return Some(self.part(&expr));
        }
        let Kind::Path(Start::Focus, steps) = &self.expr.kind else {
            return None;
        };
        let mut joined = root.stream_path()?.to_vec();
        joined.extend_from_slice(steps);
        Some(Query {
            expr: std::sync::Arc::new(Expr {
                kind: Kind::Path(Start::Focus, joined),
                offset: self.expr.offset,
            }),
            ..self.clone()
        })
    }

    pub(crate) fn selects_records(&self) -> bool {
        self.stream_path().and_then(path_depth).is_some()
    }

    pub(crate) fn record_depth(&self) -> usize {
        self.stream_path()
            .and_then(path_depth)
            .expect("checked merge selection")
    }

    pub(crate) fn event_test(&self) -> Option<(Query, bool)> {
        let (expr, invert) = match &self.expr.kind {
            Kind::Call(n, args) if matches!(n.as_str(), "exists" | "empty" | "boolean") => {
                (args.first()?, n == "empty")
            }
            _ => (self.expr.as_ref(), false),
        };
        event_set(expr, None)?;
        Some((
            Query {
                expr: std::sync::Arc::new(expr.clone()),
                ..self.clone()
            },
            invert,
        ))
    }

    pub(crate) fn matches_event(&self, path: &[super::QName]) -> bool {
        event_set(&self.expr, Some(path)) == Some(true)
    }

    pub(crate) fn record_split(&self) -> Option<RecordSplit> {
        record_split(&self.expr)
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
            || matches!(&self.expr.kind, Kind::Call(n,args) if args.is_empty() && matches!(n.as_str(),"true"|"false"))
            || matches!(&self.expr.kind,Kind::Sequence(v) if v.is_empty())
    }

    pub(crate) fn source_independent(&self) -> bool {
        fn fixed(e: &Expr) -> bool {
            match &e.kind {
                Kind::Literal(_) | Kind::Variable(_) => true,
                Kind::Path(Start::Input(base), _) => fixed(base) && local(e),
                Kind::Sequence(items) | Kind::Array(items, _) => items.iter().all(fixed),
                Kind::Filter(base, tests) => fixed(base) && tests.iter().all(fixed),
                Kind::Lookup(base, key) => fixed(base) && key.as_deref().is_none_or(fixed),
                Kind::Unary(_, v) | Kind::Constructor(_, v) | Kind::Type(_, v) => fixed(v),
                Kind::Binary(op, a, b) if op != "!" => fixed(a) && fixed(b),
                Kind::If {
                    condition,
                    then_branch,
                    else_branch,
                } => fixed(condition) && fixed(then_branch) && fixed(else_branch),
                Kind::Call(n, args)
                    if matches!(
                        n.as_str(),
                        "array:size"
                            | "array:get"
                            | "array:flatten"
                            | "current-date"
                            | "current-time"
                            | "current-dateTime"
                            | "concat"
                            | "upper-case"
                            | "lower-case"
                            | "true"
                            | "false"
                            | "abs"
                            | "round"
                            | "round-half-to-even"
                            | "floor"
                            | "ceiling"
                            | "count"
                            | "min"
                            | "max"
                            | "sum"
                            | "avg"
                            | "boolean"
                            | "not"
                            | "empty"
                            | "exists"
                            | "string-to-codepoints"
                    ) =>
                {
                    args.iter().all(fixed)
                }
                Kind::Call(n, args)
                    if matches!(
                        n.as_str(),
                        "number"
                            | "string"
                            | "string-length"
                            | "normalize-space"
                            | "name"
                            | "local-name"
                            | "namespace-uri"
                            | "translate"
                            | "substring"
                    ) && !args.is_empty() =>
                {
                    args.iter().all(fixed)
                }
                _ => false,
            }
        }
        fixed(&self.expr)
    }

    // A constructor AVT may wrap a single head(path) in scalar functions.
    // Evaluate the original expression on the first matching record.
    pub(crate) fn first_probe(&self) -> Option<Query> {
        let mut e = ungroup(&self.expr);
        loop {
            let Kind::Call(n, args) = &e.kind else {
                return None;
            };
            if n == "head" && args.len() == 1 {
                let q = self.part(&args[0]);
                q.record_split()?;
                return Some(q);
            }
            if !matches!(
                n.as_str(),
                "string"
                    | "number"
                    | "substring"
                    | "translate"
                    | "upper-case"
                    | "lower-case"
                    | "normalize-space"
                    | "concat"
                    | "name"
                    | "local-name"
                    | "namespace-uri"
            ) {
                return None;
            }
            let mut dynamic = args.iter().filter(|a| !self.part(a).source_independent());
            e = ungroup(dynamic.next()?);
            if dynamic.next().is_some() {
                return None;
            }
        }
    }

    pub(crate) fn reads_current_group(&self) -> bool {
        fn reads(e: &Expr) -> bool {
            match &e.kind {
                Kind::Call(name, args) => name == "current-group" || args.iter().any(reads),
                Kind::Sequence(v) | Kind::Array(v, _) => v.iter().any(reads),
                Kind::Unary(_, a) | Kind::Type(_, a) | Kind::Constructor(_, a) => reads(a),
                Kind::Filter(base, tests) => reads(base) || tests.iter().any(reads),
                Kind::Path(start, steps) => {
                    matches!(start, Start::Input(base) if reads(base))
                        || steps.iter().flat_map(|step| &step.predicates).any(reads)
                }
                Kind::Lookup(base, key) => reads(base) || key.as_deref().is_some_and(reads),
                Kind::ComputedStep {
                    input: a, step: b, ..
                }
                | Kind::Binary(_, a, b)
                | Kind::Let(_, a, b)
                | Kind::For(_, a, b)
                | Kind::Quantified(_, _, a, b) => reads(a) || reads(b),
                Kind::If {
                    condition,
                    then_branch,
                    else_branch,
                } => reads(condition) || reads(then_branch) || reads(else_branch),
                Kind::Map(pairs) => pairs.iter().any(|(k, v)| reads(k) || reads(v)),
                _ => false,
            }
        }
        reads(&self.expr)
    }

    pub(crate) fn group_local(&self) -> bool {
        local_with_size(&self.expr, true)
    }

    pub(crate) fn group_pattern(&self) -> bool {
        matches!(&self.expr.kind,Kind::Filter(base, tests) if matches!(base.kind,Kind::Context)
            && tests.iter().all(|e| boolean_filter(e) && !uses_position(e)))
    }

    pub(crate) fn record_local(&self) -> bool {
        local(&self.expr) || (set_operands(&self.expr).is_some() && spine_attributes(&self.expr))
    }
}

// A record carries all of its ancestor headers. Predicates here may only
// inspect those headers, since their child lists may be incomplete.
fn spine_attributes(e: &Expr) -> bool {
    if let Some((_, a, b)) = set_operands(e) {
        return spine_attributes(a) && spine_attributes(b);
    }
    let Kind::Path(Start::Focus, steps) = &ungroup(e).kind else {
        return false;
    };
    let Some((attr, parents)) = steps.split_last() else {
        return false;
    };
    attr.axis == Axis::Attribute && !attr.deep && attr.predicates.is_empty()
        && parents.iter().all(|s| !s.deep && matches!(s.axis, Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf)
            && s.predicates.iter().all(|p| matches!(&p.kind,Kind::Path(Start::Focus,path)
                if matches!(path.as_slice(), [a] if a.axis==Axis::Attribute && !a.deep && a.predicates.is_empty()))))
}

// Only expressions distributive over ordered, disjoint XML records may
// run once per batch. In particular a positional filter on a split step
// must see its entire sibling list, so retain its parent instead.
fn path_depth(mut steps: &[super::parser::Step]) -> Option<usize> {
    while let Some((step, rest)) = steps.split_first() {
        if step.axis != Axis::SelfNode || step.deep || !step.predicates.is_empty() {
            break;
        }
        steps = rest;
    }
    let mut depth = 0;
    let mut split = true;
    for step in steps {
        if !matches!(
            step.axis,
            Axis::Child
                | Axis::Descendant
                | Axis::DescendantOrSelf
                | Axis::SelfNode
                | Axis::Attribute
        ) || !step.predicates.iter().all(local)
        {
            return None;
        }
        if split
            && step.axis == Axis::Child
            && !step.deep
            && matches!(
                step.test,
                Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
            )
            && step.predicates.iter().all(record_filter)
        {
            depth += 1;
            split = step.predicates.is_empty();
        } else {
            split = false;
        }
    }
    (depth >= 2).then_some(depth)
}

// Cut at the first eligible element, then evaluate the original query
// on its complete subtree and ancestor spine. Overlapping matches therefore
// stay together even when several selections share a single reader.
#[derive(Clone)]
pub(crate) struct RecordSplit {
    pub(crate) depth: usize,
    targets: Vec<(usize, Test)>,
    pub(crate) headers_only: bool,
}

impl RecordSplit {
    pub(crate) fn fixed(depth: usize) -> Self {
        Self {
            depth,
            targets: vec![],
            headers_only: false,
        }
    }

    pub(crate) fn combine(mut self, other: Self) -> Self {
        self.depth = self.depth.min(other.depth);
        self.targets.extend(other.targets);
        self
    }

    pub(crate) fn crawling(&self) -> bool {
        !self.targets.is_empty()
    }

    pub(crate) fn matches(&self, depth: usize, uri: &str, local: &str) -> bool {
        self.targets
            .iter()
            .any(|(min, test)| depth >= *min && element_matches(test, uri, local))
    }
}

fn element_matches(test: &Test, uri: &str, local: &str) -> bool {
    match test {
        Test::Name(n) | Test::Element(Some(n), _, _) => n.uri == uri && n.local == local,
        Test::Wildcard {
            uri: ns,
            local: name,
        } => ns.as_deref().is_none_or(|u| u == uri) && name.as_deref().is_none_or(|n| n == local),
        Test::Element(None, _, _) => true,
        _ => false,
    }
}

fn path_split(steps: &[super::parser::Step]) -> Option<RecordSplit> {
    if let Some(depth) = path_depth(steps) {
        return Some(RecordSplit::fixed(depth));
    }
    let mut min = 1;
    for (i, step) in steps.iter().enumerate() {
        if step.axis == Axis::SelfNode && !step.deep && step.predicates.is_empty() {
            continue;
        }
        if !(step.deep && step.axis == Axis::Child || step.axis == Axis::Descendant) {
            if step.axis == Axis::Child && !step.deep && step.predicates.is_empty() {
                min += 1;
                continue;
            }
            return None;
        }
        // Positional tests on the boundary need siblings or the complete
        // descendant list. Tests below it see a complete subtree.
        if !matches!(
            step.test,
            Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
        ) || !step.predicates.iter().all(record_filter)
            || !steps[i + 1..].iter().all(|s| {
                matches!(
                    s.axis,
                    Axis::Attribute
                        | Axis::SelfNode
                        | Axis::Child
                        | Axis::Descendant
                        | Axis::DescendantOrSelf
                ) && s.predicates.iter().all(local)
            })
        {
            return None;
        }
        return Some(RecordSplit {
            depth: usize::MAX,
            targets: vec![(min, step.test.clone())],
            headers_only: false,
        });
    }
    None
}

fn record_split(e: &Expr) -> Option<RecordSplit> {
    match &e.kind {
        Kind::Sequence(items) if items.len() == 1 => record_split(&items[0]),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } if matches!(condition.kind, Kind::Variable(_) | Kind::Literal(_)) => {
            match (&then_branch.kind, &else_branch.kind) {
                (Kind::Sequence(v), _) if v.is_empty() => record_split(else_branch),
                (_, Kind::Sequence(v)) if v.is_empty() => record_split(then_branch),
                _ => Some(record_split(then_branch)?.combine(record_split(else_branch)?)),
            }
        }
        Kind::Path(start, steps) => {
            if let Start::Input(input) = start
                && !matches!(input.kind, Kind::Context)
            {
                if steps.iter().any(|s| {
                    !matches!(
                        s.axis,
                        Axis::Child
                            | Axis::SelfNode
                            | Axis::Attribute
                            | Axis::Descendant
                            | Axis::DescendantOrSelf
                    ) || !s.predicates.iter().all(local)
                }) {
                    return None;
                }
                return record_split(input);
            }
            path_split(steps)
        }
        Kind::ComputedStep { input, step, .. } if local(step) && !uses_position(step) => {
            record_split(input)
        }
        Kind::Binary(op, input, step) if op == "!" && local(step) && !uses_position(step) => {
            record_split(input)
        }
        Kind::Binary(op, a, b) if matches!(op.as_str(), "union" | "|" | "intersect" | "except") => {
            match (&a.kind, &b.kind) {
                (Kind::Sequence(v), _) if v.is_empty() => record_split(b),
                (_, Kind::Sequence(v)) if v.is_empty() => record_split(a),
                _ => Some(record_split(a)?.combine(record_split(b)?)),
            }
        }
        Kind::Filter(input, tests) if tests.iter().all(record_filter) => record_split(input),
        Kind::Call(n, args)
            if matches!(
                n.as_str(),
                "data" | "copy-of" | "snapshot" | "unordered" | "outermost" | "innermost"
            ) && args.len() == 1 =>
        {
            record_split(&args[0])
        }
        _ => None,
    }
}

fn record_filter(expr: &Expr) -> bool {
    boolean_filter(expr) && !uses_position(expr)
}
fn boolean_filter(expr: &Expr) -> bool {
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
            "matches" | "contains" | "empty" | "exists" | "boolean" | "not" | "true" | "false"
        ),
        _ => false,
    };
    boolean_or_nodes && local(expr)
}

fn uses_position(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Call(n, args) => n == "position" || args.iter().any(uses_position),
        Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => uses_position(e),
        Kind::Binary(_, l, r) => uses_position(l) || uses_position(r),
        Kind::Sequence(v) | Kind::Array(v, _) => v.iter().any(uses_position),
        Kind::Lookup(base, key) => uses_position(base) || key.as_deref().is_some_and(uses_position),
        Kind::Filter(e, _) => uses_position(e),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => [condition, then_branch, else_branch]
            .iter()
            .any(|e| uses_position(e)),
        Kind::Context | Kind::Variable(_) | Kind::Literal(_) | Kind::Path(Start::Focus, _) => false,
        _ => true,
    }
}

fn local(expr: &Expr) -> bool {
    local_with_size(expr, false)
}

fn local_with_size(expr: &Expr, sized: bool) -> bool {
    let local = |e: &Expr| local_with_size(e, sized);
    match &expr.kind {
        Kind::Context | Kind::Variable(_) | Kind::Literal(_) => true,
        Kind::Unary(_, e) | Kind::Constructor(_, e) | Kind::Type(_, e) => local(e),
        Kind::Binary(_, l, r) => local(l) && local(r),
        Kind::Sequence(v) | Kind::Array(v, _) => v.iter().all(local),
        Kind::Lookup(base, key) => local(base) && key.as_deref().is_none_or(local),
        Kind::If {
            condition,
            then_branch,
            else_branch,
        } => local(condition) && local(then_branch) && local(else_branch),
        Kind::Filter(base, tests) => local(base) && tests.iter().all(local),
        Kind::ComputedStep { input, step, .. } => local(input) && local(step),
        Kind::Path(start, steps)
            if matches!(start, Start::Focus)
                || matches!(start,Start::Input(base) if local(base)) =>
        {
            steps.iter().all(|s| {
                matches!(
                    s.axis,
                    Axis::Child
                        | Axis::SelfNode
                        | Axis::Attribute
                        | Axis::Descendant
                        | Axis::DescendantOrSelf
                ) && s.predicates.iter().all(local)
            })
        }
        Kind::Call(name, _) if sized && name == "last" => true,
        Kind::Call(name, args)
            if matches!(
                name.as_str(),
                "name" | "local-name" | "namespace-uri" | "node-name"
            ) && matches!(args.as_slice(), [e] if matches!(&e.kind, Kind::Path(Start::Focus, steps)
            if steps.iter().all(|s| !s.deep && matches!(s.axis,Axis::Parent|Axis::Ancestor) && s.predicates.iter().all(|p|matches!(p.kind,Kind::Literal(_)))))) =>
        {
            true
        }
        Kind::Call(name, args) => {
            matches!(
                name.as_str(),
                "array:size"
                    | "array:get"
                    | "array:flatten"
                    | "head"
                    | "tail"
                    | "subsequence"
                    | "remove"
                    | "abs"
                    | "round"
                    | "tokenize"
                    | "matches"
                    | "contains"
                    | "snapshot"
                    | "copy-of"
                    | "xslt:accumulator-before"
                    | "xslt:accumulator-after"
                    | "node-name"
                    | "insert-before"
                    | "year-from-date"
                    | "month-from-date"
                    | "day-from-date"
                    | "format-date"
                    | "substring"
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

// Each stage counts only the items delivered by its predecessor. Bounds
// are evaluated once in the stylesheet focus, before the first XML batch.
#[derive(Default)]
pub(crate) struct Window(Vec<Stage>);
struct Stage {
    seen: usize,
    operation: Operation,
}
#[derive(Clone, Copy)]
enum ArrayUse {
    Whole,
    Members,
    Size,
    Singleton,
}

enum Operation {
    FixedPart {
        query: Query,
        first: bool,
    },
    ArrayPlan {
        before: Vec<Query>,
        after: Vec<Query>,
        curly: bool,
        usage: ArrayUse,
    },
    CollectArray {
        before: Vec<super::Sequence<'static>>,
        member: super::Sequence<'static>,
        after: Vec<super::Sequence<'static>>,
        curly: bool,
    },
    ArraySize {
        count: usize,
        count_items: bool,
    },
    Flatten,
    Bounds {
        remove: bool,
        args: Vec<Query>,
    },
    InsertPlan {
        position: Query,
        fixed: Query,
        stream_target: bool,
    },
    Insert {
        remaining: usize,
        before: super::Sequence<'static>,
        after: super::Sequence<'static>,
    },
    Slice(f64, f64),
    Omit(i64),
    Filter(Query),
    Map(Query),
}
fn insertion_point(remaining: &mut usize, len: usize, finish: bool) -> Option<usize> {
    let offset = (*remaining).min(len);
    *remaining -= offset;
    (finish || *remaining == 0).then_some(offset)
}

impl Stage {
    fn keep(&mut self) -> bool {
        self.seen += 1;
        match self.operation {
            Operation::Slice(start, end) => {
                let p = self.seen as f64;
                p >= start && p < end
            }
            Operation::Omit(index) => i64::try_from(self.seen).ok() != Some(index),
            _ => unreachable!("uninitialized or non-positional window"),
        }
    }
}
impl Window {
    pub(crate) fn initialize<E>(
        &mut self,
        mut evaluate: impl FnMut(&Query) -> Result<super::Sequence<'static>, E>,
        fault: impl Fn((super::ErrorCode, &'static str)) -> E,
    ) -> Result<(), E> {
        for stage in &mut self.0 {
            if let Operation::FixedPart { query, first } = &stage.operation {
                let values = evaluate(query)?;
                let (before, after) = if *first {
                    (values, vec![])
                } else {
                    (vec![], values)
                };
                stage.operation = Operation::Insert {
                    remaining: 0,
                    before,
                    after,
                };
            } else if let Operation::ArrayPlan {
                before,
                after,
                curly,
                usage,
            } = &stage.operation
            {
                let before = before
                    .iter()
                    .map(&mut evaluate)
                    .collect::<Result<Vec<_>, _>>()?;
                let after = after
                    .iter()
                    .map(&mut evaluate)
                    .collect::<Result<Vec<_>, _>>()?;
                stage.operation = match usage {
                    ArrayUse::Members => Operation::Insert {
                        remaining: 0,
                        before: before.into_iter().flatten().collect(),
                        after: after.into_iter().flatten().collect(),
                    },
                    ArrayUse::Whole => Operation::CollectArray {
                        before,
                        member: vec![],
                        after,
                        curly: *curly,
                    },
                    ArrayUse::Size | ArrayUse::Singleton => {
                        let count_items = *curly && matches!(usage, ArrayUse::Size);
                        let count = if matches!(usage, ArrayUse::Singleton) {
                            1
                        } else if count_items {
                            before.iter().chain(&after).map(Vec::len).sum()
                        } else {
                            before.len() + 1 + after.len()
                        };
                        Operation::ArraySize { count, count_items }
                    }
                };
            } else if let Operation::InsertPlan {
                position,
                fixed,
                stream_target,
            } = &stage.operation
            {
                let pos = super::functions::integer(&evaluate(position)?).map_err(&fault)?;
                let index = usize::try_from(pos.max(1) - 1).unwrap_or(usize::MAX);
                let mut before = evaluate(fixed)?;
                let (remaining, after) = if *stream_target {
                    (index, Vec::new())
                } else {
                    (0, before.split_off(index.min(before.len())))
                };
                stage.operation = Operation::Insert {
                    remaining,
                    before,
                    after,
                };
            } else if let Operation::Bounds { remove, args } = &stage.operation {
                let bounds = args
                    .iter()
                    .map(&mut evaluate)
                    .collect::<Result<Vec<_>, _>>()?;
                stage.operation = if *remove {
                    Operation::Omit(super::functions::integer(&bounds[0]).map_err(&fault)?)
                } else {
                    let (start, end) = super::functions::window(&bounds).map_err(&fault)?;
                    Operation::Slice(start, end)
                };
            }
        }
        Ok(())
    }
    fn positional(&self) -> bool {
        self.0.iter().all(|stage| {
            matches!(
                stage.operation,
                Operation::FixedPart { .. }
                    | Operation::Bounds { .. }
                    | Operation::Slice(..)
                    | Operation::Omit(_)
                    | Operation::InsertPlan { .. }
                    | Operation::Insert { .. }
            )
        })
    }
    pub(crate) fn apply<E>(
        &mut self,
        mut items: super::Sequence<'static>,
        finish: bool,
        mut evaluate: impl FnMut(
            &Query,
            super::Item<'static>,
            usize,
        ) -> Result<super::Sequence<'static>, E>,
        fault: impl Fn() -> E,
    ) -> Result<super::Sequence<'static>, E> {
        for stage in &mut self.0 {
            match &mut stage.operation {
                Operation::Flatten => items = super::flatten_arrays(&items),
                Operation::ArraySize { count, count_items } => {
                    if *count_items {
                        *count += items.len();
                    }
                    items.clear();
                    if finish {
                        items.push(super::Item::Atomic(super::Atomic::from_integer(
                            (*count).into(),
                        )));
                    }
                }
                Operation::CollectArray {
                    before,
                    member,
                    after,
                    curly,
                } => {
                    member.append(&mut items);
                    if finish {
                        before.push(std::mem::take(member));
                        before.append(after);
                        let mut members = std::mem::take(before);
                        if *curly {
                            members = members.into_iter().flatten().map(|v| vec![v]).collect();
                        }
                        items.push(super::Item::Function(super::FunctionItem::array(members)));
                    }
                }
                Operation::Insert {
                    remaining,
                    before,
                    after,
                } => {
                    // At EOF an out-of-range insertion becomes an append. Pass
                    // it through every downstream stage before flushing that stage.
                    if let Some(index) = insertion_point(remaining, items.len(), finish)
                        && !before.is_empty()
                    {
                        items.splice(index..index, before.drain(..));
                    }
                    if finish {
                        items.append(after);
                    }
                }
                Operation::Filter(query) => {
                    let mut result = Vec::new();
                    for item in items {
                        stage.seen += 1;
                        let values = evaluate(query, item.clone(), stage.seen)?;
                        if super::effective_boolean(&values).ok_or_else(&fault)? {
                            result.push(item);
                        }
                    }
                    items = result;
                }
                Operation::Map(query) => {
                    let mut result = Vec::new();
                    for item in items {
                        stage.seen += 1;
                        result.extend(evaluate(query, item, stage.seen)?);
                    }
                    items = result;
                }
                _ => items.retain(|_| stage.keep()),
            }
        }
        Ok(items)
    }
}

fn ungroup(mut e: &Expr) -> &Expr {
    while let Kind::Sequence(items) = &e.kind
        && items.len() == 1
    {
        e = &items[0];
    }
    e
}

fn set_operands(e: &Expr) -> Option<(&str, &Expr, &Expr)> {
    let Kind::Binary(op, a, b) = &ungroup(e).kind else {
        return None;
    };
    matches!(op.as_str(), "union" | "|" | "except" | "intersect").then_some((op, a, b))
}

// Source nodes and constructed stylesheet globals are disjoint trees.
// Apply the set operator separately to each domain. Keeping the operator
// on both sides preserves type checks, document order and deduplication,
// including when the input contains no matching records.
fn split_set(e: &Expr) -> Option<(Expr, Expr)> {
    fn partition(e: &Expr, found: &mut bool) -> Option<(Expr, Expr)> {
        let e = ungroup(e);
        if let Some((op, a, b)) = set_operands(e) {
            let (input_a, fixed_a) = partition(a, found)?;
            let (input_b, fixed_b) = partition(b, found)?;
            let part = |a, b| Expr {
                offset: e.offset,
                kind: Kind::Binary(op.into(), Box::new(a), Box::new(b)),
            };
            return Some((part(input_a, input_b), part(fixed_a, fixed_b)));
        }
        let empty = Expr {
            offset: e.offset,
            kind: Kind::Sequence(vec![]),
        };
        match &e.kind {
            Kind::Variable(_) => {
                *found = true;
                Some((empty, e.clone()))
            }
            Kind::Path(Start::Root | Start::Focus, _) => Some((e.clone(), empty)),
            Kind::Call(n, args)
                if matches!(n.as_str(), "copy-of" | "snapshot")
                    && args.len() == 1
                    && record_split(&args[0]).is_some() =>
            {
                Some((e.clone(), empty))
            }
            _ => None,
        }
    }
    let mut found = false;
    let result = match &e.kind {
        Kind::Path(Start::Input(base), steps) if set_operands(base).is_some() => {
            let (input, fixed) = partition(base, &mut found)?;
            let path = |base| Expr {
                offset: e.offset,
                kind: Kind::Path(Start::Input(Box::new(base)), steps.clone()),
            };
            (path(input), path(fixed))
        }
        _ => {
            set_operands(e)?;
            partition(e, &mut found)?
        }
    };
    found.then_some(result)
}

// Shared ancestors of distinct records must have the same identity. For
// name and attribute projections retain a single tree of relevant element
// headers, including all peers needed by positional child predicates.
fn ancestor_set(e: &Expr, existence: bool) -> Option<RecordSplit> {
    let (set, names_only) = match &ungroup(e).kind {
        Kind::Binary(op, input, step)
            if op == "!"
                && matches!(&ungroup(step).kind, Kind::Call(n,args) if args.is_empty() && matches!(n.as_str(),"name"|"local-name"|"namespace-uri")) =>
        {
            (input.as_ref(), true)
        }
        _ => (e, false),
    };
    let names_only = names_only || existence;
    if !names_only
        && set_operands(set).is_none()
        && !matches!(&ungroup(set).kind,Kind::Path(_,steps) if steps.last().is_some_and(|s| s.axis == Axis::Attribute))
    {
        return None;
    }
    fn positional(e: &Expr) -> bool {
        match &e.kind {
            Kind::Literal(_) => true,
            Kind::Call(n, args) => args.is_empty() && matches!(n.as_str(), "position" | "last"),
            Kind::Binary(_, a, b) => positional(a) && positional(b),
            Kind::Sequence(items) => items.iter().all(positional),
            _ => false,
        }
    }
    fn visit(e: &Expr, names_only: bool, targets: &mut Vec<(usize, Test)>) -> Option<()> {
        if let Some((_, a, b)) = set_operands(e) {
            visit(a, names_only, targets)?;
            return visit(b, names_only, targets);
        }
        let steps = match &ungroup(e).kind {
            Kind::Variable(_) => return Some(()),
            Kind::Path(Start::Root | Start::Focus, steps) => steps,
            _ => return None,
        };
        let pivot = steps
            .iter()
            .position(|s| matches!(s.axis, Axis::Parent | Axis::Ancestor | Axis::AncestorOrSelf))?;
        let (down, up) = steps.split_at(pivot);
        if down.is_empty()
            || up[0].deep
            || !up[0].predicates.is_empty()
            || !(names_only && up.len() == 1
                || up.len() == 2
                    && up[1].axis == Axis::Attribute
                    && !up[1].deep
                    && up[1].predicates.is_empty())
        {
            return None;
        }
        for (i, step) in down.iter().enumerate() {
            if !matches!(step.axis, Axis::Child | Axis::Descendant)
                || !matches!(
                    step.test,
                    Test::Name(_) | Test::Wildcard { .. } | Test::Element(_, None, _)
                )
                || !step.predicates.iter().all(positional)
            {
                return None;
            }
            if i + 1 == down.len() || !step.predicates.is_empty() {
                targets.push((1, step.test.clone()));
            }
        }
        Some(())
    }
    let mut targets = vec![];
    visit(set, names_only, &mut targets)?;
    (!targets.is_empty()).then_some(RecordSplit {
        depth: usize::MAX,
        targets,
        headers_only: true,
    })
}

// Evaluate fixed sequence members once even when the XML has no matching
// records. Variables here are source-independent stylesheet globals.
struct Choice {
    test: Query,
    yes: Batch,
    no: Batch,
}

pub(crate) struct Batch {
    choice: Option<Box<Choice>>,
    projection: Option<RecordSplit>,
    pub query: Query,
    pub prefix: Option<Query>,
    pub suffix: Option<Query>,
    pub window: Option<Window>,
}
impl Batch {
    // When the consumer only observes array content, keep each record
    // independent. A consumer that needs the array item retains its members.
    pub(crate) fn stream_content(&mut self) {
        self.array_use(ArrayUse::Members);
    }

    fn array_use(&mut self, usage: ArrayUse) {
        if let Some(choice) = &mut self.choice {
            choice.yes.array_use(usage);
            choice.no.array_use(usage);
        }
        if let Some(Stage {
            operation: Operation::ArrayPlan { usage: mode, .. },
            ..
        }) = self.window.as_mut().and_then(|w| w.0.last_mut())
            && matches!(mode, ArrayUse::Whole)
        {
            *mode = usage;
        }
    }

    fn fixed(query: Query) -> Self {
        let mut empty = query.clone();
        empty.expr = std::sync::Arc::new(Expr {
            offset: query.expr.offset,
            kind: Kind::Sequence(vec![]),
        });
        let mut batch = Self::plain(empty);
        batch.prefix = Some(query);
        batch
    }

    fn plain(query: Query) -> Self {
        Self {
            query,
            choice: None,
            projection: None,
            window: None,
            prefix: None,
            suffix: None,
        }
    }

    pub(crate) fn resolve<E>(&mut self, test: impl Fn(&Query) -> Result<bool, E>) -> Result<(), E> {
        while let Some(choice) = self.choice.take() {
            *self = if test(&choice.test)? {
                choice.yes
            } else {
                choice.no
            };
        }
        Ok(())
    }

    pub(crate) fn split(&self) -> Option<RecordSplit> {
        if let Some(c) = &self.choice {
            return Some(c.yes.split()?.combine(c.no.split()?));
        }
        if matches!(&self.query.expr.kind, Kind::Sequence(v) if v.is_empty()) {
            return Some(RecordSplit::fixed(2));
        }
        self.projection
            .clone()
            .or_else(|| self.query.record_split())
    }

    fn events(&self) -> bool {
        if let Some(c) = &self.choice {
            return c.yes.events() && c.no.events();
        }
        self.window.as_ref().is_none_or(Window::positional)
            && event_set(&self.query.expr, None).is_some()
    }
}

impl Query {
    pub(crate) fn batch(&self) -> Option<Batch> {
        self.plan_batch(false)
    }

    fn plan_batch(&self, allow_events: bool) -> Option<Batch> {
        let mut prefix = None;
        let mut suffix = None;
        let mut base = self.clone();
        let mut expr = self.expr.as_ref();
        while let Kind::Sequence(items) = &expr.kind
            && items.len() == 1
        {
            expr = &items[0];
        }
        if !std::ptr::eq(expr, self.expr.as_ref()) {
            base.expr = std::sync::Arc::new(expr.clone());
        }
        if matches!(&expr.kind, Kind::Array(..) | Kind::Lookup(..))
            || matches!(&expr.kind, Kind::Call(n,_) if matches!(n.as_str(),"array:size"|"array:get"|"array:flatten"))
        {
            if base.source_independent() {
                return Some(Batch::fixed(base));
            }
        }
        // Distribute a local map over a parameter-selected branch. Only
        // the selected population supplies the map's position counter.
        if let Kind::Binary(op, left, step) = &expr.kind
            && op == "!"
            && local(step)
            && let Kind::If {
                condition,
                then_branch,
                else_branch,
            } = &ungroup(left).kind
            && self.part(condition).source_independent()
        {
            let map = |input: &Expr| {
                let mut mapped = expr.clone();
                mapped.kind = Kind::Binary(op.clone(), Box::new(input.clone()), step.clone());
                let q = self.part(&mapped);
                if self.part(input).source_independent() {
                    Some(Batch::fixed(q))
                } else {
                    q.plan_batch(allow_events)
                }
            };
            let mut batch = Batch::plain(base);
            batch.choice = Some(Box::new(Choice {
                test: self.part(condition),
                yes: map(then_branch)?,
                no: map(else_branch)?,
            }));
            return Some(batch);
        }
        if let Kind::If {
            condition,
            then_branch,
            else_branch,
        } = &expr.kind
        {
            let test = self.part(condition);
            if test.source_independent() {
                let branch = |e: &Expr| {
                    let q = self.part(e);
                    if q.source_independent() {
                        // Emit once, even if no source records are delivered.
                        Some(Batch::fixed(q))
                    } else {
                        q.plan_batch(allow_events)
                    }
                };
                let choice = Choice {
                    test,
                    yes: branch(then_branch)?,
                    no: branch(else_branch)?,
                };
                let mut batch = Batch::plain(base);
                batch.choice = Some(Box::new(choice));
                return Some(batch);
            }
        }
        if let Kind::Sequence(items) = &expr.kind {
            let fixed = |e: &Expr| matches!(e.kind, Kind::Variable(_) | Kind::Literal(_));
            let pivot = items.iter().position(|e| !fixed(e))?;
            if !items[pivot + 1..].iter().all(fixed) {
                return None;
            }
            let fragment = |part: &[Expr]| {
                (!part.is_empty()).then(|| Query {
                    expr: std::sync::Arc::new(Expr {
                        offset: part[0].offset,
                        kind: Kind::Sequence(part.to_vec()),
                    }),
                    ..self.clone()
                })
            };
            prefix = fragment(&items[..pivot]);
            suffix = fragment(&items[pivot + 1..]);
            base.expr = std::sync::Arc::new(items[pivot].clone());
        }
        if !allow_events && let Some(projection) = ancestor_set(&base.expr, false) {
            let mut batch = Batch::plain(base);
            batch.projection = Some(projection);
            batch.prefix = prefix;
            batch.suffix = suffix;
            return Some(batch);
        }
        let (query, window) = match base.window(allow_events) {
            Some((query, w)) => (query, Some(w)),
            None => {
                if !allow_events || event_set(&base.expr, None).is_none() {
                    base.record_split()?;
                }
                (base, None)
            }
        };
        Some(Batch {
            choice: None,
            projection: None,
            query,
            prefix,
            suffix,
            window,
        })
    }

    fn window(&self, allow_events: bool) -> Option<(Query, Window)> {
        let subquery = |e: &Expr| Query {
            expr: std::sync::Arc::new(e.clone()),
            ..self.clone()
        };
        let mut input = self.expr.as_ref();
        let mut stages = Vec::new();
        let mut has_window = false;
        let mut array_use = ArrayUse::Whole;
        loop {
            match &input.kind {
                Kind::Sequence(v) if v.len() == 1 => input = &v[0],
                Kind::Filter(base, tests) if tests.iter().all(boolean_filter) => {
                    for test in tests.iter().rev() {
                        stages.push(Operation::Filter(subquery(test)));
                    }
                    input = base;
                }
                Kind::ComputedStep {
                    input: base,
                    step,
                    intermediate: false,
                } if local(step)
                    && !uses_position(step)
                    && (matches!(&ungroup(step).kind, Kind::Constructor(..))
                        || matches!(&ungroup(step).kind, Kind::Call(n,_) if matches!(n.as_str(),"number"|"string"|"data"|"abs"|"normalize-space"))) =>
                {
                    stages.push(Operation::Map(subquery(step)));
                    input = match &base.kind {
                        Kind::Path(Start::Input(inner), steps) if steps.is_empty() => inner,
                        _ => base,
                    };
                }
                Kind::Binary(op, base, step) if op == "!" && local(step) => {
                    stages.push(Operation::Map(subquery(step)));
                    input = base;
                }
                Kind::Lookup(base, None) if matches!(base.kind, Kind::Array(..)) => {
                    array_use = ArrayUse::Members;
                    input = base;
                }
                Kind::Call(n, args)
                    if matches!(n.as_str(), "array:size" | "array:flatten")
                        && matches!(args.first()?.kind, Kind::Array(..)) =>
                {
                    if n == "array:flatten" {
                        stages.push(Operation::Flatten);
                        array_use = ArrayUse::Members;
                    } else {
                        array_use = ArrayUse::Size;
                    }
                    input = &args[0];
                }
                Kind::Lookup(base, Some(key))
                    if matches!(base.kind, Kind::Array(..))
                        && subquery(key).source_independent() =>
                {
                    let mut lookup = input.clone();
                    if let Kind::Lookup(target, _) = &mut lookup.kind {
                        target.kind = Kind::Context;
                    }
                    stages.push(Operation::Map(subquery(&lookup)));
                    input = base;
                }
                Kind::Call(n, args)
                    if n == "array:get"
                        && matches!(args.first()?.kind, Kind::Array(..))
                        && subquery(args.get(1)?).source_independent() =>
                {
                    let mut lookup = input.clone();
                    if let Kind::Call(_, v) = &mut lookup.kind {
                        v[0].kind = Kind::Context;
                    }
                    stages.push(Operation::Map(subquery(&lookup)));
                    input = &args[0];
                }
                Kind::Array(members, curly) => {
                    let fixed = |e: &Expr| subquery(e).source_independent();
                    let pivot = members.iter().position(|e| !fixed(e))?;
                    if !members[pivot + 1..].iter().all(fixed) {
                        return None;
                    }
                    let usage = std::mem::replace(&mut array_use, ArrayUse::Whole);
                    stages.push(Operation::ArrayPlan {
                        before: members[..pivot].iter().map(subquery).collect(),
                        after: members[pivot + 1..].iter().map(subquery).collect(),
                        curly: *curly,
                        usage,
                    });
                    has_window = true;
                    input = &members[pivot];
                }
                Kind::Call(n, args) if n == "insert-before" => {
                    let [target, position, inserts] = args.as_slice() else {
                        return None;
                    };
                    let position = subquery(position);
                    if !position.source_independent() {
                        return None;
                    }
                    let stream_target = subquery(inserts).source_independent();
                    let (source, fixed) = if stream_target {
                        (target, inserts)
                    } else {
                        (inserts, target)
                    };
                    let fixed = subquery(fixed);
                    if !fixed.source_independent() {
                        return None;
                    }
                    stages.push(Operation::InsertPlan {
                        position,
                        fixed,
                        stream_target,
                    });
                    has_window = true;
                    input = source;
                }
                Kind::Call(n, args)
                    if matches!(n.as_str(), "head" | "tail" | "subsequence" | "remove") =>
                {
                    let op = match n.as_str() {
                        "head" => Operation::Slice(1., 2.),
                        "tail" => Operation::Slice(2., f64::INFINITY),
                        _ => {
                            let params: Vec<_> = args[1..].iter().map(subquery).collect();
                            if !params.iter().all(Query::source_independent) {
                                return None;
                            }
                            Operation::Bounds {
                                remove: n == "remove",
                                args: params,
                            }
                        }
                    };
                    stages.push(op);
                    has_window = true;
                    input = &args[0];
                }
                _ => break,
            }
        }
        // Merge the fixed domain before downstream stages. Positions,
        // predicates and maps must see the combined sequence exactly once.
        // A document has one element child. Predicates on its child
        // record axis therefore share one position counter across batches.
        let selected = if let Kind::Path(start @ (Start::Focus | Start::Root), steps) = &input.kind
            && let [root, record, rest @ ..] = steps.as_slice()
            && [root, record].iter().all(|s| {
                !s.deep
                    && s.axis == Axis::Child
                    && matches!(
                        s.test,
                        Test::Name(_) | Test::Wildcard { .. } | Test::Element(..)
                    )
            })
            && root.predicates.is_empty()
            && record.predicates.iter().any(uses_position)
            && record.predicates.iter().all(boolean_filter)
            && rest.iter().all(|s| {
                matches!(s.axis, Axis::Child | Axis::Attribute | Axis::Descendant)
                    && s.predicates.iter().all(local)
            }) {
            if !rest.is_empty() {
                stages.push(Operation::Map(subquery(&Expr {
                    offset: input.offset,
                    kind: Kind::Path(Start::Focus, rest.to_vec()),
                })));
            }
            for predicate in record.predicates.iter().rev() {
                stages.push(Operation::Filter(subquery(predicate)));
            }
            let mut record = record.clone();
            record.predicates.clear();
            subquery(&Expr {
                offset: input.offset,
                kind: Kind::Path(start.clone(), vec![root.clone(), record]),
            })
        } else if let Some((source, fixed)) = split_set(input) {
            // Source nodes predate stylesheet globals. A copy instead
            // belongs to a new tree created when that operand is evaluated.
            let first = set_operands(input).is_some_and(|(_,a,b)|
                matches!(ungroup(a).kind,Kind::Variable(_)) &&
                matches!(&ungroup(b).kind,Kind::Call(n,_) if matches!(n.as_str(),"copy-of"|"snapshot")));
            stages.push(Operation::FixedPart {
                query: subquery(&fixed),
                first,
            });
            subquery(&source)
        } else if !stages.is_empty()
            && let Kind::Sequence(parts) = &input.kind
            && let [a, b] = parts.as_slice()
        {
            let first = subquery(a).source_independent();
            let (fixed, source) = if first { (a, b) } else { (b, a) };
            let query = subquery(fixed);
            if !query.source_independent() {
                return None;
            }
            stages.push(Operation::FixedPart { query, first });
            subquery(source)
        } else if has_window
            || (!stages.is_empty()
                && (set_operands(input).is_some()
                    || matches!(input.kind, Kind::Path(..))
                        && stages.iter().any(|s| matches!(s, Operation::Filter(_)))))
        {
            subquery(input)
        } else {
            return None;
        };
        let window = Window(
            stages
                .into_iter()
                .rev()
                .map(|operation| Stage { seen: 0, operation })
                .collect(),
        );
        if !(allow_events && window.positional() && event_set(&selected.expr, None).is_some()) {
            selected.record_split()?;
        }
        Some((selected, window))
    }
}

// Reuse the XPath aggregate implementation so promotion, collation and
// empty input semantics are identical to normal XPath evaluation.
pub(crate) struct Reduction<'s> {
    pub(crate) batch: Batch,
    value: Fold<'s>,
    comparison_split: Option<RecordSplit>,
    // Outer scalar calls are evaluated once, after finishing the fold.
    wrappers: Vec<&'s Expr>,
}
// Only the fixed operand is retained. Never atomize the streamed side:
// node kinds, array member boundaries and maps participate in equality.
struct DeepEqual {
    streamed: usize,
    timezone: i16,
    fixed: Vec<(usize, Query)>,
    args: [super::Sequence<'static>; 3],
    collation: super::Collation,
    position: usize,
    equal: Result<bool, super::ErrorCode>,
}

impl DeepEqual {
    fn resolve(&mut self, query: &Query) -> Result<(), super::ErrorCode> {
        let mut context = super::DynamicContext::default();
        context.base_uri = query.base_uri.clone();
        self.collation =
            super::functions::resolve_collation(Some(&self.args[2]), &query.collation, &context)
                .map_err(|e| e.0)?;
        Ok(())
    }
    fn accept(&mut self, items: super::Sequence<'static>) -> Result<(), super::ErrorCode> {
        if self.streamed == 2 {
            // Two items already exceed the singleton collation argument.
            self.args[2].extend(items.into_iter().take(2 - self.args[2].len()));
            return Ok(());
        }
        let expected = &self.args[1 - self.streamed];
        let end = self.position + items.len();
        let tz = self.timezone;
        // Top-level function items are errors even when lengths differ.
        super::functions::check_comparable(&items).map_err(|e| e.0)?;
        if end <= expected.len() && matches!(self.equal, Ok(true)) {
            let slice = &expected[self.position..end];
            let (a, b) = if self.streamed == 0 {
                (&items[..], slice)
            } else {
                (slice, &items[..])
            };
            self.equal = super::functions::deep_equal(a, b, &self.collation, tz).map_err(|e| e.0);
        }
        self.position = end;
        Ok(())
    }
    fn finish(mut self, query: &Query) -> Result<bool, super::ErrorCode> {
        let tz = self.timezone;
        if self.streamed == 2 {
            self.resolve(query)?;
            return super::functions::deep_equal(&self.args[0], &self.args[1], &self.collation, tz)
                .map_err(|e| e.0);
        }
        let expected = &self.args[1 - self.streamed];
        super::functions::check_comparable(expected).map_err(|e| e.0)?;
        if self.position != expected.len() {
            return Ok(false);
        }
        self.equal
    }
}
enum Fold<'s> {
    Deep(Box<DeepEqual>),
    Comparison(bool),
    Count(super::BigInt),
    Exists(bool, bool),
    Numeric(super::functions::Aggregate<'s>),
}
impl Query {
    pub(crate) fn reduction(&self) -> Option<Reduction<'_>> {
        self.reduce_expr(&self.expr)
    }

    // Only node sequences have an effective boolean value equivalent
    // to existence. Atomic tests must retain normal XPath EBV errors.
    fn node_test<'s>(&self, expr: &Expr, wrappers: Vec<&'s Expr>) -> Option<Reduction<'s>> {
        fn nodes(e: &Expr) -> bool {
            match &ungroup(e).kind {
                Kind::Path(_, steps) => !steps.is_empty(),
                Kind::Filter(base, _) => nodes(base),
                Kind::Call(n, args)
                    if matches!(
                        n.as_str(),
                        "copy-of"
                            | "snapshot"
                            | "outermost"
                            | "innermost"
                            | "head"
                            | "tail"
                            | "subsequence"
                            | "remove"
                    ) =>
                {
                    args.first().is_some_and(nodes)
                }
                _ => false,
            }
        }
        if !nodes(expr) {
            return None;
        }
        let q = self.part(expr);
        let batch = if let Some(projection) = ancestor_set(expr, true) {
            let mut batch = Batch::plain(q);
            batch.projection = Some(projection);
            batch
        } else {
            q.plan_batch(true)?
        };
        Some(Reduction {
            batch,
            value: Fold::Exists(false, false),
            comparison_split: None,
            wrappers,
        })
    }
    pub(crate) fn test_reduction(&self) -> Option<Reduction<'_>> {
        self.node_test(&self.expr, vec![])
            .or_else(|| self.reduction())
    }

    pub(crate) fn conditional_reductions(&self) -> Option<(Query, Reduction<'_>, Reduction<'_>)> {
        let Kind::If {
            condition,
            then_branch,
            else_branch,
        } = &self.expr.kind
        else {
            return None;
        };
        let test = self.part(condition);
        if !test.source_independent() {
            return None;
        }
        Some((
            test,
            self.reduce_expr(then_branch)?,
            self.reduce_expr(else_branch)?,
        ))
    }

    fn part(&self, expr: &Expr) -> Query {
        Query {
            expr: std::sync::Arc::new(expr.clone()),
            ..self.clone()
        }
    }

    fn reduce_expr<'s>(&'s self, mut expr: &'s Expr) -> Option<Reduction<'s>> {
        let fixed_arms = |e: &Expr| match &e.kind {
            Kind::If {
                condition,
                then_branch,
                else_branch,
            } => {
                !self.part(condition).source_independent()
                    && self.part(then_branch).source_independent()
                    && self.part(else_branch).source_independent()
            }
            _ => false,
        };
        let mut wrappers = Vec::new();
        loop {
            let inner = match &expr.kind {
                Kind::Sequence(items) if items.len() == 1 => {
                    expr = &items[0];
                    continue;
                }
                // Fold only the test. Reconstruct the conditional at EOF so
                // normal XPath evaluation keeps the unselected arm lazy.
                Kind::If { condition, .. } if fixed_arms(expr) => condition.as_ref(),
                Kind::Call(n, args)
                    if matches!(
                        n.as_str(),
                        "count" | "sum" | "avg" | "min" | "max" | "exists" | "empty"
                    ) && args.len() == 1
                        && fixed_arms(&args[0]) =>
                {
                    &args[0]
                }
                Kind::Binary(op, left, right)
                    if op == "!" && fixed_arms(ungroup(left)) && local(right) =>
                {
                    left.as_ref()
                }
                Kind::Binary(op, left, right)
                    if matches!(
                        op.as_str(),
                        "+" | "-"
                            | "*"
                            | "div"
                            | "idiv"
                            | "mod"
                            | "||"
                            | "="
                            | "!="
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
                    ) && self.part(right).source_independent()
                        && matches!(&ungroup(left).kind,Kind::Call(n,_) if matches!(n.as_str(),"count"|"sum"|"avg"|"min"|"max"|"exists"|"empty"|"deep-equal")) =>
                {
                    left.as_ref()
                }
                Kind::Constructor(_, e) | Kind::Unary(_, e) => e.as_ref(),
                Kind::Call(n, args)
                    if matches!(
                        n.as_str(),
                        "round"
                            | "round-half-to-even"
                            | "abs"
                            | "ceiling"
                            | "floor"
                            | "format-number"
                            | "string"
                            | "not"
                            | "boolean"
                    ) && args
                        .iter()
                        .skip(1)
                        .all(|a| matches!(a.kind, Kind::Literal(_))) =>
                {
                    args.first()?
                }
                _ => break,
            };
            wrappers.push(expr);
            expr = inner;
        }
        if matches!(wrappers.last().map(|e| &e.kind), Some(Kind::If { .. }))
            && let Some(fold) = self.node_test(expr, wrappers.clone())
        {
            return Some(fold);
        }
        if let Kind::Binary(op, a, b) = &expr.kind
            && matches!(op.as_str(), "=" | "!=" | "<" | ">" | "<=" | ">=")
        {
            // General comparisons are existential. Evaluate the original
            // comparison in each batch to preserve promotion and collation.
            let depth = match (&a.kind, &b.kind) {
                (Kind::Literal(_), _) => record_split(b)?,
                (_, Kind::Literal(_)) => record_split(a)?,
                _ => return None,
            };
            return Some(Reduction {
                batch: Batch::plain(Query {
                    expr: std::sync::Arc::new(expr.clone()),
                    ..self.clone()
                }),
                value: Fold::Comparison(false),
                comparison_split: Some(depth),
                wrappers,
            });
        }
        let Kind::Call(name, args) = &expr.kind else {
            return None;
        };
        if name == "deep-equal" && (2..=3).contains(&args.len()) {
            let mut fixed = Vec::new();
            let mut source = None;
            for (index, arg) in args.iter().enumerate() {
                let q = self.part(arg);
                if q.source_independent() {
                    fixed.push((index, q));
                } else if source.replace((index, q)).is_some() {
                    return None;
                }
            }
            let (streamed, query) = source?;
            let batch = query.batch()?;
            batch.split()?;
            return Some(Reduction {
                batch,
                comparison_split: None,
                wrappers,
                value: Fold::Deep(Box::new(DeepEqual {
                    streamed,
                    timezone: super::DynamicContext::default().implicit_timezone,
                    fixed,
                    args: Default::default(),
                    collation: self.collation.clone(),
                    position: 0,
                    equal: Ok(true),
                })),
            });
        }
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
        let mut batch = select.plan_batch(true)?;
        batch.array_use(if matches!(value, Fold::Numeric(_)) {
            ArrayUse::Members
        } else {
            ArrayUse::Singleton
        });
        let fold = Reduction {
            batch,
            comparison_split: None,
            value,
            wrappers,
        };
        (fold.events() || fold.split().is_some()).then_some(fold)
    }
}
// Set membership is evaluated once for each start event. This preserves
// document order and deduplicates nodes that match multiple branches.
fn event_set(expr: &Expr, path: Option<&[super::QName]>) -> Option<bool> {
    let steps = match &expr.kind {
        Kind::Sequence(v) if v.is_empty() => return Some(false),
        Kind::Sequence(v) if v.len() == 1 => return event_set(&v[0], path),
        Kind::Binary(op, l, r) => {
            let a = event_set(l, path)?;
            let b = event_set(r, path)?;
            return Some(match op.as_str() {
                "|" | "union" => a || b,
                "intersect" => a && b,
                "except" => a && !b,
                _ => return None,
            });
        }
        Kind::Path(start, steps) if !matches!(start,Start::Input(e) if !matches!(e.kind,Kind::Context)) => {
            steps
        }
        _ => return None,
    };
    if steps.is_empty()
        || !steps.iter().all(|s| {
            s.predicates.is_empty()
                && matches!(s.axis, Axis::Child | Axis::Descendant)
                && matches!(
                    s.test,
                    Test::Name(_) | Test::Wildcard { .. } | Test::Element(_, None, _)
                )
        })
    {
        return None;
    }
    let Some(path) = path else { return Some(false) };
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
            matches[i + 1] = prev && element_matches(&step.test, &q.uri, &q.local);
            prev = prior || deep && prev;
        }
    }
    Some(matches[path.len()])
}

impl Reduction<'_> {
    pub(crate) fn split(&self) -> Option<RecordSplit> {
        self.comparison_split.clone().or_else(|| self.batch.split())
    }
    pub(crate) fn prepare<E>(
        &mut self,
        mut eval: impl FnMut(&Query) -> Result<super::Sequence<'static>, E>,
        error: impl FnOnce(super::ErrorCode) -> E,
    ) -> Result<(), E> {
        if let Fold::Deep(state) = &mut self.value {
            let mut explicit = false;
            for (i, q) in state.fixed.drain(..) {
                state.args[i] = eval(&q)?;
                explicit |= i == 2;
            }
            if explicit {
                state.resolve(&self.batch.query).map_err(error)?;
            }
        }
        Ok(())
    }

    pub(crate) fn finish(self) -> Result<Query, super::ErrorCode> {
        let value = Self::finish_value(self.value, &self.batch.query)?;
        let mut current = Expr {
            offset: 0,
            kind: value.map_or_else(|| Kind::Sequence(vec![]), Kind::Literal),
        };
        for wrapper in self.wrappers.iter().rev() {
            let mut outer = (*wrapper).clone();
            match &mut outer.kind {
                Kind::Constructor(_, e) | Kind::Unary(_, e) => **e = current,
                Kind::If { condition, .. } => **condition = current,
                Kind::Binary(_, left, _) => **left = current,
                Kind::Call(_, args) => args[0] = current,
                _ => unreachable!(),
            }
            current = outer;
        }
        Ok(Query {
            expr: std::sync::Arc::new(current),
            ..self.batch.query
        })
    }

    pub(crate) fn events(&self) -> bool {
        matches!(self.value, Fold::Count(_) | Fold::Exists(..)) && self.batch.events()
    }
    pub(crate) fn start_element(&mut self, path: &[super::QName]) {
        if self.satisfied() {
            return;
        }
        if !self.batch.query.matches_event(path) {
            return;
        }
        // Inspection folds need only cardinality. Keep descendant matches
        // on the event path without constructing nodes for them.
        let mut count = 1;
        if let Some(window) = &mut self.batch.window {
            for stage in &mut window.0 {
                if let Operation::Insert {
                    remaining, before, ..
                } = &mut stage.operation
                {
                    if insertion_point(remaining, count, false).is_some() {
                        count += before.len();
                        before.clear();
                    }
                } else {
                    count = (0..count).filter(|_| stage.keep()).count();
                }
            }
        }
        match &mut self.value {
            Fold::Count(n) => *n += count,
            Fold::Exists(_, v) => *v |= count != 0,
            _ => unreachable!(),
        }
    }

    pub(crate) fn satisfied(&self) -> bool {
        matches!(self.value, Fold::Exists(_, true) | Fold::Comparison(true))
    }
    pub(crate) fn accept_fixed(
        &mut self,
        items: super::Sequence<'static>,
    ) -> Result<(), super::ErrorCode> {
        match &mut self.value {
            Fold::Deep(state) => state.accept(items)?,
            Fold::Comparison(found) => {
                *found |= matches!(
                    items.as_slice(),
                    [super::Item::Atomic(super::Atomic::Boolean(true))]
                )
            }
            Fold::Count(n) => *n += items.len(),
            Fold::Exists(_, found) => *found |= !items.is_empty(),
            Fold::Numeric(state) => {
                for item in super::functions::collections::expand(&items).iter() {
                    for a in item.atomized_values()? {
                        state.push(&super::Item::Atomic(a)).map_err(|e| e.0)?;
                    }
                }
            }
        }
        Ok(())
    }
    fn finish_value(value: Fold, query: &Query) -> Result<Option<super::Atomic>, super::ErrorCode> {
        match value {
            Fold::Deep(state) => Ok(Some(super::Atomic::Boolean(state.finish(query)?))),
            Fold::Comparison(found) => Ok(Some(super::Atomic::Boolean(found))),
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
            // Descending through a union of grounded nodes and overlapping
            // streamed subtrees is not a scanning path.
            if value.posture == Crawling
                && let Start::Input(input) = start
                && let Some(("union" | "|", a, b)) = set_operands(input)
                && (classify(a)?.posture == Grounded || classify(b)?.posture == Grounded)
                && steps.iter().any(|s| {
                    s.deep
                        || matches!(
                            s.axis,
                            Axis::Child | Axis::Descendant | Axis::DescendantOrSelf
                        )
                })
            {
                return Some(Usage::FREE);
            }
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
            // A local projection can consume a crawling selection when
            // the reader retains each outermost match until its end tag.
            let buffered_projection = left.posture == Crawling
                && right.posture == Grounded
                && (set_operands(input).is_some() && local(step) && !uses_position(step)
                    || matches!(&step.kind, Kind::Call(n,args) if args.is_empty() &&
                    matches!(n.as_str(), "data"|"string"|"number"|"copy-of"|"snapshot"|"normalize-space"|"string-length")))
                && record_split(input).is_some();
            if right.sweep == FreeRanging
                || (right.sweep == Consuming
                    && left.posture != Striding
                    && !disjoint_union(input)
                    && !buffered_projection)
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
                "current-group" => Usage {
                    posture: Striding,
                    sweep: Consuming,
                },
                "current-merge-group" => focus,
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

// A simple map or loop can consume a union of equal-depth children
// independently, even though the general union posture is crawling.
fn disjoint_union(expr: &Expr) -> bool {
    if let Kind::Sequence(v) = &expr.kind
        && v.len() == 1
    {
        return disjoint_union(&v[0]);
    }
    let Kind::Binary(op, a, b) = &expr.kind else {
        return false;
    };
    if !matches!(op.as_str(), "union" | "|") {
        return false;
    }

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
            ("a | b", Crawling, Consuming),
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
