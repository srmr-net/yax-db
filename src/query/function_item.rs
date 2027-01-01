//! Callable XDM values own their lexical environment independently of the caller.
use super::{Arc, Bindings, Collation, DecimalFormats, DynamicContext, Error, ErrorCode, Evaluation, FN, Locals, Module, Query, Resources, STACK_GROW_SIZE, STACK_RED_ZONE, Stored, Variables, XS, functions, lazy, map, modules, parser, types, update};
use super::ErrorCode::{Unsupported, XPTY0004, XUDY0038};
use crate::query::{Atomic, Item, QName, Sequence};
use lazy::Stream;
mod tail;
use types::{SequenceType, Signature};

#[derive(Clone)]
pub struct FunctionItem<'a> {
    binding: Arc<Binding<'a>>,
    // Only values leaving an evaluation own the graph. Cached global
    // values inside it must never hold a strong reference back to it.
    libraries: Option<Arc<modules::Libraries<'a>>>,
}

const NAMED_CALL_LIMIT: usize = 128;
const INLINE_CALL_LIMIT: usize = 64;
const COERCED_CALL_LIMIT: usize = 64;
const UPDATING_CALL_LIMIT: usize = 512;

// Named recursion is stack-guarded like inline functions. Keep a bound
// on captured environments as well as the native stack.
fn call_limit(name: &Option<QName>) -> usize {
    if name.is_some() {
        NAMED_CALL_LIMIT
    } else {
        INLINE_CALL_LIMIT
    }
}

enum Binding<'a> {
    Map(map::Map<'a>),
    Array(Vec<Sequence<'a>>),
    Random(u64, bool),
    Named {
        module: Option<Arc<Module<'a>>>,
        name: QName,
        arity: usize,
        focus: Option<(Item<'a>, usize, usize)>,
        collation: Collation,
        formats: Arc<DecimalFormats>,
        namespaces: Arc<Bindings>,
        timezone: i16,
        base_uri: Option<Arc<str>>,
        resources: Arc<Resources<'a>>,
        evaluation: Arc<Evaluation<'a>>,
    },
    Closure {
        name: Option<QName>,
        module: Option<Arc<Module<'a>>>,
        definition: Arc<parser::Inline>,
        query: Query,
        variables: Variables<'a>,
        timezone: i16,
        base_uri: Option<Arc<str>>,
        resources: Arc<Resources<'a>>,
        evaluation: Arc<Evaluation<'a>>,
        scan_only: bool,
    },
    Coerced {
        target: FunctionItem<'a>,
        signature: Arc<Signature>,
        namespaces: Arc<Bindings>,
    },
    Partial {
        target: FunctionItem<'a>,
        arguments: Vec<Option<Stored<'a>>>,
        caller: Query,
        arity: usize,
    },
}

impl std::fmt::Debug for FunctionItem<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FunctionItem")
            .field("name", &self.name())
            .field("arity", &self.arity())
            .finish()
    }
}

impl PartialEq for FunctionItem<'_> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.binding, &other.binding)
    }
}

impl<'a> FunctionItem<'a> {
    fn from_binding(binding: Binding<'a>) -> Self {
        Self {
            binding: Arc::new(binding),
            libraries: None,
        }
    }

    pub(super) fn retain_libraries(&mut self, graph: &Arc<modules::Libraries<'a>>) {
        self.libraries.get_or_insert_with(|| graph.clone());
    }

    pub(crate) fn map(entries: Vec<(Atomic, Sequence<'a>)>) -> Self {
        Self::from_map(map::Map::new(entries))
    }
    pub(super) fn from_map(map: map::Map<'a>) -> Self {
        Self::from_binding(Binding::Map(map))
    }
    pub(super) fn map_data(&self) -> Option<&map::Map<'a>> {
        match self.binding.as_ref() {
            Binding::Map(m) => Some(m),
            _ => None,
        }
    }
    pub(super) fn array(members: Vec<Sequence<'a>>) -> Self {
        Self::from_binding(Binding::Array(members))
    }
    pub(super) fn random(seed: u64, permute: bool) -> Self {
        Self::from_binding(Binding::Random(seed, permute))
    }
    /// Borrow map entries without imposing an order on the keys.
    pub fn as_map(&self) -> Option<&[(Atomic, Sequence<'a>)]> {
        self.map_data().map(map::Map::entries)
    }
    /// Borrow array members in order, retaining empty and multi-item members.
    pub fn as_array(&self) -> Option<&[Sequence<'a>]> {
        if let Binding::Array(m) = self.binding.as_ref() {
            Some(m)
        } else {
            None
        }
    }
    pub(super) fn new(
        (name, arity): (&QName, usize),
        collation: &Collation,
        namespaces: &Arc<Bindings>,
        formats: &Arc<DecimalFormats>,
        ctx: &DynamicContext<'a>,
    ) -> Self {
        let key = (name.clone(), arity);
        if let Some(module) = ctx.module.as_ref().and_then(|m| m.function(&key)) {
            let definition = &module.query.declarations.functions[&key];
            let mut defining = ctx.clone();
            defining.base_uri = module.query.base_uri.clone();
            defining.module = Some(module.clone());
            return Self::bind(
                Some(name.clone()),
                definition,
                &module.query,
                &defining,
                module.globals.clone(),
            );
        }
        Self::from_binding(Binding::Named {
            module: ctx.module.clone(),
            name: name.clone(),
            arity,
            focus: if arity == 0
                || (name.uri == FN && name.local == "key" && arity == 2)
                || matches!(
                    name.local.as_str(),
                    "function-lookup" | "lang" | "id" | "idref" | "element-with-id"
                    | "accumulator-before" | "accumulator-after"
                ) {
                ctx.focus.clone()
            } else {
                None
            },
            collation: collation.clone(),
            formats: formats.clone(),
            namespaces: namespaces.clone(),
            timezone: ctx.implicit_timezone,
            base_uri: ctx.base_uri.clone(),
            resources: ctx.resources.clone(),
            evaluation: ctx.evaluation.clone(),
        })
    }

    pub(super) fn closure(
        definition: &Arc<parser::Inline>,
        query: &Query,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Self {
        // Inline functions have absent focus. Copy-on-write variable bindings
        // preserve lexical shadowing even after the enclosing scope exits.
        let variables = ctx.capture(locals).variables;
        Self::bind(None, definition, query, ctx, variables)
    }

    fn bind(
        name: Option<QName>,
        definition: &Arc<parser::Inline>,
        query: &Query,
        ctx: &DynamicContext<'a>,
        variables: Variables<'a>,
    ) -> Self {
        Self::from_binding(Binding::Closure {
            name,
            module: ctx.module.clone(),
            definition: definition.clone(),
            query: query.clone(),
            variables,
            timezone: ctx.implicit_timezone,
            base_uri: ctx.base_uri.clone(),
            resources: ctx.resources.clone(),
            evaluation: ctx.evaluation.clone(),
            scan_only: ctx.scan_only,
        })
    }

    pub(super) fn partial(&self, caller: &Query, arguments: Vec<Option<Stored<'a>>>) -> Self {
        let arity = arguments.iter().filter(|a| a.is_none()).count();
        // Compose successive applications without building a chain of calls.
        let (target, arguments) = match self.binding.as_ref() {
            Binding::Partial {
                target,
                arguments: prior,
                ..
            } => {
                let mut supplied = arguments.into_iter();
                (
                    target.clone(),
                    prior
                        .iter()
                        .map(|v| v.clone().or_else(|| supplied.next().flatten()))
                        .collect(),
                )
            }
            _ => (self.clone(), arguments),
        };
        Self::from_binding(Binding::Partial {
            target,
            arguments,
            caller: caller.clone(),
            arity,
        })
    }

    /// Whether ordinary dynamic invocation must be rejected for this item.
    pub fn is_updating(&self) -> bool {
        match self.binding.as_ref() {
            Binding::Named { name, .. } => name.uri == FN && name.local == "put",
            Binding::Closure { definition, .. } => definition.is_updating(),
            Binding::Partial { target, .. } | Binding::Coerced { target, .. } => {
                target.is_updating()
            }
            _ => false,
        }
    }

    fn signature(&self) -> Signature {
        match self.binding.as_ref() {
            Binding::Array(_) | Binding::Map(_) | Binding::Random(..) => {
                functions::signatures::callable(self)
            }
            Binding::Named {
                name,
                arity,
                module,
                namespaces,
                evaluation,
                ..
            } => {
                if let Some((params, result)) = evaluation
                    .stylesheet
                    .as_ref()
                    .and_then(|s| s.types(name, *arity))
                {
                    let ty = |t: Option<&super::BindingType>| {
                        t.map_or_else(SequenceType::any, |t| t.0.clone())
                    };
                    return Signature {
                        category: types::Category::Simple,
                        params: params.into_iter().map(ty).collect(),
                        result: ty(result),
                    };
                }
                if namespaces.schemas.constructor(name) {
                    return namespaces.schemas.constructor_signature(name);
                }
                let mut signature = functions::signatures::named(name, *arity);
                // Only a module with visible updating declarations can look
                // up an updating item. Preserve the standard signature elsewhere.
                if name.uri == FN
                    && name.local == "function-lookup"
                    && module
                        .as_ref()
                        .is_some_and(|m| m.query.declarations.has_updating_functions)
                    && let SequenceType::Items(types::ItemType::Function(category), _) =
                        &mut signature.result
                {
                    *category = types::Category::Allowed;
                }
                signature
            }
            Binding::Closure { definition, .. } => Signature {
                category: if definition.is_updating() {
                    types::Category::Required
                } else {
                    types::Category::Simple
                },
                params: definition
                    .params
                    .iter()
                    .map(|(_, ty)| ty.clone().unwrap_or_else(SequenceType::any))
                    .collect(),
                result: definition.result.clone().unwrap_or_else(SequenceType::any),
            },
            Binding::Partial {
                target, arguments, ..
            } => {
                let mut signature = target.signature();
                signature.params = signature
                    .params
                    .into_iter()
                    .zip(arguments)
                    .filter_map(|(ty, arg)| arg.is_none().then_some(ty))
                    .collect();
                signature
            }
            Binding::Coerced { signature, .. } => Signature {
                category: if self.is_updating() {
                    types::Category::Required
                } else {
                    types::Category::Simple
                },
                ..signature.as_ref().clone()
            },
        }
    }

    pub(super) fn matches(&self, expected: &Signature) -> bool {
        if !expected.category.accepts(self.is_updating()) || self.arity() != expected.params.len() {
            return false;
        }
        if let Some(m) = self.as_map() {
            return expected.params[0].subtype_of(&self.signature().params[0])
                && expected.result.matches(&[])
                && m.iter().all(|(_, v)| expected.result.matches(v));
        }
        if let Some(a) = self.as_array() {
            return expected.params[0].subtype_of(&self.signature().params[0])
                && a.iter().all(|v| expected.result.matches(v));
        }
        self.signature().conforms_to(expected)
    }

    pub(super) fn coerce(
        &self,
        signature: &Arc<Signature>,
        namespaces: &Arc<Bindings>,
    ) -> Result<Self, ErrorCode> {
        if !signature.category.accepts(self.is_updating()) || self.arity() != signature.params.len()
        {
            return Err(XPTY0004);
        }
        Ok(Self::from_binding(Binding::Coerced {
            target: self.clone(),
            signature: signature.clone(),
            namespaces: namespaces.clone(),
        }))
    }

    pub fn name(&self) -> Option<&QName> {
        match self.binding.as_ref() {
            Binding::Named { name, .. }
            | Binding::Closure {
                name: Some(name), ..
            } => Some(name),
            Binding::Coerced { target, .. } => target.name(),
            _ => None,
        }
    }
    pub fn arity(&self) -> usize {
        match self.binding.as_ref() {
            Binding::Array(_) | Binding::Map(_) => 1,
            Binding::Random(_, p) => usize::from(*p),
            Binding::Named { arity, .. } | Binding::Partial { arity, .. } => *arity,
            Binding::Closure { definition, .. } => definition.params.len(),
            Binding::Coerced { signature, .. } => signature.params.len(),
        }
    }

    /// Supply one sequence for each parameter or remaining placeholder.
    pub fn invoke(&self, args: Vec<Sequence<'a>>) -> Result<Sequence<'a>, ErrorCode> {
        if args.len() != self.arity() {
            return Err(XPTY0004);
        }
        let mut result = self.invoke_checked(args, 0, "", 0).map_err(|e| e.code)?;
        if let Some(graph) = &self.libraries {
            modules::retain(&mut result, graph);
        }
        Ok(result)
    }

    pub(super) fn invoke_stream(
        &self,
        args: Vec<Stored<'a>>,
        depth: usize,
        caller: &Query,
        offset: usize,
    ) -> Result<Stream<'a>, Error> {
        self.invoke_with_context(args, depth, caller, offset, None)
    }

    // Only a direct or explicit updating call may borrow the caller's list.
    // A function item can outlive its creation context and never captures it.
    pub(super) fn invoke_with_context(
        &self,
        args: Vec<Stored<'a>>,
        depth: usize,
        caller: &Query,
        offset: usize,
        updating_context: Option<&DynamicContext<'a>>,
    ) -> Result<Stream<'a>, Error> {
        let error = |code, msg| Error::new(&caller.source, offset, code, msg);
        match self.binding.as_ref() {
            Binding::Partial {
                target, arguments, ..
            } => {
                let mut supplied = args.into_iter();
                let values = arguments
                    .iter()
                    .map(|v| {
                        v.clone()
                            .or_else(|| supplied.next())
                            .ok_or_else(|| error(XPTY0004, "missing function argument"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                target.invoke_with_context(values, depth, caller, offset, updating_context)
            }
            Binding::Named {
                name,
                base_uri,
                namespaces,
                ..
            } if name.uri == FN && name.local == "put" => {
                let ctx = updating_context
                    .ok_or_else(|| error(XUDY0038, "use invoke updating for fn:put"))?;
                let signature = self.signature();
                let values = args
                    .into_iter()
                    .zip(&signature.params)
                    .map(|(arg, ty)| {
                        let seq = arg.open()?.collect_at(&caller.source, offset)?;
                        types::convert(seq, Some(ty), namespaces)
                            .map_err(|code| error(code, "invalid fn:put argument"))
                    })
                    .collect::<Result<Vec<_>, Error>>()?;
                update::put(ctx, values, base_uri.as_deref())
                    .map_err(|(code, msg)| error(code, msg))?;
                Ok(Stream::items(vec![]))
            }
            Binding::Named {
                module,
                name,
                collation,
                formats,
                namespaces,
                timezone,
                base_uri,
                resources,
                evaluation,
                focus,
                ..
            } if !evaluation
                .stylesheet
                .as_ref()
                .is_some_and(|s| s.contains(name, args.len()))
                && name.uri != XS
                && !namespaces.schemas.constructor(name)
                && lazy::handles(&functions::signatures::key(name)) =>
            {
                let ctx = DynamicContext {
                    module: module.clone(),
                    focus: focus.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    evaluation: evaluation.clone(),
                    call_depth: depth,
                    ..DynamicContext::default()
                };
                let mut q = caller.clone();
                q.collation = collation.clone();
                q.formats = formats.clone();
                q.namespaces = namespaces.clone();
                let inputs = args
                    .into_iter()
                    .map(|v| v.open())
                    .collect::<Result<Vec<_>, _>>()?;
                q.stream_call(
                    &functions::signatures::key(name),
                    inputs,
                    offset,
                    &ctx,
                    None,
                )
            }
            Binding::Coerced {
                target,
                signature,
                namespaces,
            } => {
                if depth >= COERCED_CALL_LIMIT {
                    return Err(error(Unsupported, "function call nesting limit exceeded"));
                }
                let values = args
                    .into_iter()
                    .zip(&signature.params)
                    .map(|(arg, ty)| convert_argument(arg, Some(ty), namespaces, caller, offset))
                    .collect::<Result<Vec<_>, _>>()?;
                let out = stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                    target.invoke_with_context(values, depth + 1, caller, offset, updating_context)
                })?;
                convert_stream(out, Some(&signature.result), namespaces, caller, offset)
            }
            Binding::Closure {
                module,
                name,
                definition,
                query,
                variables,
                timezone,
                base_uri,
                resources,
                evaluation,
                scan_only,
            } => {
                // Named updating calls share one pending list and return no
                // value stream. Keep a separate bound for recursive updates.
                let limit = if name.is_some() && definition.is_updating() {
                    UPDATING_CALL_LIMIT
                } else {
                    call_limit(name)
                };
                if depth >= limit {
                    return Err(error(Unsupported, "function call nesting limit exceeded"));
                }
                let updates = if definition.is_updating() {
                    Some(
                        updating_context
                            .and_then(|ctx| ctx.updates.clone())
                            .ok_or_else(|| {
                                error(
                                    XUDY0038,
                                    "use invoke updating for an updating function item",
                                )
                            })?,
                    )
                } else {
                    None
                };
                let ctx = DynamicContext {
                    updates,
                    module: module.clone(),
                    variables: variables.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    evaluation: evaluation.clone(),
                    scan_only: *scan_only,
                    call_depth: depth + 1,
                    ..DynamicContext::default()
                };
                if name.is_some() && !definition.is_updating() {
                    let out = stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                        tail::run(
                            query,
                            ctx,
                            tail::Call {
                                definition: definition.clone(),
                                args,
                                offset,
                            },
                            caller,
                        )
                    })?;
                    return convert_stream(
                        out,
                        definition.result.as_ref(),
                        &query.namespaces,
                        caller,
                        offset,
                    );
                }
                let mut locals = Vec::with_capacity(args.len());
                for ((name, annotation), arg) in definition.params.iter().zip(args) {
                    let value = convert_argument(
                        arg,
                        annotation.as_ref(),
                        &query.namespaces,
                        caller,
                        offset,
                    )?;
                    locals.push((name, value.for_body(name, &definition.body)));
                }
                let out = stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                    query.stream(&definition.body, &ctx, &mut locals)
                })?;
                convert_stream(
                    out,
                    definition.result.as_ref(),
                    &query.namespaces,
                    caller,
                    offset,
                )
            }
            _ => {
                let values = args
                    .into_iter()
                    .map(|arg| arg.open()?.collect_at(&caller.source, offset))
                    .collect::<Result<Vec<_>, Error>>()?;
                self.invoke_checked(values, depth, &caller.source, offset)
                    .map(Stream::items)
            }
        }
    }

    pub(super) fn invoke_checked(
        &self,
        mut args: Vec<Sequence<'a>>,
        depth: usize,
        source: &str,
        offset: usize,
    ) -> Result<Sequence<'a>, Error> {
        let error = |code, msg| Error::new(source, offset, code, msg);
        match self.binding.as_ref() {
            Binding::Array(_) | Binding::Map(_) => {
                functions::collections::lookup(self, &args[0]).map_err(|(c, m)| error(c, m))
            }
            Binding::Random(seed, p) => Ok(functions::collections::random(
                *seed,
                if *p { args.pop() } else { None },
            )),
            Binding::Named {
                module,
                name,
                focus,
                collation,
                formats,
                namespaces,
                timezone,
                base_uri,
                resources,
                evaluation,
                ..
            } => {
                if let Some(sheet) = &evaluation.stylesheet
                    && sheet.contains(name, args.len())
                {
                    return stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                        sheet.call(name, args)
                    })
                    .map_err(|e| Error::stylesheet(source, offset, e));
                }
                if name.uri == FN && name.local == "put" {
                    return Err(error(XUDY0038, "ordinary invocation of fn:put"));
                }
                if name.uri == XS || namespaces.schemas.constructor(name) {
                    return types::cast(
                        args.remove(0),
                        &crate::schema::type_key(name),
                        true,
                        namespaces,
                    )
                    .map_err(|code| error(code, "XML Schema constructor failed"));
                }
                let ctx = DynamicContext {
                    module: module.clone(),
                    focus: focus.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    evaluation: evaluation.clone(),
                    call_depth: depth,
                    ..DynamicContext::default()
                };
                let key = functions::signatures::key(name);
                let dispatch = if name.uri == FN && name.local == "key" {
                    "xslt:key"
                } else if name.uri == FN && name.local == "accumulator-before" {
                    "xslt:accumulator-before"
                } else if name.uri == FN && name.local == "accumulator-after" {
                    "xslt:accumulator-after"
                } else if name.uri == FN && name.local == "regex-group" {
                    // Dynamic calls have no current captured substrings.
                    "xslt:regex-group"
                } else {
                    &key
                };
                functions::invoke(
                    dispatch,
                    args,
                    &ctx,
                    functions::CallEnv {
                        collation,
                        namespaces,
                        formats,
                    },
                    (source, offset),
                )
            }
            Binding::Coerced {
                target,
                signature,
                namespaces,
            } => {
                if depth >= COERCED_CALL_LIMIT {
                    return Err(error(Unsupported, "function call nesting limit exceeded"));
                }
                // Convert at the wrapper boundary. The target still applies its
                // own argument and result contracts, including earlier coercions.
                let values = args
                    .into_iter()
                    .zip(&signature.params)
                    .map(|(value, ty)| {
                        types::convert(value, Some(ty), namespaces)
                            .map_err(|code| error(code, "invalid coerced argument"))
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                let result = stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                    target.invoke_checked(values, depth + 1, source, offset)
                })?;
                types::convert(result, Some(&signature.result), namespaces)
                    .map_err(|code| error(code, "invalid coerced result"))
            }
            Binding::Partial { caller, .. } => self
                .invoke_stream(
                    args.into_iter().map(Stored::items).collect(),
                    depth,
                    caller,
                    offset,
                )?
                .collect_at(source, offset),
            Binding::Closure {
                module,
                name,
                definition,
                query,
                variables,
                timezone,
                base_uri,
                resources,
                evaluation,
                scan_only,
            } => {
                if definition.is_updating() {
                    return Err(error(
                        XUDY0038,
                        "dynamic invocation of an updating function",
                    ));
                }
                if name.is_some() {
                    return self
                        .invoke_stream(
                            args.into_iter().map(Stored::items).collect(),
                            depth,
                            query,
                            offset,
                        )?
                        .collect_at(source, offset);
                }
                if depth >= call_limit(name) {
                    return Err(error(Unsupported, "function call nesting limit exceeded"));
                }
                let ctx = DynamicContext {
                    module: module.clone(),
                    variables: variables.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    evaluation: evaluation.clone(),
                    scan_only: *scan_only,
                    call_depth: depth + 1,
                    ..DynamicContext::default()
                };
                let mut locals = Vec::with_capacity(args.len());
                for ((name, annotation), value) in definition.params.iter().zip(args) {
                    let value = types::convert(value, annotation.as_ref(), &query.namespaces)
                        .map_err(|code| error(code, "invalid function argument"))?;
                    locals.push((name, Stored::items(value)));
                }
                let result = stacker::maybe_grow(STACK_RED_ZONE, STACK_GROW_SIZE, || {
                    query.eval(&definition.body, &ctx, &mut locals)
                })?;
                types::convert(result, definition.result.as_ref(), &query.namespaces)
                    .map_err(|code| error(code, "invalid function result"))
            }
        }
    }
}

fn unrestricted(ty: Option<&SequenceType>) -> bool {
    matches!(
        ty,
        None | Some(SequenceType::Items(
            types::ItemType::Any,
            types::Occurrence::Many
        ))
    )
}

fn convert_argument<'a>(
    arg: Stored<'a>,
    ty: Option<&SequenceType>,
    ns: &Arc<Bindings>,
    q: &Query,
    offset: usize,
) -> Result<Stored<'a>, Error> {
    if unrestricted(ty) {
        arg.check_argument()?;
        return Ok(arg);
    }
    Ok(Stored::from_stream(convert_stream(
        arg.open()?,
        ty,
        ns,
        q,
        offset,
    )?))
}

// Convert repeated types one source item at a time. Atomization can
// produce zero or many values per item, so check '+' after conversion.
fn convert_stream<'a>(
    input: Stream<'a>,
    ty: Option<&SequenceType>,
    ns: &Arc<Bindings>,
    q: &Query,
    offset: usize,
) -> Result<Stream<'a>, Error> {
    use types::{ItemType, Occurrence};
    if unrestricted(ty) {
        return Ok(input);
    }
    let error = |code| Error::new(&q.source, offset, code, "function conversion failed");
    let Some(SequenceType::Items(item, occ)) = ty else {
        if let Some(first) = input.take(1).next() {
            first?;
            return Err(error(XPTY0004));
        }
        return Ok(Stream::items(vec![]));
    };
    if let Stream::Range(r) = &input
        && matches!(occ, Occurrence::Many | Occurrence::NonEmpty)
        && (matches!(item, ItemType::Any)
            || matches!(item,ItemType::Atomic(n) if types::subtype("integer",n)))
    {
        if matches!(occ, Occurrence::NonEmpty) && r.is_empty() {
            return Err(error(XPTY0004));
        }
        return Ok(input);
    }
    let target = SequenceType::Items(item.clone(), Occurrence::Many);
    let (source, ns) = (q.source.clone(), ns.clone());
    let mut values = input.flat_map(move |item| {
        Stream::deferred(item.and_then(|v| {
            types::convert(vec![v], Some(&target), &ns)
                .map(Stream::items)
                .map_err(|code| Error::new(&source, offset, code, "function conversion failed"))
        }))
    });
    if matches!(occ, Occurrence::One | Occurrence::Optional) {
        let values = values.take(2).collect::<Result<Vec<_>, _>>()?;
        if values.len() > 1 || values.is_empty() && matches!(occ, Occurrence::One) {
            return Err(error(XPTY0004));
        }
        return Ok(Stream::items(values));
    }
    if matches!(occ, Occurrence::NonEmpty) {
        let first = values.next().transpose()?.ok_or_else(|| error(XPTY0004))?;
        return Ok(Stream::pull(std::iter::once(Ok(first)).chain(values)));
    }
    Ok(Stream::pull(values))
}
