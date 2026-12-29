//! XQUF static expression classification, update collection, and execution.
use super::{
    Action, Arc, Attribute, Control, Document, DynamicContext, Element, Error, Expr,
    ExpressionClass, Item, Kind, Node, PendingUpdate, PendingUpdateList, Placement,
    ProcessingInstruction, Query, Result, Root, Sink, UpdateError, UpdateResult, Value, ValueKind,
    construct, parser,
};
use crate::query::ErrorCode::{
    Unsupported, XPTY0004, XQDY0026, XQDY0072, XQTY0105, XUDY0027, XUST0001, XUST0002, XUST0028,
    XUTY0005, XUTY0006, XUTY0007, XUTY0008, XUTY0012,
};

impl Query {
    /// Static classification, independent of the values in the dynamic context.
    pub fn expression_class(&self) -> ExpressionClass {
        if self.declarations.updating {
            ExpressionClass::Updating
        } else if vacuous(&self.expr) {
            ExpressionClass::Vacuous
        } else {
            ExpressionClass::Simple
        }
    }
}

fn vacuous(expr: &Expr) -> bool {
    match &expr.kind {
        Kind::Sequence(parts) => parts.iter().all(vacuous),
        Kind::Call(name, _) => name == "error",
        Kind::If {
            then_branch,
            else_branch,
            ..
        } => vacuous(then_branch) && vacuous(else_branch),
        Kind::Transform(t) => vacuous(&t.result),
        Kind::Let(_, _, body) | Kind::For(_, _, body) => vacuous(body),
        Kind::Flwor(_, body) => vacuous(body),
        Kind::Control(control) => match control.as_ref() {
            Control::Switch(_, cases, last) => {
                vacuous(last) && cases.iter().all(|(_, body)| vacuous(body))
            }
            Control::Typeswitch(_, cases, last) => {
                vacuous(&last.body) && cases.iter().all(|case| vacuous(&case.body))
            }
            Control::Try(body, catches) => {
                vacuous(body) && catches.iter().all(|(_, body)| vacuous(body))
            }
        },
        _ => false,
    }
}


#[derive(Debug, Clone)]
pub(in crate::query) enum Primitive {
    Delete(Expr),
    Rename(Expr, Expr),
    Replace(Expr, Expr, bool),
    Insert(Expr, Placement, Expr),
}

/// Check all independent update scopes after forward and imported calls resolve.
pub(in crate::query) fn classify(
    d: &mut parser::Declarations,
    main: &Expr,
    source: &str,
) -> std::result::Result<(), Error> {
    let mut pending = std::mem::take(&mut d.updates);
    pending.extend(&d.updating_calls);
    let mut invalid_body = None;
    for transform in d.transforms.drain(..) {
        let body = &transform.modify;
        if check_positions(body, source, &mut pending)? == ExpressionClass::Simple {
            invalid_body = Some(body.offset);
        }
    }
    for f in d.inlines.drain(..) {
        let class = check_positions(&f.body, source, &mut pending)?;
        match (f.updating.get(), class) {
            (Some(false), ExpressionClass::Updating) => {
                return Err(Error::new(
                    source,
                    f.body.offset,
                    XUST0001,
                    "updating body in a simple inline function",
                ));
            }
            (Some(true), ExpressionClass::Simple) => invalid_body = Some(f.body.offset),
            (None, ExpressionClass::Updating) if f.result.is_some() => {
                return Err(Error::new(
                    source,
                    f.body.offset,
                    XUST0028,
                    "updating function cannot declare a return type",
                ));
            }
            _ => {
                f.updating
                    .get_or_init(|| class == ExpressionClass::Updating);
            }
        }
    }
    let mut functions: Vec<_> = d.functions.values().filter(|f| f.is_updating()).collect();
    functions.sort_unstable_by_key(|f| f.body.offset);
    for f in functions {
        if check_positions(&f.body, source, &mut pending)? == ExpressionClass::Simple {
            invalid_body = Some(invalid_body.map_or(f.body.offset, |p| p.min(f.body.offset)));
        }
    }
    if !pending.is_empty() {
        d.updating = check_positions(main, source, &mut pending)? == ExpressionClass::Updating;
    }
    if let Some(offset) = pending.first() {
        return Err(Error::new(
            source,
            *offset,
            XUST0001,
            "update in a simple expression",
        ));
    }
    if let Some(offset) = invalid_body {
        return Err(Error::new(
            source,
            offset,
            XUST0002,
            "expected an updating or vacuous expression",
        ));
    }
    Ok(())
}

// Each parsed update must be reachable through result positions only. An
// update hidden in an operand, constructor, declaration or predicate leaves
// an unmatched entry in the parser's list.
fn check_positions(
    expr: &Expr,
    source: &str,
    pending: &mut std::collections::BTreeSet<usize>,
) -> std::result::Result<ExpressionClass, Error> {
    use ExpressionClass::{Simple, Updating, Vacuous};
    let mut class = Vacuous;
    let mut add = |part: &Expr| -> std::result::Result<(), Error> {
        let next = check_positions(part, source, pending)?;
        if matches!((class, next), (Simple, Updating) | (Updating, Simple)) {
            return Err(Error::new(
                source,
                part.offset,
                XUST0001,
                "cannot mix values and updates",
            ));
        }
        if next != Vacuous {
            class = next;
        }
        Ok(())
    };
    match &expr.kind {
        Kind::Invoke(target, _) => {
            return Ok(
                if matches!(target.kind, Kind::Reference(..)) && pending.remove(&target.offset) {
                    Updating
                } else {
                    Simple
                },
            );
        }
        Kind::UpdatingInvoke(offset, ..) | Kind::Update(offset, _) => {
            pending.remove(offset);
            return Ok(Updating);
        }
        Kind::Sequence(parts) => {
            for part in parts {
                add(part)?;
            }
        }
        Kind::If {
            then_branch,
            else_branch,
            ..
        } => {
            add(then_branch)?;
            add(else_branch)?;
        }
        Kind::Transform(t) => add(&t.result)?,
        Kind::Let(_, _, body) | Kind::For(_, _, body) => add(body)?,
        Kind::Flwor(_, body) => add(body)?,
        Kind::Control(control) => match control.as_ref() {
            Control::Switch(_, cases, last) => {
                for (_, body) in cases {
                    add(body)?;
                }
                add(last)?;
            }
            Control::Typeswitch(_, cases, last) => {
                for case in cases {
                    add(&case.body)?;
                }
                add(&last.body)?;
            }
            Control::Try(body, catches) => {
                add(body)?;
                for (_, handler) in catches {
                    add(handler)?;
                }
            }
        },
        _ => return Ok(if vacuous(expr) { Vacuous } else { Simple }),
    }
    Ok(class)
}

impl Query {
    /// Evaluate an updating XQuery without changing the supplied document.
    pub fn plan_updates<'a>(
        &self,
        base: &'a Document,
        context: &DynamicContext<'a>,
    ) -> Result<PendingUpdateList<'a>> {
        let mut context = context.clone();
        let _ = context.set_focus(Item::Node(update_focus(base, &context)), 1, 1);
        let sink = Sink::new(vec![update_focus(base, &context)]);
        let sink = self.evaluate_updates(context, sink)?;
        Ok(PendingUpdateList { base, sink })
    }

    // qual:api
    /// Apply one update list to independently bound documents in memory.
    /// The caller supplies focus and variable bindings in `context`. Each
    /// document must have a distinct database UUID. Results follow input
    /// order, with `None` for untouched documents. No files are published.
    pub fn apply_document_updates<'a>(
        &self,
        documents: &[&'a Document],
        context: &DynamicContext<'a>,
    ) -> Result<Vec<Option<Document>>> {
        let sink = self.evaluate_updates(context.clone(), Sink::documents(documents)?)?;
        if !sink.puts.is_empty() {
            return Err(UpdateError::PutDestinationRequired);
        }
        Ok(construct::apply_batch(&sink, documents.len())?.documents)
    }

    // qual:api
    /// Evaluate one update snapshot and stage all fn:put outputs in memory.
    /// Constructed targets are returned separately from mutable documents.
    pub fn apply_updates_with_puts<'a>(
        &self,
        documents: &[&'a Document],
        context: &DynamicContext<'a>,
    ) -> Result<UpdateResult<'a>> {
        let mut sink = Sink::documents(documents)?;
        sink.constructed = Some(
            documents
                .iter()
                .enumerate()
                .map(|(i, d)| (d.metadata().database_uuid, i))
                .collect(),
        );
        let sink = self.evaluate_updates(context.clone(), sink)?;
        construct::apply_batch(&sink, documents.len())
    }

    // qual:api
    /// Evaluate an updating or vacuous query without supplying a database.
    /// Only constructed nodes can be targets. Return the rebuilt roots once
    /// each, in first-target order, after validating the entire update list.
    /// These roots are host results. The XQuery result sequence is empty.
    pub fn apply_constructed_updates<'a>(
        &self,
        context: &DynamicContext<'a>,
    ) -> Result<Vec<Node<'a>>> {
        let mut sink = Sink::new(vec![]);
        sink.constructed = Some(Default::default());
        let sink = self.evaluate_updates(context.clone(), sink)?;
        if !sink.puts.is_empty() {
            return Err(UpdateError::PutDestinationRequired);
        }
        Ok(construct::apply_batch(&sink, 0)?.constructed)
    }

    fn evaluate_updates<'a>(
        &self,
        mut context: DynamicContext<'a>,
        sink: Sink<'a>,
    ) -> Result<Sink<'a>> {
        if self.expression_class() == ExpressionClass::Simple {
            return Err(Error::new(
                &self.source,
                self.expr.offset,
                XUST0002,
                "expected an updating or vacuous expression",
            )
            .into());
        }
        let mut sink = sink;
        sink.revalidation = self.declarations.revalidation;
        sink.schemas = self.schemas.clone();
        let sink = Arc::new(std::sync::Mutex::new(sink));
        context.updates = Some(sink.clone());
        self.evaluate(&context)?;
        let mut list = sink.lock().unwrap_or_else(|e| e.into_inner());
        Ok(std::mem::replace(&mut *list, Sink::new(vec![])))
    }

    pub(in crate::query) fn collect_update<'a>(
        &self,
        op: &Primitive,
        ctx: &DynamicContext<'a>,
    ) -> std::result::Result<(), Error> {
        use Primitive::{Delete, Insert, Rename, Replace};
        let (target, code) = match op {
            Delete(e) => (e, XUTY0007),
            Rename(e, _) => (e, XUTY0012),
            Replace(e, ..) => (e, XUTY0008),
            Insert(_, Placement::Before | Placement::After, e) => (e, XUTY0006),
            Insert(_, _, e) => (e, XUTY0005),
        };
        let fail = |code, msg| Error::new(&self.source, target.offset, code, msg);
        let sink = ctx
            .updates
            .as_ref()
            .ok_or_else(|| fail(XUST0001, "missing update context"))?;

        let mut insert = if let Insert(source, position, _) = op {
            Some(Action::Insert(*position, self.update_content(source, ctx)?))
        } else {
            None
        };
        let items = self.eval(target, ctx, &mut vec![])?;
        if !matches!(op, Delete(_)) && items.len() != 1 {
            return Err(fail(
                if items.is_empty() { XUDY0027 } else { code },
                "expected one update target",
            ));
        }
        for item in items {
            let Item::Node(node) = item else {
                return Err(fail(code, "expected a node"));
            };
            let kind = node.kind();
            let action = match op {
                Delete(_) => Action::Delete,
                Insert(..) => insert
                    .take()
                    .ok_or_else(|| fail(code, "expected one update target"))?,
                Rename(_, name) => {
                    if !matches!(
                        kind,
                        Element(_) | Value(Attribute(_) | ProcessingInstruction(_))
                    ) {
                        return Err(fail(code, "invalid rename target"));
                    }
                    let (prefix, name) = self.constructor_name(
                        name,
                        ctx,
                        matches!(kind, Value(Attribute(_))),
                        matches!(kind, Value(ProcessingInstruction(_))),
                    )?;
                    Action::RenameComputed { prefix, name }
                }
                Replace(_, source, true) => {
                    let value = self.simple_content(source, ctx)?.unwrap_or_default();
                    match kind {
                        Value(ValueKind::Comment)
                            if value.contains("--") || value.ends_with('-') =>
                        {
                            return Err(fail(XQDY0072, "invalid comment content"));
                        }
                        Value(ProcessingInstruction(_)) if value.contains("?>") => {
                            return Err(fail(XQDY0026, "invalid instruction content"));
                        }
                        _ => (),
                    }
                    Action::ReplaceValue(value)
                }
                Replace(_, source, false) => Action::ReplaceNode(self.update_content(source, ctx)?),
            };
            let mut sink = sink.lock().unwrap_or_else(|e| e.into_inner());
            let reference = node
                .document()
                .node_ref(node.pre())
                .ok_or_else(|| fail(Unsupported, "missing target"))?;
            sink.register_target(&node, reference)
                .map_err(|code| fail(code, "update target is outside the allowed trees"))?;
            sink.push(
                PendingUpdate {
                    target: reference,
                    action,
                },
                self.copy_namespaces,
            )
            .map_err(|e| match e {
                UpdateError::Query(e) => {
                    Error::new(&self.source, target.offset, e.code, &e.message)
                }
                _ => fail(Unsupported, "invalid snapshot target"),
            })?;
        }
        Ok(())
    }

    fn update_content<'a>(
        &self,
        expr: &Expr,
        ctx: &DynamicContext<'a>,
    ) -> std::result::Result<Vec<Node<'a>>, Error> {
        let mut nodes = vec![];
        let mut text = String::new();
        let mut atomic = false;
        let flush =
            |text: &mut String, nodes: &mut Vec<Node<'a>>| -> std::result::Result<(), Error> {
                if !text.is_empty() {
                    let mut b = crate::DocumentBuilder::fragment();
                    let doc = b.text(text).and_then(|_| b.finish()).map_err(|_| {
                        Error::new(&self.source, expr.offset, XPTY0004, "invalid text content")
                    })?;
                    nodes.push(Node::generated(doc, 1));
                    text.clear();
                }
                Ok(())
            };
        for item in self.stream(expr, ctx, &mut vec![])?.expanded() {
            match item? {
                Item::Atomic(a) => {
                    if atomic {
                        text.push(' ');
                    }
                    text.push_str(&a.string_value());
                    atomic = true;
                }
                Item::Node(n) => {
                    atomic = false;
                    let mut append = |mut node: Node<'a>| -> std::result::Result<(), Error> {
                        if self.declarations.strip_types {
                            node.types = None;
                        }
                        if node.kind() == Value(ValueKind::Text) {
                            text.push_str(&node.string_value());
                        } else {
                            flush(&mut text, &mut nodes)?;
                            nodes.push(node);
                        }
                        Ok(())
                    };
                    if n.kind() == Root {
                        let table = n.document().table();
                        for p in std::iter::successors(table.first_child(n.pre()), |&p| {
                            table.next_sibling(p)
                        }) {
                            append(n.at(p))?;
                        }
                    } else {
                        append(n)?;
                    }
                }
                Item::Function(_) => {
                    return Err(Error::new(
                        &self.source,
                        expr.offset,
                        XQTY0105,
                        "function in update content",
                    ));
                }
            }
        }
        flush(&mut text, &mut nodes)?;
        Ok(nodes)
    }
}

pub(super) fn update_focus<'a>(doc: &'a Document, context: &DynamicContext<'a>) -> Node<'a> {
    if let Some((Item::Node(n), ..)) = &context.focus
        && std::ptr::eq(doc, n.document())
    {
        return n.at(0);
    }
    Node::stored(doc, 0).expect("document root")
}
