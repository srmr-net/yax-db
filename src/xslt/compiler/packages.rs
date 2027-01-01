//! Collect each package's component manifest before assigning names in the
//! executable. A hidden declaration still has to work for its own callers.
use super::*;
use std::{collections::HashSet, sync::Arc};
mod version;
mod visibility;
use Visibility::*;
use modules::Modules;
use visibility::{Rules, Visibility};

/// One library package supplied by the host. Versions are XSLT package versions.
pub struct PackageSource<'a> {
    pub name: &'a str,
    pub version: &'a str,
    pub xml: &'a str,
}
pub(super) fn version(s: &str) -> Result<()> {
    version::parse(s).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct Symbol(&'static str, QName, usize);
fn unnamed() -> QName {
    QName {
        uri: String::new(),
        local: String::new(),
    }
}
fn original() -> QName {
    QName {
        uri: XSL.into(),
        local: "original".into(),
    }
}
impl Symbol {
    fn order(&self) -> (&str, &str, &str, usize) {
        (self.0, &self.1.uri, &self.1.local, self.2)
    }
    fn internal(&self, id: usize) -> QName {
        QName {
            uri: format!("urn:yax-db:package:{id}:{}", self.1.uri),
            local: if self.1.local.is_empty() {
                "#unnamed".into()
            } else {
                self.1.local.clone()
            },
        }
    }
}
#[derive(Debug, Clone, Default)]
pub(crate) struct PackageScope {
    overridden: Option<QName>,
    targets: HashMap<Symbol, QName>,
    declarations: HashMap<Symbol, QName>,
    visible: HashSet<Symbol>,
    pub(crate) functions: Arc<HashSet<(QName, usize)>>,
    explicit: bool,
    declared_modes: bool,
    pub(super) id: usize,
}
impl PackageScope {
    pub(super) fn has_set(&self, name: &QName) -> bool {
        self.targets
            .iter()
            .any(|(s, q)| s.0 == "attribute-set" && q == name)
    }
    pub(crate) fn target(&self, kind: &'static str, name: &QName, n: usize) -> QName {
        let symbol = Symbol(kind, name.clone(), n);
        if let Some(target) = self.targets.get(&symbol) {
            return target.clone();
        }
        // An unresolved reference in a library must never bind to a
        // declaration contributed later by its caller.
        if self.id != 0 {
            symbol.internal(self.id)
        } else {
            name.clone()
        }
    }
    pub(crate) fn public(&self, kind: &'static str, name: &QName, n: usize) -> bool {
        self.visible.contains(&Symbol(kind, name.clone(), n))
    }
    pub(crate) fn entry(&self, kind: &'static str, name: &QName) -> bool {
        self.public(kind, name, 0)
            || !self.explicit && !self.targets.contains_key(&Symbol(kind, name.clone(), 0))
    }
}
impl Element<'_> {
    pub(super) fn overridden(&self) -> Option<&QName> {
        self.package_scope()?.overridden.as_ref()
    }
    pub(super) fn package_scope(&self) -> Option<&Arc<PackageScope>> {
        self.filter
            .originals
            .iter()
            .find(|(r, _)| r.contains(&self.pre))
            .map(|(_, s)| s)
            .or(self.filter.scope.as_ref())
    }
    pub(super) fn component(self, kind: &'static str, name: QName, n: usize) -> QName {
        self.package_scope()
            .map(|s| s.target(kind, &name, n))
            .unwrap_or(name)
    }
    pub(super) fn declared(self, kind: &'static str, name: QName, n: usize) -> QName {
        let sym = Symbol(kind, name.clone(), n);
        if let Some(q) = self.package_scope().and_then(|s| s.declarations.get(&sym)) {
            return q.clone();
        }
        self.component(kind, name, n)
    }
    pub(super) fn package_mode(self, mode: Mode) -> Result<Mode> {
        let Some(scope) = self.package_scope() else {
            return Ok(mode);
        };
        let key = Symbol("mode", mode.clone().unwrap_or_else(unnamed), 0);
        if let Some(q) = scope.targets.get(&key) {
            return Ok((!q.local.is_empty()).then(|| q.clone()));
        }
        if scope.declared_modes
            && (mode.is_some()
                || !matches!(self.name().local, "package" | "stylesheet" | "transform"))
        {
            return Err(error("XTSE3085", "undeclared mode"));
        }
        if scope.id != 0 {
            return Ok(Some(key.internal(scope.id)));
        }
        Ok(mode)
    }
    fn symbol(self) -> Result<Option<Symbol>> {
        let kind = match self.name().local {
            "variable" | "param" => "variable",
            "mode" => "mode",
            "attribute-set" => "attribute-set",
            "template" if self.attr("name").is_some() => "template",
            "function" => {
                let (q, n) = self.function_key()?;
                return Ok(Some(Symbol("function", q, n)));
            }
            _ => return Ok(None),
        };
        let name = if kind == "mode" && self.attr("name").is_none() {
            unnamed()
        } else {
            self.declaration_name()?
        };
        Ok(Some(Symbol(kind, name, 0)))
    }
}

struct Unit {
    graph: Modules,
    components: HashMap<Symbol, Visibility>,
    uses: Vec<Use>,
    explicit: bool,
    declared_modes: bool,
    id: usize,
}
struct Use {
    child: Unit,
    accepted: HashSet<Symbol>,
    overrides: HashMap<Symbol, (usize, usize)>,
}
struct Linker<'a, F> {
    library: &'a [PackageSource<'a>],
    resolve: &'a F,
    parameters: &'a HashMap<QName, Vec<Atomic>>,
    path: Vec<(String, version::Version)>,
    count: usize,
}
pub(super) fn link(
    graph: &mut Modules,
    library: &[PackageSource<'_>],
    resolve: &impl Fn(&str) -> Option<String>,
    parameters: &HashMap<QName, Vec<Atomic>>,
    empty: &Declarations,
) -> Result<()> {
    let root = graph.files[0].root(empty);
    if root.name().local != "package"
        && !graph.levels.iter().flat_map(|l| &l.entries).any(|&(i, p)| {
            let e = graph.files[i].element(p, empty);
            matches!(
                e.name().local,
                "use-package" | "expose" | "override" | "accept"
            ) || e.attr("visibility").is_some()
        })
    {
        return Ok(());
    }
    let mut linker = Linker {
        library,
        resolve,
        parameters,
        path: vec![],
        count: 0,
    };
    let unit = linker.build(std::mem::take(graph), empty)?;
    if unit.components.values().any(|v| *v == Abstract) {
        return Err(error("XTSE3080", "unresolved abstract component"));
    }
    unit.emit(graph, HashMap::new(), HashMap::new())?;
    Ok(())
}
impl<F: Fn(&str) -> Option<String>> Linker<'_, F> {
    fn build(&mut self, mut graph: Modules, empty: &Declarations) -> Result<Unit> {
        let id = self.count;
        self.count += 1;
        if self.count > 512 || self.path.len() > 64 {
            return Err(unsupported("package graph limit"));
        }
        let root = graph.files[0].root(empty);
        let explicit = root.name().local == "package";
        let declared_modes =
            explicit && (root.attr("declared-modes").is_none() || root.flag("declared-modes")?);
        let name = root.attr("name").unwrap_or("").trim();
        let identity = (
            name.to_owned(),
            version::parse(root.attr("package-version").unwrap_or("1"))?,
        );
        if !name.is_empty() && self.path.contains(&identity) {
            return Err(error("XTSE3005", name));
        }
        self.path.push(identity);
        let mut locals = HashMap::new();
        let mut exposures = vec![];
        let mut parameters = HashSet::new();
        let mut local_modes = HashSet::new();
        let mut uses = vec![];
        let mut overridden = HashSet::new();
        let last = graph.levels.len() - 1;
        for (level, l) in graph.levels.iter_mut().enumerate() {
            for (file, pre) in std::mem::take(&mut l.entries) {
                let e = graph.files[file].element(pre, empty);
                match e.name().local {
                    "expose" => {
                        exposures.push(e);
                        continue;
                    }
                    "accept" | "override" => {
                        return Err(error("XTSE0010", "misplaced package declaration"));
                    }
                    "use-package" => {
                        if level != last {
                            return Err(error("XTSE3008", "use-package in imported module"));
                        }
                        e.check(&["name", "package-version"])?;
                        let dep = e.require("name")?.trim();
                        let source = version::select(
                            self.library,
                            dep,
                            e.attr("package-version").unwrap_or("*"),
                        )?;
                        let env = Declarations::default();
                        let sub = Modules::load(
                            source.xml,
                            source.name,
                            self.resolve,
                            &env,
                            self.parameters,
                        )?;
                        let other = sub.files[0].root(&env);
                        if other.name().local != "package"
                            || other.attr("name").map(str::trim) != Some(dep)
                            || version::parse(other.attr("package-version").unwrap_or("1"))?
                                != version::parse(source.version)?
                        {
                            return Err(error("XTSE3000", dep));
                        }
                        let child = self.build(sub, &env)?;
                        let mut accepts = Rules::default();
                        let mut overrides = HashMap::new();
                        for p in e.content() {
                            let a = graph.files[file].element(p, empty);
                            match a.doc.name(p).filter(|n| n.uri == XSL).map(|n| n.local) {
                                Some("accept") => {
                                    accepts.add(a, child.components.keys().cloned(), true)?
                                }
                                Some("override") => {
                                    a.check(&[])?;
                                    for o in a.content() {
                                        let b = graph.files[file].element(o, empty);
                                        if !b.doc.name(o).is_some_and(|n| n.uri == XSL) {
                                            return Err(error("XTSE0010", "invalid override"));
                                        }
                                        if b.name().local == "template" && b.attr("match").is_some()
                                        {
                                            let end = o + b.doc.table().records()[o].subtree_size()
                                                as usize;
                                            if (o + 1..end).any(|i| {
                                                !b.filter.removed.contains(&i)
                                                    && b.doc.name(i).is_some_and(|n| {
                                                        n.uri == XSL && n.local == "apply-imports"
                                                    })
                                            }) {
                                                return Err(error(
                                                    "XTSE3460",
                                                    "apply-imports in override",
                                                ));
                                            }
                                            for token in b
                                                .attr("mode")
                                                .unwrap_or("#default")
                                                .split_ascii_whitespace()
                                            {
                                                if matches!(token, "#all" | "#unnamed") {
                                                    return Err(error("XTSE3440", token));
                                                }
                                                let mode = b
                                                    .mode(token)?
                                                    .ok_or_else(|| error("XTSE3440", token))?;
                                                if child.components.get(&Symbol("mode", mode, 0))
                                                    != Some(&Public)
                                                {
                                                    return Err(error("XTSE3060", token));
                                                }
                                            }
                                        }
                                        if let Some(sym) = b.symbol()? {
                                            if sym.0 == "mode" {
                                                return Err(error(
                                                    "XTSE0010",
                                                    "mode declaration in override",
                                                ));
                                            }
                                            let prior = child
                                                .components
                                                .get(&sym)
                                                .ok_or_else(|| error("XTSE3058", &sym.1.local))?;
                                            if !matches!(prior, Public | Abstract) {
                                                return Err(error("XTSE3060", &sym.1.local));
                                            }
                                            if locals.contains_key(&sym)
                                                || !overridden.insert(sym.clone())
                                            {
                                                return Err(error("XTSE3055", &sym.1.local));
                                            }
                                            locals.insert(
                                                sym.clone(),
                                                b.attr("visibility")
                                                    .map(Visibility::parse)
                                                    .transpose()?,
                                            );
                                            overrides.insert(sym, (file, o));
                                        } else if b.name().local != "template" {
                                            return Err(error(
                                                "XTSE0010",
                                                "invalid override component",
                                            ));
                                        }
                                        l.entries.push((file, o));
                                    }
                                }
                                _ => return Err(error("XTSE0010", "invalid use-package child")),
                            }
                        }
                        accepts.check_arities()?;
                        let mut accepted = HashSet::new();
                        let mut exports = vec![];
                        // Report the same conflict even when multiple components collide.
                        let mut candidates: Vec<_> = child.components.iter().collect();
                        candidates.sort_by(|a, b| a.0.order().cmp(&b.0.order()));
                        for (sym, &vis) in candidates {
                            let v = accepts.accept(sym, vis, overrides.contains_key(sym))?;
                            if overrides.contains_key(sym) {
                                accepted.insert(sym.clone());
                                continue;
                            }
                            if v != Hidden {
                                accepted.insert(sym.clone());
                                exports.push((sym.clone(), v));
                            }
                        }
                        uses.push((
                            Use {
                                child,
                                accepted,
                                overrides,
                            },
                            exports,
                        ));
                        continue;
                    }
                    _ => (),
                }
                if e.name().local == "template" && e.attr("match").is_some() {
                    for token in e
                        .attr("mode")
                        .unwrap_or("#default")
                        .split_ascii_whitespace()
                    {
                        if token != "#all"
                            && let Some(name) = e.mode(token)?
                        {
                            local_modes.insert(Symbol("mode", name, 0));
                        }
                    }
                }
                if let Some(sym) = e.symbol()? {
                    if e.name().local == "param" {
                        parameters.insert(sym.clone());
                    }
                    if overridden.contains(&sym) {
                        return Err(error("XTSE3055", &sym.1.local));
                    }
                    let vis = if e.name().local == "param" {
                        Some(Public)
                    } else {
                        e.attr("visibility").map(Visibility::parse).transpose()?
                    };
                    if sym.0 == "mode"
                        && (sym.1.local.is_empty() && matches!(vis, Some(Public | Final))
                            || vis == Some(Abstract))
                    {
                        return Err(error("XTSE0020", "invalid mode visibility"));
                    }
                    if vis == Some(Abstract)
                        && (e.attr("select").is_some()
                            || e.content().any(|p| {
                                !e.doc
                                    .name(p)
                                    .is_some_and(|n| n.uri == XSL && n.local == "param")
                            }))
                    {
                        return Err(error("XTSE0010", "abstract component has content"));
                    }
                    locals.insert(sym, vis);
                } else if e.attr("visibility").is_some() {
                    return Err(error(
                        if e.name().local == "template" {
                            "XTSE0500"
                        } else {
                            "XTSE0090"
                        },
                        "visibility requires a named component",
                    ));
                }
                l.entries.push((file, pre));
            }
        }
        let mut expose = Rules::default();
        for e in exposures {
            expose.add(
                e,
                locals.keys().filter(|k| !parameters.contains(*k)).cloned(),
                false,
            )?;
        }
        let mut components = HashMap::new();
        let mut locals: Vec<_> = locals.into_iter().collect();
        locals.sort_by(|a, b| a.0.order().cmp(&b.0.order()));
        for (sym, v) in locals {
            let vis = if !explicit
                && v.is_none()
                && matches!(sym.0, "template" | "mode")
                && !expose.contains(&sym)
            {
                Public
            } else {
                expose.expose(&sym, v)?
            };
            components.insert(sym, vis);
        }
        expose.check_arities()?;
        let mut deps = vec![];
        for (dep, exports) in uses {
            for (sym, v) in exports {
                if local_modes.contains(&sym) || components.insert(sym.clone(), v).is_some() {
                    return Err(error("XTSE3050", sym.1.local));
                }
            }
            deps.push(dep);
        }
        self.path.pop();
        Ok(Unit {
            graph,
            components,
            uses: deps,
            explicit,
            declared_modes,
            id,
        })
    }
}

impl Unit {
    fn emit(
        mut self,
        out: &mut Modules,
        mut targets: HashMap<Symbol, QName>,
        declarations: HashMap<Symbol, QName>,
    ) -> Result<()> {
        let mut scope = PackageScope {
            explicit: self.explicit,
            declared_modes: self.declared_modes,
            id: self.id,
            declarations,
            ..Default::default()
        };
        for (sym, vis) in &self.components {
            let q = targets.entry(sym.clone()).or_insert_with(|| {
                if self.id == 0 {
                    sym.1.clone()
                } else {
                    sym.internal(self.id)
                }
            });
            if matches!(vis, Public | Final) {
                scope.visible.insert(Symbol(sym.0, q.clone(), sym.2));
            }
            if sym.0 == "function" {
                Arc::make_mut(&mut scope.functions).insert((sym.1.clone(), sym.2));
            }
        }
        scope.targets = targets;
        let scope = Arc::new(scope);
        for file in &mut self.graph.files {
            file.filter.scope = Some(scope.clone());
        }
        let offset = out.files.len();
        out.files.extend(self.graph.files);
        for dep in self.uses {
            let mut inherited = HashMap::new();
            for sym in dep.accepted {
                if let Some(name) = scope.targets.get(&sym) {
                    inherited.insert(sym, name.clone());
                }
            }
            let mut originals = HashMap::new();
            for (sym, (i, p)) in dep.overrides {
                let mut local = (*scope).clone();
                let internal = sym.internal(dep.child.id);
                local.overridden = Some(internal.clone());
                originals.insert(sym.clone(), internal.clone());
                let alias = Symbol(sym.0, original(), sym.2);
                if dep.child.components[&sym] != Abstract {
                    local.targets.insert(alias.clone(), internal);
                    if sym.0 == "function" {
                        Arc::make_mut(&mut local.functions).insert((alias.1, sym.2));
                    }
                }
                let file = &mut out.files[offset + i];
                let end = p + file
                    .element(p, &Declarations::default())
                    .doc
                    .table()
                    .records()[p]
                    .subtree_size() as usize;
                file.filter.originals.push((p..end, Arc::new(local)));
            }
            dep.child.emit(out, inherited, originals)?;
        }
        let first = out.levels.len();
        for mut level in self.graph.levels {
            level.first += first;
            for (file, _) in &mut level.entries {
                *file += offset;
            }
            out.levels.push(level);
        }
        Ok(())
    }
}
