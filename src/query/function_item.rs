//! Callable XDM values own their lexical environment independently of the caller.
use super::*;
use types::{SequenceType, Signature};

#[derive(Clone)]
pub struct FunctionItem<'a>(Arc<Binding<'a>>);

enum Binding<'a> {
    Map(Vec<(Atomic, Sequence<'a>)>),
    Array(Vec<Sequence<'a>>),
    Random(u64, bool),
    Named {
        name: QName,
        arity: usize,
        focus: Option<(Item<'a>, usize, usize)>,
        collation: Collation,
        namespaces: Arc<HashMap<String, String>>,
        timezone: i16,
        base_uri: Option<Arc<str>>,
        resources: Arc<Resources<'a>>,
        clock: Arc<OnceLock<chrono::DateTime<chrono::Utc>>>,
    },
    Closure {
        definition: Arc<parser::Inline>,
        query: Query,
        variables: Variables<'a>,
        timezone: i16,
        base_uri: Option<Arc<str>>,
        resources: Arc<Resources<'a>>,
        clock: Arc<OnceLock<chrono::DateTime<chrono::Utc>>>,
        scan_only: bool,
    },
    Coerced {
        target: FunctionItem<'a>,
        signature: Arc<Signature>,
        namespaces: Arc<HashMap<String, String>>,
    },
    Partial {
        target: FunctionItem<'a>,
        arguments: Vec<Option<Sequence<'a>>>,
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
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<'a> FunctionItem<'a> {
    pub(super) fn map(entries: Vec<(Atomic, Sequence<'a>)>) -> Self {
        Self(Arc::new(Binding::Map(entries)))
    }
    pub(super) fn array(members: Vec<Sequence<'a>>) -> Self {
        Self(Arc::new(Binding::Array(members)))
    }
    pub(super) fn random(seed: u64, permute: bool) -> Self {
        Self(Arc::new(Binding::Random(seed, permute)))
    }
    /// Borrow map entries without imposing an order on the keys.
    pub fn as_map(&self) -> Option<&[(Atomic, Sequence<'a>)]> {
        if let Binding::Map(m) = self.0.as_ref() {
            Some(m)
        } else {
            None
        }
    }
    /// Borrow array members in order, retaining empty and multi-item members.
    pub fn as_array(&self) -> Option<&[Sequence<'a>]> {
        if let Binding::Array(m) = self.0.as_ref() {
            Some(m)
        } else {
            None
        }
    }
    pub(super) fn new(
        name: &QName,
        arity: usize,
        collation: &Collation,
        namespaces: &Arc<HashMap<String, String>>,
        ctx: &DynamicContext<'a>,
    ) -> Self {
        Self(Arc::new(Binding::Named {
            name: name.clone(),
            arity,
            focus: if arity == 0
                || matches!(
                    name.local.as_str(),
                    "function-lookup" | "lang" | "id" | "idref" | "element-with-id"
                ) {
                ctx.focus.clone()
            } else {
                None
            },
            collation: collation.clone(),
            namespaces: namespaces.clone(),
            timezone: ctx.implicit_timezone,
            base_uri: ctx.base_uri.clone(),
            resources: ctx.resources.clone(),
            clock: ctx.clock.clone(),
        }))
    }

    pub(super) fn closure(
        definition: &Arc<parser::Inline>,
        query: &Query,
        ctx: &DynamicContext<'a>,
        locals: &Locals<'_, 'a>,
    ) -> Self {
        // Inline functions have absent focus. Copy-on-write variable bindings
        // preserve lexical shadowing even after the enclosing scope exits.
        let mut variables = ctx.variables.clone();
        for (name, value) in locals {
            Arc::make_mut(&mut variables).insert((*name).clone(), value.clone());
        }
        Self(Arc::new(Binding::Closure {
            definition: definition.clone(),
            query: query.clone(),
            variables,
            timezone: ctx.implicit_timezone,
            base_uri: ctx.base_uri.clone(),
            resources: ctx.resources.clone(),
            clock: ctx.clock.clone(),
            scan_only: ctx.scan_only,
        }))
    }

    pub(super) fn partial(&self, arguments: Vec<Option<Sequence<'a>>>) -> Self {
        let arity = arguments.iter().filter(|a| a.is_none()).count();
        // Compose successive applications without building a chain of calls.
        let (target, arguments) = match self.0.as_ref() {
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
                        .map(|v| v.clone().or_else(|| supplied.next().unwrap()))
                        .collect(),
                )
            }
            _ => (self.clone(), arguments),
        };
        Self(Arc::new(Binding::Partial {
            target,
            arguments,
            arity,
        }))
    }

    fn signature(&self) -> Signature {
        match self.0.as_ref() {
            Binding::Array(_) | Binding::Map(_) | Binding::Random(..) => {
                functions::signatures::callable(self)
            }
            Binding::Named { name, arity, .. } => functions::signatures::named(name, *arity),
            Binding::Closure { definition, .. } => Signature {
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
            Binding::Coerced { signature, .. } => signature.as_ref().clone(),
        }
    }

    pub(super) fn matches(&self, expected: &Signature) -> bool {
        if self.arity() != expected.params.len() {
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
        namespaces: &Arc<HashMap<String, String>>,
    ) -> Result<Self, ErrorCode> {
        if self.arity() != signature.params.len() {
            return Err(XPTY0004);
        }
        Ok(Self(Arc::new(Binding::Coerced {
            target: self.clone(),
            signature: signature.clone(),
            namespaces: namespaces.clone(),
        })))
    }

    pub fn name(&self) -> Option<&QName> {
        match self.0.as_ref() {
            Binding::Named { name, .. } => Some(name),
            Binding::Coerced { target, .. } => target.name(),
            _ => None,
        }
    }
    pub fn arity(&self) -> usize {
        match self.0.as_ref() {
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
        self.invoke_checked(args, 0, "", 0).map_err(|e| e.code)
    }

    pub(super) fn invoke_checked(
        &self,
        mut args: Vec<Sequence<'a>>,
        depth: usize,
        source: &str,
        offset: usize,
    ) -> Result<Sequence<'a>, Error> {
        let error = |code, msg| Error::new(source, offset, code, msg);
        match self.0.as_ref() {
            Binding::Array(_) | Binding::Map(_) => {
                functions::collections::lookup(self, &args[0]).map_err(|(c, m)| error(c, m))
            }
            Binding::Random(seed, p) => Ok(functions::collections::random(
                *seed,
                if *p { args.pop() } else { None },
            )),
            Binding::Named {
                name,
                focus,
                collation,
                namespaces,
                timezone,
                base_uri,
                resources,
                clock,
                ..
            } => {
                if name.uri == XS {
                    return types::cast(args.remove(0), &name.local, true, namespaces)
                        .map_err(|code| error(code, "XML Schema constructor failed"));
                }
                let ctx = DynamicContext {
                    focus: focus.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    clock: clock.clone(),
                    call_depth: depth,
                    ..DynamicContext::default()
                };
                functions::invoke(
                    &functions::signatures::key(name),
                    args,
                    &ctx,
                    collation,
                    namespaces,
                    source,
                    offset,
                )
            }
            Binding::Coerced {
                target,
                signature,
                namespaces,
            } => {
                if depth >= 64 {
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
                let result = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                    target.invoke_checked(values, depth + 1, source, offset)
                })?;
                types::convert(result, Some(&signature.result), namespaces)
                    .map_err(|code| error(code, "invalid coerced result"))
            }
            Binding::Partial {
                target, arguments, ..
            } => {
                let mut supplied = args.into_iter();
                let values = arguments
                    .iter()
                    .map(|v| v.clone().unwrap_or_else(|| supplied.next().unwrap()))
                    .collect();
                target.invoke_checked(values, depth, source, offset)
            }
            Binding::Closure {
                definition,
                query,
                variables,
                timezone,
                base_uri,
                resources,
                clock,
                scan_only,
            } => {
                if depth >= 64 {
                    return Err(error(Unsupported, "function call nesting limit exceeded"));
                }
                let ctx = DynamicContext {
                    variables: variables.clone(),
                    implicit_timezone: *timezone,
                    base_uri: base_uri.clone(),
                    resources: resources.clone(),
                    clock: clock.clone(),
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
                let result = stacker::maybe_grow(512 * 1024, 2 * 1024 * 1024, || {
                    query.eval(&definition.body, &ctx, &mut locals)
                })?;
                types::convert(result, definition.result.as_ref(), &query.namespaces)
                    .map_err(|code| error(code, "invalid function result"))
            }
        }
    }
}
