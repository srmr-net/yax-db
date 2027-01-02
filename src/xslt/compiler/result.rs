//! Resolve module-wide declarations before compiling sequence constructors.
use super::*;
use std::{collections::HashSet, sync::Arc};

#[derive(Default)]
pub(super) struct Declarations {
    pub(super) bindings: std::cell::RefCell<HashMap<QName, preprocess::StaticBinding>>,
    pub(super) statics: std::cell::RefCell<DynamicContext<'static>>,
    pub(super) schemas: Arc<crate::schema::SchemaRegistry>,
    pub(super) accumulators: AccumulatorNames,
    pub(super) decimals: Arc<crate::query::DecimalFormats>,
    pub(super) functions: Arc<HashSet<(QName, usize)>>,
    aliases: HashMap<String, (String, String)>,
    sets: HashSet<QName>,
    pub(super) formats: HashSet<QName>,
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
        graph: &'a modules::Modules,
        empty: &'a Declarations,
        resolve: &impl Fn(&str) -> Option<String>,
        package_id: usize,
    ) -> Result<Declarations> {
        let mut env = Declarations {
            schemas: StaticContext::default().schemas,
            ..Default::default()
        };
        let mut sources = vec![];
        // Each decimal symbol has independent import precedence. Validate the
        // combined format only after all declarations have contributed.
        let mut decimals: HashMap<
            Option<QName>,
            std::collections::BTreeMap<&str, (usize, &str, bool)>,
        > = HashMap::new();
        let mut highest = HashMap::new();
        for (rank, level) in graph.levels.iter().enumerate() {
            let mut aliases = HashMap::new();
            for &(file, pre) in &level.entries {
                if graph.files[file].filter.scope.as_ref().map_or(0, |s| s.id) != package_id {
                    continue;
                }
                let e = graph.files[file].element(pre, empty);
                match e.name().local {
                    "accumulator" => {
                        env.accumulators.insert(e.declaration_name()?);
                    }
                    "decimal-format" => {
                        const ATTRIBUTES: &[&str] = &[
                            "name",
                            "use-when",
                            "extension-element-prefixes",
                            "decimal-separator",
                            "grouping-separator",
                            "exponent-separator",
                            "minus-sign",
                            "percent",
                            "per-mille",
                            "zero-digit",
                            "digit",
                            "pattern-separator",
                            "infinity",
                            "NaN",
                        ];
                        e.check(ATTRIBUTES)?;
                        if e.content().next().is_some() {
                            return Err(error("XTSE0010", "xsl:decimal-format must be empty"));
                        }
                        let name = e
                            .attr("name")
                            .map(|s| {
                                e.context()?.variable_name(s).map_err(|code| {
                                    if code == crate::query::ErrorCode::XPST0081 {
                                        error("XTSE0280", s)
                                    } else {
                                        error("XTSE0020", s)
                                    }
                                })
                            })
                            .transpose()?;
                        let symbols = decimals.entry(name).or_default();
                        for (n, v) in e.attrs() {
                            if !n.uri.is_empty()
                                || !ATTRIBUTES.contains(&n.local)
                                || matches!(
                                    n.local,
                                    "name" | "use-when" | "extension-element-prefixes"
                                )
                            {
                                continue;
                            }
                            // Lexical constraints apply even to overridden declarations.
                            if !matches!(n.local, "infinity" | "NaN") {
                                let mut chars = v.chars();
                                let Some(c) = chars.next().filter(|_| chars.next().is_none())
                                else {
                                    return Err(error("XTSE0020", n.local));
                                };
                                if n.local == "zero-digit"
                                    && crate::query::decimal_zero(c) != Some(c as u32)
                                {
                                    return Err(error("XTSE1295", v));
                                }
                            }
                            let entry = symbols.entry(n.local).or_insert((rank, v, false));
                            if entry.0 == rank {
                                entry.2 |= entry.1 != v;
                            } else {
                                *entry = (rank, v, false);
                            }
                        }
                    }
                    "output" => {
                        if let Some(name) = e.attr("name") {
                            env.formats.insert(e.qname(name)?);
                        }
                    }
                    "function" => {
                        Arc::make_mut(&mut env.functions).insert(e.function_key()?);
                    }
                    "attribute-set" => {
                        let name = e.require("name")?;
                        env.sets.insert(e.declared(
                            "attribute-set",
                            e.qname(name).map_err(|err| {
                                if name.contains(':') {
                                    err
                                } else {
                                    error("XTSE0020", name)
                                }
                            })?,
                            0,
                        ));
                    }
                    "namespace-alias" => {
                        e.check(&["stylesheet-prefix", "result-prefix"])?;
                        e.empty()?;
                        let (_, uri) = e.prefix("stylesheet-prefix")?;
                        let result = e.prefix("result-prefix")?;
                        if aliases
                            .insert(uri.clone(), result.1.clone())
                            .is_some_and(|old| old != result.1)
                        {
                            return Err(error("XTSE0810", uri));
                        }
                        env.aliases.insert(uri, result);
                    }
                    "import-schema" => {
                        e.check(&["namespace", "schema-location"])?;
                        let mut content = e.content();
                        let mut namespace = e.attr("namespace").unwrap_or("");
                        let xml = match (e.attr("schema-location"), content.next(), content.next())
                        {
                            (Some(loc), None, None) => {
                                resolve(modules::resource(&e.location(loc)?))
                                    .ok_or_else(|| error("XTSE0165", loc))?
                            }
                            (None, Some(child), None) => {
                                let schema = Self { pre: child, ..e };
                                if e.doc.name(child).is_none_or(|n| {
                                    n.local != "schema"
                                        || n.uri != "http://www.w3.org/2001/XMLSchema"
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
                            .unwrap_or_else(|| format!("inline-{file}-{pre}.xsd"));
                        let location = e.location(&location)?;
                        highest.insert(namespace.to_owned(), rank);
                        sources.push((rank, location, Arc::from(xml), namespace.to_owned()));
                    }
                    _ => (),
                }
            }
        }
        let mut sc = StaticContext::default();
        for (name, symbols) in decimals {
            let mut props = vec![];
            for (symbol, (_, value, conflict)) in symbols {
                if conflict {
                    return Err(error("XTSE1290", symbol));
                }
                props.push((symbol, value));
            }
            sc.install_decimal_format(name, &props).map_err(|code| {
                use crate::query::ErrorCode::*;
                error(
                    match code {
                        XQST0097 => "XTSE1295",
                        XQST0098 => "XTSE1300",
                        _ => "XTSE0090",
                    },
                    "invalid decimal format",
                )
            })?;
        }
        env.decimals = sc.formats;
        if !sources.is_empty() {
            let sources = sources
                .into_iter()
                .filter(|(rank, _, _, ns)| highest[ns] == *rank)
                .map(|(_, location, xml, ns)| (location, xml, Some(ns)))
                .collect();
            Arc::make_mut(&mut env.schemas)
                .load_xsd_sources(sources, |uri| resolve(modules::resource(uri)))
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
                let name = self.component(
                    "attribute-set",
                    self.qname(s).map_err(|_| error("XTSE0710", s))?,
                    0,
                );
                if !self.declarations.sets.contains(&name)
                    && !self.package_scope().is_some_and(|s| s.has_set(&name))
                {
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
            (None, None) => mode(self.option("default-validation").unwrap_or("strip")),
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
    pub(super) fn attribute_set(self, exe: &mut Program) -> Result<()> {
        self.check(&["name", "use-attribute-sets", "streamable", "visibility"])?;
        let streamable = self.flag("streamable")?;
        if self.content().any(|i| {
            self.doc
                .name(i)
                .is_none_or(|n| n.uri != XSL || n.local != "attribute")
        }) {
            return Err(error("XTSE0010", "expected xsl:attribute"));
        }
        let name = self.declared("attribute-set", self.qname(self.require("name")?)?, 0);
        let uses = self.used_sets()?;
        let body = exe.bodies.len();
        exe.bodies.push(self.body(0)?);
        exe.sets.entry(name).or_default().push(AttributeSet {
            uses,
            body,
            streamable,
        });
        Ok(())
    }
}
impl Program {
    pub(super) fn check_sets(&self) -> Result<()> {
        fn visit<'a>(
            exe: &'a Program,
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
