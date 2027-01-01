//! Optional static checks for declared streamable modes and source documents.
//! Unknown expressions remain distinct from proven streamability violations.
use super::*;
use crate::query::{Posture, Sweep, Usage};

impl Compiler {
    /// Compile with static streamability checks. Normal compilation permits
    /// materialized execution. Use streams_input to check physical eligibility.
    pub fn compile_streaming(xml: &str) -> Result<Executable> {
        let exe = Self::compile(xml)?;
        exe.check_streamability()?;
        Ok(exe)
    }
}
impl Executable {
    pub fn check_streamability(&self) -> Result<()> {
        self.check_entries(None)
    }
    /// Check a named streaming entry in a module containing independent
    /// entry points, along with every rule in a streamable mode.
    pub fn check_streaming_entry(&self, options: &Options) -> Result<()> {
        self.check_entries(
            options
                .initial_template
                .as_ref()
                .and_then(|n| self.program.named.get(n).copied()),
        )
    }
    fn check_entries(&self, entry: Option<usize>) -> Result<()> {
        let mut marked = std::collections::BTreeSet::new();
        for mode in self.program.modes.values().filter(|r| r.streamable) {
            marked.extend(mode.bodies());
        }
        for (i, body) in self.program.bodies.iter().enumerate() {
            if entry.is_none_or(|id| id == i) || marked.contains(&i) {
                check(body, marked.contains(&i))?;
            }
        }
        Ok(())
    }
}
fn violation(message: &str) -> Error {
    error("XTSE3430", message)
}
fn expr(q: &Query) -> Result<Usage> {
    let value = q
        .stream_usage()
        .ok_or_else(|| unsupported("unclassified XPath streamability"))?;
    if value.sweep == Sweep::FreeRanging {
        return Err(violation("free-ranging XPath expression"));
    }
    Ok(value)
}
fn parts(segments: &[Segment]) -> Result<Usage> {
    segments.iter().try_fold(Usage::GROUNDED, |u, p| match p {
        Segment::Text(_) => Ok(u),
        Segment::Expression(q) => Ok(u.then(expr(q)?.absorb())),
    })
}
fn returns_streamed(body: &[Instruction]) -> bool {
    body.iter().any(|ins| match ins {
        Instruction::Sequence(q) => q
            .stream_usage()
            .is_some_and(|u| u.posture != Posture::Grounded),
        Instruction::Block(b) | Instruction::Fork(b) => returns_streamed(b),
        Instruction::ForEach(q, _, b) => {
            q.stream_usage()
                .is_some_and(|u| u.posture != Posture::Grounded)
                && returns_streamed(b)
        }
        Instruction::Iterate(it) => {
            it.select
                .stream_usage()
                .is_some_and(|u| u.posture != Posture::Grounded)
                && returns_streamed(&it.body)
        }
        Instruction::Choose(arms, b) => {
            returns_streamed(b) || arms.iter().any(|(_, body)| returns_streamed(body))
        }
        _ => false,
    })
}
fn check(body: &[Instruction], active: bool) -> Result<Usage> {
    let mut usage = Usage::GROUNDED;
    for ins in body {
        let next = match ins {
            Instruction::SourceDocument(_, _, _, stream, body) => {
                if *stream && returns_streamed(body) {
                    return Err(violation("streamed node returned from source-document"));
                }
                check(body, *stream)?;
                Usage::GROUNDED
            }
            Instruction::Block(b)
            | Instruction::Conditional(b)
            | Instruction::OnEmpty(b)
            | Instruction::OnNonEmpty(b)
            | Instruction::WherePopulated(b) => check(b, active)?,
            Instruction::Literal(_, attrs, b, _) => {
                let mut value = Usage::GROUNDED;
                if active {
                    for (_, v) in attrs {
                        value = value.then(parts(v)?);
                    }
                }
                value.then(check(b, active)?)
            }
            Instruction::Fork(prongs) => {
                let mut value = Usage::GROUNDED;
                for prong in prongs {
                    if check(std::slice::from_ref(prong), active)?.sweep == Sweep::Consuming {
                        value = Usage::CONSUMING;
                    }
                }
                value
            }
            Instruction::Choose(branches, otherwise) => {
                let mut selected = check(otherwise, active)?;
                let mut tests = Usage::GROUNDED;
                for (test, b) in branches {
                    if active {
                        tests = tests.then(expr(test)?);
                    }
                    if check(b, active)?.sweep == Sweep::Consuming {
                        selected = Usage::CONSUMING;
                    }
                }
                tests.then(selected)
            }
            Instruction::ForEach(q, sorts, b) | Instruction::Group(q, _, sorts, b) => {
                if !active {
                    check(b, false)?;
                    continue;
                }
                let sel = expr(q)?;
                if sel.posture != Posture::Grounded && !sorts.is_empty() {
                    return Err(violation("sorting streamed nodes"));
                }
                let inner = check(b, sel.posture != Posture::Grounded)?;
                if sel.posture == Posture::Crawling && inner.sweep == Sweep::Consuming {
                    return Err(violation("consuming overlapping descendants"));
                }
                if sel.sweep == Sweep::Consuming {
                    Usage::CONSUMING
                } else {
                    inner
                }
            }
            Instruction::Build(c) => {
                let inner = check(&c.body, active)?;
                if !active {
                    continue;
                }
                let mut v = parts(&c.name)?;
                if let Some(q) = &c.select {
                    v = v.then(expr(q)?.absorb());
                }
                v.then(inner)
            }
            _ if !active => continue,
            Instruction::Text(v) => parts(v)?,
            Instruction::Value(q, v) => expr(q)?.absorb().then(parts(v)?),
            Instruction::Sequence(q) => expr(q)?.absorb(),
            Instruction::Bind(b) => match &b.init {
                Initializer::Select(q) => {
                    let u = expr(q)?;
                    if u.posture != Posture::Grounded {
                        return Err(violation("binding a streamed node without grounding it"));
                    }
                    u
                }
                Initializer::Body(b) => check(b, true)?,
                _ => Usage::GROUNDED,
            },
            Instruction::Apply(q, _, _, sorts) => {
                if !sorts.is_empty() {
                    return Err(violation("sorting streamed nodes"));
                }
                if let Some(q) = q {
                    expr(q)?.absorb()
                } else {
                    Usage::CONSUMING
                }
            }
            Instruction::Iterate(it) => {
                let select = expr(&it.select)?;
                check(&it.body, select.posture != Posture::Grounded)?;
                select.absorb()
            }
            _ => return Err(unsupported("unclassified XSLT streamability")),
        };
        usage = usage.then(next);
        if usage.sweep == Sweep::FreeRanging {
            return Err(violation(
                "multiple consuming operands in a sequence constructor",
            ));
        }
    }
    Ok(usage)
}
