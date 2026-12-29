//! Experimental shared XPath and XQuery subset. Unsupported expressions
//! return diagnostics. Use [Document::query] for native XPath string results.
mod axes;
mod collation;
mod construct;
mod decimal_format;
mod icu;
mod integer;
mod lazy;
use collation::Collation;
use decimal_format::DecimalFormats;
use lazy::Stored;
pub use num_bigint::BigInt;
mod function_item;
mod functions;
mod map;
pub use function_item::FunctionItem;
mod schema;
mod types;
pub mod update;
mod validation;
const XS: &str = "http://www.w3.org/2001/XMLSchema";
use ErrorCode::{
    FOQM0001, FOQM0005, FORG0002, FORG0006, Unsupported, XPDY0002, XPDY0050, XPST0003, XPST0008,
    XPST0081, XPTY0004, XPTY0018, XPTY0019, XPTY0020, XQDY0137, XQST0059, XUST0001,
};
mod lexer;
mod operators;
use crate::NameIndex;
use std::sync::{Arc, OnceLock};
// A closure may outlive its defining query and share a large bound sequence
// with many other closures. Clone the values only when evaluating a variable.
type Variables<'a> = Arc<HashMap<QName, Stored<'a>>>;
type Locals<'q, 'a> = Vec<(&'q QName, Stored<'a>)>;
mod modules;
mod parser;
mod xdm;
use crate::{Document, NameKind};
use parser::{Expr, Kind, Step};
use std::collections::HashMap;

pub use xdm::*;

const MATH_NS: &str = "http://www.w3.org/2005/xpath-functions/math";
const MAP_NS: &str = "http://www.w3.org/2005/xpath-functions/map";
const ARRAY_NS: &str = "http://www.w3.org/2005/xpath-functions/array";
const FN: &str = "http://www.w3.org/2005/xpath-functions";
pub(super) const STACK_RED_ZONE: usize = 512 * 1024;
pub(super) const STACK_GROW_SIZE: usize = 2 * 1024 * 1024;
const MAX_TIMEZONE_MINUTES: i16 = 840;
const ZERO_F64: f64 = 0.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    XPath,
    XQuery,
}

/// Local names in <http://www.w3.org/2005/xqt-errors>. Unsupported is
/// reserved for implementation gaps and is never a standard error match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorCode {
    XUST0001,
    XUST0002,
    XUST0003,
    XUST0026,
    XUST0028,
    XUST0032,
    XUST0033,
    XUST0034,
    XUDY0038,
    XUTY0004,
    XUTY0022,
    XUTY0005,
    XUTY0006,
    XUTY0007,
    XUTY0008,
    XUTY0010,
    XUTY0011,
    XUTY0012,
    XUTY0013,
    XUDY0014,
    XUDY0021,
    XUDY0023,
    XUDY0024,
    XUDY0009,
    XUDY0015,
    XUDY0016,
    XUDY0017,
    XUDY0027,
    XUDY0029,
    XUDY0030,
    XUDY0031,
    XUDY0037,
    FOUP0001,
    FOUP0002,
    XPST0001,
    XQST0046,
    XQST0134,
    XQST0070,
    XQDY0054,
    XQST0047,
    XQST0048,
    XQST0059,
    XQST0088,
    XQST0106,
    XQST0116,
    XQST0034,
    XQST0045,
    XQST0060,
    XQST0031,
    XQST0057,
    XQST0058,
    XQST0104,
    XQDY0084,
    XQDY0027,
    XQDY0061,
    XQTY0030,
    XQST0009,
    XQST0075,
    XQST0087,
    XQST0123,
    XQST0032,
    XQST0033,
    XQST0049,
    XQST0055,
    XQST0066,
    XQST0040,
    XQST0071,
    XQST0022,
    XQST0085,
    XQST0089,
    XQST0094,
    XQST0097,
    XQST0098,
    XQST0111,
    XQST0114,
    XQST0103,
    XQST0108,
    XQST0109,
    XQST0119,
    XQST0110,
    SEPM0004,
    SESU0007,
    SERE0014,
    SERE0015,
    SERE0008,
    XQST0090,
    XQST0118,
    XQDY0025,
    XQDY0026,
    XQDY0041,
    XQDY0044,
    XQDY0064,
    XQDY0072,
    XQDY0074,
    XQDY0096,
    XQDY0101,
    XQDY0102,
    XQTY0024,
    XQTY0086,
    XQTY0105,
    XQST0039,
    XQST0038,
    XQST0068,
    XQST0065,
    XQST0067,
    XQST0079,
    XQST0099,
    XQST0113,
    XQST0125,
    XQST0069,
    XQST0076,
    XQST0052,
    XPST0051,
    XPST0080,
    XPST0003,
    XPST0008,
    XPST0017,
    XPST0081,
    XPDY0002,
    XPDY0050,
    XPTY0004,
    XPTY0018,
    XPTY0019,
    XPTY0020,
    XPTY0117,
    FOAR0001,
    FOAR0002,
    FOCA0001,
    FOCA0002,
    FODT0001,
    FODT0002,
    FOCA0003,
    FOCA0005,
    FOER0000,
    FOCH0003,
    FOCH0004,
    FODT0003,
    FORG0008,
    FORG0002,
    FORG0010,
    FONS0005,
    FODC0001,
    FODC0002,
    FODC0004,
    FODC0005,
    SEPM0016,
    SEPM0017,
    SEPM0018,
    SEPM0019,
    SEPM0009,
    SEPM0010,
    SESU0011,
    SESU0013,
    FODC0006,
    FOUT1170,
    FOUT1190,
    FOUT1200,
    FODF1280,
    FODF1310,
    FOFD1340,
    FOFD1350,
    FOJS0001,
    FOJS0003,
    FOJS0005,
    FOJS0006,
    FOJS0007,
    XQDY0137,
    FOAY0001,
    FOAY0002,
    FOAP0001,
    FOQM0001,
    FOQM0002,
    FOQM0005,
    FOXT0002,
    FOXT0003,
    SERE0020,
    SERE0022,
    SERE0023,
    SENR0001,
    FOTY0012,
    FOTY0013,
    FOTY0014,
    FOTY0015,
    FORG0001,
    FORG0003,
    FORG0004,
    FORG0005,
    FORG0006,
    FOCH0001,
    FOCH0002,
    FORX0001,
    FORX0002,
    FORX0003,
    FORX0004,
    FONS0004,
    Unsupported,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorPhase {
    Static,
    Dynamic,
}
impl ErrorCode {
    fn phase(self) -> ErrorPhase {
        match self {
            Self::XUST0001
            | Self::XUST0002
            | Self::XUST0003
            | Self::XUST0026
            | Self::XUST0028
            | Self::XUST0032
            | Self::XUST0033
            | Self::XUST0034
            | Self::XPST0001
            | Self::XQST0046
            | Self::XQST0134
            | Self::XQST0047
            | Self::XQST0048
            | Self::XQST0059
            | Self::XQST0088
            | Self::XQST0106
            | Self::XQST0116
            | Self::XQST0045
            | Self::XQST0060
            | Self::XQST0031
            | Self::XQST0057
            | Self::XQST0058
            | Self::XQST0104
            | Self::XQST0009
            | Self::XQST0075
            | Self::XQST0087
            | Self::XQST0123
            | Self::XQST0032
            | Self::XQST0033
            | Self::XQST0049
            | Self::XQST0055
            | Self::XQST0066
            | Self::XQST0040
            | Self::XQST0071
            | Self::XQST0022
            | Self::XQST0085
            | Self::XQST0097
            | Self::XQST0098
            | Self::XQST0111
            | Self::XQST0114
            | Self::XQST0089
            | Self::XQST0094
            | Self::XQST0108
            | Self::XQST0109
            | Self::XQST0119
            | Self::XQST0110
            | Self::XQST0103
            | Self::XQST0090
            | Self::XQST0118
            | Self::XQST0070
            | Self::XQST0039
            | Self::XQST0069
            | Self::XQST0076
            | Self::XQST0038
            | Self::XQST0068
            | Self::XQST0065
            | Self::XQST0067
            | Self::XQST0079
            | Self::XQST0099
            | Self::XQST0113
            | Self::XQST0125
            | Self::XQST0052
            | Self::XPST0051
            | Self::XPST0080
            | Self::XPST0003
            | Self::XPST0008
            | Self::XPST0017
            | Self::XPST0081 => ErrorPhase::Static,
            _ => ErrorPhase::Dynamic,
        }
    }
}
impl std::fmt::Display for ErrorCode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}
#[derive(Debug, Clone, thiserror::Error)]
#[error("{} at {line}:{column}: {message}", self.code_name())]
pub struct Error {
    pub error_name: Option<QName>,
    payload: Option<Arc<()>>,
    binding_epoch: u64,
    pub code: ErrorCode,
    pub phase: ErrorPhase,
    pub line: usize,
    pub column: usize,
    pub offset: usize,
    pub message: String,
}
impl Error {
    /// The exact error QName supplied to fn:error, or the standard local code.
    pub fn code_name(&self) -> String {
        match &self.error_name {
            None => self.code.to_string(),
            Some(q) if q.uri == "http://www.w3.org/2005/xqt-errors" => q.local.clone(),
            Some(q) => format!("Q{{{}}}{}", q.uri, q.local),
        }
    }

    fn at(source: &str, offset: usize, message: &str) -> Self {
        Self {
            phase: ErrorPhase::Static,
            ..Self::new(source, offset, Unsupported, message)
        }
    }
    fn new(source: &str, offset: usize, code: ErrorCode, message: &str) -> Self {
        let prefix = &source[..offset];
        Self {
            code,
            error_name: None,
            payload: None,
            binding_epoch: u64::MAX,
            phase: code.phase(),
            offset,
            line: prefix.bytes().filter(|&b| b == b'\n').count() + 1,
            column: prefix
                .rsplit('\n')
                .next()
                .map_or(0, |line| line.chars().count())
                + 1,
            message: message.into(),
        }
    }
}

#[derive(Debug, Clone, Copy)]
struct CopyNamespaces {
    preserve: bool,
    inherit: bool,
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
fn default_schemas() -> Arc<crate::schema::SchemaRegistry> {
    static DEFAULT: std::sync::OnceLock<Arc<crate::schema::SchemaRegistry>> =
        std::sync::OnceLock::new();
    DEFAULT.get_or_init(Default::default).clone()
}
#[derive(Clone, Debug)]
struct Bindings {
    prefixes: HashMap<String, String>,
    schemas: Arc<crate::schema::SchemaRegistry>,
}
impl std::ops::Deref for Bindings {
    type Target = HashMap<String, String>;
    fn deref(&self) -> &Self::Target {
        &self.prefixes
    }
}
#[derive(Clone)]
pub struct StaticContext {
    schemas: Arc<crate::schema::SchemaRegistry>,
    schema_resolver: Option<Arc<TextResolver>>,
    schema_sources: Arc<std::collections::BTreeMap<String, (String, Arc<str>)>>,
    sources: Arc<modules::Sources>,
    function_namespace: String,
    constructor_prefixes: std::collections::BTreeSet<String>,
    empty_greatest: bool,
    copy_namespaces: CopyNamespaces,
    base_uri: Option<Arc<str>>,
    collation: Collation,
    formats: Arc<DecimalFormats>,
    namespaces: HashMap<String, String>,
}
impl Default for StaticContext {
    fn default() -> Self {
        Self {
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
fn resolve_eqname(name: &str, ns: &HashMap<String, String>) -> Result<QName, ErrorCode> {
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

    fn compile_unit(
        &self,
        language: Language,
        source: &str,
        target: Option<&str>,
    ) -> Result<Query, Error> {
        let (expr, compiled, externals, declarations) =
            parser::parse(source, self, language, target)?;
        Ok(Query {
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

// A named function sees the module's globals, never the caller's local bindings.
#[derive(Clone)]
struct Module<'a> {
    links: modules::Links<'a>,
    query: Query,
    globals: Variables<'a>,
    complete: Arc<OnceLock<std::sync::Weak<Module<'a>>>>,
    focus: Option<(Item<'a>, usize, usize)>,
    resolving: Vec<QName>,
}

#[derive(Default, Clone)]
pub struct DynamicContext<'a> {
    updates: Option<Arc<std::sync::Mutex<update::Sink<'a>>>>,
    module: Option<Arc<Module<'a>>>,
    base_uri: Option<Arc<str>>,
    resources: Arc<Resources<'a>>,
    focus: Option<(Item<'a>, usize, usize)>,
    variables: Variables<'a>,
    index: Arc<OnceLock<(&'a Document, NameIndex<'a>)>>,
    scan_only: bool,
    implicit_timezone: i16,
    evaluation: Arc<Evaluation<'a>>,
    call_depth: usize,
}
type DocumentResolver = dyn Fn(&str) -> Result<Document, ErrorCode> + Send + Sync;
type TextResolver = dyn Fn(&str) -> Result<String, ErrorCode> + Send + Sync;
// Error is lifetime independent, but fn:error can carry borrowed nodes.
// Keep payloads in the evaluation and let replayed errors identify them.
struct ErrorValue<'a> {
    token: std::sync::Weak<()>,
    code: Option<Item<'a>>,
    value: Sequence<'a>,
}
type ErrorValues<'a> = std::sync::Mutex<Vec<ErrorValue<'a>>>;
#[derive(Default)]
struct Evaluation<'a> {
    xquery: bool,
    resolved_documents: std::sync::Mutex<HashMap<String, Result<Node<'a>, ErrorCode>>>,
    clock: OnceLock<chrono::DateTime<chrono::Utc>>,
    error_values: std::sync::Weak<ErrorValues<'a>>,
}
#[derive(Clone)]
struct Collection<'a> {
    uris: Vec<String>,
    items: Option<Sequence<'a>>,
}

#[derive(Clone)]
enum TextResource {
    Text(String),
    Bytes(Arc<[u8]>, Option<String>),
}

impl TextResource {
    fn decode(&self, requested: Option<&str>) -> Result<std::borrow::Cow<'_, str>, ErrorCode> {
        match self {
            Self::Text(text) => Ok(text.as_str().into()),
            Self::Bytes(bytes, encoding) => {
                crate::import::decode_text(bytes, requested.or(encoding.as_deref()))
                    .map(Into::into)
                    .map_err(|_| {
                        if requested.is_some() {
                            ErrorCode::FOUT1190
                        } else {
                            ErrorCode::FOUT1200
                        }
                    })
            }
        }
    }
}

#[derive(Default, Clone)]
struct Resources<'a> {
    environment: std::collections::BTreeMap<String, String>,
    trace: Option<fn(&str, &[Item<'_>])>,
    modules: HashMap<String, FunctionItem<'a>>,
    stylesheets: HashMap<String, Stylesheet>,
    documents: HashMap<String, Node<'a>>,
    texts: HashMap<String, TextResource>,
    document_resolver: Option<Arc<DocumentResolver>>,
    text_resolver: Option<Arc<TextResolver>>,
    parameter_resolver: Option<Arc<TextResolver>>,
    entity_resolver: Option<Arc<TextResolver>>,
    collections: HashMap<String, Collection<'a>>,
}
/// A host-compiled stylesheet with a single principal document result.
pub type Stylesheet = fn(&Node<'_>) -> Result<Document, ErrorCode>;
impl<'a> DynamicContext<'a> {
    // qual:api
    /// Expose one variable without reading the process environment.
    pub fn bind_environment_variable(&mut self, name: impl Into<String>, value: impl Into<String>) {
        Arc::make_mut(&mut self.resources)
            .environment
            .insert(name.into(), value.into());
    }
    // qual:api
    /// Install a trace receiver. By default trace() produces no diagnostics.
    pub fn set_trace_handler(&mut self, handler: fn(&str, &[Item<'_>])) {
        Arc::make_mut(&mut self.resources).trace = Some(handler);
    }
    // qual:api
    /// Register a compiled stylesheet by URI for transform() with source-node.
    pub fn bind_stylesheet(&mut self, uri: impl Into<String>, stylesheet: Stylesheet) {
        Arc::make_mut(&mut self.resources)
            .stylesheets
            .insert(uri.into(), stylesheet);
    }
    // qual:api
    /// Register public exports for load-xquery-module(). Overloads are keyed by arity.
    pub fn bind_module(
        &mut self,
        uri: &str,
        functions: Vec<(QName, FunctionItem<'a>)>,
        variables: Vec<(QName, Sequence<'a>)>,
    ) -> Result<(), ErrorCode> {
        if uri.is_empty() {
            return Err(FOQM0001);
        }
        let mut exports: HashMap<QName, HashMap<usize, FunctionItem<'a>>> = HashMap::new();
        for (q, f) in functions {
            if q.uri != uri || exports.entry(q).or_default().insert(f.arity(), f).is_some() {
                return Err(FOQM0005);
            }
        }
        let mut vars = HashMap::new();
        for (q, v) in variables {
            if q.uri != uri || vars.insert(q, v).is_some() {
                return Err(FOQM0005);
            }
        }
        let map = |m| vec![Item::Function(FunctionItem::map(m))];
        let funcs = exports
            .into_iter()
            .map(|(q, fs)| {
                (
                    Atomic::QName(q),
                    map(fs
                        .into_iter()
                        .map(|(arity, f)| (Atomic::Integer(arity as i64), vec![Item::Function(f)]))
                        .collect()),
                )
            })
            .collect();
        let vars = vars
            .into_iter()
            .map(|(q, v)| (Atomic::QName(q), v))
            .collect();
        let module = FunctionItem::map(vec![
            (Atomic::String("functions".into()), map(funcs)),
            (Atomic::String("variables".into()), map(vars)),
        ]);
        Arc::make_mut(&mut self.resources)
            .modules
            .insert(uri.into(), module);
        Ok(())
    }

    // qual:api
    /// Expose an existing snapshot to doc() under this URI.
    pub fn bind_document(&mut self, uri: impl Into<String>, doc: &'a Document) {
        let _ = Node::stored(doc, 0).map(|root| self.bind_document_node(uri, root));
    }
    /// Preserve the supplied document node's identity and validated types for
    /// both doc() and URI-backed collections.
    pub fn bind_document_node(
        &mut self,
        uri: impl Into<String>,
        node: Node<'a>,
    ) -> Result<(), ErrorCode> {
        if node.kind() != crate::NodeKind::Document {
            return Err(XPTY0004);
        }
        Arc::make_mut(&mut self.resources)
            .documents
            .insert(uri.into(), node);
        Ok(())
    }
    // qual:api
    /// Resolve unbound doc() and doc-available() URIs. The host controls access.
    /// Results are cached for the evaluation to preserve document identity.
    pub fn set_document_resolver(
        &mut self,
        resolver: impl Fn(&str) -> Result<Document, ErrorCode> + Send + Sync + 'static,
    ) {
        Arc::make_mut(&mut self.resources).document_resolver = Some(Arc::new(resolver));
    }
    // qual:api
    /// Expose UTF-8 text to unparsed-text() and json-doc(). No implicit I/O occurs.
    pub fn bind_text(&mut self, uri: impl Into<String>, text: impl Into<String>) {
        Arc::make_mut(&mut self.resources)
            .texts
            .insert(uri.into(), TextResource::Text(text.into()));
    }
    // qual:api
    /// Bind raw resource bytes for decoding on access. An explicit unparsed-text
    /// encoding overrides the supplied default. Otherwise use a BOM or UTF-8.
    pub fn bind_text_bytes(
        &mut self,
        uri: impl Into<String>,
        bytes: Vec<u8>,
        encoding: Option<&str>,
    ) {
        Arc::make_mut(&mut self.resources).texts.insert(
            uri.into(),
            TextResource::Bytes(bytes.into(), encoding.map(str::to_owned)),
        );
    }
    // qual:api
    /// Resolve unbound text resources after URI resolution. Explicit bindings
    /// take precedence. The host must enforce its own access policy.
    /// Return FOUT1200 for malformed UTF-8. Explicit encoding arguments
    /// to unparsed-text and unparsed-text-lines translate it to FOUT1190.
    pub fn set_text_resolver(
        &mut self,
        resolver: impl Fn(&str) -> Result<String, ErrorCode> + Send + Sync + 'static,
    ) {
        Arc::make_mut(&mut self.resources).text_resolver = Some(Arc::new(resolver));
    }
    /// Resolve output parameter documents without granting unparsed-text() file access.
    pub fn set_parameter_resolver(
        &mut self,
        resolver: impl Fn(&str) -> Result<String, ErrorCode> + Send + Sync + 'static,
    ) {
        Arc::make_mut(&mut self.resources).parameter_resolver = Some(Arc::new(resolver));
    }
    // qual:api
    /// Opt into external general entities in parse-xml(). The callback must
    /// restrict allowed absolute URIs and bound its own I/O. External subsets
    /// and parameter entities are never fetched.
    pub fn set_xml_entity_resolver(
        &mut self,
        resolver: impl Fn(&str) -> Result<String, ErrorCode> + Send + Sync + 'static,
    ) {
        Arc::make_mut(&mut self.resources).entity_resolver = Some(Arc::new(resolver));
    }
    // qual:api
    /// Register document URIs in order. The empty name selects the default collection.
    pub fn bind_collection(&mut self, name: impl Into<String>, uris: Vec<String>) {
        Arc::make_mut(&mut self.resources)
            .collections
            .insert(name.into(), Collection { uris, items: None });
    }

    // qual:api
    /// Bind an XDM collection directly, with its separate uri-collection() result.
    pub fn bind_collection_items(
        &mut self,
        name: impl Into<String>,
        items: Sequence<'a>,
        uris: Vec<String>,
    ) {
        Arc::make_mut(&mut self.resources).collections.insert(
            name.into(),
            Collection {
                uris,
                items: Some(items),
            },
        );
    }

    pub(crate) fn index_for(&self, doc: &'a Document) -> Option<&NameIndex<'a>> {
        let (owner, index) = self.index.get_or_init(|| (doc, doc.name_index()));
        std::ptr::eq(*owner, doc).then_some(index)
    }

    // qual:api
    /// Check a stored document and use its typed root as the query focus.
    pub fn validated_document(
        doc: &'a Document,
        schemas: &crate::schema::SchemaRegistry,
    ) -> Result<Self, crate::schema::ValidationError> {
        let types = schemas.validate(doc)?.validated.unwrap_or_default();
        let focus = Node::stored(doc, 0).map(|root| (Item::Node(root.with_types(types)), 1, 1));
        Ok(Self {
            focus,
            ..Self::default()
        })
    }
    pub fn document(doc: &'a Document) -> Self {
        Self {
            focus: Node::stored(doc, 0).map(|root| (Item::Node(root), 1, 1)),
            ..Self::default()
        }
    }
    // qual:api
    /// Set the offset in minutes east of UTC for timezone-less comparisons
    /// and subtraction. The default is UTC.
    pub fn set_implicit_timezone(&mut self, minutes: i16) -> Result<(), &'static str> {
        if !(-MAX_TIMEZONE_MINUTES..=MAX_TIMEZONE_MINUTES).contains(&minutes) {
            return Err("timezone must be within ±14 hours");
        }
        self.implicit_timezone = minutes;
        Ok(())
    }

    // qual:api
    /// Disable indexed lookups for differential testing and one-off scans.
    pub fn use_indexes(&mut self, enabled: bool) {
        self.scan_only = !enabled;
    }
    pub fn set_focus(
        &mut self,
        item: Item<'a>,
        position: usize,
        size: usize,
    ) -> Result<(), &'static str> {
        if position == 0 || position > size || size > i64::MAX as usize {
            return Err("focus requires 1 <= position <= size <= i64::MAX");
        }
        self.focus = Some((item, position, size));
        Ok(())
    }
    pub fn bind(&mut self, name: QName, value: Sequence<'a>) {
        Arc::make_mut(&mut self.variables).insert(name, Stored::items(value));
    }
}

/// A parsed expression with expanded names, reusable across snapshots.
#[derive(Debug, Clone)]
pub struct Query {
    schemas: Arc<crate::schema::SchemaRegistry>,
    language: Language,
    libraries: Arc<[Query]>,
    declarations: Arc<parser::Declarations>,
    copy_namespaces: CopyNamespaces,
    base_uri: Option<Arc<str>>,
    collation: Collation,
    formats: Arc<DecimalFormats>,
    source: Arc<str>,
    expr: Arc<Expr>,
    externals: Arc<parser::Externals>,
    namespaces: Arc<Bindings>,
}
impl Query {
    pub fn xpath(source: &str) -> Result<Self, Error> {
        StaticContext::default().compile(Language::XPath, source)
    }
    pub fn xquery(source: &str) -> Result<Self, Error> {
        StaticContext::default().compile(Language::XQuery, source)
    }
    pub fn evaluate<'a>(&self, context: &DynamicContext<'a>) -> Result<Sequence<'a>, Error> {
        let values = Arc::default();
        let context = self.prepare(context, &values)?;
        let mut items = self.eval(&self.expr, &context, &mut Vec::new())?;
        if let Some(graph) = context.module.as_ref().and_then(|m| m.links.owner.as_ref()) {
            modules::retain(&mut items, graph);
        }
        Ok(items)
    }

    /// Serialize an evaluated sequence with this main module's output parameters.
    pub fn serialize_result(
        &self,
        items: &[Item<'_>],
        context: &DynamicContext<'_>,
    ) -> Result<String, Error> {
        functions::serialize_query(items, self, context, false)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

    // qual:api
    /// Evaluate and serialize using the declared method (XML by default).
    pub fn evaluate_serialized(&self, context: &DynamicContext<'_>) -> Result<String, Error> {
        self.serialize_result(&self.evaluate(context)?, context)
    }

    /// Evaluate with the declared output encoding and byte order mark.
    pub fn evaluate_bytes(&self, context: &DynamicContext<'_>) -> Result<Vec<u8>, Error> {
        functions::serialize_bytes(&self.evaluate(context)?, self, context)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

    // qual:api
    /// Legacy fragment output omits the XML declaration by default.
    pub fn evaluate_xml(&self, context: &DynamicContext<'_>) -> Result<String, Error> {
        functions::serialize_query(&self.evaluate(context)?, self, context, true)
            .map_err(|(code, message)| Error::new(&self.source, self.expr.offset, code, message))
    }

    // External variables are bound by the host after compilation. Check
    // them before any lazy consumer can short-circuit an unbound reference.
    fn prepare<'a>(
        &self,
        context: &DynamicContext<'a>,
        values: &Arc<ErrorValues<'a>>,
    ) -> Result<DynamicContext<'a>, Error> {
        if self.declarations.updating && context.updates.is_none() {
            return Err(Error::new(
                &self.source,
                self.expr.offset,
                XUST0001,
                "use plan_updates for an updating query",
            ));
        }
        let mut base = context.clone();
        base.evaluation = Arc::new(Evaluation {
            xquery: self.language == Language::XQuery,
            error_values: Arc::downgrade(values),
            ..Default::default()
        });
        let mut initialized = None;
        if let Some(decl) = &self.declarations.context_item {
            if !decl.external || base.focus.is_none() {
                let init = decl.initializer.as_ref().ok_or_else(|| {
                    Error::new(
                        &self.source,
                        decl.offset,
                        XPDY0002,
                        "missing external context item",
                    )
                })?;
                // The initializer has no focus. Globals it references are
                // evaluated in this environment before the final focus exists.
                base.focus = None;
                let initial = self.prepare_modules(&base, None)?;
                let mut items = self.eval(init, &initial, &mut vec![])?;
                if items.len() != 1 {
                    return Err(Error::new(
                        &self.source,
                        decl.offset,
                        XPTY0004,
                        "expected one context item",
                    ));
                }
                if let Some(graph) = initial.module.as_ref().and_then(|m| m.links.owner.as_ref()) {
                    modules::retain(&mut items, graph);
                }
                initialized = initial.module;
                base.focus = items.pop().map(|item| (item, 1, 1));
            } else if let Some((item, _, _)) = base.focus.take() {
                base.focus = Some((item, 1, 1));
            }
        }
        for unit in std::iter::once(self).chain(self.libraries.iter()) {
            if let Some(decl) = &unit.declarations.context_item {
                let (item, _, _) = base.focus.as_ref().ok_or_else(|| {
                    Error::new(&unit.source, decl.offset, XPDY0002, "missing context item")
                })?;
                if !decl.required.matches(std::slice::from_ref(item)) {
                    return Err(Error::new(
                        &unit.source,
                        decl.offset,
                        XPTY0004,
                        "context item does not match declared type",
                    ));
                }
            }
        }
        self.prepare_modules(&base, initialized)
    }
    fn prepare_modules<'a>(
        &self,
        base: &DynamicContext<'a>,
        initial: Option<Arc<Module<'a>>>,
    ) -> Result<DynamicContext<'a>, Error> {
        if self.libraries.is_empty() {
            let mut links = modules::Links::default();
            links.initial = initial;
            return self.prepare_unit(base, links, false);
        }
        let graph = Arc::new(modules::Libraries::new());
        let mut modules = Vec::new();
        for (id, lib) in self.libraries.iter().enumerate() {
            let mut links = modules::Links::weak(&graph);
            links.initial = initial.as_ref().and_then(|m| m.links.get(id));
            let ctx = lib.prepare_unit(base, links, true)?;
            if let Some(module) = ctx.module {
                modules.push(module);
            }
        }
        let _ = graph.set(modules);
        let mut links = modules::Links::root(graph);
        links.initial = initial;
        self.prepare_unit(base, links, true)
    }

    fn prepare_unit<'a>(
        &self,
        context: &DynamicContext<'a>,
        links: modules::Links<'a>,
        linked: bool,
    ) -> Result<DynamicContext<'a>, Error> {
        for (name, offset) in &self.declarations.required_externals {
            if !context.variables.contains_key(name) {
                return Err(Error::new(
                    &self.source,
                    *offset,
                    XPDY0002,
                    "missing external variable",
                ));
            }
        }
        for (name, offset) in self.externals.iter() {
            if !context.variables.contains_key(name) {
                return Err(Error::new(
                    &self.source,
                    *offset,
                    XPST0008,
                    "unbound variable",
                ));
            }
        }
        let mut ctx = context.clone();
        ctx.base_uri = self.base_uri.clone();
        // A host value may initialize a declared external in its defining
        // module, but cannot override an imported binding in the caller.
        for name in self
            .declarations
            .imported_variables
            .keys()
            .chain(self.declarations.globals.iter().map(|(name, _)| name))
        {
            if ctx.variables.contains_key(name) {
                Arc::make_mut(&mut ctx.variables).remove(name);
            }
        }
        if linked
            || !self.declarations.functions.is_empty()
            || !self.declarations.globals.is_empty()
        {
            // Each initializer captures the preceding bindings. Never store a
            // closure in its own environment, even for recursive functions.
            let complete = Arc::new(OnceLock::new());
            let module = |ctx: &DynamicContext<'a>| {
                Arc::new(Module {
                    links: links.clone(),
                    query: self.clone(),
                    globals: ctx.variables.clone(),
                    complete: complete.clone(),
                    focus: ctx.focus.clone(),
                    resolving: vec![],
                })
            };
            for (name, expr) in &self.declarations.globals {
                ctx.module = Some(module(&ctx));
                let value = links
                    .initial
                    .as_ref()
                    .and_then(|m| m.globals.get(name))
                    .filter(|v| v.initialized_global())
                    .cloned()
                    .unwrap_or_else(|| {
                        if self.declarations.external_names.contains(name)
                            && let Some(host) = context.variables.get(name)
                        {
                            let mut supplied = ctx.clone();
                            Arc::make_mut(&mut supplied.variables)
                                .insert(name.clone(), host.clone());
                            Stored::global(self, expr, &supplied)
                        } else {
                            Stored::global(self, expr, &ctx)
                        }
                    });
                Arc::make_mut(&mut ctx.variables).insert(name.clone(), value);
            }
            let final_module = module(&ctx);
            // A weak backlink lets early function items see the final globals
            // without keeping their own initializer alive.
            let _ = complete.set(Arc::downgrade(&final_module));
            ctx.module = Some(final_module);
        }
        Ok(ctx)
    }

    fn eval<'a: 'q, 'q>(
        &'q self,
        expr: &'q Expr,
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
    ) -> Result<Sequence<'a>, Error> {
        let error = |code, msg: &str| Error::new(&self.source, expr.offset, code, msg);
        let focus = || {
            ctx.focus
                .as_ref()
                .ok_or_else(|| error(XPDY0002, "absent context item"))
        };
        let atomic = match &expr.kind {
            Kind::Update(_, op) => {
                self.collect_update(op, &ctx.capture(locals))?;
                return Ok(vec![]);
            }
            Kind::Validate(mode, operand) => {
                let input = self.eval(operand, ctx, locals)?;
                return mode
                    .evaluate(&self.schemas, &input)
                    .map(|node| vec![Item::Node(node)])
                    .map_err(|(code, msg)| error(code, &msg));
            }
            Kind::Literal(a) => a.clone(),
            Kind::StringConstructor(parts) => {
                let mut result = String::new();
                let captured = ctx.capture(locals);
                for part in parts {
                    if let Some(text) = self.simple_content(part, &captured)? {
                        result.push_str(&text);
                    }
                }
                Atomic::String(result)
            }
            Kind::Computed(c) => return self.computed(c, expr.offset, &ctx.capture(locals)),
            Kind::Direct(node) => return self.construct(node, ctx, locals),
            Kind::Context => return Ok(vec![focus()?.0.clone()]),
            Kind::Variable(_)
            | Kind::ExternalDefault(..)
            | Kind::Transform(_)
            | Kind::Control(_)
            | Kind::If { .. }
            | Kind::Flwor(..)
            | Kind::For(..)
            | Kind::Let(..)
            | Kind::Sequence(_)
            | Kind::Filter(..) => {
                return self.stream(expr, ctx, locals)?.materialize(self, expr);
            }
            Kind::Quantified(every, binding, source, body) => {
                let mut result = *every;
                for item in self.stream(source, ctx, locals)? {
                    binding.bind((1, vec![item?]), locals, &self.source, source.offset)?;
                    let test = self.eval(body, ctx, locals);
                    locals.pop();
                    result = effective_boolean(&test?)
                        .ok_or_else(|| error(FORG0006, "invalid quantified expression"))?;
                    if result != *every {
                        break;
                    }
                }
                Atomic::Boolean(result)
            }
            Kind::Lookup(input, key) => {
                let values = self.eval(input, ctx, locals)?;
                // Computed keys use the surrounding focus, even with multiple inputs.
                let keys = key
                    .as_ref()
                    .map(|k| self.eval(k, ctx, locals))
                    .transpose()?;
                return functions::collections::select(&values, keys.as_deref())
                    .map_err(|(code, msg)| error(code, msg));
            }
            Kind::Array(items, curly) => {
                let mut v = vec![];
                for item in items {
                    let seq = self.eval(item, ctx, locals)?;
                    if *curly {
                        v.extend(seq.into_iter().map(|x| vec![x]))
                    } else {
                        v.push(seq)
                    }
                }
                return Ok(vec![Item::Function(FunctionItem::array(v))]);
            }
            Kind::Map(pairs) => {
                let mut m = vec![];
                for (k, v) in pairs {
                    let key = operators::single(&self.eval(k, ctx, locals)?)
                        .map_err(|(c, m)| error(c, m))?
                        .ok_or_else(|| error(XPTY0004, "empty map key"))?;
                    if functions::collections::position(&m, &key)
                        .map_err(|(c, m)| error(c, m))?
                        .is_some()
                    {
                        return Err(error(XQDY0137, "duplicate map key"));
                    }
                    m.push((key, self.eval(v, ctx, locals)?))
                }
                return Ok(vec![Item::Function(FunctionItem::map(m))]);
            }
            Kind::Path(start, steps) => {
                let input = match start {
                    parser::Start::Input(e) => self.eval(e, ctx, locals)?,
                    parser::Start::Focus => {
                        let Item::Node(n) = &focus()?.0 else {
                            return Err(error(XPTY0020, "axis requires a node context"));
                        };
                        vec![Item::Node(n.clone())]
                    }
                    parser::Start::Root => {
                        let Item::Node(n) = &focus()?.0 else {
                            return Err(error(XPTY0020, "path requires a node"));
                        };
                        if n.root_pre() != 0 {
                            return Err(error(XPDY0050, "root is not a document node"));
                        }
                        vec![Item::Node(n.at(0))]
                    }
                };
                return self.steps(input, steps, ctx, locals, expr.offset);
            }
            Kind::Unary(negative, e) => {
                let items = self.eval(e, ctx, locals)?;
                return operators::unary(*negative, items).map_err(|(code, msg)| error(code, msg));
            }
            Kind::ComputedStep {
                input,
                step,
                intermediate,
            } => {
                let a = self.eval(input, ctx, locals)?;
                if a.iter().any(|v| !matches!(v, Item::Node(_))) {
                    return Err(error(XPTY0019, "path requires nodes"));
                }
                // The step sees the original focus positions, including duplicates.
                // Only node results are sorted and deduplicated below.

                let mut nested = ctx.clone();
                let size = a.len();
                let mut out = vec![];
                for (i, item) in a.into_iter().enumerate() {
                    nested.focus = Some((item, i + 1, size));
                    out.extend(self.eval(step, &nested, locals)?);
                }
                if *intermediate && out.iter().any(|v| !matches!(v, Item::Node(_))) {
                    return Err(error(XPTY0019, "intermediate path step requires nodes"));
                }
                if out.iter().any(|v| matches!(v, Item::Node(_))) {
                    if !out.iter().all(|v| matches!(v, Item::Node(_))) {
                        return Err(error(XPTY0018, "mixed node and non-node path results"));
                    }
                    axes::normalize(&mut out)
                }
                return Ok(out);
            }
            Kind::Binary(op, left, right) => {
                if matches!(op.as_str(), "to" | "!") {
                    return self.stream(expr, ctx, locals)?.materialize(self, expr);
                }
                if matches!(op.as_str(), "=" | "!=" | "<" | "<=" | ">" | ">=") {
                    let a = self.stream(left, ctx, locals)?;
                    let b = self.stream(right, ctx, locals)?;
                    let result =
                        self.general_compare(op, a, b, ctx.implicit_timezone, expr.offset)?;
                    return Ok(vec![Item::Atomic(Atomic::Boolean(result))]);
                }
                if matches!(op.as_str(), "+" | "-") {
                    // Walk the left spine without regrouping floating-point operations.
                    let mut terms = Vec::new();
                    let mut head = expr;
                    while let Kind::Binary(op, l, r) = &head.kind {
                        if !matches!(op.as_str(), "+" | "-") {
                            break;
                        }
                        terms.push((op, r, head.offset));
                        head = l;
                    }
                    let mut value = self.eval(head, ctx, locals)?;
                    for (op, r, offset) in terms.into_iter().rev() {
                        let rhs = self.eval(r, ctx, locals)?;
                        value = operators::binary(
                            op,
                            value,
                            rhs,
                            ctx.implicit_timezone,
                            &self.collation,
                        )
                        .map_err(|(code, msg)| Error::new(&self.source, offset, code, msg))?;
                    }
                    return Ok(value);
                }
                let a = self.eval(left, ctx, locals)?;
                if matches!(op.as_str(), "and" | "or") {
                    let first = effective_boolean(&a)
                        .ok_or_else(|| error(FORG0006, "invalid boolean operand"))?;
                    let result = if first == (op == "or") {
                        first
                    } else {
                        effective_boolean(&self.eval(right, ctx, locals)?)
                            .ok_or_else(|| error(FORG0006, "invalid boolean operand"))?
                    };
                    Atomic::Boolean(result)
                } else {
                    let b = self.eval(right, ctx, locals)?;
                    return operators::binary(op, a, b, ctx.implicit_timezone, &self.collation)
                        .map_err(|(code, msg)| error(code, msg));
                }
            }
            Kind::Type(op, arg) => {
                let values = self.eval(arg, ctx, locals)?;
                return op
                    .apply(values, &self.namespaces)
                    .map_err(|(code, msg)| error(code, msg));
            }
            Kind::Constructor(target, arg) => {
                let values = self.eval(arg, ctx, locals)?;
                return types::cast(values, target, true, &self.namespaces)
                    .map_err(|code| error(code, &format!("cannot construct xs:{target}")));
            }
            Kind::Inline(definition) => {
                return Ok(vec![Item::Function(FunctionItem::closure(
                    definition, self, ctx, locals,
                ))]);
            }
            Kind::Reference(name, arity) => {
                return Ok(vec![Item::Function(FunctionItem::new(
                    name,
                    *arity,
                    &self.collation,
                    &self.namespaces,
                    &self.formats,
                    ctx,
                ))]);
            }
            Kind::UpdatingInvoke(..) | Kind::Invoke(..) => {
                return self.stream(expr, ctx, locals)?.materialize(self, expr);
            }
            Kind::Call(name, args) => {
                if lazy::handles(name) {
                    return self.stream(expr, ctx, locals)?.materialize(self, expr);
                }
                let values = args
                    .iter()
                    .map(|arg| self.eval(arg, ctx, locals))
                    .collect::<Result<Vec<_>, _>>()?;
                return functions::invoke(
                    name,
                    values,
                    ctx,
                    &self.collation,
                    &self.namespaces,
                    &self.formats,
                    (&self.source, expr.offset),
                );
            }
        };
        Ok(vec![Item::Atomic(atomic)])
    }
}

/// XPath effective boolean value, or None when the sequence has no defined EBV.
pub fn effective_boolean(items: &[Item<'_>]) -> Option<bool> {
    Some(match items {
        [] => false,
        [Item::Node(_), ..] => true,
        [Item::Atomic(a)] => match a.primitive() {
            Atomic::String(s) | Atomic::UntypedAtomic(s) => !s.is_empty(),
            Atomic::Boolean(b) => *b,
            Atomic::Integer(n) => *n != 0,
            Atomic::BigInteger(n) => n != &BigInt::ZERO,
            Atomic::Decimal(n) => !n.is_zero(),
            Atomic::Double(n) => *n != ZERO_F64 && !n.is_nan(),
            Atomic::QName(_) | Atomic::Schema(_) => return None,
        },
        _ => return None,
    })
}

impl Document {
    // qual:api
    /// Evaluate the shared typed XPath subset against this snapshot.
    pub fn query_typed(&self, source: &str) -> Result<Sequence<'_>, Error> {
        Query::xpath(source)?.evaluate(&DynamicContext::document(self))
    }
}

// Share the evaluator's lexical conversions and typed value comparisons with XSD.
pub(crate) fn schema_value(
    local: &str,
    text: &str,
    ns: &HashMap<String, String>,
) -> Option<Atomic> {
    schema::construct(local, Atomic::String(text.into()), ns)
        .ok()?
        .pop()
}

pub(crate) fn schema_compare(op: &str, left: &Atomic, right: &Atomic) -> bool {
    // Partial calendar types have ordered XSD facets even though XPath
    // does not expose their ordering through lt/gt.
    if let (Atomic::Schema(x), Atomic::Schema(y)) = (left, right)
        && matches!(
            x.name.as_str(),
            "gDay" | "gMonth" | "gMonthDay" | "gYear" | "gYearMonth"
        )
        && x.name == y.name
        && let Ok(order) = schema::temporal::compare("facet", x, y, 0)
    {
        return match op {
            "eq" => order.is_eq(),
            "lt" => order.is_lt(),
            "le" => order.is_le(),
            "gt" => order.is_gt(),
            "ge" => order.is_ge(),
            _ => false,
        };
    }
    operators::compare(
        op,
        left.clone(),
        right.clone(),
        false,
        0,
        &Collation::Codepoint,
    )
    .unwrap_or(false)
}
