use super::{Atomic, Collation, DynamicContext, Item, Result, Sequence, TYPE, atomize, bounds, collections, integer, resolve_collation, single};
use crate::query::collation;
use crate::query::ErrorCode::FOCH0001;

pub(crate) fn string(items: &[Item<'_>]) -> Result<String> {
    match single(items)?.map(Atomic::into_primitive) {
        None => Ok(String::new()),
        Some(Atomic::String(s) | Atomic::UntypedAtomic(s)) => Ok(s),
        _ => Err(TYPE),
    }
}

/// Shared by eager calls and pull-based consumers. An empty string still
/// contributes a position, so output length cannot track separator placement.
pub(in crate::query) struct StringBuilder {
    pub(in crate::query) output: String,
    separator: Option<String>,
    first: bool,
}

impl StringBuilder {
    pub(in crate::query) fn new(name: &str, separator: Option<&Sequence<'_>>) -> Result<Self> {
        let separator = match (name, separator) {
            ("codepoints-to-string", _) => None,
            (_, None) => Some(String::new()),
            (_, Some(items)) if items.is_empty() => return Err(TYPE),
            (_, Some(items)) => Some(string(items)?),
        };
        Ok(Self {
            output: String::new(),
            separator,
            first: true,
        })
    }

    pub(in crate::query) fn push(&mut self, item: &Item<'_>) -> Result<()> {
        if let Some(separator) = &self.separator {
            if !self.first {
                self.output.push_str(separator);
            }
            self.first = false;
            match item {
                Item::Atomic(Atomic::String(s) | Atomic::UntypedAtomic(s)) => {
                    self.output.push_str(s)
                }
                _ => self.output.push_str(&atomize(item)?.string_value()),
            }
        } else {
            let n = integer(std::slice::from_ref(item))?;
            let ch = u32::try_from(n)
                .ok()
                .and_then(char::from_u32)
                .filter(|c| !crate::import::invalid_xml_char(*c))
                .ok_or((FOCH0001, "invalid XML codepoint"))?;
            self.output.push(ch);
        }
        Ok(())
    }
}

pub(super) fn call<'a>(
    name: &str,
    input: &[Item<'a>],
    args: &[Sequence<'a>],
    default: &Collation,
    ctx: &DynamicContext<'_>,
) -> Result<Sequence<'a>> {
    use Atomic::{Boolean, Integer};
    let value = match name {
        "concat" => {
            let mut out = String::new();
            for seq in std::iter::once(input).chain(args.iter().map(Vec::as_slice)) {
                if let Some(a) = single(seq)? {
                    out.push_str(&a.string_value())
                }
            }
            Atomic::String(out)
        }
        "string-join" | "codepoints-to-string" => {
            let mut builder = StringBuilder::new(name, args.first())?;
            for item in collections::expand(input).iter() {
                builder.push(item)?;
            }
            Atomic::String(builder.output)
        }
        "string-to-codepoints" => {
            return Ok(string(input)?
                .chars()
                .map(|ch| Item::Atomic(Integer(ch as i64)))
                .collect());
        }
        "string-length" => Integer(string(input)?.chars().count() as i64),
        "lower-case" => Atomic::String(string(input)?.to_lowercase()),
        "upper-case" => Atomic::String(string(input)?.to_uppercase()),
        "normalize-space" => Atomic::String(
            string(input)?
                .split([' ', '\t', '\n', '\r'])
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(" "),
        ),
        "substring" => {
            let keep = bounds(args)?;
            Atomic::String(
                string(input)?
                    .chars()
                    .enumerate()
                    .filter_map(|(i, c)| keep(i).then_some(c))
                    .collect(),
            )
        }
        _ => {
            use collation::Search;
            let collation = resolve_collation(args.get(1), default, ctx)?;
            let (source, needle) = (string(input)?, string(args.first().ok_or(TYPE)?)?);
            if matches!(name, "compare" | "codepoint-equal")
                && (input.is_empty() || args[0].is_empty())
            {
                return Ok(vec![]);
            }
            let find = |mode| collation.find(&source, &needle, mode);
            match name {
                "compare" => Integer(collation.compare(&source, &needle) as i64),
                "codepoint-equal" => Boolean(source == needle),
                "starts-with" => Boolean(find(Search::Prefix).is_some()),
                "ends-with" => Boolean(find(Search::Suffix).is_some()),
                "contains" => Boolean(find(Search::Anywhere).is_some()),
                "substring-before" | "substring-after" => {
                    let result = find(Search::Anywhere).map_or("", |range| {
                        if name == "substring-before" {
                            &source[..range.start]
                        } else {
                            &source[range.end..]
                        }
                    });
                    Atomic::String(result.into())
                }
                _ => return Err(TYPE),
            }
        }
    };
    Ok(vec![Item::Atomic(value)])
}
