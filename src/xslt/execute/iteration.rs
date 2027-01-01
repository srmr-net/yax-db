use super::*;
use crate::query::{atomic_equal, compare_keys, stable_order};

// A call may transfer the current focus to a named template. Buffer whenever
// the body can inspect its size, including indirect calls and closures.
pub(super) fn needs_size(body: &[Instruction]) -> bool {
    let parts = |v: &[Segment]| {
        v.iter()
            .any(|s| matches!(s, Segment::Expression(q) if q.needs_focus_size()))
    };
    let initializer = |init: &Initializer| match init {
        Initializer::Select(q) => q.needs_focus_size(),
        Initializer::Body(b) => needs_size(b),
        _ => false,
    };
    body.iter().any(|ins| match ins {
        Instruction::Build(c) => {
            c.select.as_ref().is_some_and(Query::needs_focus_size)
                || parts(&c.name)
                || [&c.namespace, &c.separator]
                    .into_iter()
                    .flatten()
                    .any(|v| parts(v))
                || needs_size(&c.body)
        }
        Instruction::Sequence(q) => q.needs_focus_size(),
        Instruction::Text(v) => parts(v),
        Instruction::Value(q, sep) => q.needs_focus_size() || parts(sep),
        Instruction::Literal(_, attrs, body, _) => {
            attrs.iter().any(|(_, v)| parts(v)) || needs_size(body)
        }
        Instruction::Choose(branches, other) => {
            branches
                .iter()
                .any(|(q, b)| q.needs_focus_size() || needs_size(b))
                || needs_size(other)
        }
        Instruction::Bind(b) => initializer(&b.init),
        Instruction::Fork(body)
        | Instruction::Block(body)
        | Instruction::Conditional(body)
        | Instruction::OnEmpty(body)
        | Instruction::OnNonEmpty(body)
        | Instruction::WherePopulated(body)
        | Instruction::Map(body)
        | Instruction::Break(body) => needs_size(body),
        Instruction::NextIteration(args) => args.iter().any(|b| initializer(&b.init)),
        Instruction::AnalyzeString(a) => {
            a.select.needs_focus_size() || parts(&a.regex) || parts(&a.flags)
        }
        Instruction::Iterate(it) => {
            it.select.needs_focus_size() || it.params.iter().any(|b| initializer(&b.init))
        }
        Instruction::MapEntry(entry) => entry.key.needs_focus_size() || initializer(&entry.value),
        Instruction::ForEach(q, sorts, _) if sorts.is_empty() => q.needs_focus_size(),
        _ => true,
    })
}

impl<'a> Focus<'a> {
    pub(super) fn at(&self, item: Item<'a>, pos: usize, size: usize) -> Self {
        Self {
            current: None,
            item: Some(item),
            pos,
            size,
            ..self.clone()
        }
    }
}
pub(super) fn atomize(items: Sequence<'_>) -> Result<Vec<Atomic>> {
    let mut keys = vec![];
    for item in items {
        for value in item
            .atomized_values()
            .map_err(|code| error(code.to_string(), "cannot atomize key"))?
        {
            keys.push(match value {
                Atomic::UntypedAtomic(s) => Atomic::String(s),
                v => v,
            });
        }
    }
    Ok(keys)
}
fn explicit_collation<'a>(
    parts: &[Segment],
    f: &Focus<'a>,
    g: &Globals<'_, 'a>,
) -> Result<Collation> {
    let uri = expand(parts, f, g)?;
    Collation::resolve(uri.trim()).map_err(|_| error("XTDE1035", uri))
}
pub(super) struct Order {
    pub(super) descending: bool,
    pub(super) language: Option<String>,
    pub(super) case_order: Option<String>,
    pub(super) collation: Collation,
    pub(super) data_type: Option<String>,
}
impl Sort {
    pub(super) fn resolve<'a>(&self, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<Order> {
        let attr = |parts: &Option<Vec<Segment>>| {
            parts
                .as_ref()
                .map(|v| expand(v, f, g).map(|s| s.trim().to_owned()))
                .transpose()
        };
        let descending = match attr(&self.order)?.as_deref().unwrap_or("ascending") {
            "ascending" => false,
            "descending" => true,
            _ => return Err(error("XTDE0030", "invalid sort order")),
        };
        if let Some(stable) = attr(&self.stable)?
            && !matches!(stable.as_str(), "yes" | "no" | "true" | "false" | "0" | "1")
        {
            return Err(error("XTDE0030", "invalid stable value"));
        }
        let data_type = attr(&self.data_type)?;
        if let Some(t) = &data_type
            && !matches!(t.as_str(), "text" | "number")
        {
            return Err(error("XTDE0030", "invalid sort data type"));
        }
        let language = attr(&self.lang)?;
        let case_order = attr(&self.case_order)?;
        let collation = if let Some(parts) = &self.collation {
            explicit_collation(parts, f, g)?
        } else {
            let lang = language.as_deref().unwrap_or_default();
            if !lang.is_empty() && lang.parse::<icu_locid::Locale>().is_err() {
                return Err(error("XTDE0030", "invalid sort language"));
            }
            let case = case_order.as_deref().unwrap_or("#default");
            if lang.is_empty() && case == "#default" {
                self.default.clone()
            } else {
                let mut uri = "http://www.w3.org/2013/collation/UCA?".to_string();
                if !lang.is_empty() {
                    uri.push_str(&format!("lang={lang};"));
                }
                match case {
                    "upper-first" => uri.push_str("caseFirst=upper"),
                    "lower-first" => uri.push_str("caseFirst=lower"),
                    "#default" => uri.push_str("caseFirst=off"),
                    _ => return Err(error("XTDE0030", "invalid case order")),
                }
                Collation::resolve(&uri).map_err(|_| error("XTDE0030", "invalid sort language"))?
            }
        };
        Ok(Order {
            language,
            case_order,
            descending,
            collation,
            data_type,
        })
    }
}
impl Executable {
    pub(super) fn construct<'a>(
        &self,
        input: &Initializer,
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Sequence<'a>> {
        match input {
            Initializer::Select(q) => f.evaluate(q, g),
            Initializer::Body(body) => self.nested(body, f.clone(), g, true),
            _ => unreachable!(),
        }
    }
    pub(super) fn sorted<'a>(
        &self,
        items: Sequence<'a>,
        sorts: &[Sort],
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Vec<Focus<'a>>> {
        let size = items.len();
        let mut rows = items
            .into_iter()
            .enumerate()
            .map(|(i, item)| f.at(item, i + 1, size))
            .collect();
        self.sort_rows(&mut rows, sorts, f, g)?;
        Ok(rows)
    }
    pub(super) fn sort_rows<'a>(
        &self,
        rows: &mut Vec<Focus<'a>>,
        sorts: &[Sort],
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<()> {
        if sorts.is_empty() {
            return Ok(());
        }
        let mut columns = vec![];
        for sort in sorts {
            let order = sort.resolve(f, g)?;
            let mut keys = Vec::with_capacity(rows.len());
            for row in rows.iter() {
                let mut key = atomize(self.construct(&sort.key, row, g)?)?;
                if key.len() > 1 {
                    return Err(error("XTTE1020", "sort key must be a singleton or empty"));
                }
                if let Some(t) = &order.data_type {
                    let s = key.first().map(Atomic::string_value).unwrap_or_default();
                    key = vec![if t == "text" {
                        Atomic::String(s)
                    } else {
                        Atomic::Double(s.trim().parse().unwrap_or(f64::NAN))
                    }];
                }
                keys.push(key);
            }
            columns.push((order, keys));
        }
        let permutation = stable_order(rows.len(), |i, j| -> Result<_> {
            for (order, keys) in &columns {
                let cmp = compare_keys(&keys[i], &keys[j], 0, &order.collation)
                    .map_err(|_| error("XTDE1030", "incomparable sort keys"))?;
                if !cmp.is_eq() {
                    return Ok(if order.descending { cmp.reverse() } else { cmp });
                }
            }
            Ok(std::cmp::Ordering::Equal)
        })?;
        let mut old: Vec<_> = std::mem::take(rows).into_iter().map(Some).collect();
        for index in permutation {
            let mut row = old[index].take().unwrap();
            row.pos = rows.len() + 1;
            rows.push(row);
        }
        Ok(())
    }
}

pub(super) fn same(a: &[Atomic], b: &[Atomic], col: &Collation) -> Result<bool> {
    if a.len() != b.len() {
        return Ok(false);
    }
    for (x, y) in a.iter().zip(b) {
        if !atomic_equal(x, y, col, 0).map_err(|(code, msg)| error(code.to_string(), msg))? {
            return Ok(false);
        }
    }
    Ok(true)
}
// Adjacent and boundary groups release their members as soon as the
// boundary is known. Non-adjacent keys retain groups in first-seen order.
pub(super) struct Grouper<'s, 'a> {
    grouping: &'s Grouping,
    collation: Option<Collation>,
    buckets: HashMap<Vec<Vec<u8>>, Vec<usize>>,
    pending: Vec<Group<'a>>,
}

impl<'s, 'a> Grouper<'s, 'a> {
    pub(super) fn new(grouping: &'s Grouping, f: &Focus<'a>, g: &Globals<'_, 'a>) -> Result<Self> {
        let collation = match grouping {
            Grouping::Pattern { .. } => None,
            Grouping::Key {
                collation: None,
                default,
                ..
            } => Some(default.clone()),
            Grouping::Key {
                collation: Some(v), ..
            } => {
                let uri = expand(v, f, g)?;
                Some(Collation::resolve(uri.trim()).map_err(|_| error("XTDE1110", uri))?)
            }
        };
        Ok(Self {
            grouping,
            collation,
            buckets: HashMap::new(),
            pending: vec![],
        })
    }

    pub(super) fn push(
        &mut self,
        item: Item<'a>,
        pos: usize,
        size: usize,
        f: &Focus<'a>,
        g: &Globals<'_, 'a>,
    ) -> Result<Option<Group<'a>>> {
        let groups = &mut self.pending;
        let mut completed = None;
        match self.grouping {
            Grouping::Pattern {
                patterns,
                predicates,
                ending,
            } => {
                let mut matched = false;
                if let Item::Node(n) = &item {
                    for p in patterns {
                        if p.matches_in(n, g, Some(&f.locals))? {
                            matched = true;
                            break;
                        }
                    }
                }
                if !matched {
                    for q in predicates {
                        if !f.at(item.clone(), 1, 1).evaluate(q, g)?.is_empty() {
                            matched = true;
                            break;
                        }
                    }
                }

                if !ending && matched {
                    completed = groups.pop();
                }
                if groups.is_empty() {
                    groups.push(Group {
                        members: vec![],
                        key: None,
                    });
                }
                groups[0].members.push(item);
                if *ending && matched {
                    completed = groups.pop();
                }
            }
            Grouping::Key {
                query,
                adjacent,
                composite,
                ..
            } => {
                let col = self.collation.as_ref().unwrap();
                let buckets = &mut self.buckets;
                let key = atomize(f.at(item.clone(), pos, size).evaluate(query, g)?)?;
                if *adjacent && !composite && key.len() != 1 {
                    return Err(error("XTTE1100", "group-adjacent requires one key"));
                }
                let keys = if *composite {
                    vec![key]
                } else {
                    key.into_iter().map(|v| vec![v]).collect()
                };
                let mut assigned = std::collections::HashSet::new();
                for key in keys {
                    let mut index = None;
                    if *adjacent {
                        if let Some(last) = groups.last() {
                            if same(last.key.as_ref().unwrap(), &key, col)? {
                                index = Some(0);
                            } else {
                                completed = groups.pop();
                            }
                        }
                    } else {
                        let bucket = key
                            .iter()
                            .map(|a| crate::query::group_bucket(a, col))
                            .collect();
                        let candidates = buckets.entry(bucket).or_default();
                        for &i in candidates.iter() {
                            if same(groups[i].key.as_ref().unwrap(), &key, col)? {
                                index = Some(i);
                                break;
                            }
                        }
                        if index.is_none() {
                            candidates.push(groups.len());
                        }
                    }
                    let i = index.unwrap_or_else(|| {
                        groups.push(Group {
                            members: vec![],
                            key: Some(key),
                        });
                        groups.len() - 1
                    });
                    if assigned.insert(i) {
                        groups[i].members.push(item.clone());
                    }
                }
            }
        }
        Ok(completed)
    }

    pub(super) fn finish(self) -> Vec<Group<'a>> {
        self.pending
    }
}

pub(super) fn groups<'a>(
    items: Sequence<'a>,
    group: &Grouping,
    f: &Focus<'a>,
    g: &Globals<'_, 'a>,
) -> Result<Vec<Focus<'a>>> {
    let size = items.len();
    let mut groups = Vec::new();
    let mut grouper = Grouper::new(group, f, g)?;
    for (i, item) in items.into_iter().enumerate() {
        groups.extend(grouper.push(item, i + 1, size, f, g)?);
    }
    groups.extend(grouper.finish());
    let size = groups.len();
    Ok(groups
        .into_iter()
        .enumerate()
        .map(|(i, group)| {
            let mut row = f.at(group.members[0].clone(), i + 1, size);
            row.passed.group = Some(Arc::new(group));
            row
        })
        .collect())
}

impl Executable {
    pub(super) fn run_iteration<'a>(
        &self,
        it: &Iteration,
        mut state: Focus<'a>,
        globals: &Globals<'_, 'a>,
        output: &mut Output<'a>,
    ) -> Result<()> {
        // The selection sees the outer bindings. Only the parameter values
        // survive a step, never variables introduced by its body.
        let ctx = state.context(&it.select, globals)?;
        let mut items = it
            .select
            .evaluate_iter(&ctx)
            .map(|v| v.map_err(|e| query_error(e, None)));
        for b in &it.params {
            let value = self.binding_value(b, &state, globals, None)?;
            Arc::make_mut(&mut state.locals).insert(b.name.clone(), value);
        }
        state.depth += 1;
        if state.depth > 4096 {
            return Err(unsupported("template depth limit"));
        }
        let buffered = if needs_size(&it.body) {
            Some(items.by_ref().collect::<Result<Vec<_>>>()?)
        } else {
            None
        };
        let size = buffered.as_ref().map(Vec::len);
        let rows = buffered.into_iter().flatten().map(Ok).chain(items);
        for (i, item) in rows.enumerate() {
            let row = state.at(item?, i + 1, size.unwrap_or(i + 1));
            match self.render_control(Frame::Body(&it.body, row), globals, output, &it.params)? {
                Transfer::Break => return Ok(()),
                Transfer::Next(values) => Arc::make_mut(&mut state.locals).extend(values),
                Transfer::Done => (),
            }
        }
        state.item = None;
        state.current = None;
        self.render_into(Frame::Body(&it.completion, state), globals, output)
    }
}

type Substring = (String, Option<Vec<String>>);
pub(super) fn analyze<'a>(
    a: &AnalyzeString,
    f: &Focus<'a>,
    globals: &Globals<'_, 'a>,
) -> Result<Vec<Substring>> {
    let input = f.evaluate(&a.select, globals)?;
    let text = crate::query::optional_string(&input)
        .map_err(|(code, msg)| error(code.to_string(), msg))?;
    let pattern = expand(&a.regex, f, globals)?;
    let flags = expand(&a.flags, f, globals)?;
    if !flags.chars().all(|c| "imsxq".contains(c)) {
        return Err(error("XTDE1145", "invalid regular expression flags"));
    }
    let regex =
        crate::query::compile_regex(&pattern, &flags).map_err(|(code, msg)| match code {
            crate::query::ErrorCode::FORX0001 => error("XTDE1145", msg),
            crate::query::ErrorCode::FORX0002 => error("XTDE1140", msg),
            _ => error(code.to_string(), msg),
        })?;
    let mut parts = vec![];
    let mut chars = text.chars();
    let mut end = 0;
    for (span, groups) in regex.capture_iter(&text) {
        if span.start > end {
            parts.push((chars.by_ref().take(span.start - end).collect(), None));
        }
        end = span.end;
        parts.push((chars.by_ref().take(span.len()).collect(), Some(groups)));
    }
    if !chars.as_str().is_empty() {
        parts.push((chars.collect(), None));
    }
    Ok(parts)
}
