//! A transformation owns its key indexes. Keeping the root alive also keeps
//! temporary trees distinct even when two documents have identical content.
use super::*;
use crate::query::group_bucket;
use std::collections::BTreeSet;
use std::sync::Mutex;

#[derive(Default)]
pub(super) struct Cache<'a>(Mutex<HashMap<QName, Vec<Tree<'a>>>>);
struct Tree<'a> {
    root: Node<'a>,
    // None while building, so recursive dependencies fail without deadlocking.
    index: Option<Arc<Index>>,
}
type Bucket = Vec<Vec<u8>>;
type Posting = (Vec<Atomic>, usize);
#[derive(Default)]
struct Index(HashMap<Bucket, Vec<Posting>>);

fn bucket(values: &[Atomic], col: &Collation, scan: bool) -> Bucket {
    if scan {
        Vec::new()
    } else {
        values.iter().map(|v| group_bucket(v, col)).collect()
    }
}

impl<'a> Functions<'a> {
    pub(crate) fn key(
        &self,
        name: QName,
        values: Sequence<'a>,
        origin: &Node<'a>,
        subtree: bool,
    ) -> Result<Sequence<'a>> {
        let name = self
            .scope
            .as_ref()
            .map_or_else(|| name.clone(), |s| s.target("key", &name, 0));
        let key = self
            .program
            .keys
            .get(&name)
            .ok_or_else(|| error("XTDE1260", &name.local))?;
        let root = origin.at(origin.root_pre());
        if root.kind() != NodeKind::Document {
            return Err(error("XTDE1270", "key requires a document tree"));
        }
        let exe = Executable {
            program: self.program.clone(),
        };
        let globals = self.globals(&exe)?;
        let cache = &globals.entries.keys.0;
        let index = {
            let mut entries = cache.lock().unwrap();
            let trees = entries.entry(name.clone()).or_default();
            if let Some(tree) = trees.iter().find(|t| t.root == root) {
                tree.index
                    .clone()
                    .ok_or_else(|| error("XTDE0640", format!("circular key {}", name.local)))?
            } else {
                trees.push(Tree {
                    root: root.clone(),
                    index: None,
                });
                drop(entries);
                let built =
                    stacker::maybe_grow(256 * 1024, 2 * 1024 * 1024, || key.build(&root, &globals));
                let mut entries = cache.lock().unwrap();
                let trees = entries.get_mut(&name).unwrap();
                let pos = trees.iter().position(|t| t.root == root).unwrap();
                match built {
                    Ok(index) => {
                        let index = Arc::new(index);
                        trees[pos].index = Some(index.clone());
                        index
                    }
                    Err(e) => {
                        trees.swap_remove(pos);
                        return Err(e);
                    }
                }
            }
        };
        let start = if subtree { origin.pre() } else { root.pre() };
        let end = start + root.document().table().records()[start].subtree_size() as usize;
        let mut hits = BTreeSet::new();
        let mut lookup = |needle: &[Atomic]| -> Result<()> {
            if let Some(rows) = index.0.get(&bucket(needle, &key.collation, self.scan)) {
                for (value, pre) in rows {
                    if (start..end).contains(pre) && iteration::same(value, needle, &key.collation)?
                    {
                        hits.insert(*pre);
                    }
                }
            }
            Ok(())
        };
        let values = iteration::atomize(values)?;
        if key.composite {
            lookup(&values)?;
        } else {
            for value in &values {
                lookup(std::slice::from_ref(value))?;
            }
        }
        Ok(hits
            .into_iter()
            .map(|pre| Item::Node(root.at(pre)))
            .collect())
    }
}

impl Key {
    fn build<'a>(&self, root: &Node<'a>, globals: &Globals<'_, 'a>) -> Result<Index> {
        let mut index = Index::default();
        let doc = root.document();
        let names = std::cell::OnceCell::new();
        for (patterns, init) in &self.declarations {
            let mut visit = |pre: usize| -> Result<()> {
                let node = root.at(pre);
                let mut matched = false;
                for pattern in patterns {
                    if pattern.matches_in(&node, globals, None)? {
                        matched = true;
                        break;
                    }
                }
                if !matched {
                    return Ok(());
                }
                let focus = Focus {
                    item: Some(Item::Node(node)),
                    pos: 1,
                    size: 1,
                    mode: None,
                    current: None,
                    locals: Default::default(),
                    passed: Passed::default(),
                    depth: 0,
                };
                let result = match init {
                    Initializer::Select(q) => focus.evaluate(q, globals)?,
                    Initializer::Body(body) => globals.exe.nested(body, focus, globals, true)?,
                    _ => unreachable!("key declarations require use or content"),
                };
                let values = iteration::atomize(crate::query::flatten_arrays(&result))?;
                let mut add = |values: Vec<Atomic>| {
                    // Key comparison uses eq, so even NaN cannot match itself.
                    if values
                        .iter()
                        .any(|v| matches!(v.primitive(),Atomic::Double(d) if d.is_nan()))
                    {
                        return;
                    }
                    index
                        .0
                        .entry(bucket(&values, &self.collation, globals.scan))
                        .or_default()
                        .push((values, pre));
                };
                if self.composite {
                    add(values);
                } else {
                    for value in values {
                        add(vec![value]);
                    }
                }
                Ok(())
            };
            if !globals.scan
                && let [pattern] = patterns.as_slice()
                && let Some((attribute, q)) = pattern.key()
            {
                let kind = if attribute {
                    crate::NameKind::Attribute
                } else {
                    crate::NameKind::Element
                };
                for pre in names
                    .get_or_init(|| doc.name_index())
                    .lookup(kind, &q.uri, &q.local)
                {
                    visit(pre)?;
                }
            } else {
                for pre in 0..doc.table().records().len() {
                    visit(pre)?;
                }
            }
        }
        Ok(index)
    }
}
