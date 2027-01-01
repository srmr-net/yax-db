use super::*;

impl Element<'_> {
    fn option_avt(self, key: &str, sc: &StaticContext) -> Result<Option<Vec<Segment>>> {
        self.attr(key).map(|v| avt(sc, v)).transpose()
    }

    pub(super) fn sorts(self, depth: usize) -> Result<(Vec<Sort>, usize)> {
        let mut sorts = vec![];
        let mut skip = 0;
        let mut body = false;
        for (index, pre) in self.content().enumerate() {
            if !self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "sort")
            {
                if self.doc.name(pre).is_some()
                    || !self
                        .doc
                        .value(pre)
                        .unwrap_or("")
                        .trim_matches([' ', '\t', '\r', '\n'])
                        .is_empty()
                {
                    body = true;
                }
                continue;
            }
            skip = index + 1;
            if body {
                return Err(error("XTSE0010", "sort keys must come first"));
            }
            let e = Self { pre, ..self };
            sorts.push(e.sort_key(depth, sorts.is_empty(), false)?);
        }
        Ok((sorts, skip))
    }

    pub(super) fn sort_key(self, depth: usize, first: bool, merge: bool) -> Result<Sort> {
        let e = self;
        e.check(&[
            "select",
            "order",
            "data-type",
            "lang",
            "case-order",
            "collation",
            "stable",
        ])?;
        let sc = e.context()?;
        if merge && e.attr("stable").is_some() {
            return Err(error("XTSE0090", "stable on xsl:merge-key"));
        }
        if !first && e.attr("stable").is_some() {
            return Err(error("XTSE1017", "stable only allowed on first key"));
        }
        let key = match (e.attr("select"), e.content().next()) {
            (Some(_), Some(_)) => {
                return Err(error(
                    if merge { "XTSE3200" } else { "XTSE1015" },
                    "sort select with content",
                ));
            }
            (None, Some(_)) => Initializer::Body(e.body(depth + 1)?),
            (select, None) => Initializer::Select(xpath(&sc, select.unwrap_or("."))?),
        };
        for (attr, allowed) in [
            ("order", &["ascending", "descending"][..]),
            ("case-order", &["lower-first", "upper-first", "#default"]),
            ("stable", &["yes", "no", "true", "false", "0", "1"]),
        ] {
            if let Some(v) = e.attr(attr)
                && !v.contains('{')
                && !allowed.contains(&v.trim())
            {
                return Err(error("XTSE0020", attr));
            }
        }
        Ok(Sort {
            key,
            order: e.option_avt("order", &sc)?,
            data_type: e.option_avt("data-type", &sc)?,
            collation: e.option_avt("collation", &sc)?,
            lang: e.option_avt("lang", &sc)?,
            case_order: e.option_avt("case-order", &sc)?,
            stable: e.option_avt("stable", &sc)?,
            default: sc.collation,
        })
    }

    pub(super) fn iteration(self, depth: usize, sc: &StaticContext) -> Result<Instruction> {
        let kind = self.name().local;
        if kind == "for-each-group" {
            self.check(&[
                "select",
                "group-by",
                "group-adjacent",
                "group-starting-with",
                "group-ending-with",
                "collation",
                "composite",
            ])?;
        } else {
            self.check(&["select"])?;
        }
        let (sorts, skip) = self.sorts(depth)?;
        let body = self.body_after(depth + 1, skip)?;
        if kind == "perform-sort" {
            if sorts.is_empty() {
                return Err(error("XTSE0010", "xsl:perform-sort requires xsl:sort"));
            }
            let input = if let Some(select) = self.attr("select") {
                if !body.is_empty() {
                    return Err(error("XTSE1040", "perform-sort select with content"));
                }
                Initializer::Select(xpath(sc, select)?)
            } else {
                Initializer::Body(body)
            };
            return Ok(Instruction::PerformSort(input, sorts));
        }
        let select = xpath(sc, self.require("select")?)?;
        if kind == "for-each" {
            return Ok(Instruction::ForEach(select, sorts, body));
        }
        let keys = [
            "group-by",
            "group-adjacent",
            "group-starting-with",
            "group-ending-with",
        ];
        let mut specified = keys
            .into_iter()
            .filter_map(|k| self.attr(k).map(|v| (k, v)));
        let (Some((key, value)), None) = (specified.next(), specified.next()) else {
            return Err(error("XTSE1080", "expected one grouping criterion"));
        };
        let grouping = if matches!(key, "group-by" | "group-adjacent") {
            Grouping::Key {
                query: xpath(sc, value)?,
                adjacent: key == "group-adjacent",
                composite: self.flag("composite")?,
                collation: self.option_avt("collation", sc)?,
                default: sc.collation.clone(),
            }
        } else {
            if self.attr("collation").is_some() {
                return Err(error("XTSE1090", "collation requires a grouping key"));
            }
            if self.attr("composite").is_some() {
                return Err(error("XTSE1090", "composite requires a grouping key"));
            }
            let mut patterns = vec![];
            let mut predicates = vec![];
            for part in patterns::split(value, '|')? {
                if part == "."
                    || part
                        .strip_prefix('.')
                        .is_some_and(|p| p.trim_start().starts_with('['))
                {
                    predicates.push(xpath(sc, part)?);
                } else {
                    patterns.push(
                        Pattern::compile(
                            sc,
                            self.option("xpath-default-namespace").unwrap_or(""),
                            part,
                        )?
                        .0,
                    );
                }
            }
            Grouping::Pattern {
                predicates,
                patterns,
                ending: key == "group-ending-with",
            }
        };
        Ok(Instruction::Group(select, Box::new(grouping), sorts, body))
    }
}

impl Element<'_> {
    fn loop_result(self, depth: usize) -> Result<Vec<Instruction>> {
        self.check(&["select"])?;
        if let Some(expr) = self.attr("select") {
            if self.content().next().is_some() {
                return Err(error(
                    "XTSE3125",
                    "select and content are mutually exclusive",
                ));
            }
            Ok(vec![Instruction::Sequence(xpath(&self.context()?, expr)?)])
        } else {
            self.body(depth + 1)
        }
    }

    pub(super) fn iterate(self, depth: usize, sc: &StaticContext) -> Result<Instruction> {
        self.check(&["select"])?;
        let select = xpath(sc, self.require("select")?)?;
        let mut params = vec![];
        let mut names = std::collections::HashSet::new();
        let mut completion = vec![];
        let mut skip = 0;
        for pre in self.content() {
            let Some(n) = self.doc.name(pre).filter(|n| n.uri == XSL) else {
                break;
            };
            let e = Self { pre, ..self };
            match n.local {
                "param" => {
                    if e.attr("required").is_some() || e.attr("tunnel").is_some() {
                        return Err(error("XTSE0090", "invalid iteration parameter attribute"));
                    }
                    let b = e.binding(false, depth)?;
                    if !names.insert(b.name.clone()) {
                        return Err(error("XTSE0580", b.name.local));
                    }
                    if b.mandatory() {
                        return Err(error("XTSE3520", b.name.local));
                    }
                    params.push(b);
                    skip += 1;
                }
                "on-completion" => {
                    completion = e.loop_result(depth)?;
                    skip += 1;
                    break;
                }
                _ => break,
            }
        }
        let body = self.body_after(depth + 1, skip)?;
        validate_transfers(&body, true, &names)?;
        Ok(Instruction::Iterate(Box::new(Iteration {
            select,
            params,
            body,
            completion,
        })))
    }

    // Only conditional branches and try/catch can relay a tail transfer.
    pub(super) fn loop_transfer(self, depth: usize) -> Result<Instruction> {
        let mut child = self;
        let mut tail = true;
        loop {
            let Some(pre) = self.doc.table().parent(child.pre).filter(|&p| p != 0) else {
                return Err(error("XTSE0010", "iteration control outside xsl:iterate"));
            };
            let parent = Self { pre, ..self };
            let n = parent.name();
            if n.uri != XSL
                || !matches!(
                    n.local,
                    "choose" | "if" | "when" | "otherwise" | "try" | "catch" | "iterate"
                )
            {
                tail = false;
            }
            if n.uri == XSL && n.local == "iterate" {
                break;
            }
            child = parent;
        }
        if !tail {
            return Err(error(
                "XTSE3120",
                "iteration control must be in tail position",
            ));
        }
        if self.name().local == "break" {
            return Ok(Instruction::Break(self.loop_result(depth)?));
        }
        self.check(&[])?;
        for pre in self.content() {
            if !self
                .doc
                .name(pre)
                .is_some_and(|n| n.uri == XSL && n.local == "with-param")
            {
                return Err(error("XTSE0010", "expected xsl:with-param"));
            }
            if (Self { pre, ..self }).attr("tunnel").is_some() {
                return Err(error("XTSE0090", "tunnel on iteration argument"));
            }
        }
        Ok(Instruction::NextIteration(self.arguments(depth, 0)?))
    }
}

// Validate the complete body after parsing, so misplaced declarations are
// diagnosed before control flow. Nested iterate instructions own their exits.
fn validate_transfers(
    body: &[Instruction],
    tail: bool,
    names: &std::collections::HashSet<QName>,
) -> Result<()> {
    for (i, ins) in body.iter().enumerate() {
        let last = tail && i + 1 == body.len();
        match ins {
            Instruction::NextIteration(_) | Instruction::Break(_) if !last => {
                return Err(error(
                    "XTSE3120",
                    "iteration control must be in tail position",
                ));
            }
            Instruction::NextIteration(args) => {
                if let Some(arg) = args.iter().find(|b| !names.contains(&b.name)) {
                    return Err(error("XTSE3130", arg.name.local.clone()));
                }
            }
            Instruction::Choose(branches, fallback) => {
                for (_, branch) in branches {
                    validate_transfers(branch, last, names)?;
                }
                validate_transfers(fallback, last, names)?;
            }
            Instruction::Conditional(body) => validate_transfers(body, last, names)?,
            Instruction::Try(attempt) => {
                validate_transfers(&attempt.body, last, names)?;
                for h in &attempt.handlers {
                    validate_transfers(&h.body, last, names)?;
                }
            }
            _ => (),
        }
    }
    Ok(())
}

impl Element<'_> {
    pub(super) fn analyze_string(self, depth: usize, sc: &StaticContext) -> Result<Instruction> {
        self.check(&["select", "regex", "flags"])?;
        let select = xpath(sc, self.require("select")?)?;
        let regex = avt(sc, self.require("regex")?)?;
        let flags = avt(sc, self.attr("flags").unwrap_or(""))?;
        let mut matching = None;
        let mut non_matching = None;
        let mut fallback = false;
        for pre in self.content() {
            let e = Self { pre, ..self };
            let kind = self.doc.name(pre).filter(|n| n.uri == XSL).map(|n| n.local);
            let slot = match kind {
                Some("matching-substring")
                    if !fallback && matching.is_none() && non_matching.is_none() =>
                {
                    &mut matching
                }
                Some("non-matching-substring") if !fallback && non_matching.is_none() => {
                    &mut non_matching
                }
                Some("fallback") => {
                    fallback = true;
                    continue;
                }
                _ => return Err(error("XTSE0010", "invalid xsl:analyze-string content")),
            };
            e.check(&[])?;
            *slot = Some(e.body(depth + 1)?);
        }
        if matching.is_none() && non_matching.is_none() {
            return Err(error("XTSE1130", "missing substring branch"));
        }
        Ok(Instruction::AnalyzeString(Box::new(AnalyzeString {
            select,
            regex,
            flags,
            matching: matching.unwrap_or_default(),
            non_matching: non_matching.unwrap_or_default(),
        })))
    }
}
