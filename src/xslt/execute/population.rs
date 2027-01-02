//! XSLT 3.0 §8.4. Test XDM items before result-tree normalization.
use super::*;

pub(super) fn populated(item: &Item<'_>) -> bool {
    significant(item, true)
}

pub(super) fn significant(item: &Item<'_>, filter: bool) -> bool {
    match item {
        Item::Atomic(a) => !a.string_value().is_empty(),
        Item::Node(n) => match n.kind() {
            NodeKind::Document => n.document().table().first_child(n.pre()).is_some(),
            NodeKind::Element(_) => !filter || n.document().table().first_child(n.pre()).is_some(),
            NodeKind::Value(kind) => {
                !(filter || matches!(kind, ValueKind::Text)) || !n.string_value().is_empty()
            }
        },
        Item::Function(fun) => {
            if let Some(array) = fun.as_array() {
                array.iter().flatten().any(|v| significant(v, filter))
            } else {
                !filter || fun.as_map().is_none_or(|m| !m.is_empty())
            }
        }
    }
}

impl Executable {
    pub(super) fn conditional<'a>(
        &self,
        body: &[Instruction],
        mut f: Focus<'a>,
        g: &Globals<'_, 'a>,
        out: &mut Output<'a>,
        params: &[Binding],
    ) -> Result<Transfer<'a>> {
        // Only the undecided prefix needs buffering. Save the lexical focus
        // at each header, including bindings later shadowed by a sibling.
        let mut pending = Vec::new();
        let mut prefix = Vec::new();
        let mut triggered = false;
        for ins in body {
            match ins {
                Instruction::Bind(b) => self.bind_local(b, &mut f, g)?,
                Instruction::OnEmpty(branch) => {
                    if !triggered {
                        return self.render_control(Frame::Body(branch, f), g, out, params);
                    }
                }
                Instruction::OnNonEmpty(branch) => {
                    if triggered {
                        self.render_into(Frame::Body(branch, f.clone()), g, out)?;
                    } else {
                        pending.push((prefix.len(), branch.as_slice(), f.clone()));
                    }
                }
                _ => {
                    let frame = Frame::Body(std::slice::from_ref(ins), f.clone());
                    let transfer = if triggered {
                        self.render_control(frame, g, out, params)?
                    } else {
                        let mut temp = Output::new(true);
                        let signal = self.render_control(frame, g, &mut temp, params)?;
                        let values = temp.value()?;
                        triggered = values.iter().any(|v| significant(v, false));
                        prefix.extend(values);
                        if triggered {
                            let mut items = std::mem::take(&mut prefix).into_iter();
                            let mut pos = 0;
                            for (index, branch, focus) in pending.drain(..) {
                                out.sequence(items.by_ref().take(index - pos).collect())?;
                                self.render_into(Frame::Body(branch, focus), g, out)?;
                                pos = index;
                            }
                            out.sequence(items.collect())?;
                        }
                        signal
                    };
                    if !matches!(transfer, Transfer::Done) {
                        out.sequence(prefix)?;
                        return Ok(transfer);
                    }
                }
            }
        }
        out.sequence(prefix)?;
        Ok(Transfer::Done)
    }
}
