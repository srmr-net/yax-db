//! Compare XML fragments independently of the evaluator's deep-equal().
use super::*;
use quick_xml::{
    NsReader, XmlVersion,
    escape::{resolve_predefined_entity, unescape},
    events::Event,
    name::{QName, ResolveResult},
};

#[derive(Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Name(String, String);

fn name(q: QName<'_>, ns: ResolveResult<'_>, ignore: bool) -> Option<Name> {
    let uri = match ns {
        ResolveResult::Unknown(_) => return None,
        ResolveResult::Bound(ns) => unescape(ns.0).ok()?.into_owned(),
        ResolveResult::Unbound => String::new(),
    };
    Some(Name(
        uri,
        if ignore {
            q.local_name().into_inner()
        } else {
            q.0
        }
        .into(),
    ))
}

#[derive(Debug, PartialEq)]
enum Part {
    Start(Name, BTreeMap<Name, String>),
    End,
    Text(String),
    Comment(String),
    Instruction(String, String),
}

fn parts(s: &str, ignore: bool, normalize_space: bool) -> Option<Vec<Part>> {
    let mut reader = NsReader::from_str(s);
    reader.config_mut().enable_all_checks(true);
    reader.config_mut().expand_empty_elements = true;
    let mut out = vec![];
    let mut text = String::new();
    let mut depth = 0usize;
    let mut declaration = false;
    loop {
        let event = reader.read_event().ok()?;
        match event {
            Event::Text(t) => {
                text.push_str(&t.xml10_content());
                continue;
            }
            Event::CData(t) => {
                text.push_str(&t.xml10_content());
                continue;
            }
            Event::GeneralRef(r) => {
                if let Some(c) = r.resolve_char_ref().ok()? {
                    text.push(c)
                } else {
                    text.push_str(resolve_predefined_entity(&r)?)
                }
                continue;
            }
            _ => (),
        }
        if !text.is_empty() {
            // Whitespace between an XML declaration and the document
            // element belongs to the prolog, outside the XDM text content.
            if declaration
                && out.is_empty()
                && matches!(event, Event::Start(_))
                && text.trim_matches([' ', '\t', '\n', '\r']).is_empty()
            {
                text.clear();
            }
            if normalize_space {
                text = normalize(&text)
            }
            if !text.is_empty() {
                out.push(Part::Text(std::mem::take(&mut text)))
            }
        }
        match event {
            Event::Start(tag) => {
                let ns = reader.resolver();
                let element = name(tag.name(), ns.resolve_element(tag.name()).0, ignore)?;
                let mut attrs = BTreeMap::new();
                for attr in tag.attributes() {
                    let a = attr.ok()?;
                    if a.key.as_namespace_binding().is_some() {
                        continue;
                    }
                    let key = name(a.key, ns.resolve_attribute(a.key).0, ignore)?;
                    if attrs
                        .insert(
                            key,
                            a.normalized_value(XmlVersion::Explicit1_0)
                                .ok()?
                                .into_owned(),
                        )
                        .is_some()
                    {
                        return None;
                    }
                }
                depth += 1;
                out.push(Part::Start(element, attrs))
            }
            Event::End(_) => {
                depth = depth.checked_sub(1)?;
                out.push(Part::End)
            }
            Event::Comment(c) => out.push(Part::Comment(c.xml10_content().into_owned())),
            Event::PI(pi) => out.push(Part::Instruction(
                pi.target().into(),
                pi.content()
                    .trim_start_matches([' ', '\t', '\r', '\n'])
                    .replace("\r\n", "\n")
                    .replace('\r', "\n"),
            )),
            Event::Decl(_) if out.is_empty() => declaration = true,
            Event::Eof => return (depth == 0).then_some(out),
            _ => return None,
        }
    }
}

pub(super) fn matches(
    items: &[Item<'_>],
    expected: &str,
    ignore: bool,
    normalize_space: bool,
) -> Check<bool> {
    // Only trim catalog padding around element/document sequences.
    // Whitespace between elements or in a text result remains significant.
    let expected = if !items.is_empty() && items.iter().all(|item| matches!(item,Item::Node(n) if matches!(n.kind(),NodeKind::Document | NodeKind::Element(_))))
        && expected.trim_start().starts_with('<')
        && expected.trim_end().ends_with('>')
    {
        expected.trim_matches([' ', '\t', '\n', '\r'])
    } else {
        expected
    };
    let expected = parts(expected, ignore, normalize_space)
        .ok_or_else(|| ("SKIP", "invalid expected XML fragment".into()))?;
    let mut bytes = Vec::new();
    let mut atomic = false;
    let mut stack: Vec<_> = items.iter().rev().collect();
    while let Some(item) = stack.pop() {
        match item {
            Item::Function(f) => {
                let Some(array) = f.as_array() else {
                    return Ok(false);
                };
                stack.extend(array.iter().flatten().rev());
            }
            Item::Atomic(v) => {
                if atomic {
                    bytes.push(b' ')
                }
                bytes.extend_from_slice(
                    quick_xml::escape::partial_escape(v.string_value()).as_bytes(),
                );
                atomic = true
            }
            Item::Node(n) => {
                if n.write_xml(&mut bytes).is_err() {
                    return Ok(false);
                }
                atomic = false
            }
        }
    }
    Ok(std::str::from_utf8(&bytes)
        .ok()
        .and_then(|s| parts(s, ignore, normalize_space))
        .is_some_and(|actual| actual == expected))
}

#[cfg(test)]
mod tests {
    use super::*;
    use yax_db::query::{DynamicContext, Query};
    #[test]
    fn catalog_padding_preserves_whitespace_inside_elements() {
        let items = Query::xquery("<out> a </out>")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap();
        assert!(matches(&items, "\n<out> a </out>\n", false, false).unwrap());
        assert!(!matches(&items, "<out>a</out>", false, false).unwrap());
        assert!(
            matches(
                &items,
                "<?xml version='1.0'?>\r\n<out> a </out>",
                false,
                false
            )
            .unwrap()
        );
        let siblings = Query::xquery("<a/>,<b/>")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap();
        assert!(matches(&siblings, " <a/><b/>\n ", false, false).unwrap());
        assert!(!matches(&siblings, "<a/> <b/>", false, false).unwrap());
        let text = vec![Item::Atomic(Atomic::String(" a ".into()))];
        assert!(!matches(&text, "a", false, false).unwrap());
    }

    #[test]
    fn compares_structure_and_mixed_content() {
        let items=Query::xpath(r#"parse-xml-fragment('<a xmlns:p="urn:p" b="2" p:x="1">a<![CDATA[b]]><!--c--><?t x?></a><b/>'), 1, 2"#).unwrap().evaluate(&DynamicContext::default()).unwrap();
        let xml = r#"<a xmlns:q="urn:p" q:x="1" b="2">ab<!--c--><?t x?></a><b></b>1 2"#;
        assert!(matches(&items, xml, true, false).unwrap());
        assert!(!matches(&items, xml, false, false).unwrap());
        for changed in [
            xml.replace("urn:p", "urn:q"),
            xml.replace("ab", "a b"),
            xml.replace("<!--c-->", ""),
            xml.replace("<?t x?>", "<?t y?>"),
            xml.replace("1 2", "12"),
        ] {
            assert!(
                !matches(&items, &changed, true, false).unwrap(),
                "{changed}"
            );
        }
        assert!(matches(&items, "<a>", false, false).is_err());
    }

    #[test]
    fn external_expectation_and_compound_assertions() {
        let result=catalog::parse(r#"<result><all-of><assert-type>document-node()</assert-type><assert-xml file="expected.xml"/><not><assert-xml>&lt;b/&gt;</assert-xml></not></all-of></result>"#).unwrap();
        let items = Query::xpath("parse-xml('<a/>')")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap();
        let load = |path: &str| {
            assert_eq!(path, "expected.xml");
            Ok(b"<a></a>".to_vec())
        };
        assert!(
            check(
                &StaticContext::default(),
                None,
                &result,
                &items,
                &load,
                &mut |_| unreachable!()
            )
            .unwrap()
        );
    }

    #[test]
    fn repeated_captures_are_sibling_groups() {
        let items = Query::xpath("analyze-string('ab','((a)|b)+')")
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap();
        let xml = r#"<analyze-string-result xmlns="http://www.w3.org/2005/xpath-functions"><match><group nr="2">a</group><group nr="1">b</group></match></analyze-string-result>"#;
        assert!(matches(&items, xml, false, false).unwrap());
    }
}
