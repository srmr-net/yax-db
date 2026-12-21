use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Query},
};

const UCA: &str = "http://www.w3.org/2013/collation/UCA";

fn check(expr: &str, expected: &[&str]) {
    let expr = expr.replace("UCA?", &format!("{UCA}?"));
    for q in [Query::xpath(&expr), Query::xquery(&expr)] {
        let values = q
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{expr}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{expr}"
        );
    }
}

#[test]
fn distinct_keeps_first_type_and_order() {
    check(
        "distinct-values((3,'3',2,3.0,true(),xs:double(2),false(),true())),
        distinct-values((xs:byte(1),1.0)) instance of xs:byte,
        distinct-values((xs:untypedAtomic('a'),xs:anyURI('a'),'a')) instance of xs:untypedAtomic,
        count(distinct-values(()))",
        &["3", "3", "2", "true", "false", "true", "true", "0"],
    );
}

#[test]
fn numeric_promotions_and_special_values() {
    check(
        "count(distinct-values((xs:double('NaN'),xs:float('NaN'),0,-0e0))),
        deep-equal(xs:double('NaN'),xs:float('NaN')),
        count(distinct-values((16777216,16777217, xs:float(16777216)))),
        deep-equal(1,'1'),deep-equal((),()),deep-equal((1,2),(2,1)),deep-equal((),1)",
        &["2", "true", "2", "false", "true", "false", "false"],
    );
}

#[test]
fn collations_and_timezones() {
    check("distinct-values(('Résumé','other','resume'),'UCA?lang=fr;strength=primary'),
        deep-equal('Résumé','resume','UCA?lang=fr;strength=primary'),
        count(distinct-values((xs:dateTime('2020-01-01T00:00:00Z'),xs:dateTime('2020-01-01T01:00:00+01:00')))),
        deep-equal(analyze-string('abc','b'),analyze-string('abc','b'))",
        &["Résumé","other","true","1","true"]);
}

#[test]
fn untyped_tree_structure_and_atomization() {
    let doc = Document::from_xml(
        "<r xmlns:p='urn:x' xmlns:q='urn:x'>
        <a x='1' p:y='2'><p:b/>hi<!--a--><?go a?></a>
        <a q:y='2' x='1'><q:b/>hi<!--b--><?go b?></a>
        <a x='1' q:y='2'>hi<q:b/></a>
        <a x='2' q:y='2'><q:b/>hi</a></r>",
    )
    .unwrap();
    let q = Query::xpath(
        "deep-equal(/r/a[1],/r/a[2]),deep-equal(/r/a[1],/r/a[3]),
        deep-equal(/r/a[1],/r/a[4]),deep-equal(/r/a[1]/comment(),/r/a[2]/comment()),
        deep-equal(/r/a[1]/processing-instruction(),/r/a[2]/processing-instruction()),
        deep-equal(/r/a[1],'hi'), distinct-values(/r/a) instance of xs:untypedAtomic",
    )
    .unwrap();
    let values = q.evaluate(&DynamicContext::document(&doc)).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["true", "false", "false", "false", "false", "false", "true"]
    );
}

#[test]
fn arity_and_collation_errors() {
    for source in ["distinct-values()", "deep-equal(1)"] {
        assert_eq!(Query::xpath(source).unwrap_err().code, XPST0017);
    }
    for source in [
        "distinct-values((),'urn:unknown')",
        "deep-equal((),(),'urn:unknown')",
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            FOCH0002
        );
    }
}
