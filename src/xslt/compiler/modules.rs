//! Includes splice declarations into the same precedence level. Imports form
//! a postorder tree, so every subtree occupies a contiguous interval.
use super::*;
use iri_string::types::{IriAbsoluteStr, IriReferenceStr};

pub(super) struct Module {
    pub(super) filter: preprocess::Filter,
    locations: HashMap<usize, std::sync::Arc<Location>>,
    doc: Document,
    root: usize,
    uri: String,
}
impl Module {
    pub(super) fn element<'a>(&'a self, pre: usize, declarations: &'a Declarations) -> Element<'a> {
        Element {
            filter: &self.filter,
            locations: &self.locations,
            doc: &self.doc,
            pre,
            declarations,
            uri: &self.uri,
        }
    }
    pub(super) fn root<'a>(&'a self, declarations: &'a Declarations) -> Element<'a> {
        self.element(self.root, declarations)
    }
}

#[derive(Default)]
pub(super) struct Level {
    pub(super) precedence: Vec<usize>,
    pub first: usize,
    pub entries: Vec<(usize, usize)>,
}
#[derive(Default)]
pub(super) struct Modules {
    principal: String,
    pub files: Vec<Module>,
    pub levels: Vec<Level>,
}
const BASE: &str = "xslt:/module/";
pub(in crate::xslt) fn resource(uri: &str) -> &str {
    uri.strip_prefix(BASE).unwrap_or(uri)
}
fn join(base: &str, href: &str) -> Result<String> {
    let base = IriAbsoluteStr::new(base).map_err(|_| error("XTSE0165", base))?;
    Ok(IriReferenceStr::new(href)
        .map_err(|_| error("XTSE0165", href))?
        .resolve_against(base)
        .to_string())
}
impl Element<'_> {
    pub(super) fn location(self, href: &str) -> Result<String> {
        self.resolve_from(self.uri, href)
    }
    pub(super) fn resolve_from(self, base: &str, href: &str) -> Result<String> {
        let mut base = base.to_owned();
        let mut path = vec![];
        let mut current = Some(self.pre);
        while let Some(pre) = current {
            let e = Self { pre, ..self };
            if let Some((_, s)) = e
                .attrs()
                .find(|(a, _)| a.uri == "http://www.w3.org/XML/1998/namespace" && a.local == "base")
            {
                path.push(s);
            }
            current = self.doc.table().parent(pre).filter(|p| *p != 0);
        }
        for s in path.into_iter().rev() {
            base = join(&base, s)?;
        }
        join(&base, href)
    }
}

impl Modules {
    pub(super) fn load(
        xml: &str,
        name: &str,
        resolve: &impl Fn(&str) -> Option<String>,
        env: &Declarations,
        parameters: &HashMap<QName, Vec<Atomic>>,
    ) -> Result<Self> {
        let mut graph = Self::default();
        graph.principal = join(BASE, name).unwrap_or_else(|_| BASE.into());
        let mut level = Level::default();
        graph.expand(
            xml,
            BASE.to_owned(),
            resolve,
            env,
            parameters,
            &mut vec![],
            &mut level,
        )?;
        if !name.is_empty() {
            let module: std::sync::Arc<str> = name.into();
            for loc in graph.files[0].locations.values_mut() {
                std::sync::Arc::make_mut(loc).module = module.clone();
            }
        }
        graph.levels.push(level);
        Ok(graph)
    }
    fn expand(
        &mut self,
        xml: &str,
        uri: String,
        resolve: &impl Fn(&str) -> Option<String>,
        env: &Declarations,
        parameters: &HashMap<QName, Vec<Atomic>>,
        path: &mut Vec<String>,
        level: &mut Level,
    ) -> Result<()> {
        if path.len() >= 128 || self.files.len() >= 2048 {
            return Err(unsupported("stylesheet module limit"));
        }
        path.push(uri.clone());
        let (document_uri, fragment) = uri
            .split_once('#')
            .map_or((uri.as_str(), None), |(u, id)| (u, Some(id)));
        let doc = Document::from_xml(xml).map_err(|e| {
            if matches!(e, crate::ImportError::Invalid("DTDs are disabled")) {
                return unsupported("stylesheet DTD");
            }
            error(
                if path.len() == 1 {
                    "XTSE0010"
                } else {
                    "XTSE0165"
                },
                e.to_string(),
            )
        })?;
        let pre = if let Some(id) = fragment {
            doc.table()
                .descendants(0)
                .into_iter()
                .flatten()
                .find(|&p| {
                    matches!(doc.table().records()[p].kind(), NodeKind::Element(_))
                        && doc.table().attributes(p).unwrap().any(|a| {
                            doc.name(a).is_some_and(|n| {
                                n.local == "id" && n.uri == "http://www.w3.org/XML/1998/namespace"
                            }) && doc.value(a) == Some(id)
                        })
                })
                .ok_or_else(|| error("XTSE0165", "unknown stylesheet fragment"))?
        } else {
            children(&doc, 0)
                .find(|&i| matches!(doc.table().records()[i].kind(), NodeKind::Element(_)))
                .ok_or_else(|| error("XTSE0150", "missing stylesheet"))?
        };
        let mut module = Module {
            filter: preprocess::Filter {
                base: if path.len() == 1 {
                    self.principal.clone()
                } else {
                    document_uri.into()
                },
                ..Default::default()
            },
            locations: locations(xml, &doc, resource(document_uri))?,
            doc,
            uri: document_uri.into(),
            root: pre,
        };
        let included = module.include_element(pre, env, true)?;
        let root = module.root(env);
        if root.name().uri != XSL
            && root
                .attrs()
                .any(|(n, _)| n.uri == XSL && n.local == "version")
        {
            return Err(unsupported("simplified stylesheet"));
        }
        if root.name().uri != XSL
            || !matches!(root.name().local, "stylesheet" | "transform" | "package")
        {
            return Err(error(
                "XTSE0150",
                "expected xsl:stylesheet or xsl:transform",
            ));
        }
        root.require("version")?;
        if root.name().local == "package" {
            root.check(&[
                "name",
                "package-version",
                "declared-modes",
                "default-validation",
                "extension-element-prefixes",
                "id",
                "input-type-annotations",
            ])?;
            if root.attrs().any(|(n, _)| n.uri == XSL) {
                return Err(error("XTSE0090", "XSLT attribute on package"));
            }
            root.flag("declared-modes")?;
            packages::version(root.attr("package-version").unwrap_or("1"))?;
        } else {
            if root.attr("package-version").is_some() || root.attr("declared-modes").is_some() {
                return Err(error("XTSE0090", "package attribute on stylesheet"));
            }
            root.check(&["default-validation", "extension-element-prefixes", "id"])?;
        }
        let mut extensions = std::collections::HashSet::new();
        if let Some(prefixes) = root.attr("extension-element-prefixes") {
            for token in prefixes.split_ascii_whitespace() {
                let prefix = if token == "#default" { "" } else { token };
                let uri = root
                    .doc
                    .namespace_scope(pre)
                    .find(|(p, _)| *p == prefix)
                    .map(|(_, u)| u)
                    .ok_or_else(|| error("XTSE1430", prefix))?;
                extensions.insert(uri.to_owned());
            }
        }
        module.filter.extensions = extensions;
        let root = module.root(env);
        if !matches!(
            root.attr("default-validation").unwrap_or("strip").trim(),
            "strip" | "preserve"
        ) {
            return Err(error("XTSE0020", "default-validation"));
        }
        let index = self.files.len();
        let entries = if included {
            root.content().collect::<Vec<_>>()
        } else {
            vec![]
        };
        self.files.push(module);
        for pre in entries {
            if self.files[index].doc.name(pre).is_none() {
                return Err(error("XTSE0120", "text at stylesheet top level"));
            }
            if !self.files[index].preprocess(pre, env, parameters, &level.precedence)? {
                continue;
            }
            let e = self.files[index].element(pre, env);
            if e.name().uri.is_empty() {
                return Err(error("XTSE0130", "top-level element in no namespace"));
            }
            if e.doc.name(pre).is_none_or(|n| n.uri != XSL) {
                return Err(error("XTSE0010", "invalid top-level content"));
            }
            let kind = e.name().local;
            if !matches!(kind, "include" | "import") {
                level.entries.push((index, pre));
                continue;
            }
            e.check(&["href"])?;
            if e.content().next().is_some() {
                return Err(error("XTSE0010", "module reference must be empty"));
            }
            let import = kind == "import";
            let location = e.location(e.require("href")?.trim())?;
            if path.contains(&location) {
                return Err(error(
                    if import { "XTSE0210" } else { "XTSE0180" },
                    resource(&location),
                ));
            }
            let source = resolve(resource(location.split('#').next().unwrap()))
                .ok_or_else(|| error("XTSE0165", resource(&location)))?;
            if import {
                let mut precedence = level.precedence.clone();
                precedence.push(self.files.len());
                let mut child = Level {
                    precedence,
                    first: self.levels.len(),
                    ..Default::default()
                };
                self.expand(
                    &source, location, resolve, env, parameters, path, &mut child,
                )?;
                self.levels.push(child);
            } else {
                self.expand(&source, location, resolve, env, parameters, path, level)?;
            }
        }
        path.pop();
        Ok(())
    }
}

// Match XML start events to element records in document order. The source
// cursor moves only forward, even for multi-line tags and multibyte text.
fn locations(
    xml: &str,
    doc: &Document,
    uri: &str,
) -> Result<HashMap<usize, std::sync::Arc<Location>>> {
    use quick_xml::{Reader, events::Event};
    let module: std::sync::Arc<str> = uri.into();
    let mut reader = Reader::from_str(xml);
    let mut result = HashMap::new();
    let mut elements = doc
        .table()
        .records()
        .iter()
        .enumerate()
        .filter(|(_, r)| matches!(r.kind(), NodeKind::Element(_)));
    let (mut offset, mut line, mut column) = (0, 1, 1);
    loop {
        let start = reader.buffer_position() as usize;
        match reader
            .read_event()
            .map_err(|e| error("XTSE0010", e.to_string()))?
        {
            Event::Start(_) | Event::Empty(_) => {
                for c in xml[offset..start].chars() {
                    if c == '\n' {
                        line += 1;
                        column = 1;
                    } else {
                        column += 1;
                    }
                }
                offset = start;
                let (pre, _) = elements
                    .next()
                    .ok_or_else(|| error("XTSE0010", "invalid stylesheet element position"))?;
                result.insert(
                    pre,
                    std::sync::Arc::new(Location {
                        module: module.clone(),
                        line,
                        column,
                    }),
                );
            }
            Event::Eof => break,
            _ => (),
        }
    }
    Ok(result)
}
