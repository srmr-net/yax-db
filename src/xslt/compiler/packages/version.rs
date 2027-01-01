use super::*;
use std::cmp::Ordering;

// Compare integer parts without converting unbounded version fields to u64.
#[derive(Debug, Clone, Eq, PartialEq)]
pub(super) struct Version(Vec<String>, Option<String>);
impl Ord for Version {
    fn cmp(&self, b: &Self) -> Ordering {
        fn parts(s: &Version) -> impl Iterator<Item = (usize, &str)> {
            s.0.iter().map(|n| (n.len(), n.as_str()))
        }
        parts(self)
            .cmp(parts(b))
            .then_with(|| match (&self.1, &b.1) {
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (a, b) => a.cmp(b),
            })
    }
}
impl PartialOrd for Version {
    fn partial_cmp(&self, b: &Self) -> Option<Ordering> {
        Some(self.cmp(b))
    }
}
pub(super) fn parse(s: &str) -> Result<Version> {
    let s = s.trim();
    let (v, suffix) = s.split_once('-').map_or((s, None), |(v, s)| (v, Some(s)));
    if suffix.is_some_and(|s| !crate::import::ncname(s)) {
        return Err(error("XTSE0020", s));
    }
    let mut parts = vec![];
    for part in v.split('.') {
        if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
            return Err(error("XTSE0020", s));
        }
        parts.push(part.trim_start_matches('0').to_owned());
    }
    while parts.len() > 1 && parts.last().unwrap().is_empty() {
        parts.pop();
    }
    Ok(Version(parts, suffix.map(str::to_owned)))
}
enum Range {
    Any,
    Exact(Version),
    Prefix(Version, usize),
    From(Version),
    To(Version),
    Between(Version, Version),
}
impl Range {
    fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        if s == "*" {
            return Ok(Self::Any);
        }
        if let Some(p) = s.strip_suffix(".*") {
            return Ok(Self::Prefix(parse(p)?, p.split('.').count()));
        }
        if let Some(p) = s.strip_suffix('+') {
            return Ok(Self::From(parse(p)?));
        }
        match s.split_ascii_whitespace().collect::<Vec<_>>().as_slice() {
            [a, "to", b] => Ok(Self::Between(parse(a)?, parse(b)?)),
            ["to", b] => Ok(Self::To(parse(b)?)),
            [v] => Ok(Self::Exact(parse(v)?)),
            _ => Err(error("XTSE0020", s)),
        }
    }
    fn matches(&self, v: &Version) -> bool {
        match self {
            Self::Any => true,
            Self::Exact(a) => a == v,
            Self::From(a) => v >= a,
            Self::To(b) => v <= b,
            Self::Between(a, b) => a <= v && v <= b,
            Self::Prefix(a, n) => (0..*n).all(|i| {
                a.0.get(i).map_or("", String::as_str) == v.0.get(i).map_or("", String::as_str)
            }),
        }
    }
}
pub(super) fn select<'a>(
    lib: &'a [PackageSource<'a>],
    name: &str,
    range: &str,
) -> Result<&'a PackageSource<'a>> {
    let ranges = range
        .split(',')
        .map(Range::parse)
        .collect::<Result<Vec<_>>>()?;
    let mut best = None;
    for source in lib.iter().filter(|p| p.name == name) {
        let v = parse(source.version)?;
        if ranges.iter().any(|r| r.matches(&v)) && best.as_ref().is_none_or(|(prev, _)| v > *prev) {
            best = Some((v, source))
        }
    }
    best.map(|(_, p)| p)
        .ok_or_else(|| error("XTSE3000", format!("no package {name} matching {range}")))
}
