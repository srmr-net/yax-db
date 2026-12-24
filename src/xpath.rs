use crate::Document;

#[derive(Debug, thiserror::Error)]
pub enum QueryError {
    #[error(transparent)]
    Native(#[from] crate::query::Error),
    #[error("missing name or value at preorder position {0}")]
    MissingRecord(usize),
}

/// An independent native snapshot that can outlive the source document.
pub struct XPath {
    document: Document,
}

impl Document {
    /// Copy this snapshot for independent XPath evaluation.
    /// Prefer [Document::queries] to borrow the document and reuse its indexes.
    pub fn xpath(&self) -> Result<XPath, QueryError> {
        Ok(XPath {
            document: self.detached_snapshot(),
        })
    }
}

impl XPath {
    /// Return one string value per item in sequence order.
    pub fn query(&mut self, expression: &str) -> Result<Vec<String>, QueryError> {
        self.document.query(expression)
    }

    /// An empty prefix sets the default element namespace for this call.
    pub fn query_with_namespaces(
        &mut self,
        expression: &str,
        namespaces: &[(&str, &str)],
    ) -> Result<Vec<String>, QueryError> {
        self.document.query_with_namespaces(expression, namespaces)
    }
}
