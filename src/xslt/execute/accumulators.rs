//! Per-transformation accumulator state. Each tree has one traversal shared
//! by all accumulators. Advance only to the requested event, so a dependency
//! on an earlier (already computed) event is not mistaken for a cycle.
use super::*;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Cache<'a> {
    trees: Mutex<Vec<Tree<'a>>>,
    copies: Mutex<HashMap<usize, (Node<'a>, Node<'a>)>>,
}
struct Tree<'a> {
    root: Node<'a>,
    names: Option<AccumulatorNames>,
    traversal: Option<Arc<Traversal>>,
    states: HashMap<QName, Arc<Mutex<State<'a>>>>,
}
#[derive(Default)]
struct State<'a> {
    busy: bool,
    initial: Option<Arc<Sequence<'a>>>,
    values: Vec<Arc<Sequence<'a>>>,
}
struct Traversal {
    events: Vec<(usize, bool)>,
    positions: Vec<[usize; 2]>,
}
impl Traversal {
    fn new(root: &Node<'_>) -> Self {
        let records = root.document().table().records();
        let start = root.pre();
        let size = records[start].subtree_size() as usize;
        let mut positions = vec![[0; 2]; size];
        let mut events = vec![];
        let mut stack: Vec<(usize, usize)> = vec![];
        for pre in start..=start + size {
            while stack.last().is_some_and(|&(_, end)| end == pre) {
                let (p, _) = stack.pop().unwrap();
                positions[p - start][1] = events.len();
                events.push((p, true));
            }
            if pre == start + size {
                break;
            }
            let record = &records[pre];
            if matches!(
                record.kind(),
                NodeKind::Value(ValueKind::Attribute(_) | ValueKind::Namespace(_))
            ) {
                continue;
            }
            positions[pre - start][0] = events.len();
            events.push((pre, false));
            stack.push((pre, pre + record.subtree_size() as usize));
        }
        Self { events, positions }
    }
}
impl<'a> Cache<'a> {
    fn tree<'s>(trees: &'s mut Vec<Tree<'a>>, node: &Node<'a>) -> &'s mut Tree<'a> {
        let root = node.at(node.root_pre());
        if let Some(i) = trees.iter().position(|t| t.root == root) {
            return &mut trees[i];
        }
        trees.push(Tree {
            root,
            names: None,
            traversal: None,
            states: HashMap::new(),
        });
        trees.last_mut().unwrap()
    }
    fn original(&self, node: &Node<'a>) -> Node<'a> {
        let mut n = node.clone();
        let copies = self.copies.lock().unwrap();
        // The retained copy keeps the document address unique until teardown.
        while let Some((copy, source)) = copies.get(&std::ptr::from_ref(n.document()).addr()) {
            if n.pre() >= copy.pre() {
                n = source.at(source.pre() + (n.pre() - copy.pre()));
            } else {
                // Snapshot ancestors omit siblings, so their PRE offsets differ.
                let mut c = copy.pre();
                let mut s = source.pre();
                while c > n.pre() {
                    let Some(cp) = copy.document().table().parent(c) else {
                        break;
                    };
                    let Some(sp) = source.document().table().parent(s) else {
                        break;
                    };
                    c = cp;
                    s = sp;
                }
                n = source.at(s);
            }
        }
        n
    }
}
// A record document has two persistent ancestors, the document and
// its root element. Seed their start events from the previous record and
// stop before their end events. Only the boundary values survive.
#[derive(Default)]
pub(super) struct Carry<'a>(HashMap<QName, Arc<Sequence<'a>>>);

impl<'a> Globals<'_, 'a> {
    pub(super) fn start_record(
        &self,
        root: &Node<'a>,
        names: &AccumulatorNames,
        carry: &Carry<'a>,
    ) {
        if self.exe.program.accumulators.is_empty() {
            return;
        }
        let cache = &self.entries.accumulators;
        cache.copies.lock().unwrap().clear();
        let mut trees = cache.trees.lock().unwrap();
        trees.clear();
        let tree = Cache::tree(&mut trees, root);
        tree.names = Some(names.clone());
        for (name, value) in &carry.0 {
            tree.states.insert(
                name.clone(),
                Arc::new(Mutex::new(State {
                    values: vec![value.clone(); 2],
                    ..Default::default()
                })),
            );
        }
    }

    pub(super) fn finish_record(
        &self,
        root: &Node<'a>,
        names: &AccumulatorNames,
        carry: &mut Carry<'a>,
    ) -> Result<()> {
        if names.is_empty() {
            return Ok(());
        }
        let table = root.document().table();
        let child = table
            .first_child(0)
            .and_then(|p| table.first_child(p))
            .ok_or_else(|| error("FODC0006", "missing stream record"))?;
        let mut ordered: Vec<_> = names.iter().collect();
        ordered.sort_by_key(|n| (&n.uri, &n.local));
        for name in ordered {
            let value = self.accumulator(name.clone(), &root.at(child), true)?;
            carry.0.insert(name.clone(), Arc::new(value));
        }
        Ok(())
    }

    pub(super) fn restrict_accumulators(&self, node: &Node<'a>, names: &AccumulatorNames) {
        if self.exe.program.accumulators.is_empty() {
            return;
        }
        Cache::tree(&mut self.entries.accumulators.trees.lock().unwrap(), node).names =
            Some(names.clone());
    }
    pub(super) fn copy_accumulators(&self, source: &Node<'a>, copy: &Node<'a>) {
        if !self.exe.program.accumulators.is_empty() {
            self.entries.accumulators.copies.lock().unwrap().insert(
                std::ptr::from_ref(copy.document()).addr(),
                (copy.clone(), source.clone()),
            );
        }
    }
}
impl<'a> Functions<'a> {
    pub(crate) fn register_copy(&self, source: &Node<'a>, copy: &Node<'a>) {
        if !self.program.accumulators.is_empty()
            && let Some(entries) = self.entries.upgrade()
        {
            entries.accumulators.copies.lock().unwrap().insert(
                std::ptr::from_ref(copy.document()).addr(),
                (copy.clone(), source.clone()),
            );
        }
    }
    pub(crate) fn accumulator(
        &self,
        name: QName,
        node: &Node<'a>,
        end: bool,
    ) -> Result<Sequence<'a>> {
        let exe = Executable {
            program: self.program.clone(),
        };
        self.globals(&exe)?.accumulator(name, node, end)
    }
}
impl<'a> Globals<'_, 'a> {
    // Re-reading a URI must not replace the applicability of another read
    // or change the document returned by doc() in the same transformation.
    pub(super) fn accumulator_source(
        &self,
        node: &Node<'a>,
        names: &AccumulatorNames,
        streamable: bool,
    ) -> Result<Node<'a>> {
        if self.exe.program.accumulators.is_empty() {
            return Ok(node.clone());
        }
        let root = node
            .source_copy(&self.entries.resources)
            .map_err(|c| error(c.to_string(), "cannot copy source document"))?;
        self.restrict_accumulators(&root, names);
        if streamable {
            // Materialized fallback still processes the complete event stream.
            for name in names {
                self.accumulator(name.clone(), &root, true)?;
            }
        }
        Ok(root.at(root.pre() + node.pre() - node.root_pre()))
    }
    fn accumulator(&self, name: QName, node: &Node<'a>, end: bool) -> Result<Sequence<'a>> {
        let acc = self
            .exe
            .program
            .accumulators
            .get(&name)
            .ok_or_else(|| error("XTDE3340", &name.local))?;
        if matches!(
            node.kind(),
            NodeKind::Value(ValueKind::Attribute(_) | ValueKind::Namespace(_))
        ) {
            return Err(error(
                "XTTE3360",
                "attribute or namespace accumulator context",
            ));
        }
        let exe = self.exe;
        let g = self;
        let cache = &g.entries.accumulators;
        let node = cache.original(node);
        let (events, state, target) = {
            let mut trees = cache.trees.lock().unwrap();
            let tree = Cache::tree(&mut trees, &node);
            if tree.names.as_ref().is_some_and(|set| !set.contains(&name)) {
                return Err(error("XTDE3362", &name.local));
            }
            let traversal = tree
                .traversal
                .get_or_insert_with(|| Arc::new(Traversal::new(&tree.root)));
            let target = traversal.positions[node.pre() - tree.root.pre()][end as usize];
            (
                traversal.clone(),
                tree.states.entry(name.clone()).or_default().clone(),
                target,
            )
        };
        let (start, previous) = {
            let mut s = state.lock().unwrap();
            if let Some(v) = s.values.get(target) {
                return Ok((**v).clone());
            }
            if s.busy {
                return Err(error("XTDE3400", &name.local));
            }
            s.busy = true;
            (
                s.values.len(),
                s.values.last().or(s.initial.as_ref()).cloned(),
            )
        };
        // Never hold a cache lock while running user expressions or patterns.
        let result = stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || {
            let mut focus = Focus {
                item: Some(Item::Node(node.at(node.root_pre()))),
                pos: 1,
                size: 1,
                current: None,
                mode: None,
                passed: Default::default(),
                locals: Default::default(),
                depth: 0,
            };
            let mut value = if let Some(v) = previous {
                v
            } else {
                let v = Arc::new(acc.convert(focus.evaluate(&acc.initial, g)?)?);
                state.lock().unwrap().initial = Some(v.clone());
                v
            };
            for &(pre, phase) in &events.events[start..=target] {
                let current = node.at(pre);
                focus.item = Some(Item::Node(current.clone()));
                'rules: for rule in acc.rules.iter().rev().filter(|r| r.end == phase) {
                    for pattern in &rule.patterns {
                        if !pattern.matches_in(&current, g, None)? {
                            continue;
                        }
                        Arc::make_mut(&mut focus.locals).insert(value_name(), (*value).clone());
                        value = Arc::new(acc.convert(exe.construct(&rule.action, &focus, g)?)?);
                        break 'rules;
                    }
                }
                state.lock().unwrap().values.push(value.clone());
            }
            Ok((*value).clone())
        });
        state.lock().unwrap().busy = false;
        result
    }
}
impl Accumulator {
    fn convert<'a>(&self, v: Sequence<'a>) -> Result<Sequence<'a>> {
        match &self.result {
            Some(ty) => ty
                .convert(v)
                .map_err(|_| error("XPTY0004", "invalid accumulator value")),
            None => Ok(v),
        }
    }
}
