//! Collect the schema graph before linking any component references.
use super::{
    SchemaError::{self, Invalid, Unsupported},
    SchemaRegistry, XSD,
    compile::{self, Source},
};
use iri_string::types::{IriAbsoluteStr, IriReferenceStr};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    sync::Arc,
};

fn absolute(base: &str, reference: &str) -> Result<String, SchemaError> {
    let reference = reference.trim();
    if IriAbsoluteStr::new(reference).is_ok() {
        return Ok(reference.into());
    }
    let base = IriAbsoluteStr::new(base)
        .map_err(|_| Unsupported(format!("schema location without base URI: {reference}")))?;
    let r = IriReferenceStr::new(reference)
        .map_err(|_| Invalid(format!("invalid schema location {reference}")))?;
    if r.fragment().is_some() {
        return Err(Invalid("fragment in schema location".into()));
    }
    Ok(r.resolve_against(base).to_string())
}

impl SchemaRegistry {
    // qual:api
    /// Load an XSD at an absolute URI. Only the supplied resolver can read dependencies.
    pub fn load_xsd_with_resolver(
        &mut self,
        location: &str,
        xml: &str,
        resolve: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), SchemaError> {
        self.load_xsd_sources(vec![(location.into(), xml.into(), None)], resolve)
    }

    /// Link a set of (absolute URI, schema text, optional expected namespace)
    /// roots atomically. Relative locations use the referring document's base URI.
    pub fn load_xsd_sources(
        &mut self,
        roots: Vec<(String, Arc<str>, Option<String>)>,
        resolve: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), SchemaError> {
        if roots
            .iter()
            .any(|(uri, _, _)| IriAbsoluteStr::new(uri).is_err())
        {
            return Err(Invalid("expected absolute schema URI".into()));
        }
        self.load_sources(roots, &[], resolve)
    }

    pub(crate) fn load_sources(
        &mut self,
        roots: Vec<(String, Arc<str>, Option<String>)>,
        registered: &[(String, String)],
        mut resolve: impl FnMut(&str) -> Option<String>,
    ) -> Result<(), SchemaError> {
        let mut staged = self.clone();
        let mut queue = VecDeque::new();
        let mut cache = HashMap::new();
        for (uri, xml, expected) in roots {
            if let Some(old) = cache.insert(uri.clone(), xml.clone())
                && old != xml
            {
                return Err(Invalid(format!("conflicting sources for {uri}")));
            }
            queue.push_back((uri, expected, false));
        }
        let mut seen = HashSet::new();
        let mut required = HashSet::new();
        let mut sources = vec![];
        let mut locations = HashMap::new();
        let mut edges = HashMap::new();
        const MAX_SCHEMA_DEPENDENCIES: usize = 4096;
        const XML: &str = "http://www.w3.org/XML/1998/namespace";
        while let Some((uri, expected, include)) = queue.pop_front() {
            if !seen.insert((uri.clone(), expected.clone(), include)) {
                continue;
            }
            if seen.len() > MAX_SCHEMA_DEPENDENCIES {
                return Err(Unsupported("schema dependency limit".into()));
            }
            let xml = if let Some(xml) = cache.get(&uri) {
                xml.clone()
            } else {
                let Some(text) = resolve(&uri) else {
                    if !include
                        && expected
                            .as_ref()
                            .is_some_and(|ns| ns == XML || self.targets.contains(ns))
                    {
                        continue;
                    }
                    return Err(Unsupported(format!("unresolved schema location {uri}")));
                };
                let text: Arc<str> = text.into();
                cache.insert(uri.clone(), text.clone());
                text
            };
            let source = Source::parse(&xml, expected.as_deref().filter(|_| include))?;
            if let Some(ns) = expected
                && ns != source.target
            {
                return Err(Invalid(format!(
                    "namespace mismatch at {uri}: expected {ns:?}, found {:?}",
                    source.target
                )));
            }
            if !uri.is_empty()
                && let Some(old) = staged
                    .locations
                    .insert((uri.clone(), source.target.clone()), source.digest.clone())
            {
                if old != source.digest {
                    return Err(Invalid(format!("schema changed at {uri}")));
                }
                continue;
            }
            let root = source.root()?;
            let base = root
                .xml_base()
                .map(|s| absolute(&uri, s))
                .transpose()?
                .unwrap_or_else(|| uri.clone());
            let mut declarations = false;
            for e in root.children() {
                let include = match e.kind()? {
                    "include" | "redefine" => true,
                    "import" => false,
                    _ => {
                        declarations = true;
                        continue;
                    }
                };
                if declarations || (e.kind()? != "redefine" && e.children().next().is_some()) {
                    return Err(Invalid("misplaced or malformed schema directive".into()));
                }
                let ns = if include {
                    e.required("schemaLocation")?;
                    if e.attr("namespace").is_some() {
                        return Err(Invalid("namespace on include or redefine".into()));
                    }
                    &source.target[..]
                } else {
                    let ns = e.attr("namespace").unwrap_or("");
                    if ns == source.target || e.attr("namespace") == Some("") {
                        return Err(Invalid("invalid import namespace".into()));
                    }
                    // A supplied xml.xsd can define xml:lang and xml:space.
                    // The standard namespace also works without an external schema.
                    if ns == XSD || (ns == XML && (uri.is_empty() || e.attr("schemaLocation").is_none())) {
                        continue;
                    }
                    ns
                };
                if let Some(hint) = e.attr("schemaLocation") {
                    let local = e.xml_base().map(|s| absolute(&base, s)).transpose()?;
                    let location = absolute(local.as_deref().unwrap_or(&base), hint)?;
                    if include {
                        edges.insert(e.key(), (location.clone(), ns.to_owned()));
                    }
                    queue.push_back((location, Some(ns.into()), include));
                } else if !self.targets.contains(ns) {
                    required.insert(ns.to_owned());
                    for (location, target) in registered {
                        if target == ns {
                            queue.push_back((location.clone(), Some(ns.into()), false))
                        }
                    }
                }
            }
            locations.insert((uri, source.target.clone()), sources.len());
            sources.push(Arc::new(source));
        }
        for ns in required {
            if !sources.iter().any(|s| s.target == ns) {
                return Err(Unsupported(format!("unresolved schema namespace {ns}")));
            }
        }
        let dependencies = edges
            .into_iter()
            .filter_map(|(key, loc)| locations.get(&loc).map(|&index| (key, index)))
            .collect();
        compile::compile(&sources, &dependencies, &mut staged)?;
        *self = staged;
        Ok(())
    }
}
