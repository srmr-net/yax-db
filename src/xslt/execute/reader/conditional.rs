//! Conditional sequence construction over a single consuming instruction.
use super::*;

pub(super) fn fixed(body: &[Instruction]) -> bool {
    body.iter().all(|ins| match ins {
        Instruction::Sequence(q) => q.source_independent(),
        Instruction::Value(q, sep) => q.source_independent() && constant_parts(sep),
        Instruction::Choose(arms, other) => {
            arms.iter().all(|(q, b)| q.source_independent() && fixed(b)) && fixed(other)
        }
        Instruction::WherePopulated(b) | Instruction::OnEmpty(b) | Instruction::OnNonEmpty(b) => {
            fixed(b)
        }
        _ => literal_body(std::slice::from_ref(ins)),
    })
}

pub(super) struct Content<'s> {
    before: &'s [Instruction],
    after: &'s [Instruction],
    row: Option<&'s [Instruction]>,
    filter: bool,
    wrapper: Option<&'s Instruction>,
}

impl<'s> Content<'s> {
    pub(super) fn plan(ins: &'s Instruction) -> Option<(Self, crate::query::Batch)> {
        let (before, source, after) = match ins {
            Instruction::Conditional(b) => {
                let i = b.iter().position(|v| !fixed(std::slice::from_ref(v)))?;
                (&b[..i], &b[i], &b[i + 1..])
            }
            Instruction::WherePopulated(_) => (&[][..], ins, &[][..]),
            _ => return None,
        };
        if !after
            .iter()
            .all(|i| matches!(i, Instruction::OnEmpty(_) | Instruction::OnNonEmpty(_)))
            || !fixed(after)
        {
            return None;
        }
        let mut wrapper = None;
        let filter = matches!(source, Instruction::WherePopulated(_));
        let source = if let Instruction::WherePopulated(body) = source {
            let [one] = body.as_slice() else { return None };
            if let Some(inner) = wrapper_body(one) {
                wrapper = Some(one);
                let [child] = inner else { return None };
                child
            } else {
                one
            }
        } else {
            source
        };
        let (q, row) = match source {
            Instruction::Sequence(q) => (q, None),
            Instruction::ForEach(q, sorts, b) if sorts.is_empty() && local(b) => {
                (q, Some(b.as_slice()))
            }
            _ => return None,
        };
        Some((
            Self {
                before,
                after,
                row,
                filter,
                wrapper,
            },
            q.batch()?,
        ))
    }
}

// A leading on-non-empty must precede even insignificant items once a
// later item triggers it. Keep that undecided prefix in XDM form.
#[derive(Default)]
pub(super) struct State<'s> {
    pending: Vec<(&'s [Instruction], usize)>,
    prefix: Sequence<'static>,
    triggered: bool,
    wrapper: Option<Output<'static>>,
}
impl<'s> State<'s> {
    pub(super) fn begin(
        &mut self,
        plan: &'s Content<'s>,
        f: &Focus<'static>,
        g: &Globals<'_, 'static>,
        out: &mut Output<'static>,
        exe: &Executable,
    ) -> Result<()> {
        for i in plan.before {
            if let Instruction::OnNonEmpty(b) = i {
                if self.triggered {
                    exe.render_into(Frame::Body(b, f.clone()), g, out)?
                } else {
                    self.pending.push((b, self.prefix.len()))
                }
            } else {
                let values = exe
                    .render(Frame::Body(std::slice::from_ref(i), f.clone()), g, true)?
                    .value()?;
                self.push(values, f, g, out, exe)?;
            }
        }
        if let Some(ins) = plan.wrapper {
            let mut temp = Output::new(true);
            open_wrapper(ins, f, g, &mut temp)?;
            self.wrapper = Some(temp);
        }
        Ok(())
    }
    fn push(
        &mut self,
        values: Sequence<'static>,
        f: &Focus<'static>,
        g: &Globals<'_, 'static>,
        out: &mut Output<'static>,
        exe: &Executable,
    ) -> Result<()> {
        self.triggered |= values.iter().any(|v| population::significant(v, false));
        if !self.triggered || !self.pending.is_empty() || !self.prefix.is_empty() {
            if !self.triggered {
                self.prefix.extend(values);
                return Ok(());
            }
            let mut items = std::mem::take(&mut self.prefix).into_iter();
            let mut offset = 0;
            for (branch, end) in self.pending.drain(..) {
                out.sequence(items.by_ref().take(end - offset).collect())?;
                exe.render_into(Frame::Body(branch, f.clone()), g, out)?;
                offset = end;
            }
            out.sequence(items.collect())?;
        }
        out.sequence(values)
    }
    pub(super) fn accept(
        &mut self,
        plan: &Content<'_>,
        row: Focus<'static>,
        f: &Focus<'static>,
        g: &Globals<'_, 'static>,
        out: &mut Output<'static>,
        exe: &Executable,
    ) -> Result<()> {
        let mut items = if let Some(body) = plan.row {
            exe.render(Frame::Body(body, row), g, true)?.value()?
        } else {
            vec![row.item.unwrap()]
        };
        if let Some(wrapper) = &mut self.wrapper {
            return wrapper.sequence(items);
        }
        if plan.filter {
            items.retain(population::populated)
        }
        self.push(items, f, g, out, exe)
    }
    pub(super) fn finish(
        mut self,
        plan: &Content<'_>,
        f: &Focus<'static>,
        g: &Globals<'_, 'static>,
        out: &mut Output<'static>,
        exe: &Executable,
    ) -> Result<()> {
        if let Some(mut wrapper) = self.wrapper.take() {
            wrapper.end()?;
            let mut items = wrapper.value()?;
            items.retain(population::populated);
            self.push(items, f, g, out, exe)?;
        }
        for i in plan.after {
            let b = match i {
                Instruction::OnEmpty(b) if !self.triggered => {
                    self.prefix.clear();
                    b
                }
                Instruction::OnNonEmpty(b) if self.triggered => b,
                _ => continue,
            };
            exe.render_into(Frame::Body(b, f.clone()), g, out)?;
        }
        out.sequence(self.prefix)
    }
}
