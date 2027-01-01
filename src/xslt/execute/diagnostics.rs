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
        let mut messages = g.entries.messages.lock().unwrap();
        let failure = terminate.then(|| {
            let name = if code.uri == ERR {
                code.local.clone()
            } else {
                format!("Q{{{}}}{}", code.uri, code.local)
            };
            let mut e = error(name, content.string_value());
            e.failure.diagnostic = Some(messages.len());
            e.failure.location = d.location.clone();
            e
        });
        messages.push(Message {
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
        attempt: &Attempt,
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
        output: &mut Output<'a>,
        params: &[Binding],
    ) -> Result<Transfer<'a>> {
        let run = |body: &[Instruction], mut focus: Focus<'a>, written: &mut bool| {
            focus.depth += 1;
            if focus.depth > 4096 {
                return Err(unsupported("template depth limit"));
            }
            stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
                let mut temp = Output::new(true);
                let signal = self.render_control(Frame::Body(body, focus), g, &mut temp, params);
                *written = temp.has_output();
                let signal = signal?;
                Ok((temp.value()?, signal))
            })
        };
        let checkpoint = g.destinations.as_ref().map(|d| d.checkpoint());
        let mut written = false;
        let e = match run(&attempt.body, f.clone(), &mut written) {
            Ok((items, signal)) => {
                output.sequence(items)?;
                return Ok(signal);
            }
            Err(e) if e.code == "UNSUPPORTED" || e.failure.global => return Err(e),
            Err(e) => e,
        };
        let code = expanded_error(&e.code);
        let Some(handler) = attempt.handlers.iter().find(|h| {
            h.names.iter().any(|(uri, local)| {
                uri.as_ref().is_none_or(|u| u == &code.uri)
                    && local.as_ref().is_none_or(|l| l == &code.local)
            })
        }) else {
            return Err(e);
        };
        if !attempt.rollback && written {
            return Err(error(
                "XTDE3530",
                format!("cannot catch {} after writing output", e.code),
            ));
        }
        if let (Some(dest), Some(before)) = (&g.destinations, checkpoint) {
            dest.rollback(before);
        }
        let (original_code, value) = if let Some(token) = &e.failure.payload {
            let weak = Arc::downgrade(token);
            g.entries
                .errors
                .lock()
                .unwrap()
                .iter()
                .find(|entry| entry.token.ptr_eq(&weak))
                .map(|entry| (entry.code.clone(), entry.value.clone()))
                .unwrap_or_default()
        } else if let Some(index) = e.failure.diagnostic {
            let content = g.entries.messages.lock().unwrap()[index].content.clone();
            (None, vec![Item::Node(content)])
        } else {
            Default::default()
        };
        let locals = Arc::make_mut(&mut f.locals);
        for name in ERROR_LOCATION_VARS {
            locals.insert(error_variable(name), vec![]);
        }
        if let Some(loc) = e.failure.location.as_ref().or(attempt.location.as_ref()) {
            if !loc.module.is_empty() {
                locals.insert(
                    error_variable("module"),
                    vec![Item::Atomic(Atomic::String(loc.module.to_string()))],
                );
            }
            for (key, n) in [("line-number", loc.line), ("column-number", loc.column)] {
                locals.insert(
                    error_variable(key),
                    vec![Item::Atomic(Atomic::Integer(n as i64))],
                );
            }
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
            vec![
                original_code.unwrap_or_else(|| Item::Atomic(qname.unwrap_or(Atomic::QName(code)))),
            ],
        );
        locals.insert(
            error_variable("description"),
            vec![Item::Atomic(Atomic::String(e.message))],
        );
        locals.insert(error_variable("value"), value);
        let result = run(&handler.body, f, &mut written);
        if let Some(dest) = &g.destinations {
            dest.finish_handler();
        }
        let (items, signal) = result?;
        output.sequence(items)?;
        Ok(signal)
    }
}
