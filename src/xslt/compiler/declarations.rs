use super::*;
use serialization::{CharacterMap, Definitions};

impl Element<'_> {
    fn map_names(self, value: &str) -> Result<Vec<QName>> {
        value
            .split_ascii_whitespace()
            .map(|s| self.qname(s))
            .collect()
    }
    pub(super) fn character_map(self, defs: &mut Definitions) -> Result<()> {
        self.check(&["name", "use-character-maps"])?;
        let name = self.qname(self.require("name")?)?;
        let mut map = CharacterMap {
            uses: self.map_names(self.attr("use-character-maps").unwrap_or(""))?,
            ..Default::default()
        };
        for pre in self.content() {
            let child = Self { pre, ..self };
            if self
                .doc
                .name(pre)
                .is_none_or(|n| n.uri != XSL || n.local != "output-character")
            {
                return Err(error("XTSE0010", "expected xsl:output-character"));
            }
            child.check(&["character", "string"])?;
            child.empty()?;
            let mut chars = child.require("character")?.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                return Err(error("XTSE0020", "expected one character"));
            };
            map.entries.insert(c, child.require("string")?.into());
        }
        if defs.maps.insert(name.clone(), map).is_some() {
            return Err(error("XTSE1580", name.local));
        }
        Ok(())
    }
    pub(super) fn output(
        self,
        defs: &mut Definitions,
        resolve: &impl Fn(&str) -> Option<String>,
    ) -> Result<()> {
        if self.content().next().is_some() {
            return Err(error("XTSE0010", "xsl:output must be empty"));
        }
        let def = match self.attr("name") {
            Some(n) => defs.named.entry(self.qname(n)?).or_default(),
            None => &mut defs.principal,
        };
        let sc = self.context()?;
        let default_ns = self
            .doc
            .namespace_scope(self.pre)
            .find(|(p, _)| p.is_empty())
            .map_or("", |(_, u)| u);
        let mut values = HashMap::new();
        for (n, raw) in self.attrs() {
            if !n.uri.is_empty() {
                continue;
            }
            let key = n.local;
            let Some(normalized) = serialization::property(def, key, raw, &sc, default_ns)? else {
                continue;
            };
            values.insert(key.to_string(), normalized);
        }
        if let Some(xml) = self.attr("parameter-document").and_then(resolve) {
            let external = crate::query::Serialization::from_document(&xml)
                .map_err(|(code, msg)| error(code.to_string(), msg))?;
            values.extend(external.values);
            def.params.cdata.extend(external.cdata);
            def.params.suppress.extend(external.suppress);
            def.params.replacements.extend(external.replacements);
        }
        for (key, normalized) in values {
            if let Some(previous) = def.params.values.get(&key)
                && *previous != normalized
            {
                return Err(error("XTSE1560", format!("conflicting output {key}")));
            }
            def.params.values.insert(key, normalized);
        }
        Ok(())
    }
}

impl Element<'_> {
    pub(super) fn redirect(self, sc: &StaticContext, depth: usize) -> Result<Instruction> {
        let format = self.attr("format").map(|s| avt(sc, s)).transpose()?;
        if let Some(parts) = &format
            && !parts.iter().any(|s| matches!(s, Segment::Expression(_)))
        {
            let name = match parts.first() {
                Some(Segment::Text(s)) => s.as_str(),
                _ => "",
            };
            let q = sc
                .variable_name(name)
                .map_err(|_| error("XTDE1460", name))?;
            if !self.declarations.formats.contains(&q) {
                return Err(error("XTDE1460", name));
            }
        }
        let mut properties = vec![];
        for (name, raw) in self.attrs() {
            if !name.uri.is_empty() {
                continue;
            }
            let key = match name.local {
                "format"
                | "href"
                | "validation"
                | "type"
                | "use-character-maps"
                | "version"
                | "default-collation"
                | "xpath-default-namespace"
                | "default-mode"
                | "expand-text"
                | "exclude-result-prefixes" => continue,
                "output-version" => "version",
                "parameter-document" => continue,
                "use-when" => {
                    return Err(unsupported(format!("xsl:result-document @{}", name.local)));
                }
                k if k.starts_with('_') => {
                    // Shadow attributes use the static XPath context.
                    let mut context = sc.clone();
                    context.xslt = false;
                    avt(&context, raw)?;
                    return Err(unsupported("shadow attribute on xsl:result-document"));
                }
                "name" => return Err(error("XTSE0090", name.local)),
                key => key,
            };
            let parts = avt(sc, raw)?;
            if !parts.iter().any(|s| matches!(s, Segment::Expression(_))) {
                let text = match parts.first() {
                    Some(Segment::Text(s)) => s.as_str(),
                    _ => "",
                };
                serialization::property(&mut Default::default(), key, text, sc, "")?;
            }
            properties.push((key.into(), parts));
        }
        let attr = |k| self.attr(k).map(|s| avt(sc, s)).transpose();
        Ok(Instruction::ResultDocument(Box::new(Redirect {
            location: sc.xslt_location.clone(),
            parameter_document: match attr("parameter-document")? {
                Some(parts) => Some((self.location("")?, parts)),
                None => None,
            },
            href: attr("href")?,
            format,
            namespaces: self
                .doc
                .namespace_scope(self.pre)
                .map(|(p, u)| (p.into(), u.into()))
                .collect(),
            properties,
            maps: self.map_names(self.attr("use-character-maps").unwrap_or(""))?,
            validation: self.validation()?,
            body: self.body(depth + 1)?,
        })))
    }
}
