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
                if marked.contains(&i) && self.returns_streamed(body) {
                    return Err(violation("streamed node returned from template"));
                }
                self.check(body, marked.contains(&i))?;
            }
        }
        Ok(())
    }
}
// A nested loop can repeat even when its own focus is grounded. It
// cannot consume an enclosing streamed group on each iteration. A new
// grouping instruction binds a different current-group() in its body.
fn repeats_group(body: &[Instruction], repeated: bool) -> bool {
    let reads = |q: &Query| repeated && q.reads_current_group();
    let parts = |v: &[Segment]| {
        v.iter()
            .any(|s| matches!(s,Segment::Expression(q) if reads(q)))
    };
    body.iter().any(|ins| match ins {
        Instruction::ForEach(q, _, b) => reads(q) || repeats_group(b, true),
        Instruction::Iterate(it) => reads(&it.select) || repeats_group(&it.body, true),
        Instruction::Group(q, ..) => reads(q),
        Instruction::Sequence(q) => reads(q),
        Instruction::Value(q, sep) => reads(q) || parts(sep),
        Instruction::Text(v) => parts(v),
        Instruction::Bind(b) => match &b.init {
            Initializer::Select(q) => reads(q),
            Initializer::Body(b) => repeats_group(b, repeated),
            _ => false,
        },
        Instruction::Build(c) => {
            c.select.as_ref().is_some_and(reads) || repeats_group(&c.body, repeated)
        }
        Instruction::Choose(arms, other) => {
            arms.iter()
                .any(|(q, b)| reads(q) || repeats_group(b, repeated))
                || repeats_group(other, repeated)
        }
        Instruction::Literal(_, attrs, b, _) => {
            attrs.iter().any(|(_, v)| parts(v)) || repeats_group(b, repeated)
        }
        Instruction::Block(b)
        | Instruction::Fork(b)
        | Instruction::Conditional(b)
        | Instruction::OnEmpty(b)
        | Instruction::OnNonEmpty(b)
        | Instruction::WherePopulated(b) => repeats_group(b, repeated),
        _ => false,
    })
}

fn violation(message: &str) -> Error {
    error("XTSE3430", message)
}
impl Executable {
    fn stream_usage(&self, q: &Query) -> Option<Usage> {
        q.stream_usage(&|name, arity, index| {
            let function = self.program.functions.get(&(name.clone(), arity))?;
            let param = function.params.get(index)?;
            Some(param.ty.as_ref().is_some_and(BindingType::atomizes))
        })
    }

    fn expr(&self, q: &Query) -> Result<Usage> {
        let value = self
            .stream_usage(q)
            .ok_or_else(|| unsupported("unclassified XPath streamability"))?;
        if value.sweep == Sweep::FreeRanging {
            return Err(violation("free-ranging XPath expression"));
        }
        Ok(value)
    }
    fn parts(&self, segments: &[Segment]) -> Result<Usage> {
        segments.iter().try_fold(Usage::GROUNDED, |u, p| match p {
            Segment::Text(_) => Ok(u),
            Segment::Expression(q) => Ok(u.then(self.expr(q)?.absorb())),
        })
    }
    fn returns_streamed(&self, body: &[Instruction]) -> bool {
        body.iter().any(|ins| match ins {
            Instruction::Sequence(q) => self
                .stream_usage(q)
                .is_some_and(|u| u.posture != Posture::Grounded),
            Instruction::Block(b) | Instruction::Fork(b) => self.returns_streamed(b),
            Instruction::ForEach(q, _, b) => {
                self.stream_usage(q)
                    .is_some_and(|u| u.posture != Posture::Grounded)
                    && self.returns_streamed(b)
            }
            Instruction::Iterate(it) => {
                self.stream_usage(&it.select)
                    .is_some_and(|u| u.posture != Posture::Grounded)
                    && self.returns_streamed(&it.body)
            }
            Instruction::Choose(arms, b) => {
                self.returns_streamed(b) || arms.iter().any(|(_, body)| self.returns_streamed(body))
            }
            _ => false,
        })
    }
    fn check_sets(&self, names: &[QName]) -> Result<Usage> {
        let mut usage = Usage::GROUNDED;
        for name in names {
            for set in &self.program.sets[name] {
                if !set.streamable {
                    return Err(violation("non-streamable attribute set"));
                }
                usage = usage
                    .then(self.check_sets(&set.uses)?)
                    .then(self.check(&self.program.bodies[set.body], true)?);
            }
        }
        Ok(usage)
    }
    fn check(&self, body: &[Instruction], active: bool) -> Result<Usage> {
        let mut usage = Usage::GROUNDED;
        for ins in body {
            let next = match ins {
                Instruction::SourceDocument(_, _, _, stream, body) => {
                    if *stream && self.returns_streamed(body) {
                        return Err(violation("streamed node returned from source-document"));
                    }
                    self.check(body, *stream)?;
                    Usage::GROUNDED
                }
                Instruction::Block(b)
                | Instruction::Conditional(b)
                | Instruction::OnEmpty(b)
                | Instruction::OnNonEmpty(b)
                | Instruction::WherePopulated(b) => self.check(b, active)?,
                Instruction::Literal(_, attrs, b, opts) => {
                    let mut value = Usage::GROUNDED;
                    if active {
                        value = self.check_sets(&opts.sets)?;
                        for (_, v) in attrs {
                            value = value.then(self.parts(v)?);
                        }
                    }
                    value.then(self.check(b, active)?)
                }
                Instruction::Fork(prongs) => {
                    let mut value = Usage::GROUNDED;
                    for prong in prongs {
                        if self.check(std::slice::from_ref(prong), active)?.sweep
                            == Sweep::Consuming
                        {
                            value = Usage::CONSUMING;
                        }
                    }
                    value
                }
                Instruction::Choose(branches, otherwise) => {
                    let mut selected = self.check(otherwise, active)?;
                    let mut tests = Usage::GROUNDED;
                    for (test, b) in branches {
                        if active {
                            tests = tests.then(self.expr(test)?);
                        }
                        if self.check(b, active)?.sweep == Sweep::Consuming {
                            selected = Usage::CONSUMING;
                        }
                    }
                    tests.then(selected)
                }
                Instruction::ForEach(q, sorts, b) | Instruction::Group(q, _, sorts, b) => {
                    if !active {
                        self.check(b, false)?;
                        continue;
                    }
                    let sel = self.expr(q)?;
                    if sel.posture != Posture::Grounded && !sorts.is_empty() {
                        return Err(violation("sorting streamed nodes"));
                    }
                    if matches!(ins, Instruction::Group(..))
                        && sel.posture != Posture::Grounded
                        && repeats_group(b, false)
                    {
                        return Err(violation("repeated consumption of a streamed group"));
                    }
                    let inner = self.check(b, sel.posture != Posture::Grounded)?;
                    if sel.posture == Posture::Crawling
                        && inner.sweep == Sweep::Consuming
                        && !q.disjoint_union()
                    {
                        return Err(violation("consuming overlapping descendants"));
                    }
                    if sel.sweep == Sweep::Consuming {
                        Usage::CONSUMING
                    } else {
                        inner
                    }
                }
                Instruction::Build(c) => {
                    let inner = self.check(&c.body, active)?;
                    if !active {
                        continue;
                    }
                    let mut v = self.parts(&c.name)?.then(self.check_sets(&c.options.sets)?);
                    for parts in [&c.namespace, &c.separator].into_iter().flatten() {
                        v = v.then(self.parts(parts)?);
                    }
                    if let Some(q) = &c.select {
                        v = v.then(self.expr(q)?.absorb());
                    }
                    v.then(inner)
                }
                _ if !active => continue,
                Instruction::Text(v) => self.parts(v)?,
                Instruction::Value(q, v) => self.expr(q)?.absorb().then(self.parts(v)?),
                Instruction::Sequence(q) => self.expr(q)?.absorb(),
                Instruction::Bind(b) => match &b.init {
                    Initializer::Select(q) => {
                        let u = self.expr(q)?;
                        if u.posture != Posture::Grounded {
                            return Err(violation("binding a streamed node without grounding it"));
                        }
                        u
                    }
                    Initializer::Body(b) => self.check(b, true)?,
                    _ => Usage::GROUNDED,
                },
                Instruction::Apply(q, _, _, sorts) => {
                    if !sorts.is_empty() {
                        return Err(violation("sorting streamed nodes"));
                    }
                    if let Some(q) = q {
                        let selection = self.expr(q)?;
                        if selection.posture == Posture::Crawling {
                            return Err(violation("applying templates to overlapping descendants"));
                        }
                        selection.absorb()
                    } else {
                        Usage::CONSUMING
                    }
                }
                Instruction::Iterate(it) => {
                    let select = self.expr(&it.select)?;
                    self.check(&it.body, select.posture != Posture::Grounded)?;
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
}
