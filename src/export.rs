use crate::{
    Document, Name, NodeKind, ValueKind,
    import::{ncname, valid_chars},
};
use std::{
    collections::HashMap,
    io::{self, Write},
    path::Path,
};

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "record cannot be represented in XML 1.0",
    )
}

fn qualified(out: &mut impl Write, name: Name<'_>) -> io::Result<()> {
    if !ncname(name.local) {
        return Err(invalid());
    }
    if !name.prefix.is_empty() {
        if !ncname(name.prefix) || name.prefix == "xmlns" {
            return Err(invalid());
        }
        write!(out, "{}:", name.prefix)?;
    }
    out.write_all(name.local.as_bytes())
}

// Numeric references survive XML line-ending and attribute normalization.
fn escaped(out: &mut (impl Write + ?Sized), s: &str, attribute: bool) -> io::Result<()> {
    valid_chars(s).map_err(|_| invalid())?;
    let mut start = 0;
    for (i, byte) in s.bytes().enumerate() {
        let replacement = match byte {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' if attribute => "&quot;",
            b'\r' => "&#13;",
            b'\n' if attribute => "&#10;",
            b'\t' if attribute => "&#9;",
            _ => continue,
        };
        out.write_all(&s.as_bytes()[start..i])?;
        out.write_all(replacement.as_bytes())?;
        start = i + 1;
    }
    out.write_all(&s.as_bytes()[start..])
}

#[derive(Default)]
pub(crate) struct Output {
    pub method: String,
    pub html_encoding: Option<String>,
    pub escape_uri_attributes: bool,
    pub indent: bool,
    pub suppress: Vec<(String, String)>,
    pub cdata: Vec<(String, String)>,
    pub replacements: HashMap<char, String>,
    pub doctype: Option<String>,
}
fn listed(list: &[(String, String)], n: Name<'_>) -> bool {
    list.iter().any(|(u, l)| u == n.uri && l == n.local)
}
impl Output {
    pub fn text(&self, out: &mut impl Write, s: &str, attr: bool) -> io::Result<()> {
        let plain = |out: &mut dyn Write, s: &str| {
            if self.method == "text" {
                out.write_all(s.as_bytes())
            } else {
                escaped(out, s, attr)
            }
        };
        if self.replacements.is_empty() {
            return plain(out, s);
        }
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if let Some(replacement) = self.replacements.get(&c) {
                plain(out, &s[start..i])?;
                out.write_all(replacement.as_bytes())?;
                start = i + c.len_utf8();
            }
        }
        plain(out, &s[start..])
    }
}
impl Document {
    /// Serialize stored names and values as UTF-8 without adding whitespace.
    pub fn write_xml(&self, mut out: impl Write) -> io::Result<()> {
        self.write_subtree(0, &mut out)
    }

    pub(crate) fn write_subtree(&self, root: usize, out: impl Write) -> io::Result<()> {
        self.write_output(root, out, &Output::default())
    }
    pub(crate) fn write_output(
        &self,
        root: usize,
        mut out: impl Write,
        options: &Output,
    ) -> io::Result<()> {
        let html = options.method == "html";
        let xhtml = options.method == "xhtml";
        let mut first = true;
        let records = self.table().records();
        let limit = root + records.get(root).ok_or_else(invalid)?.subtree_size() as usize;
        let name = |pre| self.name(pre).ok_or_else(invalid);
        let value = |pre| self.value(pre).ok_or_else(invalid);
        let mut stack: Vec<(usize, Name<'_>, &str, bool, bool)> = Vec::new();
        let mut pre = root.max(1);
        loop {
            while stack.last().is_some_and(|entry| entry.0 == pre) {
                let (_, n, _, indent, _) = stack.pop().unwrap();
                if indent {
                    write!(out, "\n{}", "  ".repeat(stack.len()))?;
                }
                write!(out, "</")?;
                qualified(&mut out, n)?;
                write!(out, ">")?;
            }
            if pre >= limit {
                break;
            }
            let Some(record) = records.get(pre) else {
                break;
            };
            match record.kind() {
                NodeKind::Element(_) => {
                    let n = name(pre)?;
                    if first && let Some(id) = &options.doctype {
                        write!(out, "<!DOCTYPE ")?;
                        qualified(&mut out, n)?;
                        writeln!(out, "{id}>")?;
                    }
                    first = false;
                    if stack.last().is_some_and(|entry| entry.3) {
                        write!(out, "\n{}", "  ".repeat(stack.len()))?;
                    }
                    let attrs = self.table().attributes(pre).ok_or_else(invalid)?;
                    let end = pre + record.subtree_size() as usize;
                    write!(out, "<")?;
                    qualified(&mut out, n)?;
                    let inherited = stack.last().map_or("", |entry| entry.2);
                    let mut default = if n.prefix.is_empty() {
                        n.uri
                    } else {
                        inherited
                    };

                    let mut bindings = HashMap::new();
                    // A detached subtree inherits the namespaces in scope at its root.
                    let scope = (pre == root)
                        .then(|| self.namespace_scope(pre))
                        .into_iter()
                        .flatten();
                    for (prefix, uri) in self.declarations(pre).chain(scope) {
                        if prefix == "xml" || bindings.contains_key(prefix) {
                            continue;
                        }
                        bindings.insert(prefix, uri);
                        if prefix.is_empty() {
                            default = uri;
                            if uri == inherited {
                                continue;
                            }
                            write!(out, " xmlns=\"")?;
                        } else {
                            write!(out, " xmlns:{prefix}=\"")?;
                        }
                        escaped(&mut out, uri, true)?;
                        write!(out, "\"")?;
                    }
                    // A prefixed copy with no inherited default needs an explicit
                    // reset when serialized under an XML default namespace.
                    if !self.inherits_namespaces(pre)
                        && !n.prefix.is_empty()
                        && !inherited.is_empty()
                        && !bindings.contains_key("")
                    {
                        default = "";
                        write!(out, " xmlns=\"\"")?;
                    }
                    for pos in pre..attrs.end {
                        let q = name(pos)?;
                        if pos != pre && q.prefix.is_empty() {
                            if !q.uri.is_empty() || q.local == "xmlns" {
                                return Err(invalid());
                            }
                            continue;
                        }
                        if let Some(old) = bindings.insert(q.prefix, q.uri) {
                            if old != q.uri {
                                return Err(invalid());
                            }
                            continue;
                        }
                        if q.prefix == "xml" {
                            if q.uri != "http://www.w3.org/XML/1998/namespace" {
                                return Err(invalid());
                            }
                            continue;
                        }
                        if q.prefix.is_empty() {
                            if q.uri == inherited {
                                continue;
                            }
                            write!(out, " xmlns=\"")?;
                        } else {
                            if !ncname(q.prefix) {
                                return Err(invalid());
                            }
                            write!(out, " xmlns:{}=\"", q.prefix)?;
                        }
                        escaped(&mut out, q.uri, true)?;
                        write!(out, "\"")?;
                    }
                    for pos in attrs.clone() {
                        write!(out, " ")?;
                        qualified(&mut out, name(pos)?)?;
                        write!(out, "=\"")?;
                        let attr = name(pos)?;
                        let text = value(pos)?;
                        if options.escape_uri_attributes
                            && attr.uri.is_empty()
                            && matches!(
                                attr.local.to_ascii_lowercase().as_str(),
                                "href"
                                    | "src"
                                    | "action"
                                    | "cite"
                                    | "longdesc"
                                    | "usemap"
                                    | "profile"
                                    | "data"
                                    | "classid"
                                    | "codebase"
                                    | "background"
                                    | "poster"
                                    | "formaction"
                            )
                        {
                            let uri = percent_encoding::utf8_percent_encode(
                                text,
                                percent_encoding::CONTROLS,
                            )
                            .to_string();
                            options.text(&mut out, &uri, true)?;
                        } else {
                            options.text(&mut out, text, true)?;
                        }
                        write!(out, "\"")?;
                    }
                    let head = options
                        .html_encoding
                        .as_deref()
                        .filter(|_| n.uri.is_empty() && n.local.eq_ignore_ascii_case("head"));
                    let meta = |out: &mut dyn Write| -> io::Result<()> {
                        if let Some(encoding) = head {
                            write!(out, "<meta charset=\"")?;
                            escaped(out, encoding, true)?;
                            write!(out, "\">")?;
                        }
                        Ok(())
                    };
                    if attrs.end == end {
                        let void = matches!(
                            n.local.to_ascii_lowercase().as_str(),
                            "area"
                                | "base"
                                | "br"
                                | "col"
                                | "embed"
                                | "hr"
                                | "img"
                                | "input"
                                | "link"
                                | "meta"
                                | "param"
                                | "source"
                                | "track"
                                | "wbr"
                        );
                        if html && n.uri.is_empty() && void {
                            write!(out, ">")?
                        } else if xhtml && void {
                            write!(out, " />")?
                        } else if html && n.uri.is_empty() || xhtml {
                            write!(out, ">")?;
                            meta(&mut out)?;
                            write!(out, "</")?;
                            qualified(&mut out, n)?;
                            write!(out, ">")?
                        } else {
                            write!(out, "/>")?
                        }
                    } else {
                        write!(out, ">")?;
                        meta(&mut out)?;
                        let suppress = options.indent
                            && (stack.last().is_some_and(|e| e.4)
                                || listed(&options.suppress, n)
                                || attrs.clone().any(|i| {
                                    name(i).is_ok_and(|q| q.prefix == "xml" && q.local == "space")
                                        && self.value(i) == Some("preserve")
                                }));
                        let indent = options.indent
                            && !suppress
                            && !std::iter::successors(self.table().first_child(pre), |&i| {
                                self.table().next_sibling(i)
                            })
                            .any(|i| matches!(records[i].kind(), NodeKind::Value(ValueKind::Text)));
                        stack.push((end, n, default, indent, suppress));
                    }
                    pre = attrs.end;
                    continue;
                }
                NodeKind::Value(ValueKind::Text) => {
                    let text = value(pre)?;
                    if stack.last().is_some_and(|e| listed(&options.cdata, e.1)) {
                        write!(
                            out,
                            "<![CDATA[{}]]>",
                            text.replace("]]>", "]]]]><![CDATA[>")
                        )?;
                    } else if html
                        && stack.last().is_some_and(|e| {
                            e.1.uri.is_empty() && matches!(e.1.local, "style" | "script")
                        })
                    {
                        out.write_all(text.as_bytes())?;
                    } else {
                        options.text(&mut out, text, false)?
                    }
                }
                NodeKind::Value(ValueKind::Comment) => {
                    let s = value(pre)?;
                    if s.contains("--") || s.ends_with('-') || valid_chars(s).is_err() {
                        return Err(invalid());
                    }
                    write!(out, "<!--{s}-->")?;
                }
                NodeKind::Value(ValueKind::ProcessingInstruction(_)) => {
                    let target = name(pre)?.local;
                    let s = value(pre)?;
                    if !ncname(target)
                        || target.eq_ignore_ascii_case("xml")
                        || s.contains("?>")
                        || valid_chars(s).is_err()
                    {
                        return Err(invalid());
                    }
                    write!(
                        out,
                        "<?{target}{}{s}?>",
                        if s.is_empty() { "" } else { " " }
                    )?;
                }
                _ => return Err(invalid()),
            }
            pre += 1;
        }
        Ok(())
    }

    /// Replace the destination only after successful serialization.
    pub fn export_xml(&self, path: impl AsRef<Path>) -> io::Result<()> {
        crate::storage::snapshot::write_atomic(path.as_ref(), |out| self.write_xml(out))
    }
}
