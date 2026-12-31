//! Compiled output definitions and principal result delivery.
use super::*;
use crate::query::Serialization;

#[derive(Debug, Default)]
pub(super) struct Definitions {
    pub principal: Definition,
    pub named: HashMap<QName, Definition>,
    pub maps: HashMap<QName, CharacterMap>,
}
#[derive(Debug, Default)]
pub(super) struct CharacterMap {
    pub uses: Vec<QName>,
    pub entries: HashMap<char, String>,
}
#[derive(Debug, Default)]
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
            let external = std::mem::take(&mut def.params.replacements);
            for name in &def.uses {
                let values = resolved
                    .get(name)
                    .ok_or_else(|| error("XTSE1590", &name.local))?;
                def.params.replacements.extend(values.clone());
            }
            def.params.replacements.extend(external);
        }
        Ok(())
    }
}
impl Definition {
    pub fn build_tree(&self) -> bool {
        let value = |k| self.params.values.get(k).map(String::as_str);
        match value("build-tree") {
            Some(v) => v == "yes",
            None => !matches!(value("method"), Some("json" | "adaptive")),
        }
    }
    fn method(&self, items: &[Item<'_>]) -> &str {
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
    fn definition(&self, name: Option<&QName>) -> Result<&Definition> {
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
        let items = self.transform_sequence(Some(source), options, Parameters::default(), None)?;
        self.serialize(&items, None)
    }
    /// Transform and serialize with the declared encoding and byte-order mark.
    pub fn transform_bytes(&self, source: Node<'_>, options: Options) -> Result<Vec<u8>> {
        let items = self.transform_sequence(Some(source), options, Parameters::default(), None)?;
        self.serialize_bytes(&items, None)
    }
}
