//! XPath regular expressions use XML Schema character classes, backreferences
//! and XPath-specific flags and replacement semantics.
use super::{Atomic, Collation, Fault, Item, Result, Sequence, TYPE, strings};
use crate::query::{FN, Node, validation};
use crate::query::ErrorCode::{FORX0001, FORX0002, FORX0003, FORX0004, Unsupported};
use crate::{BuildError, DocumentBuilder, Name};
use regexml::{AnalyzeEntry, MatchEntry, Regex};
use std::{cell::RefCell, rc::Rc};

struct Pattern {
    source: String,
    flags: String,
    compiled: Rc<Regex>,
}

const MAX_CACHED_PATTERN_LEN: usize = 4096;
const PATTERN_CACHE_CAPACITY: usize = 8;

// Reuse repeated patterns in predicates and quantified expressions. Keep
// the cache small and thread-local because regexml uses non-Send state.
pub(crate) fn compile(source: &str, flags: &str) -> Result<Rc<Regex>> {
    thread_local! {
        static CACHE: RefCell<Vec<Pattern>> = const { RefCell::new(Vec::new()) };
    }
    CACHE.with_borrow_mut(|cache| {
        if let Some(hit) = cache
            .iter()
            .find(|p| p.source == source && p.flags == flags)
        {
            return Ok(hit.compiled.clone());
        }
        let compiled = Rc::new(Regex::xpath(source, flags).map_err(fault)?);
        if source.len() + flags.len() <= MAX_CACHED_PATTERN_LEN {
            if cache.len() == PATTERN_CACHE_CAPACITY {
                cache.remove(0);
            }
            cache.push(Pattern {
                source: source.into(),
                flags: flags.into(),
                compiled: compiled.clone(),
            });
        }
        Ok(compiled)
    })
}

fn fault(error: regexml::Error) -> Fault {
    use regexml::Error::{
        Internal, InvalidFlags, InvalidReplacementString, MatchesEmptyString, Syntax,
    };
    match error {
        InvalidFlags(_) => (FORX0001, "invalid regular expression flags"),
        Syntax(_) => (FORX0002, "invalid regular expression"),
        MatchesEmptyString => (FORX0003, "pattern matches the empty string"),
        InvalidReplacementString(_) => (FORX0004, "invalid replacement string"),
        Internal => (Unsupported, "regular expression engine failure"),
    }
}

fn required(items: &[Item<'_>]) -> Result<String> {
    if items.is_empty() {
        return Err(TYPE);
    }
    strings::string(items)
}

pub(super) fn call<'a>(
    name: &str,
    input: &[Item<'a>],
    args: &[Sequence<'a>],
) -> Result<Sequence<'a>> {
    let text = strings::string(input)?;
    let string = |s: String| Item::Atomic(Atomic::String(s));
    if args.is_empty() {
        // fn:tokenize#1 is defined in terms of normalize-space and a space separator.
        return Ok(text
            .split([' ', '\t', '\r', '\n'])
            .filter(|s| !s.is_empty())
            .map(|s| string(s.into()))
            .collect());
    }
    let pattern = required(&args[0])?;
    let flags = args
        .get(if name == "replace" { 2 } else { 1 })
        .map(|s| required(s))
        .transpose()?
        .unwrap_or_default();
    // Reject implementation-specific switches accepted by the backend.
    if !flags.chars().all(|c| "imsxq".contains(c)) {
        return Err((FORX0001, "invalid regular expression flags"));
    }
    // Literal searches need no regex compiler. Simple Unicode folding
    // distinguishes dotted I from i and unifies long s with s.
    const META: &str = r"\.^$|?*+()[]{}";
    if name == "matches"
        && (flags.contains('q')
            || (!flags.contains('x') && !pattern.contains(|c| META.contains(c))))
    {
        let collation = if flags.contains('i') {
            Collation::UnicodeInsensitive
        } else {
            Collation::Codepoint
        };
        let matched = collation
            .key(&text)
            .contains(collation.key(&pattern).as_ref());
        return Ok(vec![Item::Atomic(Atomic::Boolean(matched))]);
    }
    // The analyzer inspects parentheses to reconstruct nested groups, even
    // in literal mode. Escape metacharacters before that inspection.
    let regex = if name == "analyze-string" && flags.contains('q') {
        let mut escaped = String::new();
        for c in pattern.chars() {
            if META.contains(c) {
                escaped.push('\\')
            }
            escaped.push(c)
        }
        compile(&escaped, if flags.contains('i') { "i" } else { "" })?
    } else {
        compile(&pattern, &flags)?
    };
    if name == "tokenize" && text.is_empty() && regex.is_match("") {
        return Err(fault(regexml::Error::MatchesEmptyString));
    }
    Ok(match name {
        "analyze-string" => vec![Item::Node(analyze(&regex, &text)?)],
        "matches" => vec![Item::Atomic(Atomic::Boolean(regex.is_match(&text)))],
        "replace" => {
            let replacement = required(&args[1])?;
            // Validate even when the input has no matches.
            if !flags.contains('q') {
                let mut chars = replacement.chars();
                while let Some(c) = chars.next() {
                    match c {
                        '$' if !chars.next().is_some_and(|c| c.is_ascii_digit()) => {
                            return Err((FORX0004, "expected a capture number"));
                        }
                        '\\' if !matches!(chars.next(), Some('$' | '\\')) => {
                            return Err((FORX0004, "invalid replacement escape"));
                        }
                        _ => {}
                    }
                }
            }
            vec![string(
                regex.replace_all(&text, &replacement).map_err(fault)?,
            )]
        }
        "tokenize" => regex.tokenize(&text).map_err(fault)?.map(string).collect(),
        _ => return Err(TYPE),
    })
}

fn element(local: &str) -> Name<'_> {
    Name {
        uri: FN,
        local,
        prefix: "",
    }
}

fn groups(
    tree: &mut DocumentBuilder,
    entries: Vec<MatchEntry>,
) -> std::result::Result<(), BuildError> {
    for entry in entries {
        match entry {
            MatchEntry::String(s) => {
                if !s.is_empty() {
                    tree.text(&s)?;
                }
            }
            MatchEntry::Group { nr, value } => {
                tree.start_element(element("group"))?;
                tree.attribute(Name::unqualified("nr"), &nr.to_string())?;
                groups(tree, value)?;
                tree.end_element()?;
            }
        }
    }
    Ok(())
}

fn analyze<'a>(regex: &Regex, text: &str) -> Result<Node<'a>> {
    let entries = regex.analyze(text).map_err(fault)?;
    let build = || -> std::result::Result<_, BuildError> {
        let mut tree = DocumentBuilder::default();
        let root = tree.start_element(element("analyze-string-result"))?;
        for entry in entries {
            match entry {
                AnalyzeEntry::Match(parts) => {
                    tree.start_element(element("match"))?;
                    groups(&mut tree, parts)?;
                }
                AnalyzeEntry::NonMatch(s) => {
                    tree.start_element(element("non-match"))?;
                    tree.text(&s)?;
                }
            }
            tree.end_element()?;
        }
        tree.end_element()?;
        Ok(Node::generated(tree.finish()?, root))
    };
    let node = build().map_err(|_| (Unsupported, "cannot construct analyze-string result"))?;
    validation::function_result(node)
}
