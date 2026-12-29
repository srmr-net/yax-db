use super::parser::{Axis, Start, Test};
use super::{BigInt, Collation, DynamicContext, Error, Expr, Kind, Locals, NameKind, Query, Step, effective_boolean};
use super::ErrorCode::{FORG0006, XPTY0019};
use crate::query::{Atomic, Item, Node, QName, Sequence};
use rust_decimal::Decimal;
use crate::{NodeKind, ValueKind};

fn matches_test(node: &Node<'_>, p: usize, step: &Step) -> bool {
    let doc = node.document();
    let kind = doc.table().records()[p].kind();
    // Adjacent sibling text records from DocumentBuilder form one XDM text node.
    if kind == NodeKind::Value(ValueKind::Text)
        && doc.table().records()[p - 1].kind() == kind
        && doc.table().parent(p - 1) == doc.table().parent(p)
    {
        return false;
    }
    matches_kind(node, p, &step.test, step.axis == Axis::Attribute)
}

pub(super) fn matches_kind(node: &Node<'_>, p: usize, test: &Test, attribute: bool) -> bool {
    let doc = node.document();
    let kind = doc.table().records()[p].kind();
    let named = |name: &Option<QName>| {
        name.as_ref().is_none_or(|q| {
            doc.name(p)
                .is_some_and(|n| n.uri == q.uri && n.local == q.local)
        })
    };
    match test {
        Test::Any => true,
        Test::Alternatives(choices) => choices.iter().any(|t| matches_kind(node, p, t, attribute)),
        Test::Namespace => matches!(kind, NodeKind::Value(ValueKind::Namespace(_))),
        Test::Element(name, annotation, nillable) => {
            matches!(kind, NodeKind::Element(_))
                && named(name)
                && (*nillable || !node.types.as_ref().is_some_and(|t| t.nil.contains(&p)))
                && annotation
                    .as_ref()
                    .is_none_or(|a| node.matches_annotation(p, a, false))
        }
        Test::Attribute(name, annotation) => {
            matches!(kind, NodeKind::Value(ValueKind::Attribute(_)))
                && named(name)
                && annotation
                    .as_ref()
                    .is_none_or(|a| node.matches_annotation(p, a, true))
        }
        Test::Document(child) => {
            kind == NodeKind::Document
                && child.as_ref().is_none_or(|t| {
                    let table = doc.table();
                    let mut children =
                        std::iter::successors(table.first_child(p), |&i| table.next_sibling(i))
                            .filter(|&i| {
                                !matches!(
                                    table.records()[i].kind(),
                                    NodeKind::Value(
                                        ValueKind::Comment | ValueKind::ProcessingInstruction(_)
                                    )
                                )
                            });
                    children
                        .next()
                        .is_some_and(|i| matches_kind(node, i, t, false))
                        && children.next().is_none()
                })
        }
        Test::Comment => kind == NodeKind::Value(ValueKind::Comment),
        Test::Text => kind == NodeKind::Value(ValueKind::Text),
        Test::Pi(target) => {
            matches!(kind, NodeKind::Value(ValueKind::ProcessingInstruction(_)))
                && target
                    .as_ref()
                    .is_none_or(|s| doc.name(p).is_some_and(|n| n.local == s))
        }
        test => {
            let principal = if attribute {
                matches!(kind, NodeKind::Value(ValueKind::Attribute(_)))
            } else {
                matches!(kind, NodeKind::Element(_))
            };
            principal
                && doc.name(p).is_some_and(|n| match test {
                    Test::Name(name) => n.uri == name.uri && n.local == name.local,
                    Test::Wildcard { uri, local } => {
                        uri.as_ref().is_none_or(|u| u == n.uri)
                            && local.as_ref().is_none_or(|l| l == n.local)
                    }
                    _ => false,
                })
        }
    }
}

// Keep reverse axes in proximity order until every step predicate has run.
fn axis(node: &Node<'_>, p: usize, step: &Step) -> Vec<usize> {
    let doc = node.document();
    use Axis::{
        Ancestor, AncestorOrSelf, Attribute, Child, Descendant, DescendantOrSelf, Following,
        FollowingSibling, Parent, Preceding, PrecedingSibling, SelfNode,
    };
    let t = doc.table();
    let records = t.records();
    let end = |i: usize| i + records[i].subtree_size() as usize;
    let attr = |i: usize| matches!(records[i].kind(), NodeKind::Value(ValueKind::Attribute(_)));
    let mut out = vec![];
    let mut add = |i| {
        if matches_test(node, i, step) {
            out.push(i)
        }
    };
    match step.axis {
        Child => std::iter::successors(t.first_child(p), |&i| t.next_sibling(i)).for_each(add),
        Attribute => t.attributes(p).into_iter().flatten().for_each(add),
        Parent => {
            if let Some(i) = t.parent(p) {
                add(i)
            }
        }
        SelfNode => add(p),
        Ancestor | AncestorOrSelf => {
            if step.axis == AncestorOrSelf {
                add(p)
            }
            std::iter::successors(t.parent(p), |&i| t.parent(i)).for_each(add)
        }
        Descendant | DescendantOrSelf => {
            if step.axis == DescendantOrSelf {
                add(p)
            }
            t.descendants(p).into_iter().flatten().for_each(add)
        }
        PrecedingSibling | FollowingSibling => {
            if !attr(p)
                && let Some(parent) = t.parent(p)
            {
                if step.axis == FollowingSibling {
                    std::iter::successors(t.next_sibling(p), |&i| t.next_sibling(i)).for_each(add)
                } else {
                    std::iter::successors(t.first_child(parent), |&i| t.next_sibling(i))
                        .take_while(|&i| i < p)
                        .for_each(add);
                    out.reverse()
                }
            }
        }
        Following => (end(p)..records.len()).filter(|&i| !attr(i)).for_each(add),
        Preceding => (0..p)
            .rev()
            .filter(|&i| !attr(i) && end(i) <= p)
            .for_each(add),
    }
    out
}

fn equality(step: &Step) -> Option<(&QName, &str)> {
    let Kind::Binary(op, left, right) = &step.predicates.first()?.kind else {
        return None;
    };
    if !matches!(op.as_str(), "=" | "eq") {
        return None;
    }
    let Kind::Literal(Atomic::String(value)) = &right.kind else {
        return None;
    };
    let Kind::Path(Start::Focus, steps) = &left.kind else {
        return None;
    };
    let [
        Step {
            deep: false,
            axis: Axis::Attribute,
            test: Test::Name(name),
            predicates,
        },
    ] = steps.as_slice()
    else {
        return None;
    };
    predicates.is_empty().then_some((name, value.as_str()))
}

// Only collapse // into a single range when no positional predicate can
// observe the individual child lists. Exact attribute equality is focus-safe.
fn indexed<'a>(
    ctx: &DynamicContext<'a>,
    node: &Node<'a>,
    step: &Step,
    collation: &Collation,
) -> Option<Vec<usize>> {
    let doc = node.borrowed()?;
    let Test::Name(name) = &step.test else {
        return None;
    };
    if ctx.scan_only || !matches!(step.axis, Axis::Child | Axis::Descendant | Axis::Attribute) {
        return None;
    }
    // Attribute postings use exact byte equality. A locale may equate
    // different byte strings, so evaluate that predicate against the nodes.
    let eq = if node.types.is_none() && matches!(collation, Collation::Codepoint) {
        equality(step)
    } else {
        None
    };
    if !step.predicates.is_empty() && (eq.is_none() || step.predicates.len() != 1) {
        return None;
    }
    if step.axis == Axis::Attribute && (!step.deep || eq.is_some()) {
        return None;
    }
    let index = ctx.index_for(doc)?;
    let t = doc.table();
    let p = node.pre();
    let end = p + t.records()[p].subtree_size() as usize;
    // Restrict sorted postings to this subtree before examining parents.
    let within = |hits: &[u32]| {
        hits.partition_point(|&i| i as usize <= p)..hits.partition_point(|&i| (i as usize) < end)
    };
    let deep = step.deep || step.axis == Axis::Descendant;
    let in_scope = |&i: &usize| i > p && i < end && (deep || t.parent(i) == Some(p));
    Some(if let Some((attr, value)) = eq {
        let hits = index.lookup_attribute_value_positions(&attr.uri, &attr.local, value);
        hits[within(hits)]
            .iter()
            .filter_map(|&i| t.parent(i as usize))
            .filter(in_scope)
            .filter(|&i| matches_test(node, i, step))
            .collect()
    } else {
        let kind = if step.axis == Axis::Attribute {
            NameKind::Attribute
        } else {
            NameKind::Element
        };
        let hits = index.lookup_positions(kind, &name.uri, &name.local);
        hits[within(hits)]
            .iter()
            .map(|&i| i as usize)
            .filter(in_scope)
            .collect()
    })
}

pub(super) fn normalize(items: &mut Sequence<'_>) {
    items.sort_unstable_by_key(|item| match item {
        Item::Node(n) => n.order_key(),
        _ => unreachable!(),
    });
    items.dedup();
}

impl Query {
    pub(super) fn predicate(
        &self,
        result: &[Item<'_>],
        pred: &Expr,
        i: usize,
    ) -> Result<bool, Error> {
        let singleton = match result {
            [Item::Atomic(a)] => Some(a.primitive()),
            _ => None,
        };
        Ok(match singleton {
            Some(Atomic::Integer(n)) => *n == (i + 1) as i64,
            Some(Atomic::BigInteger(n)) => *n == BigInt::from(i + 1),
            Some(Atomic::Decimal(n)) => *n == Decimal::from(i + 1),
            Some(Atomic::Double(n)) => *n == (i + 1) as f64,
            _ => effective_boolean(result).ok_or_else(|| {
                Error::new(
                    &self.source,
                    pred.offset,
                    FORG0006,
                    "invalid predicate value",
                )
            })?,
        })
    }

    pub(super) fn filter<'a: 'q, 'q>(
        &'q self,
        mut items: Sequence<'a>,
        predicates: &'q [Expr],
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
    ) -> Result<Sequence<'a>, Error> {
        for pred in predicates {
            let size = items.len();
            let mut kept = Vec::new();
            let mut nested = ctx.clone();
            for (i, item) in items.into_iter().enumerate() {
                nested.focus = Some((item.clone(), i + 1, size));
                let result = self.eval(pred, &nested, locals)?;
                let pass = self.predicate(&result, pred, i)?;
                if pass {
                    kept.push(item)
                }
            }
            items = kept;
        }
        Ok(items)
    }

    pub(super) fn steps<'a: 'q, 'q>(
        &'q self,
        mut items: Sequence<'a>,
        steps: &'q [Step],
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
        offset: usize,
    ) -> Result<Sequence<'a>, Error> {
        for step in steps {
            let mut output = vec![];
            for item in items {
                let Item::Node(n) = item else {
                    return Err(Error::new(
                        &self.source,
                        offset,
                        XPTY0019,
                        "path requires nodes",
                    ));
                };
                let doc = n.document();
                if let Some(hits) = indexed(ctx, &n, step, &self.collation) {
                    output.extend(hits.into_iter().map(|i| Item::Node(n.at(i))));
                    continue;
                }
                let mut visit = |p| {
                    let candidates = axis(&n, p, step)
                        .into_iter()
                        // Hide backing records above a detached node.
                        .filter(|&i| i >= n.root_pre())
                        .map(|i| Item::Node(n.at(i)))
                        .collect();
                    output.extend(self.filter(candidates, &step.predicates, ctx, locals)?);
                    Ok::<_, Error>(())
                };
                visit(n.pre())?;
                if step.deep {
                    for p in doc.table().descendants(n.pre()).into_iter().flatten() {
                        visit(p)?
                    }
                }
            }
            normalize(&mut output);
            items = output;
        }
        Ok(items)
    }
}

#[cfg(test)]
mod tests {
    use crate::Document;
    use crate::query::{DynamicContext, Query};

    #[test]
    fn equality_uses_the_value_index_only_when_enabled() {
        let doc = Document::from_xml("<r><a key='x'/><a key='y'/></r>").unwrap();
        let mut ctx = DynamicContext::document(&doc);
        let query = Query::xpath("//a[@key='y']").unwrap();
        ctx.use_indexes(false);
        let expected = query.evaluate(&ctx).unwrap();
        assert!(ctx.index.get().is_none());
        ctx.use_indexes(true);
        Query::xpath("//a").unwrap().evaluate(&ctx).unwrap();
        let index = &ctx.index.get().unwrap().1;
        assert!(!index.has_value_index("", "key"));
        assert_eq!(query.evaluate(&ctx).unwrap(), expected);
        assert!(index.has_value_index("", "key"));
        assert_eq!(query.evaluate(&ctx).unwrap(), expected);
    }
}
