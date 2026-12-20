//! Standard functions shared by XPath and XQuery.
use super::*;
use operators::{Fault, MATH, TYPE, double, numeric, single};
mod numbers;
mod patterns;
mod strings;
type Result<T> = std::result::Result<T, Fault>;

// None leaves unknown functions available to the fallback engine.
pub(super) fn arity(name: &str, n: usize) -> Option<bool> {
    Some(match name {
        "true" | "false" | "position" | "last" => n == 0,
        "error" if n != 0 => return None,
        "error" => true,
        "data" | "string" | "number" | "string-length" | "normalize-space" => n <= 1,
        "count"
        | "exists"
        | "empty"
        | "boolean"
        | "not"
        | "head"
        | "tail"
        | "reverse"
        | "zero-or-one"
        | "one-or-more"
        | "exactly-one"
        | "abs"
        | "ceiling"
        | "floor"
        | "avg"
        | "upper-case"
        | "lower-case"
        | "string-to-codepoints"
        | "codepoints-to-string" => n == 1,
        "round" | "round-half-to-even" | "sum" | "min" | "max" | "string-join" => {
            (1..=2).contains(&n)
        }
        "concat" => n >= 2,
        "matches" | "analyze-string" => (2..=3).contains(&n),
        "replace" => (3..=4).contains(&n),
        "tokenize" => (1..=3).contains(&n),
        "remove" | "codepoint-equal" => n == 2,
        "insert-before" => n == 3,
        "subsequence" | "substring" | "compare" | "contains" | "starts-with" | "ends-with"
        | "substring-before" | "substring-after" => (2..=3).contains(&n),
        _ => return None,
    })
}

fn integer(items: &[Item<'_>]) -> Result<i64> {
    match single(items)?.ok_or(TYPE)?.into_primitive() {
        Atomic::Integer(i) => Ok(i),
        Atomic::UntypedAtomic(s) => s.trim().parse().map_err(|_| (FORG0001, "invalid integer")),
        _ => Err(TYPE),
    }
}

fn bounds(args: &[Sequence<'_>]) -> Result<impl Fn(usize) -> bool + use<>> {
    let position = |seq: &Sequence<'_>| -> Result<f64> {
        let n = double(&numeric(single(seq)?.ok_or(TYPE)?.into_primitive())?)?;
        Ok(numbers::round(n, false))
    };
    let start = position(&args[0])?;
    let end = if args.len() > 1 {
        start + position(&args[1])?
    } else {
        f64::INFINITY
    };
    Ok(move |i| {
        let p = (i + 1) as f64;
        p >= start && p < end
    })
}

#[derive(Clone, Copy)]
enum Collation {
    Codepoint,
    AsciiInsensitive,
    UnicodeInsensitive,
}
impl Collation {
    fn parse(seq: Option<&Sequence<'_>>) -> Result<Self> {
        let Some(seq) = seq else {
            return Ok(Self::Codepoint);
        };
        if seq.is_empty() {
            return Err(TYPE);
        }
        match strings::string(seq)?.as_str() {
            "http://www.w3.org/2005/xpath-functions/collation/codepoint" => Ok(Self::Codepoint),
            "http://www.w3.org/2005/xpath-functions/collation/html-ascii-case-insensitive" => {
                Ok(Self::AsciiInsensitive)
            }
            "http://www.w3.org/2005/xpath-functions/collation/unicode-case-insensitive" => {
                Ok(Self::UnicodeInsensitive)
            }
            s if s.split('?').next() == Some("http://www.w3.org/2013/collation/UCA") => {
                Err((Unsupported, "Unicode Collation Algorithm not implemented"))
            }
            _ => Err((FOCH0002, "unknown collation")),
        }
    }
    fn key(self, s: &str) -> std::borrow::Cow<'_, str> {
        match self {
            Self::Codepoint => s.into(),
            Self::AsciiInsensitive => s.to_ascii_lowercase().into(),
            Self::UnicodeInsensitive => {
                let mapper = icu_casemap::CaseMapper::new();
                s.chars()
                    .map(|c| mapper.simple_fold(c))
                    .collect::<String>()
                    .into()
            }
        }
    }
}

pub(super) fn call<'a>(
    name: &str,
    mut args: Vec<Sequence<'a>>,
    ctx: &DynamicContext<'a>,
) -> Result<Sequence<'a>> {
    use Atomic::{Boolean, Integer, String};
    let focus = || ctx.focus.as_ref().ok_or((XPDY0002, "absent context item"));
    if args.is_empty()
        && matches!(
            name,
            "data" | "string" | "number" | "normalize-space" | "string-length"
        )
    {
        args.push(vec![focus()?.0.clone()]);
    }
    let mut input = if args.is_empty() {
        vec![]
    } else {
        args.remove(0)
    };
    let value = match name {
        "error" => return Err((FOER0000, "explicit error")),
        "true" | "false" => Boolean(name == "true"),
        "position" => Integer(focus()?.1 as i64),
        "last" => Integer(focus()?.2 as i64),
        "count" => Integer(input.len() as i64),
        "exists" | "empty" => Boolean((name == "empty") == input.is_empty()),
        "data" => return Ok(input.iter().map(|i| Item::Atomic(i.atomize())).collect()),
        "string" if input.len() <= 1 => {
            String(input.first().map(Item::string_value).unwrap_or_default())
        }
        "string" => return Err(TYPE),
        "boolean" | "not" => Boolean(
            (name == "not")
                ^ effective_boolean(&input)
                    .ok_or((FORG0006, "undefined effective boolean value"))?,
        ),
        "head" => {
            input.truncate(1);
            return Ok(input);
        }
        "tail" => return Ok(input.into_iter().skip(1).collect()),
        "reverse" => {
            input.reverse();
            return Ok(input);
        }
        "zero-or-one" | "one-or-more" | "exactly-one" => {
            return match name {
                "zero-or-one" if input.len() > 1 => Err((FORG0003, "expected at most one item")),
                "one-or-more" if input.is_empty() => Err((FORG0004, "expected at least one item")),
                "exactly-one" if input.len() != 1 => Err((FORG0005, "expected exactly one item")),
                _ => Ok(input),
            };
        }
        "subsequence" => {
            let keep = bounds(&args)?;
            return Ok(input
                .into_iter()
                .enumerate()
                .filter_map(|(i, item)| keep(i).then_some(item))
                .collect());
        }
        "remove" | "insert-before" => {
            let pos = integer(&args[0])?;
            if name == "remove" {
                if pos > 0 && pos as usize <= input.len() {
                    input.remove(pos as usize - 1);
                }
            } else {
                let index = (pos.max(1) as usize - 1).min(input.len());
                input.splice(index..index, args.remove(1));
            }
            return Ok(input);
        }
        "sum" | "avg" | "min" | "max" => {
            return Ok(
                numbers::aggregate(name, &input, &args, ctx.implicit_timezone)?
                    .map(Item::Atomic)
                    .into_iter()
                    .collect(),
            );
        }
        "abs" | "round" | "round-half-to-even" | "ceiling" | "floor" | "number" => {
            return Ok(numbers::scalar(name, &input, &args)?
                .map(Item::Atomic)
                .into_iter()
                .collect());
        }
        "matches" | "replace" | "tokenize" | "analyze-string" => {
            return patterns::call(name, &input, &args);
        }
        _ => return strings::call(name, &input, &args),
    };
    Ok(vec![Item::Atomic(value)])
}
