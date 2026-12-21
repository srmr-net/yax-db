//! Try specialized plans, then the shared typed engine, then Xee on the
//! entire original expression. Both native paths share a snapshot index.
use crate::query::{DynamicContext, Item, Language, StaticContext};
use crate::{
    Document, NameIndex, NameKind, NodeKind, QueryError, ValueKind, XPath, import::ncname,
};

/// Reuse the name index and, when needed, an independent Xee tree.
pub struct Queries<'a> {
    doc: &'a Document,
    context: DynamicContext<'a>,
    xee: Option<XPath>,
    cache_values: bool,
}

impl Document {
    /// Evaluate once. Specialized plans scan attribute postings on one-shot calls.
    pub fn query_with_namespaces(
        &self,
        expr: &str,
        bindings: &[(&str, &str)],
    ) -> Result<Vec<String>, QueryError> {
        let mut session = self.queries();
        session.cache_values = false;
        session.query_with_namespaces(expr, bindings)
    }

    pub fn queries(&self) -> Queries<'_> {
        Queries {
            doc: self,
            context: DynamicContext::document(self),
            xee: None,
            cache_values: true,
        }
    }
}

impl Queries<'_> {
    pub fn query(&mut self, expr: &str) -> Result<Vec<String>, QueryError> {
        self.query_with_namespaces(expr, &[])
    }

    pub fn query_with_namespaces(
        &mut self,
        expr: &str,
        bindings: &[(&str, &str)],
    ) -> Result<Vec<String>, QueryError> {
        if let Some(plan) = Plan::parse(expr, bindings) {
            let index = self.context.index_for(self.doc).unwrap();
            return Ok(plan.execute(self.doc, index, self.cache_values));
        }
        let mut context = StaticContext::default();
        for &(prefix, uri) in bindings {
            context.namespace(prefix, uri);
        }
        let native_error = match context
            .compile(Language::XPath, expr)
            .and_then(|q| q.evaluate(&self.context))
        {
            Ok(items) => return Ok(items.iter().map(Item::string_value).collect()),
            Err(e) => e,
        };
        if self.xee.is_none() {
            self.xee = Some(self.doc.xpath()?);
        }
        self.xee
            .as_mut()
            .unwrap()
            .query_with_namespaces(expr, bindings)
            .map_err(|fallback| {
                if native_error.code == crate::query::ErrorCode::Unsupported {
                    fallback
                } else {
                    QueryError::Native(native_error)
                }
            })
    }
}

struct Test<'a> {
    uri: &'a str,
    local: &'a str,
}

impl<'a> Test<'a> {
    fn parse(s: &'a str, attribute: bool, bindings: &[(&'a str, &'a str)]) -> Option<Self> {
        let (prefix, local) = match s.split_once(':') {
            Some((prefix, local)) if ncname(prefix) => (prefix, local),
            Some(_) => return None,
            None => ("", s),
        };
        if !ncname(local) {
            return None;
        }
        let uri = if prefix.is_empty() && attribute {
            ""
        } else if prefix == "xml" {
            "http://www.w3.org/XML/1998/namespace"
        } else if let Some((_, uri)) = bindings.iter().rev().find(|(p, _)| *p == prefix) {
            *uri
        } else if prefix.is_empty() {
            ""
        } else {
            return None;
        };
        Some(Self { uri, local })
    }
}

struct Step<'a> {
    descendant: bool,
    kind: NameKind,
    name: Test<'a>,
    predicate: Option<(Test<'a>, &'a str)>,
}

struct Plan<'a> {
    steps: Vec<Step<'a>>,
    text: bool,
    count: bool,
}

impl<'a> Plan<'a> {
    fn parse(expr: &'a str, bindings: &[(&'a str, &'a str)]) -> Option<Self> {
        let expr = expr.trim_matches([' ', '\t', '\n', '\r']);
        let count = expr.starts_with("count(");
        let mut path = if count {
            expr.strip_prefix("count(")?.strip_suffix(')')?
        } else {
            expr
        };
        let text = path.ends_with("/text()");
        if text {
            path = path.strip_suffix("/text()")?;
        }
        let mut steps = Vec::new();
        while !path.is_empty() {
            path = path.strip_prefix('/')?;
            let descendant = path.starts_with('/');
            if descendant {
                path = &path[1..];
            }
            let (part, tail) = path.split_at(path.find('/').unwrap_or(path.len()));
            path = tail;
            let attribute = part.starts_with('@');
            if attribute && (!path.is_empty() || text) {
                return None;
            }
            let (name, predicate) = if let Some((name, filter)) = part.split_once("[@") {
                if attribute {
                    return None;
                }
                let (key, literal) = filter.strip_suffix(']')?.split_once('=')?;
                let quote = literal.chars().next()?;
                if !matches!(quote, '\'' | '"') {
                    return None;
                }
                let value = literal.strip_prefix(quote)?.strip_suffix(quote)?;
                if value.contains(quote) {
                    return None;
                }
                (name, Some((Test::parse(key, true, bindings)?, value)))
            } else {
                (part, None)
            };
            steps.push(Step {
                descendant,
                kind: if attribute {
                    NameKind::Attribute
                } else {
                    NameKind::Element
                },
                name: Test::parse(name.strip_prefix('@').unwrap_or(name), attribute, bindings)?,
                predicate,
            });
        }
        if steps.is_empty() {
            return None;
        }
        Some(Self { steps, text, count })
    }

    fn execute(&self, doc: &Document, index: &NameIndex<'_>, cache_values: bool) -> Vec<String> {
        let t = doc.table();
        let records = t.records();
        let mut matches = vec![0];
        for step in &self.steps {
            let mut next = Vec::new();
            let Some(id) = doc.names().lookup(step.name.uri, step.name.local) else {
                matches.clear();
                break;
            };
            // After a selective predicate, reading the owners' contiguous
            // attributes avoids scanning every occurrence of the output name.
            if step.kind == NameKind::Attribute && !step.descendant {
                let target = NodeKind::Value(ValueKind::Attribute(id));
                for owner in matches {
                    next.extend(
                        t.attributes(owner)
                            .unwrap()
                            .filter(|&p| records[p].kind() == target),
                    );
                }
                matches = next;
                continue;
            }
            // Merge sorted hits with subtree intervals. Nested contexts can
            // overlap, so keep the furthest end and visit each hit only once.
            let mut contexts = matches.iter().copied().peekable();
            let mut end = 0;
            let accept = |pre: usize| {
                if step.descendant {
                    while let Some(start) = contexts.next_if(|&start| start < pre) {
                        end = end.max(start + records[start].subtree_size() as usize);
                    }
                    if pre >= end {
                        return;
                    }
                } else {
                    let parent = pre - records[pre].parent_distance() as usize;
                    if matches.binary_search(&parent).is_err() {
                        return;
                    }
                }
                if next.last() != Some(&pre) {
                    next.push(pre);
                }
            };
            if let Some((attr, value)) = &step.predicate {
                // Attribute postings are ordered by owner PRE, including for
                // nested elements. Check both the owner name and path context.
                let owner = |p: usize| {
                    let parent = p - records[p].parent_distance() as usize;
                    (records[parent].kind() == NodeKind::Element(id)).then_some(parent)
                };
                if cache_values {
                    index
                        .lookup_attribute_value(attr.uri, attr.local, value)
                        .filter_map(owner)
                        .for_each(accept);
                } else {
                    index
                        .lookup(NameKind::Attribute, attr.uri, attr.local)
                        .filter(|&p| doc.value(p) == Some(*value))
                        .filter_map(owner)
                        .for_each(accept);
                }
            } else {
                index
                    .lookup(step.kind, step.name.uri, step.name.local)
                    .for_each(accept);
            }
            matches = next;
            if matches.is_empty() {
                break;
            }
        }
        if self.text {
            // Xee merges adjacent text siblings, including separate calls
            // to DocumentBuilder::text. Keep their ranges until after sorting.
            let mut runs = Vec::new();
            for pre in matches {
                let mut child = t.first_child(pre);
                while let Some(p) = child {
                    child = t.next_sibling(p);
                    if records[p].kind() != NodeKind::Value(ValueKind::Text) {
                        continue;
                    }
                    let mut end = p + 1;
                    while let Some(next) = child
                        && records[next].kind() == NodeKind::Value(ValueKind::Text)
                    {
                        end = next + 1;
                        child = t.next_sibling(next);
                    }
                    runs.push(p..end);
                }
            }
            if self.count {
                return vec![runs.len().to_string()];
            }
            // Nested matched elements can interleave direct text children.
            runs.sort_unstable_by_key(|run| run.start);
            return runs
                .into_iter()
                .map(|run| run.filter_map(|p| doc.value(p)).collect())
                .collect();
        }
        if self.count {
            return vec![matches.len().to_string()];
        }
        matches
            .into_iter()
            .map(|pre| {
                if let Some(value) = doc.value(pre) {
                    return value.to_owned();
                }
                let end = pre + records[pre].subtree_size() as usize;
                (pre + 1..end)
                    .filter(|&i| records[i].kind() == NodeKind::Value(ValueKind::Text))
                    .filter_map(|i| doc.value(i))
                    .collect()
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_path_matches_xee_without_building_a_tree() {
        let doc=Document::from_xml(r#"<r id="0"><a id="1">before<a id="2">inner</a>after<b><a id="3">long external text</a></b></a><a id="4"/><!--ignored--></r>"#).unwrap();
        let mut queries = doc.queries();
        let mut xee = doc.xpath().unwrap();
        for expr in [
            "/r",
            "//a",
            "/r/a",
            "//a/a",
            "//a//a",
            "/r//a/@id",
            "//@id",
            "//a//@id",
            "//a/text()",
            "count(//a/text())",
            "//a[@id='2']/text()",
            r#"/r/a[@id="1"]//a/@id"#,
            "count(/r/a)",
            "count(//missing)",
            "//a[@absent='x']",
            "//id",
            "//a/@missing",
        ] {
            assert_eq!(
                queries.query(expr).unwrap(),
                xee.query(expr).unwrap(),
                "{expr}"
            );
            assert!(queries.xee.is_none(), "{expr}");
        }
    }

    #[test]
    fn namespace_bindings_are_scoped_to_each_query() {
        let doc =
            Document::from_xml(r#"<r xmlns="u" xmlns:p="v"><p:a p:id="7" id="8"/><a id="9"/></r>"#)
                .unwrap();
        let mut queries = doc.queries();
        let mut xee = doc.xpath().unwrap();
        for uri in ["v", "u"] {
            let bindings = [("", "u"), ("q", uri)];
            for expr in [
                "/r/q:a/@id",
                "//q:a/@q:id",
                "//q:a[@q:id='7']/@id",
                "count(//a)",
            ] {
                assert_eq!(
                    queries.query_with_namespaces(expr, &bindings).unwrap(),
                    xee.query_with_namespaces(expr, &bindings).unwrap(),
                    "{expr}"
                );
                assert!(queries.xee.is_none());
            }
        }
    }

    #[test]
    fn unsupported_queries_and_errors_go_to_xee() {
        let doc = Document::from_xml("<r><a>first</a><a>second</a></r>").unwrap();
        let mut queries = doc.queries();
        assert_eq!(queries.query("/r/a[2]").unwrap(), ["second"]);
        assert!(queries.xee.is_none());
        assert_eq!(
            queries.query("//a[2]/preceding-sibling::a[1]").unwrap(),
            ["first"]
        );
        assert_eq!(queries.query("1 + count(//a)").unwrap(), ["3"]);
        assert!(queries.xee.is_none());
        assert_eq!(queries.query("upper-case('hi')").unwrap(), ["HI"]);
        assert!(queries.xee.is_none());
        assert_eq!(queries.query("matches('hi', 'h')").unwrap(), ["true"]);
        assert!(queries.xee.is_none());
        assert_eq!(queries.query("translate('hi', 'h', 'H')").unwrap(), ["Hi"]);
        assert!(queries.xee.is_none());
        assert_eq!(
            queries.query("for $x in 1 to 2 return $x").unwrap(),
            ["1", "2"]
        );
        assert!(queries.xee.is_none());
        assert_eq!(
            queries.query("/r/a/(string(.))").unwrap(),
            ["first", "second"]
        );
        assert!(queries.xee.is_some());
        assert_eq!(queries.query("string(//a[1])").unwrap(), ["first"]);
        assert!(queries.query("//*[").is_err());
        assert_eq!(queries.query("//a/text()").unwrap(), ["first", "second"]);
    }
}
