//! Read-only XQuery Update planning. A list describes effects on one immutable
//! tree. Building or merging a list never applies those effects.
use super::{parser::control::Control, *};
use crate::{Name, NodeKind, NodeRef, SnapshotMetadata, ValueKind};
use NodeKind::{Document as Root, Element, Value};
use ValueKind::{Attribute, Namespace, ProcessingInstruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionClass {
    Simple,
    Vacuous,
    Updating,
}

impl Query {
    /// Static classification, independent of the values in the dynamic context.
    pub fn expression_class(&self) -> ExpressionClass {
        if vacuous(&self.expr) {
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    Into,
    First,
    Last,
    Before,
    After,
}

/// Already evaluated operands. Insert and replacement content is a flat
/// sequence of nodes, before copying and namespace fixup.
#[derive(Debug, Clone)]
pub enum Action<'a> {
    Delete,
    Rename(Name<'a>),
    ReplaceValue(String),
    ReplaceNode(Vec<Node<'a>>),
    Insert(Placement, Vec<Node<'a>>),
}

#[derive(Debug, Clone)]
pub struct PendingUpdate<'a> {
    pub target: NodeRef,
    pub action: Action<'a>,
}

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error(transparent)]
    Query(#[from] Error),
    #[error("target is not a stored node in the selected snapshot")]
    InvalidTarget,
    #[error("pending updates belong to another snapshot")]
    SnapshotMismatch,
}

type Result<T> = std::result::Result<T, UpdateError>;

/// Typed planning interface until update syntax is available. Query operands
/// can only contain ordinary XPath/XQuery, so targets are simple by construction.
#[derive(Debug, Clone)]
pub enum UpdateExpr<'a> {
    Value(Query),
    Apply(Query, Action<'a>),
    Sequence(Vec<Self>),
}

impl<'a> UpdateExpr<'a> {
    /// Strict updating mode permits vacuous expressions alongside updates.
    pub fn expression_class(&self) -> Result<ExpressionClass> {
        use ExpressionClass::*;
        match self {
            Self::Value(q) => Ok(q.expression_class()),
            Self::Apply(..) => Ok(Updating),
            Self::Sequence(parts) => {
                let mut class = Vacuous;
                for part in parts {
                    class = match (class, part.expression_class()?) {
                        (Simple, Updating) | (Updating, Simple) => {
                            return Err(Error::new(
                                "",
                                0,
                                XUST0001,
                                "cannot mix values and updates",
                            )
                            .into());
                        }
                        (previous, Vacuous) => previous,
                        (_, next) => next,
                    };
                }
                Ok(class)
            }
        }
    }

    /// Evaluate against the document root, preserving caller bindings and resources.
    pub fn plan(
        &self,
        base: &'a Document,
        context: &DynamicContext<'a>,
    ) -> Result<PendingUpdateList<'a>> {
        if self.expression_class()? == ExpressionClass::Simple {
            return Err(Error::new(
                "",
                0,
                XUST0002,
                "expected an updating or vacuous expression",
            )
            .into());
        }
        let mut context = context.clone();
        context
            .set_focus(
                Item::Node(Node::stored(base, 0).expect("document root")),
                1,
                1,
            )
            .expect("singleton focus");
        let mut list = PendingUpdateList::new(base);
        self.collect(&context, &mut list)?;
        Ok(list)
    }

    fn collect(
        &self,
        context: &DynamicContext<'a>,
        list: &mut PendingUpdateList<'a>,
    ) -> Result<()> {
        match self {
            Self::Sequence(parts) => {
                for part in parts {
                    part.collect(context, list)?;
                }
            }
            Self::Value(q) => {
                q.evaluate(context)?;
            }
            Self::Apply(q, action) => {
                let items = q.evaluate(context)?;
                let fail =
                    |code| Error::new(&q.source, q.expr.offset, code, "invalid update target");
                if !matches!(action, Action::Delete) && items.len() != 1 {
                    return Err(fail(if items.is_empty() {
                        XUDY0027
                    } else {
                        action.target_error()
                    })
                    .into());
                }
                for item in items {
                    let Item::Node(node) = item else {
                        return Err(fail(action.target_error()).into());
                    };
                    if !std::ptr::eq(node.document(), list.base) {
                        return Err(UpdateError::InvalidTarget);
                    }
                    let target = node.reference().ok_or(UpdateError::InvalidTarget)?;
                    list.push(PendingUpdate {
                        target,
                        action: action.clone(),
                    })
                    .map_err(|e| match e {
                        UpdateError::Query(err) => {
                            Error::new(&q.source, q.expr.offset, err.code, &err.message).into()
                        }
                        other => other,
                    })?;
                }
            }
        }
        Ok(())
    }
}

impl Action<'_> {
    fn target_error(&self) -> ErrorCode {
        match self {
            Self::Delete => XUTY0007,
            Self::Rename(_) => XUTY0012,
            Self::ReplaceValue(_) | Self::ReplaceNode(_) => XUTY0008,
            Self::Insert(Placement::Before | Placement::After, _) => XUTY0006,
            Self::Insert(..) => XUTY0005,
        }
    }

    fn validate(
        &self,
        kind: NodeKind,
        parent: Option<NodeKind>,
    ) -> std::result::Result<(), ErrorCode> {
        let attribute = |node: &Node<'_>| matches!(node.kind(), Value(Attribute(_)));
        let child = |node: &Node<'_>| {
            matches!(
                node.kind(),
                Element(_) | Value(ValueKind::Text | ValueKind::Comment | ProcessingInstruction(_))
            )
        };
        match self {
            Self::Delete => (),
            Self::Rename(_)
                if matches!(
                    kind,
                    Element(_) | Value(Attribute(_) | ProcessingInstruction(_))
                ) => {}
            Self::ReplaceValue(_) if !matches!(kind, Root | Value(Namespace(_))) => (),
            Self::ReplaceNode(nodes) if !matches!(kind, Root | Value(Namespace(_))) => {
                if parent.is_none() {
                    return Err(XUDY0009);
                }
                if matches!(kind, Value(Attribute(_))) {
                    if !nodes.iter().all(attribute) {
                        return Err(XUTY0011);
                    }
                } else if !nodes.iter().all(child) {
                    return Err(XUTY0010);
                }
            }
            Self::Insert(position, nodes) => {
                let destination = match position {
                    Placement::Before | Placement::After => {
                        if matches!(kind, Root | Value(Attribute(_) | Namespace(_))) {
                            return Err(XUTY0006);
                        }
                        parent.ok_or(XUDY0029)?
                    }
                    _ if matches!(kind, Root | Element(_)) => kind,
                    _ => return Err(XUTY0005),
                };
                if destination == Root && nodes.iter().any(attribute) {
                    return Err(
                        if matches!(position, Placement::Before | Placement::After) {
                            XUDY0030
                        } else {
                            XUTY0022
                        },
                    );
                }
                for node in nodes.iter().skip_while(|n| attribute(n)) {
                    if attribute(node) {
                        return Err(XUTY0004);
                    }
                    if !child(node) {
                        return Err(XUTY0010);
                    }
                }
            }
            _ => return Err(self.target_error()),
        }
        Ok(())
    }

    fn conflict(&self) -> Option<ErrorCode> {
        match self {
            Self::Rename(_) => Some(XUDY0015),
            Self::ReplaceNode(_) => Some(XUDY0016),
            Self::ReplaceValue(_) => Some(XUDY0017),
            _ => None,
        }
    }
}

/// Ordered primitives plus a per-target index of mutually exclusive operations.
#[derive(Debug)]
pub struct PendingUpdateList<'a> {
    base: &'a Document,
    entries: Vec<PendingUpdate<'a>>,
    conflicts: std::collections::HashSet<(NodeRef, ErrorCode)>,
}
impl<'a> PendingUpdateList<'a> {
    pub fn new(base: &'a Document) -> Self {
        Self {
            base,
            entries: Vec::new(),
            conflicts: Default::default(),
        }
    }
    pub fn snapshot(&self) -> SnapshotMetadata {
        self.base.metadata()
    }
    pub fn entries(&self) -> &[PendingUpdate<'a>] {
        &self.entries
    }
    pub fn push(&mut self, update: PendingUpdate<'a>) -> Result<()> {
        let pre = self
            .base
            .resolve(update.target)
            .ok_or(UpdateError::InvalidTarget)?;
        let table = self.base.table();
        let kind = |p: usize| table.records()[p].kind();
        update
            .action
            .validate(kind(pre), table.parent(pre).map(kind))
            .map_err(|code| Error::new("", 0, code, "invalid update operand"))?;
        if let Some(code) = update.action.conflict()
            && !self.conflicts.insert((update.target, code))
        {
            return Err(conflict(code));
        }
        self.entries.push(update);
        Ok(())
    }
    /// Preflight the complete incoming list before changing either index or entries.
    pub fn merge(&mut self, other: Self) -> Result<()> {
        if !std::ptr::eq(self.base, other.base) {
            return Err(UpdateError::SnapshotMismatch);
        }
        for entry in &other.entries {
            if let Some(code) = entry.action.conflict()
                && self.conflicts.contains(&(entry.target, code))
            {
                return Err(conflict(code));
            }
        }
        self.conflicts.extend(other.conflicts);
        self.entries.extend(other.entries);
        Ok(())
    }
}
fn conflict(code: ErrorCode) -> UpdateError {
    Error::new("", 0, code, "duplicate update on the same target").into()
}
