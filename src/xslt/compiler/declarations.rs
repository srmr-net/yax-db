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
        let mut values = HashMap::new();
        for (n, raw) in self.attrs() {
            if !n.uri.is_empty() {
                continue;
            }
            let key = n.local;
            let value = raw.trim_matches([' ', '\t', '\r', '\n']);
            let invalid = || error("XTSE0020", format!("invalid output {key}={raw:?}"));
            let normalized = match key {
                "name"
                | "parameter-document"
                | "exclude-result-prefixes"
                | "xpath-default-namespace"
                | "default-mode"
                | "expand-text" => continue,
                "method" | "json-node-output-method" => {
                    let q = self.qname(value).map_err(|_| error("XTSE1570", value))?;
                    if !q.uri.is_empty() {
                        return Err(unsupported(format!("extension output method {value}")));
                    }
                    if !matches!(q.local.as_str(), "xml" | "html" | "xhtml" | "text")
                        && !(key == "method" && matches!(q.local.as_str(), "json" | "adaptive"))
                    {
                        return Err(error("XTSE1570", value));
                    }
                    q.local
                }
                "cdata-section-elements" | "suppress-indentation" => {
                    let list = if key == "cdata-section-elements" {
                        &mut def.params.cdata
                    } else {
                        &mut def.params.suppress
                    };
                    for token in value.split_ascii_whitespace() {
                        let mut q = self.qname(token)?;
                        if !token.contains(':') && !token.starts_with("Q{") {
                            q.uri = self
                                .doc
                                .namespace_scope(self.pre)
                                .find(|(prefix, _)| prefix.is_empty())
                                .map_or("", |(_, uri)| uri)
                                .into();
                        }
                        list.push((q.uri, q.local));
                    }
                    continue;
                }
                "use-character-maps" => {
                    def.uses.extend(self.map_names(value)?);
                    continue;
                }
                "standalone" if value == "omit" => "omit".into(),
                "build-tree"
                | "allow-duplicate-names"
                | "byte-order-mark"
                | "escape-uri-attributes"
                | "include-content-type"
                | "indent"
                | "omit-xml-declaration"
                | "standalone"
                | "undeclare-prefixes" => match value {
                    "yes" | "true" | "1" => "yes".into(),
                    "no" | "false" | "0" => "no".into(),
                    _ => return Err(invalid()),
                },
                "item-separator" | "doctype-public" | "doctype-system" => raw.into(),
                "html-version" => Decimal::from_str_exact(value)
                    .map_err(|_| invalid())?
                    .normalize()
                    .to_string(),
                "version" | "encoding" | "normalization-form" | "media-type" => value.into(),
                "use-when" => return Err(unsupported("xsl:output @use-when")),
                _ => return Err(error("XTSE0090", key)),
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
