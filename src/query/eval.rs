//! Query preparation and eager expression evaluation.
use super::{
    Arc, Atomic, DynamicContext, Error, ErrorValues, Evaluation, Expr, FunctionItem, Item, Kind,
    Language, Locals, Module, OnceLock, Query, Sequence, Stored, axes, effective_boolean,
    functions, lazy, modules, operators, parser, types,
};
use super::ErrorCode::{
    FORG0006, XPDY0002, XPDY0050, XPST0008, XPTY0004, XPTY0018, XPTY0019, XPTY0020, XQDY0137,
    XUST0001,
};

impl Query {
    // External variables are bound by the host after compilation. Check
    // them before any lazy consumer can short-circuit an unbound reference.
    pub(super) fn prepare<'a>(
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
            stylesheet: context.stylesheet.clone(),
            xquery: self.language == Language::XQuery,
            error_values: if context.xslt_errors.strong_count() != 0 {
                context.xslt_errors.clone()
            } else {
                Arc::downgrade(values)
            },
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

    pub(super) fn eval<'a: 'q, 'q>(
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
                    (name, *arity),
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
                    functions::CallEnv {
                        collation: &self.collation,
                        namespaces: &self.namespaces,
                        formats: &self.formats,
                    },
                    (&self.source, expr.offset),
                );
            }
        };
        Ok(vec![Item::Atomic(atomic)])
    }
}
