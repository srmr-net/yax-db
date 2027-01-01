use super::*;

impl Element<'_> {
    pub(super) fn diagnostic(self, sc: &StaticContext, depth: usize) -> Result<Instruction> {
        let assertion = self.name().local == "assert";
        let test = if assertion {
            self.check(&["test", "select", "error-code", "use-when"])?;
            Some(xpath(sc, self.require("test")?)?)
        } else {
            self.check(&["terminate", "select", "error-code", "use-when"])?;
            if self
                .attr("terminate")
                .is_some_and(|s| !s.contains(['{', '}']))
            {
                self.flag("terminate")?;
            }
            None
        };
        Ok(Instruction::Diagnostic(Box::new(Diagnostic {
            location: sc.xslt_location.clone(),
            test,
            terminate: avt(sc, self.attr("terminate").unwrap_or("no"))?,
            code: self.attr("error-code").map(|s| avt(sc, s)).transpose()?,
            namespaces: self.scope(),
            select: self.attr("select").map(|s| xpath(sc, s)).transpose()?,
            body: self.body(depth + 1)?,
        })))
    }

    pub(super) fn attempt(self, sc: &StaticContext, depth: usize) -> Result<Instruction> {
        self.check(&["select", "rollback-output"])?;
        let rollback = self.attr("rollback-output").is_none() || self.flag("rollback-output")?;
        let start = self
            .content()
            .position(|pre| {
                self.doc
                    .name(pre)
                    .is_some_and(|n| n.uri == XSL && n.local == "catch")
            })
            .ok_or_else(|| error("XTSE0010", "missing xsl:catch"))?;
        let body = if let Some(expr) = self.attr("select") {
            if start != 0 {
                return Err(error("XTSE3140", "try select with content"));
            }
            vec![Instruction::Sequence(xpath(sc, expr)?)]
        } else {
            self.body_range(depth + 1, 0, start)?
        };
        let mut handlers = vec![];
        for pre in self.content().skip(start) {
            if self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "fallback")
            {
                continue;
            }
            if !self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "catch")
            {
                return Err(error("XTSE0010", "expected xsl:catch"));
            }
            let e = Self { pre, ..self };
            e.check(&["errors", "select"])?;
            let mut names = vec![];
            for token in e.attr("errors").unwrap_or("*").split_ascii_whitespace() {
                names.push(if token == "*" {
                    (None, None)
                } else if let Some(local) = token.strip_prefix("*:") {
                    if !crate::import::ncname(local) {
                        return Err(error("XTSE0280", token));
                    }
                    (None, Some(local.to_owned()))
                } else if let Some(prefix) = token.strip_suffix('*') {
                    if !(prefix.ends_with(':')
                        || (prefix.starts_with("Q{") && prefix.ends_with('}')))
                    {
                        return Err(error("XTSE0020", token));
                    }
                    (Some(e.qname(&format!("{prefix}x"))?.uri), None)
                } else {
                    let q = e.qname(token)?;
                    (Some(q.uri), Some(q.local))
                });
            }
            if names.is_empty() {
                return Err(error("XTSE0020", "empty catch errors"));
            }
            let body = if let Some(expr) = e.attr("select") {
                if e.content().next().is_some() {
                    return Err(error("XTSE3150", "catch select with content"));
                }
                vec![Instruction::Sequence(xpath(&e.context()?, expr)?)]
            } else {
                e.body(depth + 1)?
            };
            handlers.push(Handler { names, body });
        }
        Ok(Instruction::Try(Box::new(Attempt {
            body,
            handlers,
            rollback,
            location: sc.xslt_location.clone(),
        })))
    }
}
