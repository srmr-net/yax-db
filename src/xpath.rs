use crate::{Document, NodeKind, ValueKind};
use xee_xpath::{DocumentHandle, Documents, Queries, Query, context::StaticContextBuilder};
use xot::{Node, Xot};

#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    #[error(transparent)]
    Native(#[from] crate::query::Error),
    #[error("cannot construct XPath tree: {0}")]
    Tree(#[from] xot::Error),
    #[error("cannot register XPath document: {0}")]
    Document(#[from] xee_xpath::error::DocumentsError),
    #[error("XPath error: {0}")]
    XPath(#[from] xee_xpath::error::Error),
    #[error("missing name or value at preorder position {0}")]
    MissingRecord(usize),
}

/// An independent Xee snapshot. Reuse it to run multiple queries on one tree.
pub struct XPath {
    documents: Documents,
    handle: DocumentHandle,
}

fn bind(xot: &mut Xot, element: Node, prefix: &str, uri: &str) {
    let prefix = xot.add_prefix(prefix);
    let ns = xot.add_namespace(uri);
    if xot
        .namespace_for_prefix(element, prefix)
        .unwrap_or(xot.no_namespace())
        != ns
    {
        xot.set_namespace(element, prefix, ns);
    }
}

impl Document {
    /// Evaluate a single expression. For repeated queries use [Document::queries].
    pub fn query(&self, expression: &str) -> Result<Vec<String>, QueryError> {
        self.query_with_namespaces(expression, &[])
    }

    /// Build Xee's tree directly from preorder records, without XML serialization.
    pub fn xpath(&self) -> Result<XPath, QueryError> {
        let mut documents = Documents::new();
        let xot = documents.xot_mut();
        let root = xot.new_document();
        let records = self.table().records();
        // Each stack entry carries the exclusive end of its subtree.
        let mut parents = vec![(root, records.len())];
        for (pre, record) in records.iter().enumerate().skip(1) {
            while parents.last().is_some_and(|&(_, end)| end <= pre) {
                parents.pop();
            }
            let &(parent, _) = parents.last().ok_or(QueryError::MissingRecord(pre))?;
            let name = || self.name(pre).ok_or(QueryError::MissingRecord(pre));
            match record.kind() {
                NodeKind::Document => return Err(QueryError::MissingRecord(pre)),
                NodeKind::Element(_) => {
                    let n = name()?;
                    let ns = xot.add_namespace(n.uri);
                    let id = xot.add_name_ns(n.local, ns);
                    let element = xot.new_element(id);
                    xot.append(parent, element)?;
                    for (prefix, uri) in self.declarations(pre) {
                        bind(xot, element, prefix, uri);
                    }
                    bind(xot, element, n.prefix, n.uri);
                    parents.push((element, pre + record.subtree_size() as usize));
                }
                NodeKind::Value(kind) => {
                    let value = self.value(pre).ok_or(QueryError::MissingRecord(pre))?;
                    match kind {
                        ValueKind::Namespace(_) => return Err(QueryError::MissingRecord(pre)),
                        ValueKind::Text => xot.append_text(parent, value)?,
                        ValueKind::Comment => xot.append_comment(parent, value)?,
                        ValueKind::Attribute(_) => {
                            let n = name()?;
                            if !n.prefix.is_empty() {
                                bind(xot, parent, n.prefix, n.uri);
                            }
                            let ns = xot.add_namespace(n.uri);
                            let id = xot.add_name_ns(n.local, ns);
                            xot.set_attribute(parent, id, value);
                        }
                        ValueKind::ProcessingInstruction(_) => {
                            let id = xot.add_name(name()?.local);
                            xot.append_processing_instruction(parent, id, Some(value))?;
                        }
                    }
                }
            }
        }
        let handle = documents.documents().borrow_mut().add_root(None, root)?;
        Ok(XPath { documents, handle })
    }
}

impl XPath {
    /// Return one XPath string value per item, in result sequence order.
    pub fn query(&mut self, expression: &str) -> Result<Vec<String>, QueryError> {
        self.query_with_namespaces(expression, &[])
    }

    /// Bind expression prefixes to URIs. An empty prefix sets the default element namespace.
    pub fn query_with_namespaces(
        &mut self,
        expression: &str,
        namespaces: &[(&str, &str)],
    ) -> Result<Vec<String>, QueryError> {
        let mut context = StaticContextBuilder::default();
        for &(prefix, uri) in namespaces {
            if prefix.is_empty() {
                context.default_element_namespace(uri);
            } else {
                context.add_namespace(prefix, uri);
            }
        }
        let queries = Queries::new(context);
        let query = queries.many(expression, |docs, item| Ok(item.string_value(docs.xot())?))?;
        Ok(query.execute(&mut self.documents, self.handle)?)
    }
}
