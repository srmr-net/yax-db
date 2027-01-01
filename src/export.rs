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
    pub normalize: Option<fn(&str) -> String>,
    pub html5: bool,
    pub media_type: String,
    pub max_char: Option<u32>,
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
const XHTML: &str = "http://www.w3.org/1999/xhtml";
impl Output {
    fn html_element(&self, n: Name<'_>) -> bool {
        match self.method.as_str() {
            "html" => n.uri.is_empty() || self.html5 && n.uri == XHTML,
            "xhtml" => n.uri == XHTML || self.html5 && n.uri.is_empty(),
            _ => false,
        }
    }
    fn output_name<'a>(&self, mut n: Name<'a>) -> Name<'a> {
        if self.html5
            && matches!(
                n.uri,
                XHTML | "http://www.w3.org/2000/svg" | "http://www.w3.org/1998/Math/MathML"
            )
        {
            n.prefix = "";
        }
        n
    }
    fn phrasing(&self, n: Name<'_>) -> bool {
        self.html_element(n)
            && matches!(
                n.local.to_ascii_lowercase().as_str(),
                "script"
                    | "a"
                    | "span"
                    | "b"
                    | "i"
                    | "mark"
                    | "em"
                    | "strong"
                    | "small"
                    | "code"
                    | "label"
                    | "sup"
                    | "sub"
                    | "abbr"
                    | "bdi"
                    | "bdo"
                    | "cite"
                    | "data"
                    | "dfn"
                    | "kbd"
                    | "q"
                    | "s"
                    | "samp"
                    | "time"
                    | "u"
                    | "var"
            )
    }
    fn void(&self, n: Name<'_>) -> bool {
        self.html_element(n)
            && match n.local.to_ascii_lowercase().as_str() {
                "area" | "base" | "br" | "col" | "embed" | "hr" | "img" | "input" | "link"
                | "meta" | "param" => true,
                "source" | "track" | "wbr" | "keygen" => self.html5,
                "frame" | "isindex" | "basefont" => !self.html5,
                _ => false,
            }
    }
    fn reference(&self, c: char) -> bool {
        self.max_char.is_some_and(|max| c as u32 > max)
            || matches!(self.method.as_str(), "xml" | "xhtml")
                && matches!(c, '\u{7f}'..='\u{9f}' | '\u{2028}')
    }
    fn write_cdata(&self, out: &mut impl Write, text: &str) -> io::Result<()> {
        let normalized = self.normalize.map(|f| f(text));
        let text = normalized.as_deref().unwrap_or(text);
        let mut start = 0;
        let chunk = |out: &mut dyn Write, s: &str| {
            if s.is_empty() {
                Ok(())
            } else {
                write!(out, "<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
            }
        };
        for (i, c) in text.char_indices() {
            if self.reference(c) {
                chunk(out, &text[start..i])?;
                start = i + c.len_utf8();
                write!(out, "&#{};", c as u32)?;
            }
        }
        chunk(out, &text[start..])
    }
    pub fn text(&self, out: &mut impl Write, s: &str, attr: bool) -> io::Result<()> {
        let plain = |out: &mut dyn Write, s: &str| {
            let normalized = self.normalize.map(|f| f(s));
            let s = normalized.as_deref().unwrap_or(s);
            if self.method == "text" {
                out.write_all(s.as_bytes())
            } else {
                escaped(out, s, attr)
            }
        };
        if self.replacements.is_empty() && self.method.is_empty() {
            return plain(out, s);
        }
        let mut start = 0;
        for (i, c) in s.char_indices() {
            if let Some(replacement) = self.replacements.get(&c) {
                plain(out, &s[start..i])?;
                out.write_all(replacement.as_bytes())?;
                start = i + c.len_utf8();
            } else if (self.method != "text" && self.reference(c))
                || (attr && self.method == "xhtml" && c == '"')
            {
                plain(out, &s[start..i])?;
                write!(out, "&#{};", c as u32)?;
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
        out: impl Write,
        options: &Output,
    ) -> io::Result<()> {
        self.write_window(root, out, options, 0, false, &mut Vec::new())
    }

    // Revisit wrapper namespaces for each batch, but emit their start tags
    // only once and defer their closing tags until the entire input succeeds.
    pub(crate) fn write_xml_batch(
        &self,
        out: &mut dyn Write,
        depth: usize,
        closing: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut parent = 0;
        for _ in 0..depth {
            parent = self.table().first_child(parent).ok_or_else(invalid)?;
        }
        if self.table().first_child(parent).is_none() {
            return Ok(());
        }
        let started = !closing.is_empty();
        closing.clear();
        self.write_window(0, out, &Output::default(), depth, started, closing)
    }

    fn write_window(
        &self,
        root: usize,
        mut writer: impl Write,
        options: &Output,
        depth: usize,
        started: bool,
        closing: &mut Vec<u8>,
    ) -> io::Result<()> {
        let mut discard = io::sink();
        let html = options.method == "html";
        let xhtml = options.method == "xhtml";
        let mut first = true;
        let records = self.table().records();
        let limit = root + records.get(root).ok_or_else(invalid)?.subtree_size() as usize;
        let name = |pre| self.name(pre).ok_or_else(invalid);
        let value = |pre| self.value(pre).ok_or_else(invalid);
        let mut stack: Vec<(usize, Name<'_>, &str, bool, bool)> = Vec::new();
        // Track only changed prefix bindings so lookup stays constant-time on deep trees.
        let mut prefixes = HashMap::<&str, &str>::new();
        let mut scopes = Vec::<Vec<(&str, Option<&str>)>>::new();
        let mut pre = root.max(1);
        loop {
            while let Some((_, n, _, indent, _)) = stack.pop_if(|entry| entry.0 == pre) {
                let mut out: &mut dyn Write = if stack.len() < depth {
                    &mut *closing
                } else {
                    &mut writer
                };
                for (prefix, old) in scopes.pop().unwrap_or_default() {
                    if let Some(uri) = old {
                        prefixes.insert(prefix, uri);
                    } else {
                        prefixes.remove(prefix);
                    }
                }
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
            let mut out: &mut dyn Write = if started && stack.len() < depth {
                &mut discard
            } else {
                &mut writer
            };
            match record.kind() {
                NodeKind::Element(_) => {
                    let original = name(pre)?;
                    let n = options.output_name(original);
                    let local = n.local.to_ascii_lowercase();
                    let html_tag = html && options.html_element(n);
                    let raw = html
                        && stack.last().is_some_and(|e| {
                            options.html_element(e.1)
                                && matches!(
                                    e.1.local.to_ascii_lowercase().as_str(),
                                    "script" | "style"
                                )
                        });
                    if options.html_encoding.is_some()
                        && options.html_element(n)
                        && local == "meta"
                        && stack.last().is_some_and(|e| {
                            options.html_element(e.1) && e.1.local.eq_ignore_ascii_case("head")
                        })
                        && self.table().attributes(pre).ok_or_else(invalid)?.any(|i| {
                            name(i).is_ok_and(|q| {
                                q.uri.is_empty()
                                    && (q.local.eq_ignore_ascii_case("charset")
                                        || q.local.eq_ignore_ascii_case("http-equiv")
                                            && self.value(i).is_some_and(|v| {
                                                v.eq_ignore_ascii_case("content-type")
                                            }))
                            })
                        })
                    {
                        pre += record.subtree_size() as usize;
                        continue;
                    }
                    if first
                        && let Some(id) = &options.doctype
                        && (!id.is_empty() || local == "html" && options.html_element(n))
                    {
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
                    let inherited_prefix = |prefix: &str, uri: &str| {
                        !prefix.is_empty() && prefixes.get(prefix).is_some_and(|v| *v == uri)
                    };
                    for (prefix, uri) in self.declarations(pre).chain(scope) {
                        // HTML5 serializes HTML, SVG and MathML elements without
                        // prefixes. Attribute names below still declare any bindings
                        // they require.
                        if options.html5 && !prefix.is_empty()
                            && matches!(uri, XHTML | "http://www.w3.org/2000/svg" | "http://www.w3.org/1998/Math/MathML")
                        { continue; }
                        if original.prefix != n.prefix
                            && (prefix == original.prefix || prefix.is_empty())
                        {
                            continue;
                        }
                        if inherited_prefix(prefix, uri) {
                            continue;
                        }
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
                        let q = if pos == pre { n } else { name(pos)? };
                        if inherited_prefix(q.prefix, q.uri) {
                            continue;
                        }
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
                        let attr = name(pos)?;
                        let text = value(pos)?;
                        if html_tag
                            && attr.uri.is_empty()
                            && text.eq_ignore_ascii_case(attr.local)
                            && matches!(
                                attr.local.to_ascii_lowercase().as_str(),
                                "selected"
                                    | "checked"
                                    | "disabled"
                                    | "multiple"
                                    | "readonly"
                                    | "defer"
                                    | "ismap"
                                    | "nohref"
                                    | "noshade"
                                    | "compact"
                                    | "declare"
                                    | "nowrap"
                                    | "noresize"
                                    | "required"
                                    | "autofocus"
                                    | "autoplay"
                                    | "controls"
                                    | "hidden"
                                    | "loop"
                                    | "muted"
                                    | "open"
                                    | "reversed"
                                    | "async"
                                    | "allowfullscreen"
                                    | "formnovalidate"
                                    | "novalidate"
                                    | "default"
                                    | "itemscope"
                            )
                        {
                            continue;
                        }
                        write!(out, "=\"")?;
                        if raw {
                            out.write_all(text.as_bytes())?;
                        } else if options.escape_uri_attributes
                            && options.html_element(n)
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
                            let normalized = icu_normalizer::ComposingNormalizer::new_nfc().normalize(text);
                            let uri = percent_encoding::utf8_percent_encode(
                                &normalized,
                                percent_encoding::CONTROLS,
                            )
                            .to_string();
                            // URI escaping replaces character mapping, but markup
                            // delimiters still need attribute escaping.
                            for (i, part) in uri.split('"').enumerate() {
                                if i != 0 {
                                    out.write_all(b"&#34;")?;
                                }
                                escaped(&mut out, part, true)?;
                            }
                        } else if html_tag {
                            for (i, part) in text.split("&{").enumerate() {
                                if i != 0 {
                                    write!(out, "&{{")?;
                                }
                                options.text(&mut out, part, true)?;
                            }
                        } else {
                            options.text(&mut out, text, true)?;
                        }
                        write!(out, "\"")?;
                    }
                    let head = options
                        .html_encoding
                        .as_deref()
                        .filter(|_| options.html_element(n) && local == "head");
                    let meta = |mut out: &mut dyn Write| -> io::Result<()> {
                        if let Some(encoding) = head {
                            write!(out, "<meta http-equiv=\"")?;
                            options.text(&mut out, "Content-Type", true)?;
                            write!(out, "\" content=\"")?;
                            let content = format!("{}; charset={encoding}", options.media_type);
                            options.text(&mut out, &content, true)?;
                            write!(out, "\"{}>", if xhtml { " /" } else { "" })?;
                        }
                        Ok(())
                    };
                    if attrs.end == end {
                        let void = options.void(n);
                        if html && void {
                            write!(out, ">")?
                        } else if xhtml && void {
                            write!(out, " />")?
                        } else if html_tag || xhtml {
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
                                || html
                                    && options.suppress.iter().any(|(uri, l)| {
                                        uri == n.uri && l.eq_ignore_ascii_case(n.local)
                                    })
                                || options.html_element(n)
                                    && matches!(
                                        local.as_str(),
                                        "pre" | "textarea" | "script" | "style"
                                    )
                                || attrs.clone().any(|i| {
                                    name(i).is_ok_and(|q| q.prefix == "xml" && q.local == "space")
                                        && self.value(i) == Some("preserve")
                                }));
                        let indent = options.indent
                            && !suppress
                            && std::iter::successors(self.table().first_child(pre), |&i| {
                                self.table().next_sibling(i)
                            })
                            .any(|i| matches!(records[i].kind(), NodeKind::Element(_)))
                            && !std::iter::successors(self.table().first_child(pre), |&i| {
                                self.table().next_sibling(i)
                            })
                            .any(|i| {
                                matches!(records[i].kind(), NodeKind::Value(ValueKind::Text))
                                    || (html || xhtml) && name(i).is_ok_and(|q| options.phrasing(q))
                            });
                        scopes.push(
                            bindings
                                .into_iter()
                                .filter(|(k, _)| !k.is_empty())
                                .map(|(k, v)| (k, prefixes.insert(k, v)))
                                .collect(),
                        );
                        stack.push((end, n, default, indent, suppress));
                    }
                    pre = attrs.end;
                    continue;
                }
                NodeKind::Value(ValueKind::Text) => {
                    let text = value(pre)?;
                    if stack.last().is_some_and(|e| {
                        listed(&options.cdata, e.1) && !(html && options.html_element(e.1))
                    }) {
                        options.write_cdata(&mut out, text)?;
                    } else if html
                        && stack.iter().rev().any(|e| {
                            options.html_element(e.1)
                                && matches!(
                                    e.1.local.to_ascii_lowercase().as_str(),
                                    "style" | "script"
                                )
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
                        "<?{target}{}{s}{}>",
                        if s.is_empty() { "" } else { " " },
                        if html { "" } else { "?" }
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
