//! Read FOTS metadata independently of the engine being tested.
use super::*;
use quick_xml::{Reader, XmlVersion, escape::resolve_predefined_entity, events::Event};

#[derive(Default, Debug)]
pub struct Element {
    pub name: String,
    pub text: String,
    pub(super) attributes: Vec<(String, String)>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn attr(&self, key: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }
    pub fn get(&self, key: &str) -> &str {
        self.attr(key).unwrap_or("")
    }
    pub fn named<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |e| e.name == name)
    }
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|e| e.name == name)
    }
    pub fn load(path: &Path, root: &str) -> Result<Self> {
        let xml = fs::read_to_string(path)?;
        let tree = parse(&xml).map_err(|e| format!("{}: {e}", path.display()))?;
        if tree.name != root || tree.get("xmlns") != "http://www.w3.org/2010/09/qt-fots-catalog" {
            return Err(format!("unexpected {root} format in {}", path.display()).into());
        }
        Ok(tree)
    }
}

pub(super) fn parse(xml: &str) -> Result<Element> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut stack = vec![Element::default()];
    loop {
        let current = stack.last_mut().ok_or("unbalanced XML")?;
        match reader.read_event()? {
            Event::Start(tag) => {
                let mut el = Element {
                    name: tag.name().0.to_string(),
                    ..Default::default()
                };
                for attr in tag.attributes() {
                    let attr = attr?;
                    el.attributes.push((
                        attr.key.0.to_string(),
                        attr.normalized_value(XmlVersion::Explicit1_0)?.into_owned(),
                    ));
                }
                // A catalog QName uses XML namespace bindings. These may
                // differ from the query prefixes supplied by the environment.
                if matches!(el.name.as_str(), "decimal-format" | "param")
                    && let Some(name) = el.attr("name")
                    && !name.starts_with("Q{")
                    && let Some((prefix, local)) = name.split_once(':')
                {
                    let key = format!("xmlns:{prefix}");
                    if let Some(uri) = std::iter::once(&el)
                        .chain(stack.iter().rev())
                        .find_map(|e| e.attr(&key))
                    {
                        let expanded = format!("Q{{{uri}}}{local}");
                        el.attributes
                            .iter_mut()
                            .find(|(k, _)| k == "name")
                            .unwrap()
                            .1 = expanded;
                    }
                }
                stack.push(el);
            }
            Event::Text(t) => current.text.push_str(&t.xml10_content()),
            Event::CData(t) => current.text.push_str(&t.xml10_content()),
            Event::GeneralRef(r) => {
                if let Some(c) = r.resolve_char_ref()? {
                    current.text.push(c)
                } else {
                    current
                        .text
                        .push_str(resolve_predefined_entity(&r).ok_or("unknown entity")?)
                }
            }
            Event::End(_) => {
                let child = stack.pop().ok_or("missing start tag")?;
                stack
                    .last_mut()
                    .ok_or("unbalanced XML")?
                    .children
                    .push(child);
            }
            Event::Eof => break,
            _ => {}
        }
    }
    if stack.len() != 1 || stack[0].children.len() != 1 {
        return Err("invalid catalog document".into());
    }
    Ok(stack.remove(0).children.remove(0))
}

fn version_matches(token: &str, language: Language) -> bool {
    let family = match language {
        Language::XPath => "XP",
        Language::XQuery => "XQ",
    };
    let Some(version) = token.strip_prefix(family) else {
        return false;
    };
    version == "31" || matches!(version, "10+" | "20+" | "30+" | "31+")
}

pub fn eligible(set: &Element, case: &Element, lang: Language, updates: bool) -> Check<()> {
    let mut unknown = None;
    for d in set.named("dependency").chain(case.named("dependency")) {
        let value = d.get("value");
        if d.get("type") == "spec" {
            let matches = value.split_whitespace().any(|v| {
                version_matches(v, lang) || updates && matches!(v, "XQUF10+" | "XQUF30+" | "XQUF30")
            });
            if matches == matches!(d.get("satisfied"), "false" | "0") {
                return Err(("NA", format!("spec {value}")));
            }
        } else if updates && d.get("type") == "revalidation" {
            if matches!(value, "skip" | "strict" | "lax")
                == matches!(d.get("satisfied"), "false" | "0")
            {
                return Err(("SKIP", format!("dependency revalidation {value}")));
            }
        } else if updates && d.get("type") == "feature" && value == "XQUpdate"
            || lang == Language::XQuery && d.get("type") == "feature" && value == "moduleImport"
            || matches!(
                (d.get("type"), value),
                ("default-language", "en")
                    | ("language", "en" | "de" | "fr" | "it")
                    | ("format-integer-sequence", "١")
            )
            || d.get("type") == "feature"
                && matches!(
                    value,
                    "non_empty_sequence_collection"
                        | "collection-stability"
                        | "schemaImport"
                        | "schema-location-hint"
                        | "schemaValidation"
                        | "typedData"
                        | "serialization"
                        | "simple-uca-fallback"
                        | "advanced-uca-fallback"
                        | "olson-timezone"
                        | "higherOrderFunctions"
                        | "non_unicode_codepoint_collation"
                )
        {
            if matches!(d.get("satisfied"), "false" | "0") {
                return Err(("SKIP", format!("excluded feature {value}")));
            }
        } else {
            unknown = Some(format!("dependency {} {value}", d.get("type")));
        }
    }
    if let Some(reason) = unknown {
        return Err(("SKIP", reason));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_collections_and_static_module_imports() {
        let set = parse(r#"<test-set><dependency type="feature" value="non_empty_sequence_collection"/></test-set>"#).unwrap();
        let case = parse("<test-case/>").unwrap();
        let unstable = parse(r#"<test-case><dependency type="feature" value="collection-stability" satisfied="false"/></test-case>"#).unwrap();
        for lang in [Language::XPath, Language::XQuery] {
            eligible(&set, &case, lang, false).unwrap();
            assert_eq!(
                eligible(&set, &unstable, lang, false).unwrap_err().0,
                "SKIP"
            );
        }
        let imports =
            parse(r#"<test-set><dependency type="feature" value="moduleImport"/></test-set>"#)
                .unwrap();
        eligible(&imports, &case, Language::XQuery, false).unwrap();
        assert!(eligible(&imports, &case, Language::XPath, false).is_err());
    }

    #[test]
    fn versions_and_exclusions() {
        let set =
            parse(r#"<test-set><dependency type="spec" value="XP20+ XQ40+"/></test-set>"#).unwrap();
        let case=parse(r#"<test-case><dependency type="spec" value="XP30" satisfied="false"/><test>1 &lt; 2</test></test-case>"#).unwrap();
        assert_eq!(case.child("test").unwrap().text, "1 < 2");
        assert!(eligible(&set, &case, Language::XPath, false).is_ok());
        assert_eq!(
            eligible(&set, &case, Language::XQuery, false)
                .unwrap_err()
                .0,
            "NA"
        );
        assert!(!version_matches("XP40+", Language::XPath));
    }
}
