use super::Document;
use xee_xpath::{DocumentHandle, Documents, Queries, Query, context::StaticContextBuilder};

pub struct Reference {
    documents: Documents,
    handle: DocumentHandle,
}

impl Reference {
    pub fn new(doc: &Document) -> Self {
        let mut xml = Vec::new();
        doc.write_xml(&mut xml).unwrap();
        let mut documents = Documents::new();
        let handle = documents
            .add_string_without_uri(std::str::from_utf8(&xml).unwrap())
            .unwrap();
        Self { documents, handle }
    }

    #[allow(dead_code)]
    pub fn query(&mut self, expression: &str) -> Result<Vec<String>, xee_xpath::error::Error> {
        self.query_with_namespaces(expression, &[])
    }

    /// Bind expression prefixes to URIs. An empty prefix sets the default element namespace.
    pub fn query_with_namespaces(
        &mut self,
        expression: &str,
        namespaces: &[(&str, &str)],
    ) -> Result<Vec<String>, xee_xpath::error::Error> {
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
        query.execute(&mut self.documents, self.handle)
    }
}
