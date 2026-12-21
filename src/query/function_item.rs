//! Named functions retain the context of the reference across query boundaries.
use super::*;

#[derive(Debug, Clone)]
pub struct FunctionItem<'a>(Arc<Binding<'a>>);

#[derive(Debug)]
struct Binding<'a> {
    name: QName,
    arity: usize,
    focus: Option<(Item<'a>, usize, usize)>,
    collation: Collation,
    namespaces: Arc<HashMap<String, String>>,
    timezone: i16,
}

// Rust equality tracks cloned handles. XPath comparisons reject function items.
impl PartialEq for FunctionItem<'_> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<'a> FunctionItem<'a> {
    pub(super) fn new(name: &QName, arity: usize, query: &Query, ctx: &DynamicContext<'a>) -> Self {
        Self(Arc::new(Binding {
            name: name.clone(),
            arity,
            focus: if arity == 0 { ctx.focus.clone() } else { None },
            collation: query.collation.clone(),
            namespaces: query.namespaces.clone(),
            timezone: ctx.implicit_timezone,
        }))
    }

    pub fn name(&self) -> &QName {
        &self.0.name
    }
    pub fn arity(&self) -> usize {
        self.0.arity
    }

    /// Invoke this reference with one sequence per argument, using the
    /// focus, namespaces and comparison settings captured at creation.
    pub fn invoke(&self, args: Vec<Sequence<'a>>) -> Result<Sequence<'a>, ErrorCode> {
        if args.len() != self.arity() {
            return Err(XPTY0004);
        }
        self.invoke_checked(args).map_err(|(code, _)| code)
    }

    // Query evaluation checks arity before evaluating the arguments.
    pub(super) fn invoke_checked(
        &self,
        mut args: Vec<Sequence<'a>>,
    ) -> Result<Sequence<'a>, operators::Fault> {
        let binding = &self.0;
        if binding.name.uri == XS {
            return types::cast(
                args.remove(0),
                &binding.name.local,
                true,
                &binding.namespaces,
            )
            .map_err(|code| (code, "XML Schema constructor failed"));
        }
        let ctx = DynamicContext {
            focus: binding.focus.clone(),
            implicit_timezone: binding.timezone,
            ..DynamicContext::default()
        };
        functions::call(&binding.name.local, args, &ctx, &binding.collation)
    }
}
