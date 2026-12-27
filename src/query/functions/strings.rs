use super::*;

pub(super) fn string(items: &[Item<'_>]) -> Result<String> {
    match single(items)?.map(Atomic::into_primitive) {
        None => Ok(String::new()),
        Some(Atomic::String(s) | Atomic::UntypedAtomic(s)) => Ok(s),
        _ => Err(TYPE),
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
        "string-join" => {
            let sep = match args.first() {
                None => String::new(),
                Some(s) if s.is_empty() => return Err(TYPE),
                Some(s) => string(s)?,
            };
            Atomic::String(
                collections::expand(input)
                    .iter()
                    .map(|i| atomize(i).map(|a| a.string_value()))
                    .collect::<Result<Vec<_>>>()?
                    .join(&sep),
            )
        }
        "codepoints-to-string" => {
            let mut s = String::new();
            for item in input {
                let n = integer(std::slice::from_ref(item))?;
                let ch=u32::try_from(n).ok().and_then(char::from_u32)
                    .filter(|c|matches!(*c as u32,9|10|13|0x20..=0xd7ff|0xe000..=0xfffd|0x10000..=0x10ffff))
                    .ok_or((FOCH0001,"invalid XML codepoint"))?;
                s.push(ch)
            }
            Atomic::String(s)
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
                _ => unreachable!(),
            }
        }
    };
    Ok(vec![Item::Atomic(value)])
}
