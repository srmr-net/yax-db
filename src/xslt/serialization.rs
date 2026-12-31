//! Compiled output definitions and principal result delivery.
use super::*;
use crate::query::Serialization;

#[derive(Debug, Default)]
pub(super) struct Definitions {
    pub principal: Definition,
    pub named: HashMap<QName, Definition>,
    pub resolved: HashMap<QName, HashMap<char, String>>,
    pub maps: HashMap<QName, CharacterMap>,
}
#[derive(Debug, Default)]
pub(super) struct CharacterMap {
    pub uses: Vec<QName>,
    pub entries: HashMap<char, String>,
}
#[derive(Debug, Default, Clone)]
pub(super) struct Definition {
    pub params: Serialization,
    pub uses: Vec<QName>,
}
impl Definitions {
    // Each level has already checked conflicts between declarations of equal precedence.
    pub fn overlay(&mut self, higher: Self) {
        fn merge(low: &mut Definition, high: Definition) {
            low.params.values.extend(high.params.values);
            low.params.cdata.extend(high.params.cdata);
            low.params.suppress.extend(high.params.suppress);
            low.params.replacements.extend(high.params.replacements);
            low.uses.extend(high.uses);
        }
        merge(&mut self.principal, higher.principal);
        for (name, definition) in higher.named {
            merge(self.named.entry(name).or_default(), definition);
        }
        self.maps.extend(higher.maps);
    }
    pub fn link(&mut self) -> Result<()> {
        // Resolve forward references once. Later maps override earlier ones,
        // and explicit entries override every inherited mapping.
        let mut resolved = HashMap::<QName, HashMap<char, String>>::new();
        while !self.maps.is_empty() {
            let mut progress = false;
            for map in self.maps.values() {
                for name in &map.uses {
                    if !self.maps.contains_key(name) && !resolved.contains_key(name) {
                        return Err(error("XTSE1590", &name.local));
                    }
                }
            }
            self.maps.retain(|name, map| {
                if !map.uses.iter().all(|n| resolved.contains_key(n)) {
                    return true;
                }
                let mut entries = HashMap::new();
                for n in &map.uses {
                    entries.extend(resolved[n].clone());
                }
                entries.extend(std::mem::take(&mut map.entries));
                resolved.insert(name.clone(), entries);
                progress = true;
                false
            });
            if !progress {
                return Err(error("XTSE1600", "circular character map"));
            }
        }
        for def in std::iter::once(&mut self.principal).chain(self.named.values_mut()) {
            def.clear_empty_doctype();
            let external = std::mem::take(&mut def.params.replacements);
            for name in &def.uses {
                let values = resolved
                    .get(name)
                    .ok_or_else(|| error("XTSE1590", &name.local))?;
                def.params.replacements.extend(values.clone());
            }
            def.params.replacements.extend(external);
        }
        self.resolved = resolved;
        Ok(())
    }
}
impl Definition {
    pub fn clear_empty_doctype(&mut self) {
        for key in ["doctype-system", "doctype-public"] {
            if self.params.values.get(key).is_some_and(String::is_empty) {
                self.params.values.remove(key);
            }
        }
    }
    pub fn build_tree(&self) -> bool {
        let value = |k| self.params.values.get(k).map(String::as_str);
        match value("build-tree") {
            Some(v) => v == "yes",
            None => !matches!(value("method"), Some("json" | "adaptive")),
        }
    }
    pub(super) fn method(&self, items: &[Item<'_>]) -> &str {
        if let Some(method) = self.params.values.get("method") {
            return method;
        }
        if let [Item::Node(node)] = items
            && node.kind() == NodeKind::Document
        {
            let d = node.document();
            for i in children(d, node.pre()) {
                match d.table().records()[i].kind() {
                    NodeKind::Value(ValueKind::Text)
                        if !d
                            .value(i)
                            .unwrap()
                            .trim_matches([' ', '\t', '\n', '\r'])
                            .is_empty() =>
                    {
                        break;
                    }
                    NodeKind::Element(_) => {
                        let name = d.name(i).unwrap();
                        if name.uri.is_empty() && name.local.eq_ignore_ascii_case("html") {
                            return "html";
                        }
                        if name.uri == "http://www.w3.org/1999/xhtml" && name.local == "html" {
                            return "xhtml";
                        }
                        break;
                    }
                    _ => (),
                }
            }
        }
        "xml"
    }
}
impl Executable {
    pub(super) fn definition(&self, name: Option<&QName>) -> Result<&Definition> {
        match name {
            None => Ok(&self.program.outputs.principal),
            Some(q) => self
                .program
                .outputs
                .named
                .get(q)
                .ok_or_else(|| error("XTDE1460", &q.local)),
        }
    }
    /// Serialize XDM items with the principal or a named output definition.
    /// A requested Unicode BOM appears as U+FEFF. Use serialize_bytes for encoded bytes.
    pub fn serialize(&self, items: &[Item<'_>], name: Option<&QName>) -> Result<String> {
        let def = self.definition(name)?;
        def.params
            .text(items, def.method(items))
            .map_err(|(code, msg)| error(code.to_string(), msg))
    }
    pub fn serialize_bytes(&self, items: &[Item<'_>], name: Option<&QName>) -> Result<Vec<u8>> {
        let def = self.definition(name)?;
        def.params
            .bytes(items, def.method(items))
            .map_err(|(code, msg)| error(code.to_string(), msg))
    }
    /// Transform and serialize the principal result as a Unicode string.
    pub fn transform_serialized(&self, source: Node<'_>, options: Options) -> Result<String> {
        self.transform_results(Some(source), options, Parameters::default(), None, None)?
            .principal
            .serialize()
    }
    /// Transform and serialize with the declared encoding and byte-order mark.
    pub fn transform_bytes(&self, source: Node<'_>, options: Options) -> Result<Vec<u8>> {
        self.transform_results(Some(source), options, Parameters::default(), None, None)?
            .principal
            .serialize_bytes()
    }
}

pub(super) fn property(
    def: &mut Definition,
    key: &str,
    raw: &str,
    sc: &StaticContext,
    default_ns: &str,
) -> Result<Option<String>> {
    let value = raw.trim_matches([' ', '\t', '\r', '\n']);
    let invalid = || error("XTSE0020", format!("invalid output {key}={raw:?}"));
    let normalized = match key {
        "name"
        | "parameter-document"
        | "exclude-result-prefixes"
        | "xpath-default-namespace"
        | "default-mode"
        | "expand-text" => return Ok(None),
        "method" | "json-node-output-method" => {
            let q = sc
                .variable_name(value)
                .map_err(|_| error("XTSE1570", value))?;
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
                let mut q = sc
                    .variable_name(token)
                    .map_err(|_| error("XTSE0280", token))?;
                if !token.contains(':') && !token.starts_with("Q{") {
                    q.uri = default_ns.into();
                }
                list.push((q.uri, q.local));
            }
            return Ok(None);
        }
        "use-character-maps" => {
            def.uses.extend(
                value
                    .split_ascii_whitespace()
                    .map(|t| sc.variable_name(t).map_err(|_| error("XTSE0280", t)))
                    .collect::<Result<Vec<_>>>()?,
            );
            return Ok(None);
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

    Ok(Some(normalized))
}

/// One output with its effective serialization properties.
pub struct ResultDocument<'a> {
    pub items: Sequence<'a>,
    pub(super) definition: Definition,
}
impl ResultDocument<'_> {
    pub fn serialize(&self) -> Result<String> {
        self.definition
            .params
            .text(&self.items, self.definition.method(&self.items))
            .map_err(|(code, msg)| error(code.to_string(), msg))
    }
    pub fn serialize_bytes(&self) -> Result<Vec<u8>> {
        self.definition
            .params
            .bytes(&self.items, self.definition.method(&self.items))
            .map_err(|(code, msg)| error(code.to_string(), msg))
    }
}

/// In-memory delivery. URIs identify outputs and never authorize file or network writes.
pub struct Transformation<'a> {
    pub messages: Vec<Message>,
    pub principal: ResultDocument<'a>,
    pub secondary: std::collections::BTreeMap<String, ResultDocument<'a>>,
}
