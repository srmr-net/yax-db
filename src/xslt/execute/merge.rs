//! Sorted merge inputs. Merge adjacent runs in pairs so ties preserve
//! source order, then anchor order, then input order within each anchor.
use super::iteration::{Order, atomize};
use super::*;
use crate::query::{MergeGroup, compare_keys, stable_order};
use std::cmp::Ordering;

struct Row<'a> {
    source: usize,
    item: Item<'a>,
    key: Vec<Vec<Atomic>>,
    original: Vec<Atomic>,
}

fn compare(a: &Row<'_>, b: &Row<'_>, orders: &[Order]) -> Result<Ordering> {
    for ((left, right), order) in a.key.iter().zip(&b.key).zip(orders) {
        let cmp = compare_keys(left, right, 0, &order.collation)
            .map_err(|_| error("XTTE2230", "incomparable merge keys"))?;
        if !cmp.is_eq() {
            return Ok(if order.descending { cmp.reverse() } else { cmp });
        }
    }
    Ok(Ordering::Equal)
}

fn combine<'a>(left: Vec<Row<'a>>, right: Vec<Row<'a>>, orders: &[Order]) -> Result<Vec<Row<'a>>> {
    let mut result = Vec::with_capacity(left.len() + right.len());
    let mut l = left.into_iter().peekable();
    let mut r = right.into_iter().peekable();
    while let (Some(a), Some(b)) = (l.peek(), r.peek()) {
        result.push(if compare(a, b, orders)?.is_gt() {
            r.next().unwrap()
        } else {
            l.next().unwrap()
        });
    }
    result.extend(l);
    result.extend(r);
    Ok(result)
}

// A snapshot contains the selected subtree and its ancestor chain with
// attributes, but no siblings. Navigate back to the selected node in the copy.
pub(crate) fn snapshot<'a>(item: Item<'a>) -> Result<Item<'a>> {
    let Item::Node(n) = item else { return Ok(item) };
    if n.pre() == n.root_pre() {
        return Ok(Item::Node(
            n.copied(true)
                .map_err(|c| error(c.to_string(), "snapshot"))?
                .with_base(n.base().map(Into::into)),
        ));
    }
    let doc = n.document();
    let mut parents = vec![];
    let mut pre = n.pre();
    while pre != n.root_pre() {
        pre = doc
            .table()
            .parent(pre)
            .ok_or_else(|| error("XTDE0010", "missing parent"))?;
        if pre != 0 {
            parents.push(pre);
        }
    }
    let mut out = Output::new(false);
    for &p in parents.iter().rev() {
        out.start_copy(&n.at(p), true, true)?;
        for a in doc.table().attributes(p).unwrap() {
            out.sequence(vec![Item::Node(n.at(a))])?;
        }
    }
    let attribute = matches!(n.kind(), NodeKind::Value(ValueKind::Attribute(_)));
    if !attribute {
        out.sequence(vec![Item::Node(n.clone())])?;
    }
    for _ in &parents {
        out.end()?;
    }
    let Item::Node(root) = out.value()?.pop().unwrap() else {
        unreachable!()
    };
    let table = root.document().table();
    let mut p = root.pre();
    for _ in &parents {
        p = table.first_child(p).unwrap();
    }
    if attribute {
        let name = doc.name(n.pre()).unwrap();
        p = table
            .attributes(p)
            .unwrap()
            .find(|&a| root.document().name(a) == Some(name))
            .unwrap();
    } else {
        p = table
            .first_child(p)
            .ok_or_else(|| error("XTDE0010", "empty snapshot"))?;
    }
    let root = if n.root_pre() == 0 {
        root
    } else {
        root.at(table
            .first_child(0)
            .ok_or_else(|| error("XTDE0010", "empty snapshot"))?)
            .detached_root()
    };
    Ok(Item::Node(root.at(p).with_base(n.base().map(Into::into))))
}

impl Executable {
    fn merge_run<'a>(
        &self,
        s: &MergeSource,
        index: usize,
        anchor: &Focus<'a>,
        g: &Globals<'_, 'a>,
        orders: &[Order],
    ) -> Result<Vec<Row<'a>>> {
        let mut run = vec![];
        for item in anchor.evaluate(&s.select, g)? {
            let item = if s.snapshot {
                let copy = snapshot(item.clone())?;
                if let (Item::Node(source), Item::Node(target)) = (&item, &copy) {
                    g.copy_accumulators(source, target);
                }
                copy
            } else {
                item
            };
            let focus = anchor.at(item.clone(), 1, 1);
            let mut key = vec![];
            let mut original = vec![];
            for (sort, order) in s.keys.iter().zip(orders) {
                let mut part = atomize(self.construct(&sort.key, &focus, g)?)?;
                if part.len() > 1 {
                    return Err(error("XTTE1020", "merge key must be a singleton or empty"));
                }
                original.extend(part.iter().cloned());
                if let Some(t) = &order.data_type {
                    let value = part.first().map(Atomic::string_value).unwrap_or_default();
                    part = vec![if t == "number" {
                        Atomic::Double(value.trim().parse().unwrap_or(f64::NAN))
                    } else {
                        Atomic::String(value)
                    }];
                }
                key.push(part);
            }
            let row = Row {
                source: index,
                item,
                key,
                original,
            };
            if !s.sort
                && let Some(prev) = run.last()
                && compare(prev, &row, orders)?.is_gt()
            {
                return Err(error("XTDE2220", "merge input is out of order"));
            }
            run.push(row);
        }
        if s.sort {
            let order = stable_order(run.len(), |i, j| compare(&run[i], &run[j], orders))?;
            let mut items: Vec<_> = run.into_iter().map(Some).collect();
            run = order
                .into_iter()
                .map(|i| items[i].take().unwrap())
                .collect();
        }
        Ok(run)
    }

    pub(super) fn merge_rows<'a>(
        &self,
        m: &Merge,
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Vec<Focus<'a>>> {
        let (names, orders) = merge_spec(m, f, g)?;
        let mut runs = vec![];
        for (index, s) in m.sources.iter().enumerate() {
            if let Some(expr) = &s.anchors {
                let anchors = f.evaluate(expr, g)?;
                let size = anchors.len();
                for (i, mut item) in anchors.into_iter().enumerate() {
                    if let Some(load) = &s.load {
                        let uri = crate::query::optional_string(&[item])
                            .map_err(|(c, msg)| error(c.to_string(), msg))?;
                        let uri = if uri.starts_with('/') || uri.contains(':') {
                            uri
                        } else {
                            format!("{}{uri}", s.relative_base)
                        };
                        let doc = f
                            .at(Item::Atomic(Atomic::String(uri)), 1, 1)
                            .evaluate(load, g)?;
                        item = self
                            .validate(s.validation, doc)?
                            .pop()
                            .ok_or_else(|| error("FODC0002", "no merge document"))?;
                        if let Item::Node(n) = item {
                            let root = self.program.whitespace.prepare(&n)?.root;
                            item = Item::Node(g.accumulator_source(
                                &root,
                                &s.accumulators,
                                s.snapshot,
                            )?);
                        }
                    }
                    runs.push(self.merge_run(s, index, &f.at(item, i + 1, size), g, &orders)?);
                }
            } else {
                runs.push(self.merge_run(s, index, f, g, &orders)?);
            }
        }
        while runs.len() > 1 {
            let mut next = Vec::with_capacity(runs.len().div_ceil(2));
            let mut iter = runs.into_iter();
            while let Some(left) = iter.next() {
                next.push(if let Some(right) = iter.next() {
                    combine(left, right, &orders)?
                } else {
                    left
                });
            }
            runs = next;
        }
        let mut rows = vec![];
        let mut iter = runs.pop().unwrap_or_default().into_iter().peekable();
        while let Some(first) = iter.next() {
            let mut members = vec![(first.source, first.item.clone())];
            while let Some(next) = iter.peek()
                && compare(&first, next, &orders)?.is_eq()
            {
                let next = iter.next().unwrap();
                members.push((next.source, next.item));
            }
            let mut row = f.at(first.item, rows.len() + 1, 1);
            row.passed.merge = Some(Arc::new(MergeGroup {
                names: names.clone(),
                members,
                key: first.original,
            }));
            rows.push(row);
        }
        let size = rows.len();
        for row in &mut rows {
            row.size = size;
        }
        Ok(rows)
    }
}

type Names = Arc<HashMap<String, usize>>;
fn merge_spec<'a>(m: &Merge, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<(Names, Vec<Order>)> {
    let mut names = HashMap::new();
    let mut orders: Vec<Order> = vec![];
    for (index, s) in m.sources.iter().enumerate() {
        if let Some(name) = &s.name {
            names.insert(name.clone(), index);
        }
        for (column, key) in s.keys.iter().enumerate() {
            let order = key.resolve(f, g)?;
            if index == 0 {
                orders.push(order);
            } else {
                let first = &orders[column];
                let spec = &m.sources[0].keys[column];
                if spec.order.is_some() != key.order.is_some()
                    || spec.collation.is_some() != key.collation.is_some()
                    || first.language != order.language
                    || first.case_order != order.case_order
                    || first.descending != order.descending
                    || first.data_type != order.data_type
                    || first.collation.uri() != order.collation.uri()
                {
                    return Err(error("XTDE2210", "incompatible merge key attributes"));
                }
            }
        }
    }
    let names = Arc::new(names);

    Ok((names, orders))
}

// Keep one pending record per anchor and pull another only after its rows
// have contributed to the current group. Input order breaks ties.
impl Executable {
    pub(super) fn stream_merge<R: std::io::BufRead>(
        &self,
        m: &Merge,
        mut inputs: HashMap<String, R>,
        f: &Focus<'static>,
        g: &Globals<'_, 'static>,
        mut emit: impl FnMut(Focus<'static>) -> Result<()>,
    ) -> Result<()> {
        let (names, orders) = merge_spec(m, f, g)?;
        let invalid = |e: crate::ImportError| error("FODC0002", e.to_string());
        let mut sources = Vec::new();
        for (index, source) in m.sources.iter().enumerate() {
            for item in f.evaluate(source.anchors.as_ref().unwrap(), g)? {
                let mut uri = crate::query::optional_string(&[item])
                    .map_err(|(c, msg)| error(c.to_string(), msg))?;
                if !uri.starts_with('/') && !uri.contains(':') {
                    uri.insert_str(0, &source.relative_base);
                }
                let input = inputs
                    .remove(&uri)
                    .ok_or_else(|| error("FODC0002", format!("missing merge reader for {uri}")))?;
                sources.push((
                    index,
                    Document::records_from(input, source.select.record_depth()).map_err(invalid)?,
                    std::collections::VecDeque::<Row<'static>>::new(),
                ));
            }
        }
        let mut pos = 0;
        let mut group: Option<Row<'static>> = None;
        let mut members = vec![];
        let mut flush = |first: Row<'static>, members| {
            pos += 1;
            let mut focus = f.at(first.item, pos, pos);
            focus.passed.merge = Some(Arc::new(MergeGroup {
                names: names.clone(),
                members,
                key: first.original,
            }));
            emit(focus)
        };
        loop {
            let mut best: Option<(usize, &Row<'static>)> = None;
            for (i, (index, docs, rows)) in sources.iter_mut().enumerate() {
                while rows.is_empty() {
                    let Some(doc) = docs.next() else { break };
                    let node = Node::generated(doc.map_err(invalid)?, 0);
                    let root = self.program.whitespace.prepare(&node)?.root;
                    let anchor = f.at(Item::Node(root), 1, 1);
                    rows.extend(self.merge_run(&m.sources[*index], *index, &anchor, g, &orders)?);
                }
                if let Some(next) = rows.front()
                    && match best {
                        None => true,
                        Some((_, prior)) => compare(next, prior, &orders)?.is_lt(),
                    }
                {
                    best = Some((i, next));
                }
            }
            let Some((i, _)) = best else { break };
            let next = sources[i].2.pop_front().unwrap();
            if let Some(first) = &group {
                match compare(first, &next, &orders)? {
                    Ordering::Greater => {
                        return Err(error("XTDE2220", "merge input is out of order"));
                    }
                    Ordering::Less => flush(group.take().unwrap(), std::mem::take(&mut members))?,
                    Ordering::Equal => (),
                }
            }
            members.push((next.source, next.item.clone()));
            group.get_or_insert(next);
        }
        if let Some(first) = group {
            flush(first, members)?;
        }
        Ok(())
    }
}
