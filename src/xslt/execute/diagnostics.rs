//! Messages have their own document builder. Emitting one never flushes the
//! caller's pending attributes or contributes items to its result sequence.
use super::*;

impl Executable {
    pub(super) fn diagnostic<'a>(
        &self,
        d: &Diagnostic,
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<()> {
        let assertion = d.test.is_some();
        if let Some(test) = &d.test {
            if !g.entries.assertions {
                return Ok(());
            }
            let result = f.evaluate(test, g)?;
            if crate::query::effective_boolean(&result)
                .ok_or_else(|| error("FORG0006", "invalid assertion test"))?
            {
                return Ok(());
            }
        }
        let terminate = assertion
            || match expand(&d.terminate, &f, g)?.trim() {
                "yes" | "1" | "true" => true,
                "no" | "0" | "false" => false,
                v => return Err(error("XTDE0030", v)),
            };
        let default = if assertion { "XTMM9001" } else { "XTMM9000" };
        let mut code = error_variable(default);
        if let Some(parts) = &d.code {
            let raw = expand(parts, &f, g)?;
            let mut context = StaticContext::default();
            for (prefix, uri) in &d.namespaces {
                if !prefix.is_empty() {
                    context.namespace(prefix, uri);
                }
            }
            if let Ok(name) = context.variable_name(&raw) {
                code = name;
            }
        }
        f.depth += 1;
        if f.depth > 4096 {
            return Err(unsupported("template depth limit"));
        }
        let content = stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            let mut out = Output::new(false);
            if let Some(select) = &d.select {
                out.sequence(f.evaluate(select, g)?)?;
            }
            self.render_into(Frame::Body(&d.body, f), g, &mut out)?;
            out.document()
        });
        // An error producing diagnostic content is itself reported as text.
        // Never turn an unimplemented instruction into a successful execution.
        let doc = match content {
            Ok(doc) => doc,
            Err(e) if e.code == "UNSUPPORTED" => return Err(e),
            Err(e) => {
                let mut out = Output::new(false);
                out.text(&e.to_string())?;
                out.document()?
            }
        };
        let content = Node::generated(doc, 0);
        let failure = terminate.then(|| {
            let name = if code.uri == ERR {
                code.local.clone()
            } else {
                format!("Q{{{}}}{}", code.uri, code.local)
            };
            error(name, content.string_value())
        });
        g.entries.messages.lock().unwrap().push(Message {
            code,
            terminate,
            assertion,
            content,
        });
        match failure {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    pub(super) fn attempt<'a>(
        &self,
        body: &[Instruction],
        handlers: &[Handler],
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
        output: &mut Output<'a>,
        params: &[Binding],
    ) -> Result<Transfer<'a>> {
        let run = |body: &[Instruction], mut focus: Focus<'a>| {
            focus.depth += 1;
            if focus.depth > 4096 {
                return Err(unsupported("template depth limit"));
            }
            stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
                let mut temp = Output::new(true);
                let signal = self.render_control(Frame::Body(body, focus), g, &mut temp, params)?;
                Ok((temp.value()?, signal))
            })
        };
        let checkpoint = g.destinations.as_ref().map(|d| d.checkpoint());
        let first = g.entries.messages.lock().unwrap().len();
        let e = match run(body, f.clone()) {
            Ok((items, signal)) => {
                output.sequence(items)?;
                return Ok(signal);
            }
            Err(e) if e.code == "UNSUPPORTED" => return Err(e),
            Err(e) => e,
        };
        let code = expanded_error(&e.code);
        let Some(handler) = handlers.iter().find(|h| {
            h.names.iter().any(|(uri, local)| {
                uri.as_ref().is_none_or(|u| u == &code.uri)
                    && local.as_ref().is_none_or(|l| l == &code.local)
            })
        }) else {
            return Err(e);
        };
        if let (Some(dest), Some(before)) = (&g.destinations, checkpoint) {
            dest.rollback(before);
        }
        let value = g.entries.messages.lock().unwrap()[first..]
            .last()
            .filter(|m| m.terminate && m.code == code)
            .map(|m| vec![Item::Node(m.content.clone())])
            .unwrap_or_default();
        let locals = Arc::make_mut(&mut f.locals);
        // Source locations are optional until the compiler carries spans.
        for name in ERROR_LOCATION_VARS {
            locals.insert(error_variable(name), vec![]);
        }
        let qname = if code.uri == ERR {
            crate::atomic::schema_value(
                "QName",
                &format!("err:{}", code.local),
                &HashMap::from([("err".into(), ERR.into())]),
            )
        } else {
            None
        };
        locals.insert(
            error_variable("code"),
            vec![Item::Atomic(qname.unwrap_or(Atomic::QName(code)))],
        );
        locals.insert(
            error_variable("description"),
            vec![Item::Atomic(Atomic::String(e.message))],
        );
        locals.insert(error_variable("value"), value);
        let (items, signal) = run(&handler.body, f)?;
        output.sequence(items)?;
        Ok(signal)
    }
}
