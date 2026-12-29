use yax_db::query::{DynamicContext, Item, Query};

pub fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let values = query
            .unwrap_or_else(|e| panic!("{source}: {e}"))
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}
