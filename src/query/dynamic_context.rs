//! Evaluation-time dynamic context, external resources, and bound modules.
use super::{
    Arc, Atomic, Document, ErrorCode, FunctionItem, HashMap, Item, MAX_TIMEZONE_MINUTES,
    NameIndex, Node, OnceLock, QName, Query, Sequence, Stored, Variables, modules, update,
};
use super::ErrorCode::{FOQM0001, FOQM0005, XPTY0004};

// A named function sees the module's globals, never the caller's local bindings.
#[derive(Clone)]
pub(super) struct Module<'a> {
    pub(super) links: modules::Links<'a>,
    pub(super) query: Query,
    pub(super) globals: Variables<'a>,
    pub(super) complete: Arc<OnceLock<std::sync::Weak<Module<'a>>>>,
    pub(super) focus: Option<(Item<'a>, usize, usize)>,
    pub(super) resolving: Vec<QName>,
}

#[derive(Default, Clone)]
pub struct DynamicContext<'a> {
    pub(crate) stylesheet: Option<Arc<crate::xslt::Functions<'a>>>,
    pub(crate) output_uri: Option<String>,
    pub(crate) current: Option<Item<'a>>,
    pub(crate) xslt_errors: std::sync::Weak<ErrorValues<'a>>,
    pub(crate) xslt: bool,
    pub(crate) disable_evaluation: bool,
    pub(crate) captures: Option<Arc<Vec<String>>>,
    pub(crate) merge: Option<Arc<MergeGroup<'a>>>,
    pub(crate) group: Option<Arc<Group<'a>>>,
    pub(super) updates: Option<Arc<std::sync::Mutex<update::Sink<'a>>>>,
    pub(super) module: Option<Arc<Module<'a>>>,
    pub(super) base_uri: Option<Arc<str>>,
    pub(super) resources: Arc<Resources<'a>>,
    pub(super) focus: Option<(Item<'a>, usize, usize)>,
    pub(super) variables: Variables<'a>,
    pub(super) index: Arc<OnceLock<(&'a Document, NameIndex<'a>)>>,
    pub(super) scan_only: bool,
    pub(super) implicit_timezone: i16,
    pub(super) evaluation: Arc<Evaluation<'a>>,
    pub(super) call_depth: usize,
}
#[derive(Debug)]
pub(crate) struct MergeGroup<'a> {
    pub names: Arc<HashMap<String, usize>>,
    pub members: Vec<(usize, Item<'a>)>,
    pub key: Vec<Atomic>,
}
#[derive(Debug)]
pub(crate) struct Group<'a> {
    pub members: Sequence<'a>,
    pub key: Option<Vec<Atomic>>,
}
type DocumentResolver = dyn Fn(&str) -> Result<Node<'static>, ErrorCode> + Send + Sync;
pub(super) type TextResolver = dyn Fn(&str) -> Result<String, ErrorCode> + Send + Sync;
// Error is lifetime independent, but fn:error can carry borrowed nodes.
// Keep payloads in the evaluation and let replayed errors identify them.
pub(crate) struct ErrorValue<'a> {
    pub(crate) token: std::sync::Weak<()>,
    pub(crate) code: Option<Item<'a>>,
    pub(crate) value: Sequence<'a>,
}
pub(crate) type ErrorValues<'a> = std::sync::Mutex<Vec<ErrorValue<'a>>>;
#[derive(Default)]
pub(super) struct Evaluation<'a> {
    pub(super) stylesheet: Option<Arc<crate::xslt::Functions<'a>>>,
    pub(super) xquery: bool,
    pub(super) resolved_documents: std::sync::Mutex<HashMap<String, Result<Node<'a>, ErrorCode>>>,
    pub(super) clock: OnceLock<chrono::DateTime<chrono::Utc>>,
    pub(super) error_values: std::sync::Weak<ErrorValues<'a>>,
}
#[derive(Clone)]
pub(super) struct Collection<'a> {
    pub(super) uris: Vec<String>,
    pub(super) items: Option<Sequence<'a>>,
}

#[derive(Clone)]
pub(super) enum TextResource {
    Text(String),
    Bytes(Arc<[u8]>, Option<String>),
}

impl TextResource {
    pub(super) fn decode(
        &self,
        requested: Option<&str>,
    ) -> Result<std::borrow::Cow<'_, str>, ErrorCode> {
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
pub(super) struct Resources<'a> {
    pub(super) environment: std::collections::BTreeMap<String, String>,
    pub(super) trace: Option<fn(&str, &[Item<'_>])>,
    pub(super) modules: HashMap<String, FunctionItem<'a>>,
    pub(super) stylesheets: HashMap<String, Stylesheet>,
    pub(super) documents: HashMap<String, Node<'a>>,
    pub(super) texts: HashMap<String, TextResource>,
    pub(super) document_resolver: Option<Arc<DocumentResolver>>,
    pub(super) text_resolver: Option<Arc<TextResolver>>,
    pub(super) parameter_resolver: Option<Arc<TextResolver>>,
    pub(super) entity_resolver: Option<Arc<TextResolver>>,
    pub(super) collections: HashMap<String, Collection<'a>>,
}
/// A host-compiled stylesheet with a single principal document result.
pub type Stylesheet = fn(&Node<'_>) -> Result<Document, ErrorCode>;
impl<'a> DynamicContext<'a> {
    pub(crate) fn inherit_resources(&mut self, source:&Self) {
        self.resources=source.resources.clone();
    }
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
        Arc::make_mut(&mut self.resources).document_resolver =
            Some(Arc::new(move |uri| resolver(uri).map(|doc| Node::resolved(doc, uri))));
    }

    // A transformation runs many independent XPath evaluations. Prepare each
    // host document once and share its filtered node identities across them.
    pub(crate) fn prepare_documents(
        &mut self,
        prepare: impl Fn(&Node<'static>) -> Result<Node<'static>, ErrorCode> + Send + Sync + 'static,
    ) {
        let Some(resolve) = self.resources.document_resolver.clone() else { return };
        let cache = std::sync::Mutex::new(HashMap::new());
        Arc::make_mut(&mut self.resources).document_resolver = Some(Arc::new(move |uri| {
            cache.lock().unwrap_or_else(|e| e.into_inner())
                .entry(uri.to_owned()).or_insert_with(|| prepare(&resolve(uri)?)).clone()
        }));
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
