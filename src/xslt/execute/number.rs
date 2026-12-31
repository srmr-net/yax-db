//! Number nodes in source order, independently of the current sorted focus.
use super::*;
use crate::query::{BigInt, decimal_zero, integer_picture, numbering_integer};
use patterns::Pattern;

impl Number {
    pub(in crate::xslt) fn offsets(raw: &str) -> Option<Vec<BigInt>> {
        let mut offsets = vec![];
        for part in raw.split_ascii_whitespace() {
            if part.starts_with('+') {
                return None;
            }
            offsets.push(Atomic::parse_integer(part)?.as_integer()? - 1);
        }
        (!offsets.is_empty()).then_some(offsets)
    }

    pub(super) fn render<'a>(&self, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<String> {
        let lang = expand(&self.lang, f, g)?;
        let lang = if lang.is_empty() { "en" } else { lang.trim() };
        if !lang.split('-').enumerate().all(|(i, s)| {
            (1..=8).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphabetic() || i > 0 && b.is_ascii_digit())
        }) {
            return Err(error("XTDE0030", "invalid numbering language"));
        }
        let mut values = if let Some(q) = &self.value {
            let items = f.evaluate(q, g)?;
            iteration::atomize(crate::query::flatten_arrays(&items))?
                .into_iter()
                .map(|v| {
                    numbering_integer(v).ok_or_else(|| error("XTDE0980", "invalid numbering value"))
                })
                .collect::<Result<Vec<_>>>()?
        } else {
            let node = if let Some(q) = &self.select {
                let selected = f.evaluate(q, g)?;
                let [Item::Node(n)] = selected.as_slice() else {
                    return Err(error("XTTE1000", "select must return one node"));
                };
                n.clone()
            } else {
                let Some(Item::Node(n)) = &f.item else {
                    return Err(error("XTTE0990", "numbering requires a context node"));
                };
                n.clone()
            };
            self.positions(&node, f, g)?
        };
        let offsets = Self::offsets(&expand(&self.start, f, g)?)
            .ok_or_else(|| error("XTDE0030", "invalid start-at"))?;
        for (i, n) in values.iter_mut().enumerate() {
            *n += &offsets[i.min(offsets.len() - 1)];
            if *n < BigInt::ZERO {
                return Err(error("XTDE0980", "negative numbering value"));
            }
        }
        let letter = expand(&self.letter, f, g)?;
        if !matches!(letter.trim(), "alphabetic" | "traditional") {
            return Err(error("XTDE0030", "invalid letter-value"));
        }
        let ordinal = expand(&self.ordinal, f, g)?;
        let grouping = if let Some((size, sep)) = &self.grouping {
            let size = expand(size, f, g)?;
            let size = Atomic::parse_integer(size.trim())
                .and_then(|n| n.as_integer())
                .ok_or_else(|| error("XTDE0030", "invalid grouping-size"))?;
            Some((usize::try_from(size).unwrap_or(0), expand(sep, f, g)?))
        } else {
            None
        };
        let format = expand(&self.format, f, g)?;
        let picture = Picture::parse(&format);
        let mut out = picture.prefix.to_owned();
        for (i, value) in values.into_iter().enumerate() {
            if i > 0 {
                out.push_str(
                    picture
                        .separators
                        .get(i - 1)
                        .or_else(|| picture.separators.last())
                        .copied()
                        .unwrap_or("."),
                );
            }
            let token = picture.tokens[i.min(picture.tokens.len() - 1)];
            out.push_str(&format_one(
                value,
                token,
                lang,
                &ordinal,
                grouping.as_ref(),
            )?);
        }
        out.push_str(picture.suffix);
        Ok(out)
    }

    fn positions<'a>(
        &self,
        selected: &Node<'a>,
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Vec<BigInt>> {
        let table = selected.document().table();
        let root = selected.root_pre();
        let matches = |patterns: &[Pattern], pre: usize| -> Result<bool> {
            let node = selected.at(pre);
            for p in patterns {
                if p.matches_in(&node, g, Some(&f.locals))? {
                    return Ok(true);
                }
            }
            Ok(false)
        };
        // Name IDs are expanded names in this tree, including PI targets.
        let count = |pre: usize| {
            if self.count.is_empty() {
                Ok(table.records()[pre].kind() == selected.kind())
            } else {
                matches(&self.count, pre)
            }
        };
        let boundary =
            |pre: usize| -> Result<bool> { Ok(pre == root || matches(&self.from, pre)?) };
        let mut result = vec![];
        if self.level == Level::Any {
            let mut total = 0usize;
            for pre in (root..=selected.pre()).rev() {
                if pre != selected.pre() && !child_kind(table.records()[pre].kind()) {
                    continue;
                }
                total += usize::from(count(pre)?);
                if boundary(pre)? {
                    break;
                }
            }
            if total > 0 {
                result.push(total.into());
            }
            return Ok(result);
        }
        let mut pre = selected.pre();
        loop {
            if count(pre)? {
                let mut ordinal = 1usize;
                if pre != root
                    && child_kind(table.records()[pre].kind())
                    && let Some(parent) = table.parent(pre)
                {
                    for sibling in children(selected.document(), parent).take_while(|&p| p < pre) {
                        ordinal += usize::from(count(sibling)?);
                    }
                }
                result.push(ordinal.into());
                if self.level == Level::Single {
                    break;
                }
            }
            if boundary(pre)? {
                break;
            }
            let Some(parent) = table.parent(pre) else {
                break;
            };
            pre = parent;
        }
        result.reverse();
        Ok(result)
    }
}

fn child_kind(kind: NodeKind) -> bool {
    !matches!(
        kind,
        NodeKind::Value(ValueKind::Attribute(_) | ValueKind::Namespace(_))
    )
}

struct Picture<'a> {
    prefix: &'a str,
    tokens: Vec<&'a str>,
    separators: Vec<&'a str>,
    suffix: &'a str,
}
impl<'a> Picture<'a> {
    fn parse(s: &'a str) -> Self {
        use icu_properties::{GeneralCategory::*, maps};
        let alphanumeric = |c| {
            matches!(
                maps::general_category().get(c),
                DecimalNumber
                    | LetterNumber
                    | OtherNumber
                    | UppercaseLetter
                    | LowercaseLetter
                    | TitlecaseLetter
                    | ModifierLetter
                    | OtherLetter
            )
        };
        let mut p = Self {
            prefix: "",
            tokens: vec![],
            separators: vec![],
            suffix: "",
        };
        let mut rest = s;
        while let Some(begin) = rest.find(alphanumeric) {
            if p.tokens.is_empty() {
                p.prefix = &rest[..begin];
            } else {
                p.separators.push(&rest[..begin]);
            }
            rest = &rest[begin..];
            let end = rest.find(|c| !alphanumeric(c)).unwrap_or(rest.len());
            p.tokens.push(&rest[..end]);
            rest = &rest[end..];
        }
        p.suffix = rest;
        if p.tokens.is_empty() {
            p.prefix = rest;
            p.tokens.push("1");
        }
        p
    }
}

fn format_one(
    value: BigInt,
    token: &str,
    lang: &str,
    ordinal: &str,
    grouping: Option<&(usize, String)>,
) -> Result<String> {
    if let Ok(n) = u32::try_from(&value)
        && let Some(symbol) = numbered_symbol(token, n)
    {
        return Ok(symbol.to_string());
    }
    if matches!(token, "α" | "Α") && value > BigInt::ZERO {
        let alphabet = if token == "α" {
            "αβγδεζηθικλμνξοπρςστυφχψω"
        } else {
            "ΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡΣΤΥΦΧΨΩ"
        };
        let radix = alphabet.chars().count();
        let mut n = value;
        let mut buf = vec![];
        while n > BigInt::ZERO {
            n -= 1;
            let i = usize::try_from(&n % radix).unwrap();
            buf.push(alphabet.chars().nth(i).unwrap());
            n /= radix;
        }
        return Ok(buf.into_iter().rev().collect());
    }
    let decimal = token
        .chars()
        .last()
        .and_then(decimal_zero)
        .is_some_and(|zero| {
            let mut digits = token.chars().rev();
            matches!(digits.next(),Some(c) if c as u32==zero || c as u32==zero+1)
                && digits.all(|c| c as u32 == zero)
        });
    let token = if decimal || matches!(token, "A" | "a" | "I" | "i" | "w" | "W" | "Ww") {
        token
    } else {
        "1"
    };
    let picture = match ordinal {
        "" | "no" => token.to_owned(),
        "yes" => format!("{token};o"),
        other => format!("{token};o({other})"),
    };
    let text = integer_picture(value.clone(), &picture, lang).unwrap_or_else(|_| value.to_string());
    if let Some((size, sep)) = grouping
        && *size > 0
        && !sep.is_empty()
    {
        let digits = text
            .chars()
            .take_while(|&c| decimal_zero(c).is_some())
            .count();
        if digits > *size {
            let mut output = String::new();
            for (i, c) in text.chars().enumerate() {
                if i > 0 && i < digits && (digits - i) % size == 0 {
                    output.push_str(sep);
                }
                output.push(c);
            }
            return Ok(output);
        }
    }
    Ok(text)
}

// Some Unicode numbering series continue in a different block. Outside
// the available range, use the ordinary decimal fallback.
fn numbered_symbol(token: &str, n: u32) -> Option<char> {
    let (first, low, high) = match (token, n) {
        ("①", 0) => return Some('⓪'),
        ("①", 21..=35) => ('㉑', 21, 35),
        ("①", 36..=50) => ('㊱', 36, 50),
        ("❶", 0) => return Some('⓿'),
        ("❶", 11..=20) => ('⓫', 11, 20),
        ("⒈", 0) => return Some('🄀'),
        ("➀", 0) => return Some('🄋'),
        ("➊", 0) => return Some('🄌'),
        ("🄂", 0) => return Some('🄁'),
        ("①" | "⑴" | "⒈", _) => (token.chars().next()?, 1, 20),
        ("❶" | "⓵" | "➀" | "➊" | "㈠" | "㊀" | "𐄇" | "𐋡" | "𐹠" | "𑁒" | "𑇡", _) => {
            (token.chars().next()?, 1, 10)
        }
        ("𝍠" | "𞣇" | "🄂", _) => (token.chars().next()?, 1, 9),
        _ => return None,
    };
    (low..=high)
        .contains(&n)
        .then(|| char::from_u32(first as u32 + n - low))
        .flatten()
}
