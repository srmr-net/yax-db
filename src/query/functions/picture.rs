//! XPath decimal, integer and calendar pictures.
mod calendar;
mod number;
pub(crate) use number::integer_picture;
use super::{Atomic, BigInt, Fault, Item, Result, Sequence, TYPE, exact_integer, schema, single, strings};
use crate::query::{HashMap, decimal_format, icu, resolve_eqname};
use crate::query::ErrorCode::{FODF1280, FODF1310, FOFD1340, Unsupported};
use decimal_format::{DecimalFormat, DecimalFormats, zero};

const OTHER: Fault = (Unsupported, "unsupported formatting picture or locale");
const INVALID: Fault = (FODF1310, "invalid numeric picture");
const BAD_DATE: Fault = (FOFD1340, "invalid date/time picture");
const PLACE_ARG_INDEX: usize = 3;

pub(super) fn call<'a>(
    name: &str,
    input: Sequence<'a>,
    args: Vec<Sequence<'a>>,
    namespaces: &HashMap<String, String>,
    formats: &DecimalFormats,
) -> Result<Sequence<'a>> {
    let p = strings::string(&args[0])?;
    let third = args
        .get(1)
        .filter(|a| !a.is_empty())
        .map(|a| strings::string(a))
        .transpose()?;
    if name == "format-number" {
        let format = if let Some(name) = third {
            let unknown = (FODF1280, "unknown decimal format");
            let key = resolve_eqname(&name, namespaces).map_err(|_| unknown)?;
            formats.named.get(&key).ok_or(unknown)?
        } else {
            &formats.default
        };
        let text = number::number(single(&input)?.as_ref(), &p, format)?;
        return Ok(vec![Item::Atomic(Atomic::String(text))]);
    }
    let lang = third.as_deref().unwrap_or("en");
    let value = single(&input)?;
    let s = match name {
        "format-integer" if input.is_empty() => String::new(),
        "format-integer" => {
            number::integer_picture(exact_integer(&input)?.as_integer().ok_or(TYPE)?, &p, lang)?
        }
        _ => {
            let Some(v) = value else { return Ok(vec![]) };
            let calendar_name = args
                .get(2)
                .map(|a| strings::string(a))
                .transpose()?
                .unwrap_or_default();
            let place = args
                .get(PLACE_ARG_INDEX)
                .map(|a| strings::string(a))
                .transpose()?
                .unwrap_or_default();
            let text = calendar::calendar(name, &v, &p, lang, &place)?;
            let (uri, local) = if let Some(eq) = calendar_name.strip_prefix("Q{") {
                let (uri, local) = eq.split_once('}').ok_or(BAD_DATE)?;
                if uri.contains('{') || !crate::import::ncname(local) {
                    return Err(BAD_DATE);
                }
                (uri.trim(), local)
            } else if let Some((prefix, local)) = calendar_name.split_once(':') {
                if prefix.is_empty() || !crate::import::ncname(local) {
                    return Err(BAD_DATE);
                }
                (namespaces.get(prefix).ok_or(BAD_DATE)?.as_str(), local)
            } else {
                ("", calendar_name.as_str())
            };
            match (uri, local) {
                ("", "" | "AD" | "ISO") => text,
                ("", _) => return Err((FOFD1340, "unknown calendar")),
                _ => format!("[Calendar: AD]{text}"),
            }
        }
    };
    Ok(vec![Item::Atomic(Atomic::String(s))])
}
