//! Link main and library modules by expanded name. Library indices keep the
//! compiled graph acyclic even when two libraries import one another.
use super::{Arc, Error, ErrorCode, FN, HashMap, Language, Module, OnceLock, Query, StaticContext, Stored, functions, parser, update};
use super::ErrorCode::{FORG0002, XPST0008, XPST0017, XQST0034, XQST0049, XQST0059, XQST0088};
use crate::query::{Item, QName};
use std::collections::HashSet;

const MAX_LIBRARY_MODULES: usize = 256;

#[derive(Debug)]
pub(super) struct Import {
    pub namespace: String,
    pub locations: Vec<String>,
    pub offset: usize,
}

type Resolver = dyn Fn(&str, &str) -> Result<String, String> + Send + Sync;
#[derive(Clone, Default)]
pub(super) struct Sources {
    registered: HashMap<String, Vec<(String, Arc<str>)>>,
    resolver: Option<Arc<Resolver>>,
}

impl StaticContext {
    // qual:api
    /// Register an in-memory library for namespace imports. Its absolute
    /// location supplies the static base URI and identifies the module.
    /// Registered sources take precedence over location hints.
    pub fn register_module(
        &mut self,
        namespace: &str,
        location: &str,
        source: &str,
    ) -> Result<(), ErrorCode> {
        iri_string::types::IriAbsoluteStr::new(location).map_err(|_| FORG0002)?;
        if namespace.is_empty() {
            return Err(XQST0088);
        }
        let entries = Arc::make_mut(&mut self.sources)
            .registered
            .entry(namespace.to_owned())
            .or_default();
        entries.retain(|(uri, _)| uri != location);
        entries.push((location.into(), source.into()));
        Ok(())
    }

    /// Resolve an explicit location hint at compile time. The callback gets
    /// the target namespace and absolute URI. No I/O occurs by default.
    pub fn set_module_resolver(
        &mut self,
        resolver: impl Fn(&str, &str) -> Result<String, String> + Send + Sync + 'static,
    ) {
        Arc::make_mut(&mut self.sources).resolver = Some(Arc::new(resolver));
    }

    pub(super) fn link(&self, mut main: Query) -> Result<Query, Error> {
        let mut libraries: Vec<Query> = Vec::new();
        let mut targets: Vec<String> = Vec::new();
        let mut loaded: HashMap<String, usize> = HashMap::new();
        // Breadth-first discovery permits recursive imports without recursive
        // parsing. Resolve names only after all namespace fragments are known.
        let mut cursor = 0;
        while cursor <= libraries.len() {
            let q = if cursor == 0 {
                &main
            } else {
                &libraries[cursor - 1]
            };
            let declarations = q.declarations.clone();
            let source = q.source.clone();
            let base = q.base_uri.clone();
            cursor += 1;
            for import in &declarations.imports {
                let missing = |msg: &str| Error::new(&source, import.offset, XQST0059, msg);
                let ns = &import.namespace;
                let locations = if let Some(entries) = self.sources.registered.get(ns) {
                    entries
                        .iter()
                        .map(|(location, text)| (location.clone(), Some(text.clone())))
                        .collect::<Vec<_>>()
                } else {
                    import
                        .locations
                        .iter()
                        .map(|hint| {
                            functions::resolve_uri(hint, base.as_deref())
                                .map(|uri| (uri, None))
                                .map_err(|_| missing("invalid module location or missing base URI"))
                        })
                        .collect::<Result<Vec<_>, _>>()?
                };
                if locations.is_empty() {
                    return Err(missing(&format!("no library registered for {ns}")));
                }
                for (location, text) in locations {
                    if let Some(&id) = loaded.get(&location) {
                        if targets[id] != *ns {
                            return Err(missing("conflicting target namespaces for library"));
                        }
                        continue;
                    }
                    if libraries.len() >= MAX_LIBRARY_MODULES {
                        return Err(Error::at(
                            &source,
                            import.offset,
                            "library module limit exceeded",
                        ));
                    }
                    let text = match text {
                        Some(text) => text,
                        None => {
                            let resolve = self
                                .sources
                                .resolver
                                .as_ref()
                                .ok_or_else(|| missing("no module resolver configured"))?;
                            resolve(ns, &location)
                                .map_err(|msg| missing(&format!("{location}: {msg}")))?
                                .into()
                        }
                    };
                    // Share host resources, keeping prolog declarations module-local.
                    let mut sc = StaticContext {
                        schema_sources: self.schema_sources.clone(),
                        schema_resolver: self.schema_resolver.clone(),
                        schemas: self.schemas.clone(),
                        ..StaticContext::default()
                    };
                    sc.set_base_uri(&location)
                        .map_err(|_| missing("invalid library URI"))?;
                    let lib = sc
                        .compile_unit(
                            Language::XQuery,
                            text.trim_start_matches('\u{feff}'),
                            Some(ns),
                        )
                        .map_err(|mut e| {
                            e.message = format!("{location}: {}", e.message);
                            e
                        })?;
                    loaded.insert(location, libraries.len());
                    libraries.push(lib);
                    targets.push(ns.clone());
                }
            }
        }
        let mut functions = HashMap::new();
        let mut updating_exports = HashSet::new();
        let mut variables = HashMap::new();
        for (id, lib) in libraries.iter().enumerate() {
            let d = &lib.declarations;
            for key in d
                .functions
                .keys()
                .filter(|k| !d.private_functions.contains(*k))
            {
                if d.functions[key].is_updating() {
                    updating_exports.insert(key.clone());
                }
                if functions.insert(key.clone(), id).is_some() {
                    return Err(Error::new(
                        &lib.source,
                        0,
                        XQST0034,
                        "duplicate exported function",
                    ));
                }
            }
            for (name, expr) in &d.globals {
                if !d.private_variables.contains(name)
                    && variables.insert(name.clone(), id).is_some()
                {
                    return Err(Error::new(
                        &lib.source,
                        expr.offset,
                        XQST0049,
                        "duplicate exported variable",
                    ));
                }
            }
        }
        for (index, q) in std::iter::once(&mut main).chain(&mut libraries).enumerate() {
            let Some(d) = Arc::get_mut(&mut q.declarations) else {
                return Err(Error::at(&q.source, 0, "shared module declarations"));
            };
            // Main is index zero. A same-namespace import exposes sibling
            // libraries, while this unit's own exports are already local.
            let current_library = index.checked_sub(1);
            let visible: HashSet<_> = d.imports.iter().map(|i| i.namespace.as_str()).collect();
            for (key, id) in &functions {
                if Some(*id) != current_library && visible.contains(key.0.uri.as_str()) {
                    if d.functions.contains_key(key) {
                        return Err(Error::new(
                            &q.source,
                            0,
                            XQST0034,
                            "function conflicts with imported declaration",
                        ));
                    }
                    d.imported_functions.insert(key.clone(), *id);
                }
            }
            for (name, id) in &variables {
                if Some(*id) != current_library && visible.contains(name.uri.as_str()) {
                    if d.globals.iter().any(|(n, _)| n == name) {
                        return Err(Error::new(
                            &q.source,
                            0,
                            XQST0049,
                            "variable conflicts with imported declaration",
                        ));
                    }
                    d.imported_variables.insert(name.clone(), *id);
                }
            }
            d.has_updating_functions = d.functions.values().any(|f| f.is_updating())
                || d.imported_functions
                    .keys()
                    .any(|key| updating_exports.contains(key));
            for parser::PendingFunction {
                key,
                offset,
                direct,
            } in d.pending.drain(..)
            {
                if key.0.uri == FN && key.0.local == "put" {
                    d.updating_calls.insert(offset);
                    continue;
                }
                if !d.functions.contains_key(&key) && !d.imported_functions.contains_key(&key) {
                    return Err(Error::new(
                        &q.source,
                        offset,
                        XPST0017,
                        "unknown function or wrong arity",
                    ));
                }
                if direct
                    && d.functions
                        .get(&key)
                        .map_or_else(|| updating_exports.contains(&key), |f| f.is_updating())
                {
                    d.updating_calls.insert(offset);
                }
            }
            Arc::make_mut(&mut q.externals)
                .retain(|(name, _)| !d.imported_variables.contains_key(name));
            if let Some((_, offset)) = q
                .externals
                .iter()
                .find(|(name, _)| index != 0 || visible.contains(name.uri.as_str()))
            {
                return Err(Error::new(
                    &q.source,
                    *offset,
                    XPST0008,
                    "variable is not declared or exported",
                ));
            }
            update::classify(d, &q.expr, &q.source)?;
        }
        main.libraries = libraries.into();
        Ok(main)
    }
}

// Initializers only keep weak links to the graph they live in. A function
// returned to the host keeps the graph alive beyond the main evaluation.
pub(super) type Libraries<'a> = OnceLock<Vec<Arc<Module<'a>>>>;
#[derive(Clone, Default)]
pub(super) struct Links<'a> {
    pub(super) owner: Option<Arc<Libraries<'a>>>,
    dependencies: std::sync::Weak<Libraries<'a>>,
    // Replayed globals may contain closures linked to the initializer graph.
    pub(super) initial: Option<Arc<Module<'a>>>,
}

impl<'a> Links<'a> {
    pub(super) fn root(libraries: Arc<Libraries<'a>>) -> Self {
        Self {
            initial: None,
            dependencies: Arc::downgrade(&libraries),
            owner: Some(libraries),
        }
    }
    pub(super) fn weak(libraries: &Arc<Libraries<'a>>) -> Self {
        Self {
            initial: None,
            dependencies: Arc::downgrade(libraries),
            owner: None,
        }
    }
    pub(super) fn get(&self, id: usize) -> Option<Arc<Module<'a>>> {
        let graph = self.dependencies.upgrade()?;
        graph.get()?.get(id).cloned()
    }
}

impl<'a> Module<'a> {
    pub(super) fn function(self: &Arc<Self>, key: &(QName, usize)) -> Option<Arc<Self>> {
        let d = &self.query.declarations;
        if d.functions.contains_key(key) {
            return Some(self.clone());
        }
        self.links.get(*d.imported_functions.get(key)?)
    }
    pub(super) fn imported_variable(&self, name: &QName) -> Option<Stored<'a>> {
        let id = *self.query.declarations.imported_variables.get(name)?;
        self.links.get(id)?.globals.get(name).cloned()
    }
}

pub(super) fn retain<'a>(items: &mut [Item<'a>], graph: &Arc<Libraries<'a>>) {
    for item in items {
        if let Item::Function(f) = item {
            f.retain_libraries(graph);
        }
    }
}
