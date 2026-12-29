//! XQuery Update planning, private candidate construction and explicit atomic publication.
use super::{Arc, CopyNamespaces, Document, DynamicContext, Error, ErrorCode, Expr, Kind, Query, construct, default_schemas, functions, parser, parser::control::Control};
use super::ErrorCode::{XUDY0009, XUDY0015, XUDY0016, XUDY0017, XUDY0027, XUDY0029, XUDY0030, XUST0001, XUST0002, XUTY0004, XUTY0005, XUTY0006, XUTY0007, XUTY0008, XUTY0010, XUTY0011, XUTY0012, XUTY0022};
use crate::query::{Item, Node, QName, Sequence};
use crate::{Name, NodeKind, NodeRef, SnapshotMetadata, ValueKind};
use NodeKind::{Document as Root, Element, Value};
use ValueKind::{Attribute, Namespace, ProcessingInstruction};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExpressionClass {
    Simple,
    Vacuous,
    Updating,
}

mod eval;
mod sink;
pub(super) use eval::{Primitive, classify};
use eval::update_focus;
pub(super) use sink::{Revalidation, Sink, put};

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
    RenameComputed { prefix: String, name: QName },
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
    Storage(#[from] crate::EditError),
    #[error(transparent)]
    Query(#[from] Error),
    #[error("target is not a stored node in the selected snapshot")]
    InvalidTarget,
    #[error(
        "fn:put requires an explicit output destination. Use apply_updates_with_puts or apply_with_puts"
    )]
    PutDestinationRequired,
    #[error("pending updates belong to another snapshot")]
    SnapshotMismatch,
    #[error("incompatible revalidation modes or schema contexts")]
    RevalidationMismatch,
}

type Result<T> = std::result::Result<T, UpdateError>;

// qual:api
/// Programmatic planning interface for precomputed actions.
#[derive(Debug, Clone)]
pub enum UpdateExpr<'a> {
    Value(Query),
    Apply(Query, Action<'a>),
    Sequence(Vec<Self>),
}

impl<'a> UpdateExpr<'a> {
    /// Strict updating mode permits vacuous expressions alongside updates.
    pub fn expression_class(&self) -> Result<ExpressionClass> {
        use ExpressionClass::{Simple, Updating, Vacuous};
        match self {
            Self::Value(q) => Ok(q.expression_class()),
            Self::Apply(q, _) if q.expression_class() == Updating => {
                Err(Error::new(&q.source, q.expr.offset, XUST0001, "updating selector").into())
            }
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
        let _ = context.set_focus(Item::Node(update_focus(base, &context)), 1, 1);
        let mut list = PendingUpdateList::new(base);
        list.sink.roots[0] = update_focus(base, &context);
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
                if q.declarations.updating {
                    list.merge(q.plan_updates(list.base, context)?)?;
                } else {
                    q.evaluate(context)?;
                }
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
    pub(super) fn target_error(&self) -> ErrorCode {
        match self {
            Self::Delete => XUTY0007,
            Self::Rename(_) | Self::RenameComputed { .. } => XUTY0012,
            Self::ReplaceValue(_) | Self::ReplaceNode(_) => XUTY0008,
            Self::Insert(Placement::Before | Placement::After, _) => XUTY0006,
            Self::Insert(..) => XUTY0005,
        }
    }

    pub(super) fn validate(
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
            Self::Rename(_) | Self::RenameComputed { .. }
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

    pub(super) fn conflict(&self) -> Option<ErrorCode> {
        match self {
            Self::Rename(_) | Self::RenameComputed { .. } => Some(XUDY0015),
            Self::ReplaceNode(_) => Some(XUDY0016),
            Self::ReplaceValue(_) => Some(XUDY0017),
            _ => None,
        }
    }
}

/// Ordered primitives plus a per-target index of mutually exclusive operations.
#[derive(Debug)]
pub struct PendingUpdateList<'a> {
    pub(super) base: &'a Document,
    pub(super) sink: Sink<'a>,
}

// qual:api
/// A serialized write request. The host decides which URIs to publish.
#[derive(Debug)]
pub struct PutOutput {
    pub uri: String,
    pub bytes: Vec<u8>,
}

/// In-memory results of a validated update batch, before any external I/O.
pub struct UpdateResult<'a> {
    pub documents: Vec<Option<Document>>,
    pub constructed: Vec<Node<'a>>,
    pub puts: Vec<PutOutput>,
}
