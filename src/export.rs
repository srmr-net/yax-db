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
fn escaped(out: &mut impl Write, s: &str, attribute: bool) -> io::Result<()> {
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

impl Document {
    /// Serialize stored names and values as UTF-8 without adding whitespace.
    pub fn write_xml(&self, mut out: impl Write) -> io::Result<()> {
        self.write_subtree(0, &mut out)
    }

    pub(crate) fn write_subtree(&self, root: usize, mut out: impl Write) -> io::Result<()> {
        let records = self.table().records();
        let limit = root + records.get(root).ok_or_else(invalid)?.subtree_size() as usize;
        let name = |pre| self.name(pre).ok_or_else(invalid);
        let value = |pre| self.value(pre).ok_or_else(invalid);
        let mut stack: Vec<(usize, Name<'_>, &str)> = Vec::new();
        let mut pre = root.max(1);
        loop {
            while stack.last().is_some_and(|entry| entry.0 == pre) {
                let (_, n, _) = stack.pop().unwrap();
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
                    let attrs = self.table().attributes(pre).ok_or_else(invalid)?;
                    let end = pre + record.subtree_size() as usize;
                    write!(out, "<")?;
                    qualified(&mut out, n)?;
                    let inherited = stack.last().map_or("", |entry| entry.2);
                    let default = if n.prefix.is_empty() {
                        n.uri
                    } else {
                        inherited
                    };
                    // Declarations are reconstructed from names used on this tag.
                    let mut bindings = HashMap::new();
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
                        escaped(&mut out, value(pos)?, true)?;
                        write!(out, "\"")?;
                    }
                    if attrs.end == end {
                        write!(out, "/>")?;
                    } else {
                        write!(out, ">")?;
                        stack.push((end, n, default));
                    }
                    pre = attrs.end;
                    continue;
                }
                NodeKind::Value(ValueKind::Text) => escaped(&mut out, value(pre)?, false)?,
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
