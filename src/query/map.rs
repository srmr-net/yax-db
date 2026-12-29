//! Ordered entries for enumeration, with a lazy index for string keys.
use super::{
    Atomic, FunctionItem, HashMap, OnceLock, Sequence, functions::collections, operators::Fault,
};

type Entry<'a> = (Atomic, Sequence<'a>);

const LINEAR_SEARCH_THRESHOLD: usize = 16;
const MAX_EDIT_CHAIN_DEPTH: usize = 32;

pub(super) fn string_key(key: &Atomic) -> Option<&str> {
    match key.primitive() {
        Atomic::String(s) | Atomic::UntypedAtomic(s) => Some(s),
        _ => None,
    }
}

pub(super) struct Map<'a> {
    entries: OnceLock<Vec<Entry<'a>>>,
    strings: OnceLock<HashMap<String, usize>>,
    edit: Option<Box<Edit<'a>>>,
}

struct Edit<'a> {
    base: FunctionItem<'a>,
    key: Atomic,
    // None removes the key. An empty sequence is a present value.
    value: Option<Sequence<'a>>,
    len: usize,
    depth: usize,
}

impl<'a> Map<'a> {
    pub(super) fn new(entries: Vec<Entry<'a>>) -> Self {
        Self {
            entries: entries.into(),
            strings: OnceLock::new(),
            edit: None,
        }
    }

    pub(super) fn len(&self) -> usize {
        self.edit
            .as_ref()
            .map_or_else(|| self.entries.get().map_or(0, Vec::len), |e| e.len)
    }

    pub(super) fn entries(&self) -> &[Entry<'a>] {
        self.entries.get_or_init(|| {
            // Replay edits once, without caching copies in intermediate maps.
            let mut changes = Vec::new();
            let mut base = self;
            while let Some(e) = &base.edit {
                changes.push(e);
                let Some(next) = e.base.map_data() else {
                    break;
                };
                base = next;
            }
            let mut entries = base.entries.get().cloned().unwrap_or_default();
            for e in changes.into_iter().rev() {
                let key = string_key(&e.key);
                entries.retain(|(k, _)| string_key(k) != key);
                if let Some(v) = &e.value {
                    entries.push((e.key.clone(), v.clone()));
                }
            }
            entries
        })
    }

    pub(super) fn get(&self, key: &Atomic) -> Result<Option<&Sequence<'a>>, Fault> {
        if let Some(s) = string_key(key) {
            let mut base = self;
            while let Some(e) = &base.edit {
                if string_key(&e.key) == Some(s) {
                    return Ok(e.value.as_ref());
                }
                let Some(next) = e.base.map_data() else {
                    break;
                };
                base = next;
            }
            let entries = base.entries();
            if entries.len() < LINEAR_SEARCH_THRESHOLD {
                return Ok(entries
                    .iter()
                    .find(|(k, _)| string_key(k) == Some(s))
                    .map(|(_, v)| v));
            }
            let index = base.strings.get_or_init(|| {
                entries
                    .iter()
                    .enumerate()
                    .filter_map(|(i, (k, _))| Some((string_key(k)?.to_owned(), i)))
                    .collect()
            });
            return Ok(index.get(s).map(|&i| &entries[i].1));
        }
        let entries = self.entries();
        Ok(collections::position(entries, key)?.map(|i| &entries[i].1))
    }

    // Share large maps for point updates. Bound lookup and drop depth even
    // when a fold repeatedly updates its previous result.
    pub(super) fn update(
        base: &FunctionItem<'a>,
        key: Atomic,
        value: Option<Sequence<'a>>,
    ) -> Result<FunctionItem<'a>, Fault> {
        let Some(m) = base.map_data() else {
            return Err(crate::query::operators::TYPE);
        };
        let depth = m.edit.as_ref().map_or(1, |e| e.depth + 1);
        let present = m.get(&key)?.is_some();
        if !present && value.is_none() {
            return Ok(base.clone());
        }
        let len = m.len() - usize::from(present) + usize::from(value.is_some());
        if depth > MAX_EDIT_CHAIN_DEPTH || m.len() < LINEAR_SEARCH_THRESHOLD {
            let mut entries = m.entries().to_vec();
            entries.retain(|(k, _)| string_key(k) != string_key(&key));
            if let Some(v) = value {
                entries.push((key, v));
            }
            return Ok(FunctionItem::map(entries));
        }
        Ok(FunctionItem::from_map(Self {
            entries: OnceLock::new(),
            strings: OnceLock::new(),
            edit: Some(Box::new(Edit {
                base: base.clone(),
                key,
                value,
                len,
                depth,
            })),
        }))
    }
}
