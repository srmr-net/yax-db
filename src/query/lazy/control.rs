use super::{Arc, Atomic, DynamicContext, Error, Expr, Item, Locals, Query, Stored, Stream, binding, functions, operators};
use crate::query::{ErrorPhase, parser, schema};
use crate::query::ErrorCode::{Unsupported, XPTY0004};
use parser::{
    Test,
    control::{Control, ERROR_FIELDS, error_name},
};

impl Query {
    pub(super) fn control<'q, 'a: 'q>(
        &'q self,
        control: &'q Control,
        ctx: &DynamicContext<'a>,
        locals: &mut Locals<'q, 'a>,
    ) -> Result<Stream<'a>, Error> {
        match control {
            Control::Switch(input, cases, default) => {
                let single = |expr: &'q Expr, locals: &mut Locals<'q, 'a>| {
                    let mut items = self.stream(expr, ctx, locals)?.atomizing();
                    let first = items.next().transpose()?;
                    if items.next().transpose()?.is_some() {
                        return Err(Error::new(
                            &self.source,
                            expr.offset,
                            XPTY0004,
                            "expected a singleton switch operand",
                        ));
                    }
                    first
                        .as_ref()
                        .map(operators::atomize)
                        .transpose()
                        .map_err(|(c, m)| Error::new(&self.source, expr.offset, c, m))
                };
                let value = single(input, locals)?;
                for (keys, body) in cases {
                    for key in keys {
                        let matches = match (&value, single(key, locals)?) {
                            (None, None) => true,
                            (Some(a), Some(b)) => functions::atomic_equal(
                                a,
                                &b,
                                &self.collation,
                                ctx.implicit_timezone,
                            )
                            .map_err(|(c, m)| Error::new(&self.source, key.offset, c, m))?,
                            _ => false,
                        };
                        if matches {
                            return self.stream(body, ctx, locals);
                        }
                    }
                }
                self.stream(default, ctx, locals)
            }
            Control::Typeswitch(input, cases, default) => {
                let value = self.eval(input, ctx, locals)?;
                let case = cases
                    .iter()
                    .find(|case| case.types.iter().any(|t| t.matches(&value)))
                    .unwrap_or(default);
                if let Some(name) = &case.variable {
                    locals.push((name, Stored::items(value)));
                    let result = self.stream(&case.body, ctx, locals);
                    locals.pop();
                    result
                } else {
                    self.stream(&case.body, ctx, locals)
                }
            }
            Control::Try(body, handlers) => {
                // Consume the protected stream before publishing any items.
                let checkpoint = ctx
                    .updates
                    .as_ref()
                    .map(|sink| sink.lock().unwrap_or_else(|e| e.into_inner()).checkpoint());
                let epoch = binding::begin_try();
                let result = self.eval(body, ctx, locals);
                if let (Some(sink), Some(checkpoint)) = (&ctx.updates, checkpoint) {
                    sink.lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .finish_try(checkpoint, result.is_ok())
                        .map_err(|code| {
                            Error::new(
                                &self.source,
                                body.offset,
                                code,
                                "conflicting updates across try boundary",
                            )
                        })?;
                }
                let err = match result {
                    Ok(items) => return Ok(Stream::items(items)),
                    Err(e)
                        if e.phase == ErrorPhase::Dynamic
                            && e.code != Unsupported
                            && e.binding_epoch >= epoch =>
                    {
                        e
                    }
                    Err(e) => return Err(e),
                };
                let name = err
                    .error_name
                    .clone()
                    .unwrap_or_else(|| error_name(&err.code.to_string()));
                let Some((_, handler)) = handlers.iter().find(|(tests, _)| {
                    tests.iter().any(|test| match test {
                        Test::Name(q) => q == &name,
                        Test::Wildcard { uri, local } => {
                            uri.as_ref().is_none_or(|u| u == &name.uri)
                                && local.as_ref().is_none_or(|l| l == &name.local)
                        }
                        _ => false,
                    })
                }) else {
                    return Err(err);
                };
                let (code, value) = err
                    .payload
                    .as_ref()
                    .and_then(|id| {
                        let values = ctx.evaluation.error_values.upgrade()?;
                        let token = Arc::downgrade(id);
                        values
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .iter()
                            .find(|v| v.token.ptr_eq(&token))
                            .map(|v| (v.code.clone(), v.value.clone()))
                    })
                    .unwrap_or_default();
                let code = code.unwrap_or_else(|| {
                    let lexical = format!("err:{}", name.local);
                    let qname = Atomic::QName(name);
                    Item::Atomic(if err.error_name.is_some() {
                        qname
                    } else {
                        schema::derived("QName", lexical, Some(qname))
                    })
                });
                let mut scope = ctx.capture(locals);
                let fields = [
                    vec![code],
                    vec![Item::Atomic(Atomic::String(err.message))],
                    value,
                    vec![],
                    vec![Item::Atomic(Atomic::Integer(err.line as i64))],
                    vec![Item::Atomic(Atomic::Integer(err.column as i64))],
                    vec![],
                ];
                for (field, items) in ERROR_FIELDS.into_iter().zip(fields) {
                    scope.bind(error_name(field), items);
                }
                self.stream(handler, &scope, &mut vec![])
            }
        }
    }
}
