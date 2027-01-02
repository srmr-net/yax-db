use super::*;
mod accumulators;
mod construction;
mod destinations;
mod diagnostics;
mod evaluate;
mod iteration;
mod keys;
mod merge;
pub(crate) use merge::snapshot;
mod number;
mod population;
mod reader;
use destinations::Destinations;
use output::Output;
use serialization::Definition;
use std::sync::Arc;
use templates::Policy;
type Values<'a> = HashMap<QName, Sequence<'a>>;
#[derive(Default, Clone)]
struct Passed<'a> {
    captures: Option<Arc<Vec<String>>>,
    merge: Option<Arc<crate::query::MergeGroup<'a>>>,
    group: Option<Arc<Group<'a>>>,
    ordinary: Arc<Values<'a>>,
    tunnel: Arc<Values<'a>>,
}
// The cache belongs to a transformation. Initializers always see the global
// context item, even when first referenced from a different template focus.
#[derive(Clone)]
pub(super) struct Globals<'s, 'a> {
    // A streamed constructor can supply the completed simple content for
    // one immutable stylesheet expression during its final render.
    header: Option<(&'s Query, Arc<str>)>,
    parameters: &'s dyn Fn(&str) -> Option<String>,
    destinations: Option<std::rc::Rc<Destinations<'a>>>,
    output_uri: Option<String>,
    exe: &'s Executable,
    pub(super) scan: bool,
    initial: Focus<'a>,
    entries: Arc<Entries<'a>>,
    supplied: Arc<Values<'a>>,
}
struct Entries<'a> {
    errors: Arc<crate::query::ErrorValues<'a>>,
    resources: DynamicContext<'a>,
    messages: std::sync::Mutex<Vec<Message>>,
    assertions: bool,
    disable_evaluation: bool,
    accumulators: accumulators::Cache<'a>,
    keys: keys::Cache<'a>,
    variables: HashMap<QName, Global<'a>>,
    memo: std::sync::Mutex<HashMap<QName, Vec<Memo<'a>>>>,
}
struct Memo<'a> {
    args: Vec<Sequence<'a>>,
    result: Sequence<'a>,
}
impl<'a> Memo<'a> {
    fn matches(&self, args: &[Sequence<'a>]) -> bool {
        self.args.len() == args.len()
            && self.args.iter().zip(args).all(|(a, b)| {
                a.len() == b.len()
                    && a.iter().zip(b).all(|(x, y)| match (x, y) {
                        (Item::Atomic(Atomic::Double(a)), Item::Atomic(Atomic::Double(b))) => {
                            a.to_bits() == b.to_bits()
                        }
                        _ => x == y,
                    })
            })
    }
}
struct Global<'a> {
    binding: usize,
    value: std::sync::OnceLock<Sequence<'a>>,
    evaluating: std::sync::atomic::AtomicBool,
}
impl<'s, 'a> Globals<'s, 'a> {
    fn header_text(&self, query: &Query) -> Option<&str> {
        let (field, text) = self.header.as_ref()?;
        std::ptr::eq(*field, query).then_some(text.as_ref())
    }
    fn new(
        exe: &'s Executable,
        initial: Focus<'a>,
        mut supplied: Values<'a>,
        scan: bool,
        assertions: bool,
        disable_evaluation: bool,
        resources: DynamicContext<'a>,
    ) -> Result<Self> {
        let params = Arc::new(supplied.clone());
        let mut entries = HashMap::new();
        for (index, b) in exe.program.globals.iter().enumerate() {
            let value = std::sync::OnceLock::new();
            if b.param {
                if let Some(v) = supplied.remove(&b.name) {
                    value.set(b.convert(v, "XTTE0590")?).unwrap();
                } else if b.mandatory() {
                    return Err(error(
                        if b.required { "XTDE0050" } else { "XTDE0700" },
                        &b.name.local,
                    ));
                }
            }
            entries.insert(
                b.name.clone(),
                Global {
                    binding: index,
                    value,
                    evaluating: Default::default(),
                },
            );
        }
        Ok(Self {
            header: None,
            parameters: &|_| None,
            destinations: None,
            output_uri: None,
            exe,
            initial,
            entries: Arc::new(Entries {
                errors: Default::default(),
                resources,
                messages: Default::default(),
                assertions,
                disable_evaluation,
                accumulators: Default::default(),
                keys: Default::default(),
                variables: entries,
                memo: Default::default(),
            }),
            supplied: params,
            scan,
        })
    }
    fn resolve(&self, name: &QName) -> Result<&Sequence<'a>> {
        let g = self
            .entries
            .variables
            .get(name)
            .ok_or_else(|| error("XPST0008", &name.local))?;
        if let Some(value) = g.value.get() {
            return Ok(value);
        }
        if g.evaluating.swap(true, std::sync::atomic::Ordering::AcqRel) {
            return Err(error(
                "XTDE0640",
                format!("circular variable ${}", name.local),
            ));
        }
        let result = stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            self.exe.binding_value(
                &self.exe.program.globals[g.binding],
                &self.initial,
                self,
                None,
            )
        });
        g.evaluating
            .store(false, std::sync::atomic::Ordering::Release);
        g.value
            .set(result.map_err(|mut e| {
                e.failure.global = true;
                e
            })?)
            .unwrap();
        Ok(g.value.get().unwrap())
    }
    pub(super) fn evaluate(
        &self,
        q: &Query,
        mut ctx: DynamicContext<'a>,
        locals: Option<&Values<'a>>,
    ) -> Result<Sequence<'a>> {
        self.bind(q, &mut ctx, locals)?;
        evaluate(q, &ctx)
    }
    fn bind(
        &self,
        q: &Query,
        ctx: &mut DynamicContext<'a>,
        locals: Option<&Values<'a>>,
    ) -> Result<()> {
        self.environment(ctx, false);
        if let Some(sheet) = ctx.stylesheet.as_mut().and_then(Arc::get_mut) {
            sheet.scope = q.package.clone();
        }
        for name in q.external_names() {
            let value = match locals.and_then(|m| m.get(name)) {
                Some(v) => v,
                None => self.resolve(
                    &q.package
                        .as_ref()
                        .map_or_else(|| name.clone(), |s| s.target("variable", name, 0)),
                )?,
            };
            ctx.bind(name.clone(), value.clone());
        }
        Ok(())
    }
    fn environment(&self, ctx: &mut DynamicContext<'a>, public_only: bool) {
        ctx.xslt = !public_only;
        ctx.disable_evaluation = self.entries.disable_evaluation;
        ctx.xslt_errors = Arc::downgrade(&self.entries.errors);
        ctx.inherit_resources(&self.entries.resources);
        if !self.exe.program.accumulators.is_empty()
            || !self.exe.program.functions.is_empty()
            || !self.exe.program.keys.is_empty()
        {
            ctx.stylesheet = Some(Arc::new(Functions {
                scope: None,
                public_only,
                disable_evaluation: self.entries.disable_evaluation,
                program: self.exe.program.clone(),
                initial: self.initial.clone(),
                entries: Arc::downgrade(&self.entries),
                supplied: self.supplied.clone(),
                scan: self.scan,
            }));
        }
    }
}
// Function items may outlive a transformation. Keep the compiled program and
// input, but never create a strong cycle through a global function value.
pub(crate) struct Functions<'a> {
    scope: Option<Arc<PackageScope>>,
    public_only: bool,
    disable_evaluation: bool,
    program: Arc<Program>,
    entries: std::sync::Weak<Entries<'a>>,
    supplied: Arc<Values<'a>>,
    initial: Focus<'a>,
    scan: bool,
}
impl<'a> Functions<'a> {
    fn globals<'s>(&self, exe: &'s Executable) -> Result<Globals<'s, 'a>> {
        Ok(if let Some(entries) = self.entries.upgrade() {
            Globals {
                header: None,
                parameters: &|_| None,
                destinations: None,
                output_uri: None,
                exe,
                entries,
                initial: self.initial.clone(),
                supplied: self.supplied.clone(),
                scan: self.scan,
            }
        } else {
            Globals::new(
                exe,
                self.initial.clone(),
                (*self.supplied).clone(),
                self.scan,
                false,
                self.disable_evaluation,
                Default::default(),
            )?
        })
    }
    pub(crate) fn available(&self, name: &QName, arity: Option<i64>) -> bool {
        if let Some(scope) = &self.scope {
            return scope
                .functions
                .iter()
                .any(|(q, n)| q == name && arity.is_none_or(|a| a == *n as i64));
        }
        match arity {
            Some(n) => usize::try_from(n).is_ok_and(|n| self.contains(name, n)),
            None => self
                .program
                .functions
                .iter()
                .any(|((q, _), f)| q == name && (!self.public_only || f.public)),
        }
    }
    fn target(&self, name: &QName, arity: usize) -> QName {
        self.scope
            .as_ref()
            .map_or_else(|| name.clone(), |s| s.target("function", name, arity))
    }
    pub(crate) fn contains(&self, name: &QName, arity: usize) -> bool {
        if let Some(scope) = &self.scope {
            return scope.functions.contains(&(name.clone(), arity));
        }
        self.program
            .functions
            .get(&(name.clone(), arity))
            .is_some_and(|f| !self.public_only || f.public)
    }
    pub(crate) fn types(
        &self,
        name: &QName,
        arity: usize,
    ) -> Option<(Vec<Option<&BindingType>>, Option<&BindingType>)> {
        let f = self
            .program
            .functions
            .get(&(self.target(name, arity), arity))?;
        if self.public_only && !f.public {
            return None;
        }
        Some((
            f.params.iter().map(|p| p.ty.as_ref()).collect(),
            f.result.as_ref(),
        ))
    }
    pub(crate) fn call(&self, name: &QName, args: Vec<Sequence<'a>>) -> Result<Sequence<'a>> {
        // Count active calls, including recursion through a saved function item.
        thread_local! { static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) }; }
        struct Call;
        impl Drop for Call {
            fn drop(&mut self) {
                DEPTH.set(DEPTH.get() - 1);
            }
        }
        if DEPTH.get() >= 256 {
            return Err(unsupported("stylesheet function recursion limit"));
        }
        DEPTH.set(DEPTH.get() + 1);
        let _call = Call;
        let name = &self.target(name, args.len());
        let f = &self.program.functions[&(name.clone(), args.len())];
        if f.is_abstract {
            return Err(error("XTDE3052", &name.local));
        }
        let exe = Executable {
            program: self.program.clone(),
        };
        let globals = self.globals(&exe)?;
        let mut locals = Values::new();
        for (param, arg) in f.params.iter().zip(args) {
            locals.insert(param.name.clone(), param.convert(arg, "XPTY0004")?);
        }
        // Compare converted arguments, including node identity. Release the
        // mutex before evaluating the body, which may recurse into this cache.
        let key = f.cache.then(|| {
            f.params
                .iter()
                .map(|p| locals[&p.name].clone())
                .collect::<Vec<_>>()
        });
        if let Some(args) = &key
            && let Some(value) = globals
                .entries
                .memo
                .lock()
                .unwrap()
                .get(name)
                .and_then(|entries| entries.iter().find(|m| m.matches(args)))
        {
            return Ok(value.result.clone());
        }
        let focus = Focus {
            locals: Arc::new(locals),
            item: None,
            current: None,
            passed: Passed::default(),
            mode: None,
            pos: 1,
            size: 1,
            depth: 0,
        };
        let result = exe.nested(&f.body, focus, &globals, true)?;
        let result = match &f.result {
            Some(ty) => ty
                .convert(result)
                .map_err(|_| error("XTTE0780", format!("invalid result type of {}", name.local))),
            None => Ok(result),
        }?;
        if let Some(args) = key
            && (!f.fresh || result.iter().all(|v| matches!(v, Item::Atomic(_))))
        {
            globals
                .entries
                .memo
                .lock()
                .unwrap()
                .entry(name.clone())
                .or_default()
                .push(Memo {
                    args,
                    result: result.clone(),
                });
        }
        Ok(result)
    }
}
impl<'a> Focus<'a> {
    fn evaluate(&self, q: &Query, globals: &Globals<'_, 'a>) -> Result<Sequence<'a>> {
        let ctx = self.context(q, globals)?;
        evaluate(q, &ctx)
    }
    fn context(&self, q: &Query, globals: &Globals<'_, 'a>) -> Result<DynamicContext<'a>> {
        let mut ctx = DynamicContext::default();
        ctx.captures = self.passed.captures.clone();
        ctx.merge = self.passed.merge.clone();
        ctx.group = self.passed.group.clone();
        ctx.current = self.item.clone();
        ctx.output_uri = globals.output_uri.clone();
        ctx.use_indexes(!globals.scan);
        if let Some(item) = &self.item {
            ctx.set_focus(item.clone(), self.pos, self.size)
                .expect("valid selected position");
        }
        globals.bind(q, &mut ctx, Some(&self.locals))?;
        Ok(ctx)
    }
}
#[derive(Clone)]
struct Focus<'a> {
    current: Option<templates::Current>,
    locals: Arc<Values<'a>>,
    passed: Passed<'a>,
    item: Option<Item<'a>>,
    pos: usize,
    size: usize,
    mode: Mode,
    depth: usize,
}
enum Transfer<'a> {
    Done,
    Next(Values<'a>),
    Break,
}
enum Frame<'s, 'a> {
    Dispatch(Focus<'a>, Option<bool>),
    Substrings(&'s AnalyzeString, Box<dyn Iterator<Item = Focus<'a>> + 's>),
    Iterate(
        &'s [Instruction],
        Box<dyn Iterator<Item = Result<Focus<'a>>> + 's>,
    ),
    Body(&'s [Instruction], Focus<'a>),
    End,
    EndStrip,
    Validate(Validation, Box<Output<'a>>),
    EndDocument(Box<Output<'a>>),
}
pub(super) fn string(items: Sequence<'_>, separator: &str) -> Result<String> {
    let mut values = vec![];
    for item in items {
        for value in item
            .atomized_values()
            .map_err(|e| error("FOTY0013", e.to_string()))?
        {
            values.push(value.string_value());
        }
    }
    Ok(values.join(separator))
}
fn expand<'a>(parts: &[Segment], f: &Focus<'a>, globals: &Globals<'_, 'a>) -> Result<String> {
    let mut value = String::new();
    for part in parts {
        match part {
            Segment::Text(t) => value.push_str(t),
            Segment::Expression(q) => {
                if let Some(text) = globals.header_text(q) {
                    value.push_str(text);
                } else {
                    value.push_str(&Executable::simple_content(f.evaluate(q, globals)?, " ")?)
                }
            }
        }
    }
    Ok(value)
}
fn select_children<'a>(n: &Node<'a>) -> Vec<Node<'a>> {
    children(n.document(), n.pre()).map(|i| n.at(i)).collect()
}
fn apply<'a>(
    stack: &mut Vec<Frame<'_, 'a>>,
    nodes: Sequence<'a>,
    mode: &Mode,
    depth: usize,
    passed: &Passed<'a>,
) {
    let size = nodes.len();
    for (i, node) in nodes.into_iter().enumerate().rev() {
        stack.push(Frame::Dispatch(
            Focus {
                current: None,
                locals: Default::default(),
                passed: passed.clone(),
                item: Some(node),
                pos: i + 1,
                size,
                mode: mode.clone(),
                depth,
            },
            None,
        ));
    }
}
impl Executable {
    /// Apply the initial mode or named template, borrowing unchanged source trees.
    pub fn transform(&self, source: Node<'_>, options: Options) -> Result<Document> {
        self.transform_optional(Some(source), options)
    }

    /// Check for a named entry point without invoking it.
    pub fn has_template(&self, name: &QName) -> bool {
        self.program.named.contains_key(name)
    }

    /// Run with an absent context item when invoking a source-free named template.
    pub fn transform_optional(
        &self,
        source: Option<Node<'_>>,
        options: Options,
    ) -> Result<Document> {
        self.transform_with_parameters(source, options, Parameters::default())
    }

    /// Bind stylesheet, initial template and tunnel parameters for this invocation.
    pub fn transform_with_parameters<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
    ) -> Result<Document> {
        let ((output, _, _), _) = self.execute(
            source,
            options,
            params,
            Some(true),
            None,
            &|_| None,
            DynamicContext::default(),
        )?;
        output.document()
    }

    /// Deliver the principal result using the stylesheet's build-tree setting
    /// unless the caller explicitly requests a tree or a raw XDM sequence.
    pub fn transform_sequence<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
        build_tree: Option<bool>,
    ) -> Result<Sequence<'a>> {
        Ok(self
            .transform_results(source, options, params, build_tree, None)?
            .principal
            .items)
    }

    /// Collect the principal and secondary results without performing URI I/O.
    /// Without an absolute base, current-output-uri() starts empty and
    /// relative secondary identifiers resolve against memory:/principal.xml.
    pub fn transform_results<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
        build_tree: Option<bool>,
        base_output_uri: Option<&str>,
    ) -> Result<Transformation<'a>> {
        self.transform_results_with_resolver(
            source,
            options,
            params,
            build_tree,
            base_output_uri,
            |_| None,
        )
    }

    /// Resolve serialization parameter documents requested by result-document.
    /// The callback supplies XML and has no role in publishing result URIs.
    pub fn transform_results_with_resolver<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
        build_tree: Option<bool>,
        base_output_uri: Option<&str>,
        resolve: impl Fn(&str) -> Option<String>,
    ) -> Result<Transformation<'a>> {
        self.transform_results_with_resources(
            source,
            options,
            params,
            build_tree,
            base_output_uri,
            resolve,
            DynamicContext::default(),
        )
    }

    /// Supply host-controlled XPath resources alongside the serialization
    /// parameter resolver. Explicit transformation bindings take precedence.
    pub fn transform_results_with_resources<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
        build_tree: Option<bool>,
        base_output_uri: Option<&str>,
        resolve: impl Fn(&str) -> Option<String>,
        resources: DynamicContext<'a>,
    ) -> Result<Transformation<'a>> {
        let ((output, definition, secondary), messages) = self.execute(
            source,
            options,
            params,
            build_tree,
            base_output_uri,
            &resolve,
            resources,
        )?;
        Ok(Transformation {
            messages,
            principal: ResultDocument {
                items: output.value_at(base_output_uri)?,
                definition,
            },
            secondary,
        })
    }

    fn execute<'a>(
        &self,
        source: Option<Node<'a>>,
        options: Options,
        params: Parameters<'a>,
        build_tree: Option<bool>,
        base: Option<&str>,
        resolve: &dyn Fn(&str) -> Option<String>,
        mut resources: DynamicContext<'a>,
    ) -> Result<(destinations::Delivery<'a>, Vec<Message>)> {
        let mode = if options.unnamed_mode {
            None
        } else {
            options
                .initial_mode
                .or_else(|| self.program.default_mode.clone())
        };
        if let Some(scope) = &self.program.package {
            if let Some(name) = &options.initial_template {
                if !scope.entry("template", name) {
                    return Err(error("XTDE0040", &name.local));
                }
            } else if let Some(name) = &mode
                && mode != self.program.default_mode
                && !scope.entry("mode", name)
            {
                return Err(error("XTDE0045", &name.local));
            }
        }
        if !self.program.modes.contains_key(&mode) {
            return Err(error("XTDE0045", "unknown initial mode"));
        }
        let rules = &self.program.whitespace;
        let filter = rules.clone();
        resources.prepare_documents(move |node| {
            filter
                .prepare(node)
                .map(|v| v.root)
                .map_err(|_| crate::query::ErrorCode::FODC0002)
        });
        let view = source.as_ref().map(|n| rules.prepare(n)).transpose()?;
        let selected = source.and_then(|n| view.as_ref()?.select(n));
        let global = match params.global_context {
            Some(n) => match &view {
                Some(v) if v.contains(&n) => v.select(n),
                _ => rules.prepare(&n)?.select(n),
            },
            None => selected.clone(),
        };
        let mut initial = Focus {
            current: None,
            locals: Default::default(),
            passed: Default::default(),
            item: selected.map(Item::Node),
            pos: 1,
            size: 1,
            mode,
            depth: 0,
        };
        let mut global_focus = initial.clone();
        global_focus.item = global.map(Item::Node);
        for (uri, node) in params.documents {
            let node = match &view {
                Some(v) if v.contains(&node) => v.select(node),
                _ => rules.prepare(&node)?.select(node),
            }
            .ok_or_else(|| error("XPTY0004", "missing resource root"))?;
            resources
                .bind_document_node(uri, node)
                .map_err(|_| error("XPTY0004", "expected document node"))?;
        }
        for (uri, bytes) in params.text_resources {
            resources.bind_text_bytes(uri, bytes, None);
        }
        let mut globals = Globals::new(
            self,
            global_focus,
            params.global,
            options.scan,
            options.enable_assertions,
            options.disable_evaluation,
            resources,
        )?;
        // A named template receives a global context, not an initial match selection.
        if options.initial_template.is_none()
            && let Some(Item::Node(node)) = &initial.item
        {
            globals.restrict_accumulators(node, &self.program.modes[&initial.mode].accumulators);
        }
        globals.parameters = resolve;
        let destinations = std::rc::Rc::new(Destinations::new(base, build_tree)?);
        globals.output_uri = base.map(|_| destinations.base.clone());
        globals.destinations = Some(destinations.clone());
        initial.passed = Passed {
            captures: None,
            merge: None,
            group: None,
            ordinary: Arc::new(params.template),
            tunnel: Arc::new(params.tunnel),
        };
        let frame = if let Some(name) = options.initial_template {
            let id = self
                .program
                .named
                .get(&name)
                .ok_or_else(|| error("XTDE0040", name.local))?;
            Frame::Body(&self.program.bodies[*id], initial)
        } else {
            if initial.item.is_none() {
                return Err(error("XTDE0044", "missing initial match selection"));
            }
            Frame::Dispatch(initial, None)
        };
        let def = &self.program.outputs.principal;
        let result = self
            .render_result(frame, &globals, def, build_tree)
            .and_then(|output| destinations.finish(output, def));
        let messages = std::mem::take(&mut *globals.entries.messages.lock().unwrap());
        match result {
            Ok(output) => Ok((output, messages)),
            Err(mut e) => {
                e.messages = messages;
                Err(e)
            }
        }
    }
    fn render_result<'a, 's>(
        &'s self,
        frame: Frame<'s, 'a>,
        globals: &Globals<'_, 'a>,
        def: &Definition,
        build_tree: Option<bool>,
    ) -> Result<Output<'a>> {
        let raw = !build_tree.unwrap_or_else(|| def.build_tree());
        // Implicit sequence normalization is part of serialization. An explicit
        // build-tree request instead uses document construction errors.
        let normalizing = build_tree.is_none() && !def.params.values.contains_key("build-tree");
        if !raw
            && let Some(separator) = def.params.values.get("item-separator")
            && separator != "#absent"
        {
            let items = self.render(frame, globals, true)?.value()?;
            let mut tree = Output::result(false, normalizing);
            for (index, item) in crate::query::flatten_arrays(&items).into_iter().enumerate() {
                if index != 0 {
                    tree.text(separator)?;
                }
                tree.sequence(vec![item])?;
            }
            return Ok(tree);
        }
        let mut output = Output::result(raw, normalizing);
        self.render_into(frame, globals, &mut output)?;
        Ok(output)
    }
    fn bind_local<'a>(
        &self,
        b: &Binding,
        f: &mut Focus<'a>,
        globals: &Globals<'_, 'a>,
    ) -> Result<()> {
        let supplied = if !b.param {
            None
        } else if b.tunnel {
            f.passed.tunnel.get(&b.name)
        } else {
            f.passed.ordinary.get(&b.name)
        };
        let value = self.binding_value(b, f, globals, supplied)?;
        Arc::make_mut(&mut f.locals).insert(b.name.clone(), value);
        Ok(())
    }
    fn binding_value<'a>(
        &self,
        b: &Binding,
        f: &Focus<'a>,
        globals: &Globals<'_, 'a>,
        supplied: Option<&Sequence<'a>>,
    ) -> Result<Sequence<'a>> {
        if let Some(value) = supplied {
            return b.convert(value.clone(), "XTTE0590");
        }
        if b.param && b.mandatory() {
            return Err(error(
                "XTDE0700",
                format!("missing parameter ${}", b.name.local),
            ));
        }
        let value = match &b.init {
            Initializer::Constant(values) => values.iter().cloned().map(Item::Atomic).collect(),
            Initializer::Empty if b.ty.is_some() => vec![],
            Initializer::Empty => vec![Item::Atomic(Atomic::String(String::new()))],
            Initializer::Select(q) => {
                let mut ctx = f.context(q, globals)?;
                ctx.output_uri = None;
                evaluate(q, &ctx)?
            }
            Initializer::Body(body) => self.nested(body, f.clone(), globals, b.ty.is_some())?,
        };
        b.convert(value, if b.param { "XTTE0600" } else { "XTTE0570" })
    }

    fn arguments<'a>(
        &self,
        args: &[Binding],
        f: &Focus<'a>,
        globals: &Globals<'_, 'a>,
    ) -> Result<Passed<'a>> {
        let mut passed = Passed {
            ordinary: Default::default(),
            tunnel: f.passed.tunnel.clone(),
            captures: f.passed.captures.clone(),
            merge: None,
            group: f.passed.group.clone(),
        };
        for b in args {
            let v = self.binding_value(b, f, globals, None)?;
            let target = if b.tunnel {
                &mut passed.tunnel
            } else {
                &mut passed.ordinary
            };
            Arc::make_mut(target).insert(b.name.clone(), v);
        }
        Ok(passed)
    }

    fn render<'a, 's>(
        &'s self,
        initial: Frame<'s, 'a>,
        globals: &Globals<'_, 'a>,
        raw: bool,
    ) -> Result<Output<'a>> {
        let mut output = Output::new(raw);
        self.render_into(initial, globals, &mut output)?;
        Ok(output)
    }
    fn render_into<'a, 's>(
        &'s self,
        initial: Frame<'s, 'a>,
        globals: &Globals<'_, 'a>,
        output: &mut Output<'a>,
    ) -> Result<()> {
        self.render_control(initial, globals, output, &[])
            .map(|_| ())
    }
    fn render_control<'a, 's>(
        &'s self,
        initial: Frame<'s, 'a>,
        globals: &Globals<'_, 'a>,
        output: &mut Output<'a>,
        params: &[Binding],
    ) -> Result<Transfer<'a>> {
        let mut stack = vec![initial];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::End => output.end()?,
                Frame::EndStrip => output.stripping = false,
                Frame::Validate(mode, parent) => {
                    let items = std::mem::replace(output, *parent).value()?;
                    output.sequence(self.validate(mode, items)?)?;
                }
                Frame::EndDocument(parent) => {
                    let doc = std::mem::replace(output, *parent).value()?;
                    output.sequence(doc)?;
                }
                Frame::Substrings(a, mut rows) => {
                    if let Some(row) = rows.next() {
                        let body = if row.passed.captures.is_some() {
                            &a.matching
                        } else {
                            &a.non_matching
                        };
                        stack.push(Frame::Substrings(a, rows));
                        if !body.is_empty() {
                            stack.push(Frame::Body(body, row));
                        }
                    }
                }
                Frame::Iterate(body, mut items) => {
                    if let Some(next) = items.next() {
                        let current = next?;
                        stack.push(Frame::Iterate(body, items));
                        stack.push(Frame::Body(body, current));
                    }
                }
                Frame::Dispatch(mut f, resume) => {
                    if f.depth > 4096 {
                        return Err(unsupported("template depth limit"));
                    }
                    let item = f.item.as_ref().expect("dispatch requires an item");
                    let rules = self
                        .program
                        .modes
                        .get(&f.mode)
                        .unwrap_or(&self.program.all_modes);
                    if let Some(current) = rules.select(item, globals, f.current.zip(resume))? {
                        f.current = Some(current);
                        stack.push(Frame::Body(&self.program.bodies[current.body], f));
                        continue;
                    }
                    let Item::Node(node) = item else {
                        match rules.policy {
                            Policy::Fail => return Err(error("XTDE0555", "no matching template")),
                            Policy::Text => output.text(&string(vec![item.clone()], " ")?)?,
                            Policy::DeepCopy | Policy::ShallowCopy => {
                                output.sequence(vec![item.clone()])?
                            }
                            _ => (),
                        }
                        continue;
                    };
                    match (rules.policy, node.kind()) {
                        (Policy::Fail, _) => return Err(error("XTDE0555", "no matching template")),
                        (Policy::DeepSkip, kind) if kind != NodeKind::Document => (),
                        (Policy::DeepCopy, _) | (Policy::ShallowCopy, NodeKind::Value(_)) => {
                            output.append(vec![Item::Node(node.clone())], true, true)?
                        }
                        (Policy::ShallowSkip | Policy::ShallowCopy, NodeKind::Element(_)) => {
                            if matches!(rules.policy, Policy::ShallowCopy) {
                                output.start_copy(node, true, true)?;
                                stack.push(Frame::End);
                            }
                            let mut nodes: Vec<_> = node
                                .document()
                                .table()
                                .attributes(node.pre())
                                .unwrap()
                                .map(|i| node.at(i))
                                .collect();
                            nodes.extend(select_children(node));
                            apply(
                                &mut stack,
                                nodes.into_iter().map(Item::Node).collect(),
                                &f.mode,
                                f.depth + 1,
                                &f.passed,
                            )
                        }
                        (Policy::ShallowCopy, NodeKind::Document) => {
                            let parent = std::mem::replace(output, Output::new(false));
                            stack.push(Frame::EndDocument(Box::new(parent)));
                            apply(
                                &mut stack,
                                select_children(node).into_iter().map(Item::Node).collect(),
                                &f.mode,
                                f.depth + 1,
                                &f.passed,
                            );
                        }
                        (_, NodeKind::Document | NodeKind::Element(_)) => apply(
                            &mut stack,
                            select_children(node).into_iter().map(Item::Node).collect(),
                            &f.mode,
                            f.depth + 1,
                            &f.passed,
                        ),
                        (
                            Policy::Text,
                            NodeKind::Value(ValueKind::Text | ValueKind::Attribute(_)),
                        ) => output.text(&node.string_value())?,
                        _ => (),
                    }
                }
                Frame::Body(body, mut f) => {
                    let Some((ins, rest)) = body.split_first() else {
                        continue;
                    };
                    if let Instruction::Bind(b) = ins {
                        self.bind_local(b, &mut f, globals)?;
                        stack.push(Frame::Body(rest, f));
                        continue;
                    }
                    if !rest.is_empty() {
                        stack.push(Frame::Body(rest, f.clone()));
                    }
                    match ins {
                        Instruction::Abstract => {
                            return Err(error("XTDE3052", "unresolved abstract component"));
                        }
                        Instruction::Bind(_)
                        | Instruction::OnEmpty(_)
                        | Instruction::OnNonEmpty(_) => unreachable!(),
                        Instruction::Fork(body) | Instruction::Block(body) => {
                            stack.push(Frame::Body(body, f))
                        }
                        Instruction::WherePopulated(body) => {
                            let mut values = self.content_sequence(body, f, globals, true)?;
                            values.retain(population::populated);
                            output.sequence(values)?;
                        }
                        Instruction::Conditional(body) => {
                            let transfer =
                                stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
                                    self.conditional(body, f, globals, output, params)
                                })?;
                            if !matches!(transfer, Transfer::Done) {
                                return Ok(transfer);
                            }
                        }
                        Instruction::Choose(branches, fallback) => {
                            let mut selected = fallback;
                            for (test, branch) in branches {
                                let values = f.evaluate(test, globals)?;
                                if crate::query::effective_boolean(&values).ok_or_else(|| {
                                    error("FORG0006", "invalid effective boolean value for test")
                                })? {
                                    selected = branch;
                                    break;
                                }
                            }
                            stack.push(Frame::Body(selected, f));
                        }
                        Instruction::AnalyzeString(a) => {
                            let parts = iteration::analyze(a, &f, globals)?;
                            let size = parts.len();
                            let rows =
                                parts
                                    .into_iter()
                                    .enumerate()
                                    .map(move |(i, (text, captures))| {
                                        let mut row =
                                            f.at(Item::Atomic(Atomic::String(text)), i + 1, size);
                                        row.passed.captures = captures.map(Arc::new);
                                        row
                                    });
                            stack.push(Frame::Substrings(a, Box::new(rows)));
                        }
                        Instruction::Iterate(it) => {
                            stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
                                self.run_iteration(it, f, globals, output)
                            })?
                        }
                        Instruction::NextIteration(args) => {
                            let mut updates = Values::new();
                            for arg in args {
                                let b = params
                                    .iter()
                                    .find(|b| b.name == arg.name)
                                    .ok_or_else(|| error("XTSE3130", arg.name.local.clone()))?;
                                let value = self.binding_value(arg, &f, globals, None)?;
                                updates.insert(arg.name.clone(), b.convert(value, "XTTE0590")?);
                            }
                            return Ok(Transfer::Next(updates));
                        }
                        Instruction::Break(body) => {
                            self.render_into(Frame::Body(body, f), globals, output)?;
                            return Ok(Transfer::Break);
                        }
                        Instruction::ForEach(select, sorts, body) => {
                            if sorts.is_empty() && !iteration::needs_size(body) {
                                let ctx = f.context(select, globals)?;
                                let iter =
                                    select
                                        .evaluate_iter(&ctx)
                                        .enumerate()
                                        .map(move |(i, item)| {
                                            let item = item.map_err(|e| query_error(e, None))?;
                                            Ok(f.at(item, i + 1, i + 1))
                                        });
                                stack.push(Frame::Iterate(body, Box::new(iter)));
                            } else if sorts.is_empty() {
                                // Only the items need buffering for last(). Construct
                                // each iteration's focus when its body is about to run.
                                let items = f.evaluate(select, globals)?;
                                let size = items.len();
                                let rows = items
                                    .into_iter()
                                    .enumerate()
                                    .map(move |(i, item)| Ok(f.at(item, i + 1, size)));
                                stack.push(Frame::Iterate(body, Box::new(rows)));
                            } else {
                                let items = f.evaluate(select, globals)?;
                                let rows = self.sorted(items, sorts, &f, globals)?;
                                stack
                                    .push(Frame::Iterate(body, Box::new(rows.into_iter().map(Ok))));
                            }
                        }
                        Instruction::PerformSort(input, sorts) => {
                            let items = self.construct(input, &f, globals)?;
                            let rows = self.sorted(items, sorts, &f, globals)?;
                            output.sequence(rows.into_iter().filter_map(|r| r.item).collect())?;
                        }
                        Instruction::Merge(m) => {
                            let rows = self.merge_rows(m, &f, globals)?;
                            stack.push(Frame::Iterate(
                                &m.action,
                                Box::new(rows.into_iter().map(Ok)),
                            ));
                        }
                        Instruction::Group(select, group, sorts, body) => {
                            let items = f.evaluate(select, globals)?;
                            let mut rows = iteration::groups(items, group, &f, globals)?;
                            self.sort_rows(&mut rows, sorts, &f, globals)?;
                            stack.push(Frame::Iterate(body, Box::new(rows.into_iter().map(Ok))));
                        }
                        Instruction::Sequence(q) => output.sequence(f.evaluate(q, globals)?)?,
                        Instruction::Text(parts) => output.text(&expand(parts, &f, globals)?)?,
                        Instruction::Map(body) => {
                            let items = self.content_sequence(body, f, globals, true)?;
                            let map = crate::query::merge_maps(&items, "reject").map_err(
                                |(code, msg)| match code {
                                    crate::query::ErrorCode::FOJS0003 => error("XTDE3365", msg),
                                    crate::query::ErrorCode::XPTY0004 => {
                                        error("XTTE3375", "xsl:map requires a sequence of maps")
                                    }
                                    _ => error(code.to_string(), msg),
                                },
                            )?;
                            output.sequence(vec![Item::Function(map)])?;
                        }
                        Instruction::MapEntry(entry) => {
                            let key = crate::query::map_key(&f.evaluate(&entry.key, globals)?)
                                .map_err(|(code, msg)| error(code.to_string(), msg))?;
                            let value = match &entry.value {
                                Initializer::Select(q) => f.evaluate(q, globals)?,
                                Initializer::Body(body) => {
                                    self.content_sequence(body, f, globals, true)?
                                }
                                _ => unreachable!(),
                            };
                            let map = crate::query::FunctionItem::map(vec![(key, value)]);
                            output.sequence(vec![Item::Function(map)])?;
                        }
                        Instruction::Diagnostic(d) => self.diagnostic(d, f, globals)?,
                        Instruction::SourceDocument(href, load, names, streamable, body) => {
                            let uri = expand(href, &f, globals)?;
                            let focus = f.at(Item::Atomic(Atomic::String(uri)), 1, 1);
                            let mut doc = focus
                                .evaluate(load, globals)?
                                .pop()
                                .ok_or_else(|| error("FODC0002", "missing document"))?;
                            if let Item::Node(node) = &mut doc {
                                *node = globals.accumulator_source(node, names, *streamable)?;
                            }
                            stack.push(Frame::Body(body, f.at(doc, 1, 1)));
                        }
                        Instruction::Evaluate(d) => {
                            if globals.entries.disable_evaluation {
                                let body = d.fallback.as_ref().ok_or_else(|| {
                                    error("XTDE3175", "dynamic evaluation disabled")
                                })?;
                                stack.push(Frame::Body(body, f));
                            } else {
                                output.sequence(self.dynamic_xpath(d, &f, globals).map_err(
                                    |mut e| {
                                        if e.failure.location.is_none() {
                                            e.failure.location = d.xpath.xslt_location.clone();
                                        }
                                        e
                                    },
                                )?)?;
                            }
                        }
                        Instruction::Try(attempt) => {
                            match self.attempt(attempt, f, globals, output, params)? {
                                Transfer::Done => (),
                                signal => return Ok(signal),
                            }
                        }
                        Instruction::ResultDocument(r) => {
                            self.redirect(r, f, globals).map_err(|mut e| {
                                if e.failure.location.is_none() {
                                    e.failure.location = r.location.clone();
                                }
                                e
                            })?
                        }
                        Instruction::Number(n) => output.text(&n.render(&f, globals)?)?,
                        Instruction::Value(q, sep) => output.text(&Self::simple_content(
                            f.evaluate(q, globals)?,
                            &expand(sep, &f, globals)?,
                        )?)?,
                        Instruction::Resume(imports, args) => {
                            if f.current.is_none() {
                                return Err(error("XTDE0560", "no current template rule"));
                            }
                            f.passed = self.arguments(args, &f, globals)?;
                            f.locals = Default::default();
                            f.depth += 1;
                            stack.push(Frame::Dispatch(f, Some(*imports)));
                        }
                        Instruction::Call(name, args) => {
                            f.passed = self.arguments(args, &f, globals)?;
                            f.locals = Default::default();
                            f.depth += 1;
                            if f.depth > 4096 {
                                return Err(unsupported("template depth limit"));
                            }
                            stack.push(Frame::Body(
                                &self.program.bodies[self.program.named[name]],
                                f,
                            ));
                        }
                        Instruction::Apply(q, mode, args, sorts) => {
                            let mut nodes = match q {
                                None => match &f.item {
                                    Some(Item::Node(n)) => {
                                        select_children(n).into_iter().map(Item::Node).collect()
                                    }
                                    _ => return Err(error("XTTE0510", "no context node")),
                                },
                                Some(q) => f.evaluate(q, globals)?,
                            };
                            if !sorts.is_empty() {
                                nodes = self
                                    .sorted(nodes, sorts, &f, globals)?
                                    .into_iter()
                                    .filter_map(|row| row.item)
                                    .collect();
                            }
                            apply(
                                &mut stack,
                                nodes,
                                mode.as_ref().unwrap_or(&f.mode),
                                f.depth + 1,
                                &self.arguments(args, &f, globals)?,
                            );
                        }
                        Instruction::Build(c) => self.build(c, f, globals, output, &mut stack)?,
                        Instruction::Literal(tag, attrs, body, options) => {
                            self.begin_result(options, output, &mut stack);
                            output.start(tag.name(), options)?;
                            self.apply_sets(&options.sets, &f, globals, output)?;
                            for (name, parts) in attrs {
                                output.attribute(name.name(), &expand(parts, &f, globals)?)?;
                            }
                            stack.push(Frame::End);
                            stack.push(Frame::Body(body, f));
                        }
                    }
                }
            }
        }
        Ok(Transfer::Done)
    }
}
