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
            if !sorts.is_empty() && e.attr("stable").is_some() {
                return Err(error("XTSE1017", "stable only allowed on first key"));
            }
            let key = match (e.attr("select"), e.content().next()) {
                (Some(_), Some(_)) => return Err(error("XTSE1015", "sort select with content")),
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
            sorts.push(Sort {
                key,
                order: avt(&sc, e.attr("order").unwrap_or("ascending"))?,
                data_type: e.option_avt("data-type", &sc)?,
                collation: e.option_avt("collation", &sc)?,
                lang: e.option_avt("lang", &sc)?,
                case_order: e.option_avt("case-order", &sc)?,
                stable: e.option_avt("stable", &sc)?,
                default: sc.collation,
            });
        }
        Ok((sorts, skip))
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
