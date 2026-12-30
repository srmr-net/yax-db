//! Resolve module-wide declarations before compiling sequence constructors.
use super::*;
use std::{collections::HashSet, sync::Arc};

#[derive(Default)]
pub(super) struct Declarations {
    pub(super) schemas: Arc<crate::schema::SchemaRegistry>,
    aliases: HashMap<String, (String, String)>,
    sets: HashSet<QName>,
    validation: Validation,
}

fn mode(s: &str) -> Result<Validation> {
    match s.trim() {
        "preserve" => Ok(Validation::Preserve),
        "strip" => Ok(Validation::Strip),
        "strict" => Ok(Validation::Strict),
        "lax" => Ok(Validation::Lax),
        _ => Err(error("XTSE0020", s)),
    }
}

impl<'a> Element<'a> {
    fn prefix(self, key: &str) -> Result<(String, String)> {
        let token = self.require(key)?.trim();
        let prefix = if token == "#default" { "" } else { token };
        if prefix == "xml" {
            return Ok(("xml".into(), "http://www.w3.org/XML/1998/namespace".into()));
        }
        let uri = self
            .doc
            .namespace_scope(self.pre)
            .find(|(p, _)| *p == prefix)
            .map(|(_, u)| u)
            .or_else(|| prefix.is_empty().then_some(""))
            .ok_or_else(|| error("XTSE0812", token))?;
        Ok((prefix.into(), uri.into()))
    }
    pub(super) fn declarations(
        self,
        resolve: &impl Fn(&str) -> Option<String>,
    ) -> Result<Declarations> {
        let mut env = Declarations {
            schemas: StaticContext::default().schemas,
            validation: match self.attr("default-validation").unwrap_or("strip").trim() {
                "strip" => Validation::Strip,
                "preserve" => Validation::Preserve,
                other => return Err(error("XTSE0020", other)),
            },
            ..Default::default()
        };
        let mut sources = vec![];
        for pre in self.content() {
            if self.doc.name(pre).is_none_or(|n| n.uri != XSL) {
                continue;
            }
            let e = Self { pre, ..self };
            match e.name().local {
                "attribute-set" => {
                    let name = e.require("name")?;
                    env.sets.insert(e.qname(name).map_err(|err| {
                        if name.contains(':') {
                            err
                        } else {
                            error("XTSE0020", name)
                        }
                    })?);
                }
                "namespace-alias" => {
                    e.check(&["stylesheet-prefix", "result-prefix"])?;
                    e.empty()?;
                    let (_, uri) = e.prefix("stylesheet-prefix")?;
                    let result = e.prefix("result-prefix")?;
                    if env.aliases.get(&uri).is_some_and(|old| old.1 != result.1) {
                        return Err(error("XTSE0810", uri));
                    }
                    env.aliases.insert(uri, result);
                }
                "import-schema" => {
                    e.check(&["namespace", "schema-location"])?;
                    let mut content = e.content();
                    let mut namespace = e.attr("namespace").unwrap_or("");
                    let xml = match (e.attr("schema-location"), content.next(), content.next()) {
                        (Some(loc), None, None) => {
                            resolve(loc).ok_or_else(|| error("XTSE0165", loc))?
                        }
                        (None, Some(child), None) => {
                            let schema = Self { pre: child, ..e };
                            if self.doc.name(child).is_none_or(|n| {
                                n.local != "schema" || n.uri != "http://www.w3.org/2001/XMLSchema"
                            }) {
                                return Err(error("XTSE0010", "expected xs:schema"));
                            }
                            let target = schema.attr("targetNamespace").unwrap_or("");
                            if e.attr("namespace").is_some() && namespace != target {
                                return Err(error("XTSE0215", "schema namespace mismatch"));
                            }
                            namespace = target;
                            let mut bytes = Vec::new();
                            e.doc
                                .write_subtree(child, &mut bytes)
                                .map_err(|v| error("XTSE0165", v.to_string()))?;
                            String::from_utf8(bytes)
                                .map_err(|v| error("XTSE0165", v.to_string()))?
                        }
                        (None, None, None) => {
                            return Err(unsupported("schema import without a location"));
                        }
                        _ => return Err(error("XTSE0010", "invalid schema import")),
                    };
                    let location = e
                        .attr("schema-location")
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("inline-{pre}.xsd"));
                    let location = if iri_string::types::IriAbsoluteStr::new(&location).is_ok() {
                        location
                    } else {
                        let base = iri_string::types::IriAbsoluteStr::new("xslt:/module/").unwrap();
                        let base = e
                            .option("base")
                            .map(|s| {
                                iri_string::types::IriReferenceStr::new(s)
                                    .map(|r| r.resolve_against(base).to_string())
                            })
                            .transpose()
                            .map_err(|_| error("XTSE0220", "invalid schema base"))?
                            .unwrap_or_else(|| base.to_string());
                        let base = iri_string::types::IriAbsoluteStr::new(&base)
                            .map_err(|_| error("XTSE0220", "invalid schema base"))?;
                        iri_string::types::IriReferenceStr::new(&location)
                            .map_err(|_| error("XTSE0220", "invalid schema location"))?
                            .resolve_against(base)
                            .to_string()
                    };
                    sources.push((location, Arc::from(xml), Some(namespace.to_owned())));
                }
                _ => (),
            }
        }
        if !sources.is_empty() {
            Arc::make_mut(&mut env.schemas)
                .load_xsd_sources(sources, |uri| {
                    resolve(uri.strip_prefix("xslt:/module/").unwrap_or(uri))
                })
                .map_err(|v| match v {
                    crate::schema::SchemaError::Unsupported(message) => {
                        unsupported(format!("schema component: {message}"))
                    }
                    _ => error("XTSE0220", v.to_string()),
                })?;
        }
        Ok(env)
    }
    pub(super) fn alias(self, n: Name<'_>, attribute: bool) -> Tag {
        let mut tag: Tag = n.into();
        if (!attribute || !n.uri.is_empty())
            && let Some((prefix, uri)) = self.declarations.aliases.get(n.uri)
        {
            tag.prefix = prefix.clone();
            tag.uri = uri.clone();
        }
        tag
    }
    pub(super) fn alias_namespaces(self, ns: &mut Vec<(String, String)>) {
        for binding in ns.iter_mut() {
            if let Some(to) = self.declarations.aliases.get(&binding.1) {
                *binding = to.clone();
            }
        }
        ns.retain(|(p, u)| !u.is_empty() && p != "xml");
    }
    fn result_attr(self, key: &str) -> Option<&'a str> {
        let uri = if self.name().uri == XSL { "" } else { XSL };
        self.attrs()
            .find(|(n, _)| n.uri == uri && n.local == key)
            .map(|(_, v)| v)
    }
    pub(super) fn used_sets(self) -> Result<Vec<QName>> {
        self.result_attr("use-attribute-sets")
            .unwrap_or("")
            .split_ascii_whitespace()
            .map(|s| {
                let name = self.qname(s).map_err(|_| error("XTSE0710", s))?;
                if !self.declarations.sets.contains(&name) {
                    return Err(error("XTSE0710", s));
                }
                Ok(name)
            })
            .collect()
    }
    pub(super) fn validation(self) -> Result<Validation> {
        match (self.result_attr("validation"), self.result_attr("type")) {
            (Some(_), Some(_)) => Err(error(
                "XTSE1505",
                "type and validation are mutually exclusive",
            )),
            (Some(s), None) => mode(s),
            (None, None) => Ok(self.declarations.validation),
            (None, Some(s)) => {
                let mut q = self.qname(s).map_err(|_| error("XTSE1520", s))?;
                if !s.contains(':') && !s.starts_with("Q{") {
                    q.uri = self.option("xpath-default-namespace").unwrap_or("").into();
                }
                if q.uri == "http://www.w3.org/2001/XMLSchema" && q.local == "untyped" {
                    if self.name().uri == XSL && self.name().local == "attribute" {
                        return Err(error("XTSE1530", s));
                    }
                    return Ok(Validation::Strip);
                }
                let registry = &self.declarations.schemas;
                let id = registry
                    .type_id(&q.uri, &q.local)
                    .ok_or_else(|| error("XTSE1520", s))?;
                if self.name().uri == XSL
                    && self.name().local == "attribute"
                    && registry.definition(id).is_some_and(|t| t.complex)
                {
                    return Err(error("XTSE1530", s));
                }
                Ok(Validation::Type(id))
            }
        }
    }
    pub(super) fn attribute_set(self, exe: &mut Executable) -> Result<()> {
        self.check(&["name", "use-attribute-sets", "streamable"])?;
        self.flag("streamable")?;
        if self.content().any(|i| {
            self.doc
                .name(i)
                .is_none_or(|n| n.uri != XSL || n.local != "attribute")
        }) {
            return Err(error("XTSE0010", "expected xsl:attribute"));
        }
        let name = self.qname(self.require("name")?)?;
        let uses = self.used_sets()?;
        let body = exe.bodies.len();
        exe.bodies.push(self.body(0)?);
        exe.sets
            .entry(name)
            .or_default()
            .push(AttributeSet { uses, body });
        Ok(())
    }
}
impl Executable {
    pub(super) fn check_sets(&self) -> Result<()> {
        fn visit<'a>(
            exe: &'a Executable,
            n: &'a QName,
            path: &mut HashSet<&'a QName>,
            done: &mut HashSet<&'a QName>,
        ) -> Result<()> {
            if done.contains(n) {
                return Ok(());
            }
            if !path.insert(n) {
                return Err(error("XTSE0720", "circular attribute set reference"));
            }
            if path.len() > 128 {
                return Err(unsupported("attribute set depth limit"));
            }
            for set in &exe.sets[n] {
                for dep in &set.uses {
                    visit(exe, dep, path, done)?;
                }
            }
            path.remove(n);
            done.insert(n);
            Ok(())
        }
        let mut done = HashSet::new();
        for n in self.sets.keys() {
            visit(self, n, &mut HashSet::new(), &mut done)?;
        }
        Ok(())
    }
}
