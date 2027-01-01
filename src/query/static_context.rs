//! Compile-time static context, namespace/schema bindings, and EQName resolution.
use super::{
    ARRAY_NS, Arc, Collation, DecimalFormats, Error, ErrorCode, FN, HashMap, Item, Language,
    MAP_NS, MATH_NS, QName, Query, TextResolver, XS, modules, parser,
};
use super::ErrorCode::{FORG0002, XPST0003, XPST0081, XQST0059};

#[derive(Debug, Clone, Copy)]
pub(super) struct CopyNamespaces {
    pub(super) preserve: bool,
    pub(super) inherit: bool,
}
impl Default for CopyNamespaces {
    fn default() -> Self {
        Self {
            preserve: true,
            inherit: true,
        }
    }
}

impl Default for Bindings {
    fn default() -> Self {
        Self {
            prefixes: HashMap::new(),
            schemas: default_schemas(),
        }
    }
}
pub(super) fn default_schemas() -> Arc<crate::schema::SchemaRegistry> {
    static DEFAULT: std::sync::OnceLock<Arc<crate::schema::SchemaRegistry>> =
        std::sync::OnceLock::new();
    DEFAULT.get_or_init(Default::default).clone()
}
#[derive(Clone, Debug)]
pub(super) struct Bindings {
    pub(super) prefixes: HashMap<String, String>,
    pub(super) schemas: Arc<crate::schema::SchemaRegistry>,
}
impl std::ops::Deref for Bindings {
    type Target = HashMap<String, String>;
    fn deref(&self) -> &Self::Target {
        &self.prefixes
    }
}
#[derive(Clone)]
pub struct StaticContext {
    pub(crate) package: Option<Arc<crate::xslt::PackageScope>>,
    pub(crate) xslt_location: Option<Arc<crate::xslt::Location>>,
    pub(crate) stylesheet_functions: Arc<std::collections::HashSet<(QName, usize)>>,
    pub(crate) xslt: bool,
    pub(crate) xslt_static: bool,
    pub(crate) xslt_pattern: bool,
    pub(crate) schemas: Arc<crate::schema::SchemaRegistry>,
    pub(super) schema_resolver: Option<Arc<TextResolver>>,
    pub(super) schema_sources: Arc<std::collections::BTreeMap<String, (String, Arc<str>)>>,
    pub(super) sources: Arc<modules::Sources>,
    pub(super) function_namespace: String,
    pub(super) constructor_prefixes: std::collections::BTreeSet<String>,
    pub(super) empty_greatest: bool,
    pub(super) copy_namespaces: CopyNamespaces,
    pub(super) base_uri: Option<Arc<str>>,
    pub(crate) collation: Collation,
    pub(crate) formats: Arc<DecimalFormats>,
    pub(super) namespaces: HashMap<String, String>,
}
impl Default for StaticContext {
    fn default() -> Self {
        Self {
            stylesheet_functions: Default::default(),
            package: None,
            xslt_location: None,
            xslt: false,
            xslt_static: false,
            xslt_pattern: false,
            schemas: default_schemas(),
            schema_sources: Arc::default(),
            schema_resolver: None,
            sources: Arc::default(),
            function_namespace: FN.into(),
            constructor_prefixes: Default::default(),
            empty_greatest: false,
            base_uri: None,
            collation: Collation::Codepoint,
            formats: Arc::default(),
            copy_namespaces: CopyNamespaces::default(),
            namespaces: HashMap::from([
                ("fn".into(), FN.into()),
                ("math".into(), MATH_NS.into()),
                ("map".into(), MAP_NS.into()),
                ("array".into(), ARRAY_NS.into()),
                ("xs".into(), XS.into()),
                (
                    "xsi".into(),
                    "http://www.w3.org/2001/XMLSchema-instance".into(),
                ),
                ("err".into(), "http://www.w3.org/2005/xqt-errors".into()),
                ("xml".into(), "http://www.w3.org/XML/1998/namespace".into()),
            ]),
        }
    }
}
pub(super) fn resolve_eqname(name: &str, ns: &HashMap<String, String>) -> Result<QName, ErrorCode> {
    let name = name.trim_matches([' ', '\t', '\r', '\n']);
    let (uri, local) = if let Some(eq) = name.strip_prefix("Q{") {
        let (uri, local) = eq.split_once('}').ok_or(XPST0003)?;
        if uri.contains('{') {
            return Err(XPST0003);
        }
        (
            uri.split_ascii_whitespace().collect::<Vec<_>>().join(" "),
            local,
        )
    } else if let Some((prefix, local)) = name.split_once(':') {
        if !crate::import::ncname(prefix) {
            return Err(XPST0003);
        }
        (ns.get(prefix).ok_or(XPST0081)?.clone(), local)
    } else {
        (String::new(), name)
    };
    if !crate::import::ncname(local) {
        return Err(XPST0003);
    }
    Ok(QName {
        uri,
        local: local.into(),
    })
}

impl StaticContext {
    // qual:api
    /// Supply in-scope schema definitions for XPath and XQuery.
    pub fn set_schema_registry(&mut self, registry: crate::schema::SchemaRegistry) {
        self.schemas = registry.into();
    }
    // qual:api
    /// Access the schema definitions used to compile expressions in this context.
    pub fn schema_registry(&self) -> &crate::schema::SchemaRegistry {
        &self.schemas
    }
    // qual:api
    /// Resolve XQuery schema hints and nested XSD imports and includes under host policy.
    /// Unavailable hints are skipped. Imports still require a matching schema.
    pub fn set_schema_resolver(
        &mut self,
        resolver: impl Fn(&str) -> Result<String, ErrorCode> + Send + Sync + 'static,
    ) {
        self.schema_resolver = Some(Arc::new(resolver));
    }
    // qual:api
    /// Register an XSD at an absolute location for explicit XQuery imports.
    pub fn register_schema(&mut self, location: &str, source: &str) -> Result<(), ErrorCode> {
        iri_string::types::IriAbsoluteStr::new(location).map_err(|_| FORG0002)?;
        let target = crate::schema::target_namespace(source).map_err(|_| XQST0059)?;
        Arc::make_mut(&mut self.schema_sources).insert(location.into(), (target, source.into()));
        Ok(())
    }
    /// Set an absolute base URI for subsequently compiled queries.
    pub fn set_base_uri(&mut self, uri: &str) -> Result<(), ErrorCode> {
        iri_string::types::IriAbsoluteStr::new(uri).map_err(|_| FORG0002)?;
        self.base_uri = Some(uri.into());
        Ok(())
    }

    // qual:api
    /// Set the default string collation for subsequently compiled expressions.
    /// An invalid URI leaves the current default unchanged.
    pub fn set_default_collation(&mut self, uri: &str) -> Result<(), ErrorCode> {
        self.collation = Collation::resolve_at(uri, self.base_uri.as_deref())?;
        Ok(())
    }

    /// An empty prefix sets the default element namespace.
    pub fn namespace(&mut self, prefix: &str, uri: &str) {
        self.namespaces.insert(prefix.into(), uri.into());
    }
    // qual:api
    /// Resolve a variable EQName using the static namespaces. Unprefixed
    /// variables always belong to the empty namespace.
    pub fn variable_name(&self, name: &str) -> Result<QName, ErrorCode> {
        resolve_eqname(name, &self.namespaces)
    }

    // qual:api
    /// Test a sequence against an XPath SequenceType without invoking or
    /// coercing function items. Prefixes use this context's bindings.
    pub fn matches_type(&self, items: &[Item<'_>], sequence_type: &str) -> Result<bool, Error> {
        Ok(parser::parse_type(sequence_type, self)?.matches(items))
    }

    pub fn compile(&self, language: Language, source: &str) -> Result<Query, Error> {
        let query = self.compile_unit(language, source, None)?;
        if language == Language::XQuery {
            self.link(query)
        } else {
            Ok(query)
        }
    }

    pub(super) fn compile_unit(
        &self,
        language: Language,
        source: &str,
        target: Option<&str>,
    ) -> Result<Query, Error> {
        let (expr, compiled, externals, declarations) =
            parser::parse(source, self, language, target)?;
        Ok(Query {
            package: self.package.clone(),
            xslt_location: self.xslt_location.clone(),
            schemas: compiled.schemas.clone(),
            language,
            libraries: Arc::default(),
            declarations: Arc::new(declarations),
            base_uri: compiled.base_uri,
            expr: Arc::new(expr),
            externals: Arc::new(externals),
            collation: compiled.collation,
            formats: compiled.formats,
            copy_namespaces: compiled.copy_namespaces,
            source: source.into(),
            namespaces: Arc::new(Bindings {
                prefixes: compiled.namespaces,
                schemas: compiled.schemas,
            }),
        })
    }
}
