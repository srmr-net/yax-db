//! Snapshot-local annotation table. No registry handles or executable schema input.
use super::{Arc, HashMap, Input, Node32, ValueKind, Write, invalid, put_count, put_string};
use crate::storage::snapshot::io;
use crate::{
    NodeKind,
    atomic::{Atomic, schema_value},
    schema::Validated,
};

const NIL: u8 = 1;
const EMPTY: u8 = 2;
const UNAVAILABLE: u8 = 4;
const VALUES: u8 = 8;

fn names(out: &mut impl Write, items: &[String]) -> io::Result<()> {
    put_count(out, items.len())?;
    for item in items {
        put_string(out, item)?;
    }
    Ok(())
}
pub(super) fn write(out: &mut impl Write, data: &Validated) -> io::Result<()> {
    let mut keys: Vec<_> = data.types.keys().copied().collect();
    keys.sort_unstable();
    put_count(out, keys.len())?;
    for p in keys {
        put_count(out, p)?;
        names(out, &data.types[&p])?;
        let flags = (u8::from(data.nil.contains(&p)) * NIL)
            | (u8::from(data.empty_content.contains(&p)) * EMPTY)
            | (u8::from(data.unavailable.contains(&p)) * UNAVAILABLE)
            | (u8::from(data.values.contains_key(&p)) * VALUES);
        out.write_all(&[flags])?;
        if let Some(values) = data.values.get(&p) {
            put_count(out, values.len())?;
            for value in values {
                put_string(out, value.type_name())?;
                if let Atomic::QName(q) = value.primitive() {
                    put_string(out, &q.uri)?;
                    put_string(out, &value.string_value())?;
                } else {
                    put_string(out, &value.string_value())?;
                }
                names(
                    out,
                    match value {
                        Atomic::Schema(s) => &s.restrictions,
                        _ => &[],
                    },
                )?;
            }
        }
    }
    Ok(())
}

fn read_names(input: &mut Input) -> io::Result<Arc<[String]>> {
    let mut result = vec![];
    for _ in 0..input.u32()? {
        let key = input.string()?;
        if key.is_empty() {
            return Err(invalid("empty annotation type"));
        }
        result.push(key.to_owned());
    }
    Ok(result.into())
}

pub(super) fn read(input: &mut Input, records: &[Node32]) -> io::Result<Arc<Validated>> {
    let mut data = Validated::default();
    let mut previous = 0;
    let ns = HashMap::new();
    for _ in 0..input.u32()? {
        let p = input.u32()? as usize;
        if p <= previous || p >= records.len() {
            return Err(invalid("invalid annotation position"));
        }
        previous = p;
        let types = read_names(input)?;
        let flags = input.take(1)?[0];
        let attr = matches!(records[p].kind(), NodeKind::Value(ValueKind::Attribute(_)));
        if types.is_empty()
            || (!attr && !matches!(records[p].kind(), NodeKind::Element(_)))
            || flags & !(NIL | EMPTY | UNAVAILABLE | VALUES) != 0
            || (attr && flags != VALUES)
            || (flags & VALUES != 0 && flags & UNAVAILABLE != 0)
            || (flags & EMPTY != 0 && flags & UNAVAILABLE == 0)
        {
            return Err(invalid("invalid annotation flags or node kind"));
        }
        data.types.insert(p, types);
        if flags & NIL != 0 {
            data.nil.insert(p);
        }
        if flags & EMPTY != 0 {
            data.empty_content.insert(p);
        }
        if flags & UNAVAILABLE != 0 {
            data.unavailable.insert(p);
        }
        if flags & VALUES != 0 {
            let mut values = vec![];
            for _ in 0..input.u32()? {
                let kind = input.string()?;
                let text = input.string()?;
                let value = if kind == "QName" {
                    let lexical = input.string()?;
                    let prefix = lexical.split_once(':').map_or("", |(p, _)| p);
                    let bindings = HashMap::from([(prefix.to_owned(), text.to_owned())]);
                    schema_value("QName", lexical, &bindings)
                        .ok_or_else(|| invalid("invalid QName annotation"))?
                } else {
                    schema_value(kind, text, &ns).ok_or_else(|| invalid("invalid typed value"))?
                };
                if value.type_name() != kind || (kind != "QName" && value.string_value() != text) {
                    return Err(invalid("noncanonical typed value"));
                }
                let restrictions = read_names(input)?;
                values.push(if restrictions.is_empty() {
                    value
                } else {
                    value.restricted(restrictions)
                });
            }
            if flags & NIL != 0 && !values.is_empty() {
                return Err(invalid("nilled node with values"));
            }
            data.values.insert(p, values);
        }
    }
    Ok(data.into())
}
