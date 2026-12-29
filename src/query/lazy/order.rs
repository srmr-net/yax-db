//! Stable ordering of materialized FLWOR tuples.
use super::flwor::Row;
use super::{Atomic, Error, Query, functions, operators};
use crate::query::{Variables, parser};
use parser::OrderKey;
use std::cmp::Ordering;
impl Query {
    pub(super) fn order_rows<'a>(
        &self,
        mut rows: Vec<Row<'a>>,
        specs: &[OrderKey],
        tz: i16,
    ) -> Result<Vec<Variables<'a>>, Error> {
        for (column, spec) in specs.iter().enumerate() {
            self.prepare_column(&mut rows, column, spec, tz)?;
        }
        let order = functions::stable_order(rows.len(), |i, j| {
            for (column, spec) in specs.iter().enumerate() {
                let ord = spec
                    .compare(
                        rows[i].keys[column].as_ref(),
                        rows[j].keys[column].as_ref(),
                        tz,
                    )
                    .map_err(|(code, msg)| Error::new(&self.source, spec.expr.offset, code, msg))?;
                if ord != Ordering::Equal {
                    return Ok(ord);
                }
            }
            Ok(Ordering::Equal)
        })?;
        Ok(order
            .into_iter()
            .map(|i| rows[i].variables.clone())
            .collect())
    }
    // Promote numerics across the whole column and check comparability even
    // when an earlier key distinguishes every tuple.
    fn prepare_column(
        &self,
        rows: &mut [Row<'_>],
        column: usize,
        spec: &OrderKey,
        tz: i16,
    ) -> Result<(), Error> {
        let error = |(code, msg)| Error::new(&self.source, spec.expr.offset, code, msg);
        let mut float = false;
        let mut double = false;
        let mut first = None;
        for key in rows.iter().filter_map(|r| r.keys[column].as_ref()) {
            let reference = first.get_or_insert_with(|| key.clone());
            operators::compare(
                "lt",
                reference.clone(),
                key.clone(),
                false,
                tz,
                &spec.collation,
            )
            .map_err(error)?;
            float |= key.type_name() == "float";
            double |= key.type_name() == "double";
        }
        if float || double {
            for key in rows.iter_mut().filter_map(|r| r.keys[column].as_mut()) {
                let value = operators::double(key.primitive()).map_err(error)?;
                *key = Atomic::Double(if double { value } else { value as f32 as f64 });
            }
        }
        Ok(())
    }
}

impl OrderKey {
    fn compare(
        &self,
        a: Option<&Atomic>,
        b: Option<&Atomic>,
        tz: i16,
    ) -> Result<Ordering, operators::Fault> {
        // Empty lies beyond NaN, which itself lies beyond all ordinary values.
        let rank = |v: Option<&Atomic>| match v {
            None => 0,
            Some(Atomic::Double(n)) if n.is_nan() => 1,
            _ => 2,
        };
        let ord = match (a, b) {
            (Some(x), Some(y)) if rank(a) == 2 && rank(b) == 2 => {
                if operators::compare("lt", x.clone(), y.clone(), false, tz, &self.collation)? {
                    Ordering::Less
                } else if operators::compare(
                    "eq",
                    x.clone(),
                    y.clone(),
                    false,
                    tz,
                    &self.collation,
                )? {
                    Ordering::Equal
                } else {
                    Ordering::Greater
                }
            }
            _ if self.empty_greatest => rank(b).cmp(&rank(a)),
            _ => rank(a).cmp(&rank(b)),
        };
        Ok(if self.descending { ord.reverse() } else { ord })
    }
}
