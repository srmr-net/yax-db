use super::*;
use std::collections::HashSet;

#[derive(Debug)]
pub(super) struct Binding {
    pub name: QName,
    pub param: bool,
    pub tunnel: bool,
    pub required: bool,
    pub ty: Option<BindingType>,
    pub init: Initializer,
}
#[derive(Debug)]
pub(super) enum Initializer {
    Constant(Vec<Atomic>),
    Empty,
    Select(Query),
    Body(Vec<Instruction>),
}
impl Binding {
    // Static declarations see preceding static bindings only. Store owned
    // atomic values so no catalog document can be retained by the executable.
    pub fn freeze(
        &mut self,
        ctx: &mut DynamicContext<'_>,
        supplied: Option<Vec<Atomic>>,
    ) -> Result<()> {
        let value = if let Some(atoms) = supplied.filter(|_| self.param) {
            self.convert(atoms.into_iter().map(Item::Atomic).collect(), "XTTE0590")?
        } else {
            if self.param && self.mandatory() {
                return Err(error("XTDE0050", &self.name.local));
            }
            let values = match &self.init {
                Initializer::Select(q) => evaluate(q, ctx)?,
                Initializer::Empty if self.ty.is_some() => vec![],
                Initializer::Empty => vec![Item::Atomic(Atomic::String(String::new()))],
                _ => return Err(error("XTSE0010", "invalid static initializer")),
            };
            self.convert(values, if self.param { "XTTE0600" } else { "XTTE0570" })?
        };
        let atoms = value
            .iter()
            .map(|item| match item {
                Item::Atomic(a) => Ok(a.clone()),
                _ => Err(unsupported("non-atomic static binding")),
            })
            .collect::<Result<Vec<_>>>()?;
        ctx.bind(self.name.clone(), value);
        self.init = Initializer::Constant(atoms);
        self.param = false;
        Ok(())
    }

    pub fn mandatory(&self) -> bool {
        self.required
            || (matches!(self.init, Initializer::Empty)
                && self.ty.as_ref().is_some_and(|ty| !ty.allows_empty()))
    }
    pub fn convert<'a>(&self, values: Sequence<'a>, code: &'static str) -> Result<Sequence<'a>> {
        match &self.ty {
            None => Ok(values),
            Some(ty) => ty
                .convert(values)
                .map_err(|_| error(code, format!("type mismatch for ${}", self.name.local))),
        }
    }
}

// Traverse compiled expressions rather than searching XPath source for dollar signs.
// Template calls start fresh local scopes. Literal constructors only extend a scope.
#[derive(Default)]
struct Scope {
    locals: HashSet<QName>,
    free: HashSet<QName>,
}
impl Scope {
    fn query(&mut self, q: &Query) {
        self.free.extend(
            q.external_names()
                .filter(|n| !self.locals.contains(*n))
                .map(|n| {
                    q.package
                        .as_ref()
                        .map_or_else(|| n.clone(), |s| s.target("variable", n, 0))
                }),
        );
    }
    fn segments(&mut self, parts: &[Segment]) {
        for part in parts {
            if let Segment::Expression(q) = part {
                self.query(q)
            }
        }
    }
    fn binding(&mut self, b: &Binding, exe: &Program) -> Result<()> {
        self.initializer(&b.init, exe)
    }
    fn sorts(&mut self, sorts: &[Sort], exe: &Program) -> Result<()> {
        for sort in sorts {
            self.initializer(&sort.key, exe)?;
            if let Some(order) = &sort.order {
                self.segments(order);
            }
            for parts in [
                &sort.lang,
                &sort.data_type,
                &sort.case_order,
                &sort.collation,
                &sort.stable,
            ]
            .into_iter()
            .flatten()
            {
                self.segments(parts);
            }
        }
        Ok(())
    }
    fn initializer(&mut self, init: &Initializer, exe: &Program) -> Result<()> {
        match init {
            Initializer::Select(q) => self.query(q),
            Initializer::Body(body) => self.body(body, exe)?,
            Initializer::Empty | Initializer::Constant(_) => (),
        }
        Ok(())
    }
    fn body(&mut self, body: &[Instruction], exe: &Program) -> Result<()> {
        let saved = self.locals.clone();
        for ins in body {
            match ins {
                Instruction::Abstract => (),
                Instruction::Text(parts) => self.segments(parts),
                Instruction::Sequence(q) => self.query(q),
                Instruction::Choose(branches, fallback) => {
                    for (test, body) in branches {
                        self.query(test);
                        self.body(body, exe)?;
                    }
                    self.body(fallback, exe)?;
                }
                Instruction::AnalyzeString(a) => {
                    self.query(&a.select);
                    self.segments(&a.regex);
                    self.segments(&a.flags);
                    self.body(&a.matching, exe)?;
                    self.body(&a.non_matching, exe)?;
                }
                Instruction::Iterate(it) => {
                    self.query(&it.select);
                    let outer = self.locals.clone();
                    for b in &it.params {
                        self.binding(b, exe)?;
                        self.locals.insert(b.name.clone());
                    }
                    self.body(&it.body, exe)?;
                    self.body(&it.completion, exe)?;
                    self.locals = outer;
                }
                Instruction::NextIteration(args) => {
                    for b in args {
                        self.binding(b, exe)?;
                    }
                }
                Instruction::Break(body) => self.body(body, exe)?,
                Instruction::PerformSort(input, sorts) => {
                    self.initializer(input, exe)?;
                    self.sorts(sorts, exe)?;
                }
                Instruction::Merge(m) => {
                    for source in &m.sources {
                        if let Some(q) = &source.anchors {
                            self.query(q);
                        }
                        self.query(&source.select);
                        self.sorts(&source.keys, exe)?;
                    }
                    self.body(&m.action, exe)?;
                }
                Instruction::ForEach(select, sorts, body)
                | Instruction::Group(select, _, sorts, body) => {
                    self.sorts(sorts, exe)?;
                    if let Instruction::Group(_, group, _, _) = ins {
                        match group.as_ref() {
                            Grouping::Key {
                                query, collation, ..
                            } => {
                                self.query(query);
                                if let Some(v) = collation {
                                    self.segments(v);
                                }
                            }
                            Grouping::Pattern {
                                patterns,
                                predicates,
                                ..
                            } => {
                                for q in predicates {
                                    self.query(q);
                                }
                                for name in patterns.iter().flat_map(|p| p.variables()) {
                                    if !self.locals.contains(name) {
                                        self.free.insert(name.clone());
                                    }
                                }
                            }
                        }
                    }
                    self.query(select);
                    self.body(body, exe)?;
                }
                Instruction::Fork(body)
                | Instruction::Block(body)
                | Instruction::Conditional(body)
                | Instruction::OnEmpty(body)
                | Instruction::OnNonEmpty(body)
                | Instruction::WherePopulated(body)
                | Instruction::Map(body) => self.body(body, exe)?,
                Instruction::MapEntry(entry) => {
                    self.query(&entry.key);
                    self.initializer(&entry.value, exe)?;
                }
                Instruction::Diagnostic(d) => {
                    for q in d.test.iter().chain(&d.select) {
                        self.query(q);
                    }
                    self.segments(&d.terminate);
                    if let Some(code) = &d.code {
                        self.segments(code);
                    }
                    self.body(&d.body, exe)?;
                }
                Instruction::SourceDocument(href, _, _, _, body) => {
                    self.segments(href);
                    self.body(body, exe)?;
                }
                Instruction::Evaluate(d) => {
                    self.query(&d.xpath);
                    for q in [&d.context, &d.namespaces, &d.params].into_iter().flatten() {
                        self.query(q);
                    }
                    self.segments(&d.schema);
                    if let Some(parts) = &d.base {
                        self.segments(parts);
                    }
                    for b in &d.arguments {
                        self.binding(b, exe)?;
                    }
                    if let Some(body) = &d.fallback {
                        self.body(body, exe)?;
                    }
                }
                Instruction::Try(attempt) => {
                    self.body(&attempt.body, exe)?;
                    let outer = self.locals.clone();
                    for name in ["code", "description", "value"]
                        .into_iter()
                        .chain(ERROR_LOCATION_VARS)
                    {
                        self.locals.insert(error_variable(name));
                    }
                    for h in &attempt.handlers {
                        self.body(&h.body, exe)?;
                    }
                    self.locals = outer;
                }
                Instruction::ResultDocument(r) => {
                    if let Some(parts) = &r.format {
                        self.segments(parts);
                    }
                    if let Some((_, parts)) = &r.parameter_document {
                        self.segments(parts);
                    }
                    if let Some(parts) = &r.href {
                        self.segments(parts);
                    }
                    for (_, parts) in &r.properties {
                        self.segments(parts);
                    }
                    for q in &r.maps {
                        if !exe.outputs.resolved.contains_key(q) {
                            return Err(error("XTSE1590", &q.local));
                        }
                    }
                    self.body(&r.body, exe)?;
                }
                Instruction::Number(n) => {
                    for q in n.value.iter().chain(&n.select) {
                        self.query(q);
                    }
                    for name in n.count.iter().chain(&n.from).flat_map(|p| p.variables()) {
                        if !self.locals.contains(name) {
                            self.free.insert(name.clone());
                        }
                    }
                    for parts in [&n.format, &n.start, &n.lang, &n.letter, &n.ordinal] {
                        self.segments(parts);
                    }
                    if let Some((size, sep)) = &n.grouping {
                        self.segments(size);
                        self.segments(sep);
                    }
                }
                Instruction::Value(q, sep) => {
                    self.query(q);
                    self.segments(sep);
                }
                Instruction::Bind(b) => {
                    self.binding(b, exe)?;
                    self.locals.insert(b.name.clone());
                }
                Instruction::Build(c) => {
                    if let Some(q) = &c.select {
                        self.query(q);
                    }
                    self.segments(&c.name);
                    for v in [&c.namespace, &c.separator].into_iter().flatten() {
                        self.segments(v);
                    }
                    self.body(&c.body, exe)?;
                }
                Instruction::Literal(_, attrs, body, _) => {
                    for (_, v) in attrs {
                        self.segments(v);
                    }
                    self.body(body, exe)?;
                }
                Instruction::Apply(select, _, args, sorts) => {
                    self.sorts(sorts, exe)?;
                    if let Some(q) = select {
                        self.query(q);
                    }
                    for b in args {
                        self.binding(b, exe)?;
                    }
                }
                Instruction::Resume(_, args) => {
                    for b in args {
                        self.binding(b, exe)?;
                    }
                }
                Instruction::Call(name, args) => {
                    let id = exe
                        .named
                        .get(name)
                        .ok_or_else(|| error("XTSE0650", &name.local))?;
                    let params = exe.bodies[*id]
                        .iter()
                        .filter_map(|ins| match ins {
                            Instruction::Bind(b) if b.param && !b.tunnel => Some(b),
                            _ => None,
                        })
                        .collect::<Vec<_>>();
                    for b in args {
                        self.binding(b, exe)?;
                        if !b.tunnel && !params.iter().any(|p| p.name == b.name) {
                            return Err(error("XTSE0680", &b.name.local));
                        }
                    }
                    for p in params {
                        if p.required && !args.iter().any(|a| !a.tunnel && a.name == p.name) {
                            return Err(error("XTSE0690", &p.name.local));
                        }
                    }
                }
            }
        }
        self.locals = saved;
        Ok(())
    }
}
impl Program {
    pub(super) fn link_bindings(&self) -> Result<()> {
        let globals: HashSet<_> = self.globals.iter().map(|b| b.name.clone()).collect();
        let check = |scope: Scope| {
            if let Some(n) = scope
                .free
                .iter()
                .filter(|n| !globals.contains(*n))
                .min_by_key(|n| (&n.uri, &n.local))
            {
                return Err(error(
                    "XPST0008",
                    format!("undeclared variable ${}", n.local),
                ));
            }
            Ok(())
        };
        for acc in self.accumulators.values() {
            let mut scope = Scope::default();
            scope.query(&acc.initial);
            check(scope)?;
            for rule in &acc.rules {
                let mut scope = Scope::default();
                scope.locals.insert(value_name());
                scope
                    .free
                    .extend(rule.patterns.iter().flat_map(|p| p.variables().cloned()));
                scope.initializer(&rule.action, self)?;
                check(scope)?;
            }
        }
        for key in self.keys.values() {
            for (patterns, init) in &key.declarations {
                let mut scope = Scope::default();
                scope
                    .free
                    .extend(patterns.iter().flat_map(|p| p.variables().cloned()));
                scope.initializer(init, self)?;
                check(scope)?;
            }
        }
        for function in self.functions.values() {
            let mut scope = Scope::default();
            scope
                .locals
                .extend(function.params.iter().map(|b| b.name.clone()));
            scope.body(&function.body, self)?;
            check(scope)?;
        }
        for body in &self.bodies {
            let mut scope = Scope::default();
            scope.body(body, self)?;
            check(scope)?;
        }
        self.globals.iter().try_for_each(|b| {
            let mut scope = Scope::default();
            scope.binding(b, self)?;
            check(scope)
        })
    }
}
