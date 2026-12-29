use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Language, QName, Query, StaticContext},
};

fn check_in(source: &str, ctx: &DynamicContext<'_>, expected: &[&str]) {
    for q in [Query::xpath(source), Query::xquery(source)] {
        let result = q
            .and_then(|q| q.evaluate(ctx))
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            result.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}
fn check(source: &str, expected: &[&str]) {
    check_in(source, &DynamicContext::default(), expected)
}

#[test]
fn exact_lookup_uses_expanded_names_and_converts_arguments() {
    check(
        "function-lookup(xs:QName('math:pow'),2)(2,3),
        math:sqrt#1(81), empty(math:sin(())),
        empty(function-lookup(xs:QName('fn:pow'),2)),
        empty(function-lookup(xs:QName('array:get'),3)),
        function-lookup(xs:QName('fn:translate'),3)('ababa','aab','XYZ'),
        normalize-unicode('é'), encode-for-uri('a b'),
        resolve-uri('../x','https://example.org/a/b'),
        contains-token(('a b','c'),' b ')",
        &[
            "8",
            "9",
            "true",
            "true",
            "true",
            "XZXZX",
            "é",
            "a%20b",
            "https://example.org/x",
            "true",
        ],
    );
    let mut sc = StaticContext::default();
    sc.namespace("math", "urn:shadow");
    let v = sc
        .compile(Language::XPath, "function-lookup(xs:QName('math:pi'),0)")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap();
    assert!(v.is_empty());
}

#[test]
fn temporal_and_picture_functions() {
    check(
        "current-dateTime() eq current-dateTime#0(),
        months-from-duration(xs:duration('-P15M')),
        adjust-date-to-timezone(xs:date('2024-03-01+10:00'),xs:dayTimeDuration('-PT5H')),
        format-date(xs:date('2024-02-29'),'[Y0001]-[M01]-[D01]'),
        format-number(1234.5,'#,##0.00'), format-integer(27,'A'),
        year-from-dateTime(parse-ietf-date('Sun, 06 Nov 1994 08:49:37 GMT'))",
        &[
            "true",
            "-3",
            "2024-02-29-05:00",
            "2024-02-29",
            "1,234.50",
            "AA",
            "1994",
        ],
    );
}

#[test]
fn arrays_preserve_members_and_callback_contracts() {
    check(
        "let $a := [(1,2),(),3] return (
        array:size($a), count($a(2)), array:for-each($a,count#1)(1),
        array:fold-right([1,2,3],0,function($x,$acc){$x - $acc}),
        array:flatten(array:sort([3,1,2])), apply(concat#2,['a','b']),
        sum([[1,2],3]), deep-equal(array {1 to 3},[1,2,3]),
        array:for-each-pair([1,2],[4],function($a,$b){$a+$b})(1),
        array:filter([1,2],function($x){$x gt 1})(1))",
        &[
            "3", "0", "2", "2", "1", "2", "3", "ab", "6", "true", "5", "2",
        ],
    );
}

#[test]
fn maps_are_callable_and_preserve_empty_bindings() {
    check(
        "let $m := map:merge((map{'x':1,'y':()},map:entry('x',2)), map{'duplicates':'combine'})
        return (map:size($m),map:contains($m,'y'),$m('x'),map:get(map:put($m,'x',4),'x'),
        array:size(map:find([$m,$m],'y')),map:size(map:remove($m,('x','y'))),
        map:entry(3,5) instance of function(xs:anyAtomicType) as xs:integer?,
        map:entry(3,5) instance of map(xs:integer,xs:integer),
        deep-equal(map{'a':1,'b':2},map{'b':2,'a':1}))",
        &["2", "true", "1", "2", "4", "2", "0", "true", "true", "true"],
    );
}

#[test]
fn transient_documents_and_serialization() {
    check(
        "let $d := parse-xml-fragment('text<a>1</a><b>2</b>') return (
        count($d/*),local-name($d/*[2]),serialize($d/*[1]),string($d),
        namespace-uri(json-to-xml('{}')/*),parse-json('[true,null]')(1),
        serialize([1,(),false()],map{'method':'json'}))",
        &[
            "2",
            "b",
            "<a>1</a>",
            "text12",
            "http://www.w3.org/2005/xpath-functions",
            "true",
            "[1,null,false]",
        ],
    );
    assert!(Document::from_xml("<a/><b/>").is_err());
}

#[test]
fn resource_access_is_explicit_and_captured() {
    let d = Document::from_xml("<r>ok</r>").unwrap();
    let mut ctx = DynamicContext::default();
    ctx.bind_document("urn:d", &d);
    ctx.bind_collection("", vec!["urn:d".into()]);
    ctx.bind_text("urn:t", "x\r\ny\rz\n");
    ctx.bind_text("urn:j", r#"{"x":true}"#);
    check_in(
        "doc-available('file:///unbound'), doc#1('urn:d') is collection()[1],
           document-uri(doc('urn:d')), uri-collection(), unparsed-text-lines#1('urn:t'),
           json-doc('urn:j')('x'), unparsed-text-available('urn:other')",
        &ctx,
        &[
            "false", "true", "urn:d", "urn:d", "x", "y", "z", "true", "false",
        ],
    );
}

#[test]
fn bound_modules_and_stylesheets_are_invocable() {
    let mut ctx = DynamicContext::default();
    let Item::Function(f) = Query::xpath("upper-case#1")
        .unwrap()
        .evaluate(&ctx)
        .unwrap()
        .remove(0)
    else {
        panic!()
    };
    ctx.bind_module(
        "urn:m",
        vec![(
            QName {
                uri: "urn:m".into(),
                local: "upper".into(),
            },
            f,
        )],
        vec![],
    )
    .unwrap();
    ctx.bind_stylesheet("urn:sheet", |source| {
        assert_eq!(source.string_value(), "in");
        Document::from_xml("<out>done</out>").map_err(|_| FOXT0003)
    });
    check_in("function-lookup(xs:QName('fn:load-xquery-module'),2)('urn:m',map{})('functions')(QName('urn:m','upper'))(1)('ok'),
 string(transform#1(map{'stylesheet-location':'urn:sheet','source-node':parse-xml('<r>in</r>')})('output'))",&ctx,&["OK","done"]);
}

#[test]
fn sort_keys_and_repeatable_random_state() {
    check(
        "sort(('xx','a','bb'),(),string-length#1),
 collation-key('a') eq collation-key('a'),
 random-number-generator(7)('next')()('number') eq random-number-generator(7)('next')()('number'),
 sort(random-number-generator(7)('permute')(1 to 3))",
        &["a", "xx", "bb", "true", "true", "1", "2", "3"],
    );
}

#[test]
fn invalid_calls_report_errors() {
    for (expr, code) in [
        ("array:get([],1)", FOAY0001),
        ("array:subarray([1],1,-1)", FOAY0002),
        ("apply(count#1,[])", FOAP0001),
        ("map{1:2,1:3}", XQDY0137),
        (
            "map:merge((map{1:2},map{1:3}),map{'duplicates':'reject'})",
            FOJS0003,
        ),
        ("parse-json('{')", FOJS0001),
        ("parse-xml('<a/><b/>')", FODC0006),
        ("parse-xml-fragment('<!DOCTYPE a><a/>')", FODC0006),
        ("doc('file:///missing')", FODC0002),
        ("load-xquery-module('missing')", FOQM0002),
        ("math:pow(1)", XPST0017),
        ("array:filter([],count#2)", XPST0017),
        ("array:filter([],concat#2)", XPTY0004),
    ] {
        let err = Query::xpath(expr)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{expr}: {err}")
    }
    let e = Query::xpath("error(QName('urn:custom','oops'),'details')")
        .unwrap()
        .evaluate(&DynamicContext::default())
        .unwrap_err();
    assert_eq!(e.error_name.unwrap().local, "oops");
    assert_eq!(e.message, "details");
}

#[test]
fn lookup_invocations_with_compound_catalog_assertions() {
    check("abs(function-lookup(xs:QName('math:exp'),1)(1e0) - 2.71828182845) lt 1e-10,
 contains(function-lookup(xs:QName('fn:serialize'),1)((1,true())),'1 true'),
 contains(function-lookup(xs:QName('fn:serialize'),2)((1,false()),()),'1 false'),
 function-lookup(xs:QName('fn:parse-ietf-date'),1)('Wed, 20 Aug 2014 19:36:01 GMT') eq xs:dateTime('2014-08-20T19:36:01Z'),
 deep-equal(function-lookup(xs:QName('fn:json-to-xml'),1)('{}'),parse-xml('<map xmlns=\"http://www.w3.org/2005/xpath-functions\"/>')),
 deep-equal(function-lookup(xs:QName('map:find'),2)((),17),[]),
 (let $m := function-lookup(xs:QName('map:entry'),2)(3,5) return
 ($m instance of map(xs:integer,xs:integer) and $m instance of function(xs:anyAtomicType) as xs:integer? and $m(3) eq 5 and map:size($m) eq 1 and map:size(map:remove($m,3)) eq 0 and map:size(map:remove($m,1)) eq 1))",&["true";7]);
}

#[test]
fn lookup_captures_base_uri_and_host_settings() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/q/").unwrap();
    let mut ctx = DynamicContext::default();
    ctx.bind_environment_variable("EXAMPLE", "test");
    ctx.bind_text("https://example.org/q/a", "value");
    ctx.set_trace_handler(|label, items| {
        assert_eq!(label, "label");
        assert_eq!(items[0].string_value(), "value")
    });
    let values=sc.compile(Language::XPath,"static-base-uri#0(),resolve-uri#1('a'),trace#2(unparsed-text('a'),'label'),environment-variable#1('EXAMPLE'),available-environment-variables()").unwrap().evaluate(&ctx).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        [
            "https://example.org/q/",
            "https://example.org/q/a",
            "value",
            "test",
            "EXAMPLE"
        ]
    );
}

#[test]
fn path_calls_capture_each_node_focus() {
    let d = Document::from_xml("<root><a/><b/></root>").unwrap();
    check_in(
        "/root/*/function-lookup(xs:QName('fn:local-name'),0)(), /root/*/position(),count(/root/*/root())",
        &DynamicContext::document(&d),
        &["a", "b", "1", "2", "1"],
    );
}

#[test]
fn variable_step_retains_the_lookup_focus() {
    let d = Document::from_xml("<root xml:base='urn:a'><extra xml:base='urn:b'/></root>").unwrap();
    check_in(
        "let $f := /root/function-lookup(xs:QName('fn:base-uri'),0) return /root/extra/$f()",
        &DynamicContext::document(&d),
        &["urn:a"],
    );
}

#[test]
fn lookup_chains_preserve_sequences_and_focus() {
    check(
        "let $people := [map{'name':'Ada','age':35},map{'name':'Jo','age':17}]
           return ($people?1?name, $people?*[?age ge 18]?name,
                   $people?* ! upper-case(?name), $people?* ! ?('name'),
                   $people?* ! $people?(position())?name)",
        &["Ada", "Ada", "ADA", "JO", "Ada", "Jo", "Ada", "Jo"],
    );
    check(
        "([1,2],[3,4])?(2,1,2), [(1,2),(),[3,4]]?*[. instance of array(*)]?2,
           map{'é': 7}?é, map{1:'number','1':'string'}?1,
           map{'f':concat(?, '!')}?f('ok'), (map{'x':9} ! ?*)",
        &["2", "1", "2", "4", "3", "4", "4", "7", "number", "ok!", "9"],
    );
    check(
        "empty(()?*), empty(map{}?absent),empty([1]?()),empty(map{'k':()}?k),
           [10,20]?([2,1]), [10]?(parse-xml('<k>1</k>')/*),
           map{QName('urn:k','id'):5}?(QName('urn:k','id'))",
        &["true", "true", "true", "true", "20", "10", "10", "5"],
    );
}

#[test]
fn lookup_reports_syntax_focus_type_and_bounds_errors() {
    for (expr, code) in [
        ("?key", XPDY0002),
        ("1?*", XPTY0004),
        ("true#0?key", XPTY0004),
        ("[1]?name", XPTY0004),
        ("[1]?(1.0)", XPTY0004),
        ("[]?1", FOAY0001),
        ("[1]?0", FOAY0001),
        ("[1]?(-1)", FOAY0001),
        ("map{}?(map{})", FOTY0013),
        ("[1]?1.0", XPST0003),
        ("[1]?-1", XPST0003),
        ("map{}?xs:key", XPST0003),
        ("map{}?", XPST0003),
        ("{}??a", XPST0003),
        ("map{}??a", XPST0003),
        ("map{}?'key'", XPST0003),
    ] {
        for query in [Query::xpath(expr), Query::xquery(expr)] {
            let err = query
                .and_then(|q| q.evaluate(&DynamicContext::default()))
                .unwrap_err();
            assert_eq!(err.code, code, "{expr}: {err}");
        }
    }
}

#[test]
fn lookup_results_feed_arrow_calls() {
    check(
        "let $f := upper-case#1 return (
        parse-json('[\"abc\"]')?1 => starts-with('a'),
        map{'s':'abc'}?s => $f() => substring(2),
        'abc' => (map{'f':upper-case#1}?f)(),
        random-number-generator(1)?next instance of function() as map(xs:string,item()))",
        &["true", "BC", "ABC", "true"],
    );
}

#[test]
fn lookup_distinguishes_timezone_presence_and_precise_numeric_keys() {
    check("let $d := xs:date('2024-01-01Z') return (
        map{$d:'z',adjust-date-to-timezone($d,()):'local'}?($d),
        empty(map{1.00000000001e0:'double'}?(1.0000000000100000000001)),
        map:keys(map:merge((map{1:'a'},map{1e0:'b'}),map{'duplicates':'use-last'})) instance of xs:double)",
        &["z","true","true"]);
    assert!(Query::xpath(&format!("{}1{}", "[1]?(".repeat(500), ")".repeat(500))).is_err());
}

#[test]
fn typed_collections_as_function_parameters() {
    check("let $size := function($m as function(xs:anyAtomicType) as item()*) as xs:integer {map:size($m)}
           return (
             $size instance of function(map(xs:integer,xs:string)) as xs:integer,
             function($m as function(xs:string) as xs:string?){0}
                instance of function(map(xs:integer,xs:string)) as item()*,
             function($m as function(xs:integer) as xs:string){0}
                instance of function(map(xs:integer,xs:string)) as item()*,
             function($m as function(xs:integer) as xs:string){0}
                instance of function(array(xs:string)) as item()*,
             function($m as function(xs:string) as xs:string){0}
                instance of function(array(xs:string)) as item()*,
             function($m as function(xs:integer) as xs:integer?){0}
                instance of function(map(xs:integer,xs:string)) as item()*
           )", &["true","true","false","true","false","false"]);
}

#[test]
fn json_duplicate_policies_preserve_member_values_and_order() {
    let mut ctx = DynamicContext::default();
    ctx.bind_text("urn:duplicates", r#"{"a":1,"a":2}"#);
    check_in(
        r#"let $json := '{"outer":[{"a":null,"\u0061":2},{"a":3,"a":4}]}'
        return (empty(parse-json($json)?outer?1?a),
                map:contains(parse-json($json)?outer?1,'a'),
                parse-json($json,map{'duplicates':'use-last'})?outer?*?a,
                json-doc('urn:duplicates')?a,
                json-doc('urn:duplicates',map{'duplicates':'use-last'})?a,
                json-to-xml('{"b":1,"a":2,"b":3}')/*/*/string(),
                json-to-xml('{"b":1,"a":2,"b":3}',map{'duplicates':'use-first'})/*/*/string())"#,
        &ctx,
        &["true", "true", "2", "4", "1", "2", "1", "2", "3", "1", "2"],
    );
    for (source, code) in [
        (
            r#"parse-json('[{"x":1,"\u0078":2}]',map{'duplicates':'reject'})"#,
            FOJS0003,
        ),
        (
            r#"parse-json('{"\n":1,"\u000A":2}',map{'escape':true(),'duplicates':'reject'})"#,
            FOJS0003,
        ),
        (
            r#"json-to-xml('{"x":1,"x":2}',map{'duplicates':'reject'})"#,
            FOJS0003,
        ),
        (
            "json-doc('urn:duplicates',map{'duplicates':'reject'})",
            FOJS0003,
        ),
        ("parse-json('{}',map{'duplicates':'retain'})", FOJS0005),
        ("parse-json('{}',map{'duplicates':false()})", XPTY0004),
        ("json-to-xml('{}',map{'duplicates':'use-last'})", FOJS0005),
        (
            "json-to-xml('{}',map{'duplicates':'retain','validate':true()})",
            FOJS0005,
        ),
        (
            r#"parse-json('{"a":1,"a":}',map{'duplicates':'use-first'})"#,
            FOJS0001,
        ),
    ] {
        let err = Query::xpath(source)
            .and_then(|q| q.evaluate(&ctx))
            .unwrap_err();
        assert_eq!(err.code, code, "{source}: {err}");
    }
}

#[test]
fn map_comprehensions_bind_each_item_without_changing_focus() {
    check(
        "let $m := map:merge(for $i in 1 to 3, $j in 1 to $i return map:entry($i, $j),
           map{'duplicates':'combine'}) return ($m?1, $m?2, $m?3)",
        &["1", "1", "2", "1", "2", "3"],
    );
    check("let $m := map{'a':1} return map{$m?a:true()}?1", &["true"]);
    check(
        "let $i := 9 return ((1,2) ! (for $i in (4,5) return $i + .),$i)",
        &["5", "6", "6", "7", "9"],
    );
    check(
        "map:merge((map{1:'a'},map{2:'b'},map{1e0:'c'},map{1:'d'}),map{'duplicates':'combine'})?1",
        &["a", "c", "d"],
    );
    check(
        "if (false()) then [1]?(18446744073709551617) else 42",
        &["42"],
    );
    for (expr, code) in [
        ("map{1:2,}", XPST0003),
        ("map{1,2:3}", XPST0003),
        ("map{} instance of map(xs:integer)", XPST0003),
        ("array:get([1],18446744073709551617)", FOAY0001),
    ] {
        let err = Query::xpath(expr)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!(err.code, code, "{expr}: {err}");
    }
}

#[test]
fn sorting_handles_mixed_precision_stably_and_propagates_errors() {
    check(
        "let $v := (xs:float(1), 1.0000000000100000000001, 1.0000000000100000000002,
           1.00000000001e0,xs:float(1.00000000001),1.00000000001000000000011,
           1.00000000001000000000012,1.00000000001,1.0000000000100000000001e0)
           return count(sort(($v,reverse($v),$v)))",
        &["27"],
    );
    check(
        "array:sort(['bbb','z','aa','y','bb'],(),string-length#1)?*",
        &["z", "y", "aa", "bb", "bbb"],
    );
    for expr in ["sort((1,'x'))", "array:sort([1,'x'])"] {
        assert_eq!(
            Query::xpath(expr)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            XPTY0004
        );
    }
}

#[test]
fn serialization_methods_and_parameter_forms() {
    check(
        r#"serialize((1,2),parse-xml('<serialization-parameters xmlns="http://www.w3.org/2010/xslt-xquery-serialization"><item-separator value="|"/></serialization-parameters>')/*),
 serialize(map{'x':[true(),(),2]},map{'method':'adaptive'}),
 serialize(parse-xml('<p><br/><b/></p>'),map{'method':'html'}),
 serialize(parse-xml('<p><br/><b/></p>'),map{'method':'xhtml'}),
 serialize(parse-xml('<a x="X"><![CDATA[X<Y]]></a>'),map{'use-character-maps':map{'X':'Z'}}),
 serialize(parse-xml('<a><![CDATA[X<Y]]></a>'),map{'cdata-section-elements':QName('','a')}),
 serialize(map{1:'a','1':'b'},map{'method':'json','allow-duplicate-names':true()})"#,
        &[
            "1|2",
            r#"map{"x":[true(),(),2]}"#,
            "<p><br><b></b></p>",
            "<p><br /><b></b></p>",
            r#"<a x="Z">Z&lt;Y</a>"#,
            "<a><![CDATA[X<Y]]></a>",
            r#"{"1":"a","1":"b"}"#,
        ],
    );
    for (source, code) in [
        ("serialize((),map{'indent':'true'})", XPTY0004),
        ("serialize(1,map{'method':'bogus'})", SEPM0016),
        (
            "serialize(1,parse-xml('<serialization-parameters xmlns=\"http://www.w3.org/2010/xslt-xquery-serialization\"><indent value=\"yes\"/><indent value=\"no\"/></serialization-parameters>')/*)",
            SEPM0019,
        ),
        ("format-number(20,'0.0.0')", FODF1310),
        ("format-time(xs:time('01:23:45'),'[Y]')", FOFD1350),
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
}

#[test]
fn decimal_and_calendar_pictures() {
    check("format-number(1.10203040506070809,'0.00000000000000000%'),
 format-number(12345.678,'9.9999e999'),format-number(-2.5,'0;(0)'),
 format-integer(1234,'#,٠٠٠'),format-integer(11,'Ww','en'),
 format-date(xs:date('654321-01-01'),'[Y#0000]'),
 format-dateTime(xs:dateTime('2024-02-29T13:02:03.456+05:30'),'[F] [d] [h]:[m]:[s].[f01] [PN] [Z]')",
 &["110.20304050607080900%","1.2346e004","(2)","١,٢٣٤","Eleven","54321","Thursday 60 1:02:03.45 PM +05:30"]);
}

#[test]
fn locale_keys_follow_strength_and_numeric_order() {
    check(
        "let $c := 'http://www.w3.org/2013/collation/UCA?lang=en;strength=primary;numeric=yes'
 return (collation-key('Résumé',$c) eq collation-key('resume',$c),
 collation-key('file2',$c) lt collation-key('file10',$c),
 collation-key('a',$c) ne collation-key('b',$c))",
        &["true", "true", "true"],
    );
}

#[test]
fn relative_xml_bases_and_unused_namespace_bindings() {
    let d = Document::from_xml(
        "<r xmlns:q='urn:one' xml:base='../a/'><e xml:base='b/'><x xmlns:q='urn:two'/></e></r>",
    )
    .unwrap();
    let mut ctx = DynamicContext::document(&d);
    ctx.bind_document("https://example.org/docs/root.xml", &d);
    check_in(
        "base-uri(/r/e/x), namespace-uri-for-prefix('q',/r/e),namespace-uri-from-QName(resolve-QName('q:n',/r/e/x)),namespace-uri-for-prefix('q',parse-xml(serialize(/r/e))/*), count(/r/e/@*)",
        &ctx,
        &[
            "https://example.org/a/b/",
            "urn:one",
            "urn:two",
            "urn:one",
            "1",
        ],
    );
}

#[test]
fn text_resolver_receives_absolute_uris_and_explicit_bindings_win() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/doc/query").unwrap();
    let mut ctx = DynamicContext::default();
    ctx.bind_text("https://example.org/doc/bound", "explicit");
    ctx.set_text_resolver(|uri| match uri {
        "https://example.org/other" => Ok("resolved".into()),
        "https://example.org/bad" => Err(FOUT1190),
        _ => panic!("unexpected URI {uri}"),
    });
    let q = sc
        .compile(
            Language::XPath,
            "unparsed-text('bound'),unparsed-text('../other'),unparsed-text-available('../bad')",
        )
        .unwrap();
    let values = q.evaluate(&ctx).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["explicit", "resolved", "false"]
    );
    let tree = sc
        .compile(Language::XPath, "parse-xml('<root/>')")
        .unwrap()
        .evaluate(&ctx)
        .unwrap();
    ctx.bind(
        QName {
            uri: String::new(),
            local: "doc".into(),
        },
        tree,
    );
    check_in("base-uri($doc/*)", &ctx, &["https://example.org/doc/query"]);
}

#[test]
fn iso_week_uses_thursday_to_assign_the_month() {
    check(
        "format-date(xs:date('2006-01-30'),'[w]', (), 'ISO', ()), format-date(xs:date('1987-12-13'),'[ZZ]'),format-date(xs:date('2012-05-18+05:30'), '[Z٠٠:٠٠]'),format-date(xs:date('2024-03-09'),'[MNn]','de',(),())",
        &["1", "J", "+٠٥:٣٠", "März"],
    );
}

#[test]
fn relative_collation_uris_use_the_compiled_base() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("http://www.w3.org/2005/xpath-functions/")
        .unwrap();
    sc.set_default_collation("collation/codepoint").unwrap();
    let q=sc.compile(Language::XPath,"substring-after('banana','a','collation/codepoint'),compare('a','A','collation/html-ascii-case-insensitive')").unwrap();
    let values = q.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["nana", "0"]
    );
}

#[test]
fn html_uri_escaping_can_be_disabled() {
    check(
        r#"let $a:=parse-xml('<a href="café"/>') return (serialize($a,map{'method':'html'}),serialize($a,map{'method':'html','escape-uri-attributes':false()}))"#,
        &[r#"<a href="caf%C3%A9"></a>"#, r#"<a href="café"></a>"#],
    );
}

#[test]
fn json_surrogate_pairs_lone_units_and_escaped_backslashes() {
    check(
        r#"parse-json('["\uD834\uDD1E","\uDEAD","\ud800x","\ud800\ud800\udc00","\\uDEAD"]')?*,
 map:keys(parse-json('{"\uDEAD":1}')),
 parse-json('["\uDEAD","\\uDEAD","\u005c","\uD834\uDD1E"]',map{'escape':true()})?*,
 let $s := json-to-xml('{"\ud800":"\uDEAD"}',map{'escape':true()})/*/* return ($s/@key,$s/@escaped-key,$s/@escaped,string($s))"#,
        &[
            "𝄞", "�", "�x", "�𐀀", r"\uDEAD", "�", r"\uDEAD", r"\\uDEAD", r"\\", "𝄞", r"\ud800",
            "true", "true", r"\uDEAD",
        ],
    );
    for (q, code) in [
        (r#"parse-json('"\uD80"')"#, FOJS0001),
        (
            r#"parse-json('{"\uDEAD":0,"�":1}',map{'duplicates':'reject'})"#,
            FOJS0003,
        ),
    ] {
        assert_eq!(
            Query::xpath(q)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code
        );
    }
}

#[test]
fn xml_unicode_declarations_and_internal_entities() {
    check(
        r#"string(parse-xml('<?xml version="1.0" encoding="ISO-8859-1"?><r>café 𝄞</r>')),
 string(parse-xml-fragment('<?xml encoding="UTF-16"?>abc')),
 count(parse-xml('<!DOCTYPE r SYSTEM "urn:unused"><r/>')/*)"#,
        &["café 𝄞", "abc", "1"],
    );
    let source = r#"<!DOCTYPE r [<!ELEMENT r ANY><!ENTITY word "ok"><!ENTITY part "<b>child</b>">]><r a="&word;">&word;&part;<![CDATA[&word;]]></r>"#;
    let q = Query::xpath(&format!(
        "let $r := parse-xml('{source}')/* return ($r/@a,string($r),name($r/*))"
    ))
    .unwrap();
    let result = q.evaluate(&DynamicContext::default()).unwrap();
    assert_eq!(
        result.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["ok", "okchild&word;", "b"]
    );
    assert!(Document::from_xml(source).is_err());
}

#[test]
fn external_entities_require_a_separate_resolver_and_are_bounded() {
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/docs/test").unwrap();
    let mut ctx = DynamicContext::default();
    ctx.set_text_resolver(|_| panic!("text resolver must not grant entity access"));
    let q = sc
        .compile(
            Language::XPath,
            r#"parse-xml('<!DOCTYPE r [<!ENTITY f SYSTEM "part.xml">]><r>&f;</r>')/r/b"#,
        )
        .unwrap();
    assert_eq!(q.evaluate(&ctx).unwrap_err().code, FODC0006);
    ctx.set_xml_entity_resolver(|uri| {
        assert_eq!(uri, "https://example.org/docs/part.xml");
        Ok("<b>resolved</b>".into())
    });
    assert_eq!(q.evaluate(&ctx).unwrap()[0].string_value(), "resolved");
    ctx.set_xml_entity_resolver(|_| Ok("x".repeat(1_048_577)));
    assert_eq!(q.evaluate(&ctx).unwrap_err().code, FODC0006);
    for source in [
        r#"<!DOCTYPE r [<!ENTITY f "&f;">]><r>&f;</r>"#,
        r#"<!DOCTYPE r [<!ENTITY % f "x">]><r/>"#,
        r#"<?xml version="1.0" encoding="3bad"?><r/>"#,
        r#"<!DOCTYPE r [<!ENTITY f "<b>">]><r>&f;</b></r>"#,
    ] {
        let q = Query::xpath(&format!("parse-xml('{source}')")).unwrap();
        assert_eq!(q.evaluate(&ctx).unwrap_err().code, FODC0006, "{source}");
    }
}

#[test]
fn json_xml_number_tokens_survive_duplicate_selection() {
    check(
        r#"json-to-xml('{"1":"2","x":23E0,"x":-0,"y":0.23e+02}',map{'duplicates':'use-first'})/*/*/string(),
 json-to-xml('[-0,23E0,0.2300]')/*/*/string()"#,
        &["2", "23E0", "0.23e+02", "-0", "23E0", "0.2300"],
    );
}

#[test]
fn entity_reference_limit_counts_only_real_references() {
    for count in [4096, 4097] {
        let xml = format!(
            r#"<!DOCTYPE r [<!ENTITY e "x">]><r><!--&e;--><![CDATA[&e;]]>{}</r>"#,
            "&e;".repeat(count)
        );
        let q = Query::xpath(&format!("parse-xml('{xml}')")).unwrap();
        let r = q.evaluate(&DynamicContext::default());
        if count == 4096 {
            assert_eq!(
                r.unwrap()[0].string_value(),
                format!("&e;{}", "x".repeat(count))
            )
        } else {
            assert_eq!(r.unwrap_err().code, FODC0006)
        }
    }
}

#[test]
fn large_integer_keys_and_output_preserve_digits() {
    check(
        "let $n := 100000000000000000001 return (
        map{$n:'ok'}?100000000000000000001, empty(map:get(map{},$n)),
        map:contains(map{$n : true()},1e20), map:contains(map{$n - 1 : true()},1e20),
        count(distinct-values(($n,$n + 1,$n))), deep-equal($n,$n + 1),
        format-integer($n,'#,##0'), serialize([$n],map{'method':'json'}),
        serialize($n,map{'method':'adaptive'}), empty((1,2)[$n]))",
        &[
            "ok",
            "true",
            "false",
            "true",
            "2",
            "false",
            "100,000,000,000,000,000,001",
            "[100000000000000000001]",
            "100000000000000000001",
            "true",
        ],
    );
}

#[test]
fn ranges_span_integer_boundaries() {
    check(
        "9223372036854775807 to 9223372036854775809,
           -9223372036854775809 to -9223372036854775808,
           1 = (0 to 10000000000000000000000000000000000000000),
           (0 to 10000000000000000000000000000000000000000) > 1,
           (2 to 1) != 0, 1 != (1 to 1), 1 != (1 to 2)",
        &[
            "9223372036854775807",
            "9223372036854775808",
            "9223372036854775809",
            "-9223372036854775809",
            "-9223372036854775808",
            "true",
            "true",
            "false",
            "false",
            "true",
        ],
    );
}

#[test]
fn integer_operations_beyond_double_range() {
    let digits = "9".repeat(400);
    check(&format!("let $n := {digits} return (
        map:merge((map{{$n : 1}},map{{$n + 1 : 2}},map{{$n : 3}}),map{{'duplicates':'combine'}})($n),
        count(distinct-values(($n,$n + 1,$n))), $n * $n idiv $n,
        ($n * $n) div ($n * $n), $n + 1 - $n, xs:integer(string($n)) eq $n)"),
        &["1","3","2",&digits,"1","1","true"]);
}

#[test]
fn string_map_updates_share_values_and_preserve_key_semantics() {
    check(
        "let $m := map:merge((for $i in 1 to 64 return map:entry(string($i),$i),
                   map:entry(xs:untypedAtomic('1'),100),map:entry(1,999)),
                   map{'duplicates':'combine'}),
             $n := map:put(map:remove($m,'2'),xs:anyURI('1'),()),
             $p := map:put($n,'2',('x','y'))
         return ($m('1'),$m(1),$m('2'),map:size($n),map:contains($n,'1'),
             empty($n('1')),map:contains($n,'2'),$p('2'),$p(1),count(map:keys($p)),
             $p instance of map(*),deep-equal($p,map:merge($p)))",
        &[
            "1", "100", "999", "2", "64", "true", "true", "false", "x", "y", "999", "65", "true",
            "true",
        ],
    );
    check(
        "let $m := map:merge(for $i in 1 to 64 return map:entry(string($i),$i)),
             $n := fold-left(1 to 80,$m,function($a,$i){map:put($a,string($i),-$i)})
         return (map:size($n),$n('1'),$n('80'),$m('1'),count($n?*),
                 map:size(map:remove($n,('1','1','80'))))",
        &["80", "-1", "-80", "1", "80", "78"],
    );
}

#[test]
fn json_binary64_boundaries_and_round_trips() {
    use yax_db::query::Atomic;
    for token in [
        "-0",
        "9007199254740993",
        "1.0000000000000002",
        "1.7976931348623157e308",
        "2.2250738585072014e-308",
        "5e-324",
        "-1e-999",
    ] {
        let expected = token.parse::<f64>().unwrap();
        let source = format!(
            "let $n := parse-json('{token}') return ($n, parse-json(serialize($n,map{{'method':'json'}})))"
        );
        for q in [Query::xpath(&source), Query::xquery(&source)] {
            let values = q.unwrap().evaluate(&DynamicContext::default()).unwrap();
            assert_eq!(values.len(), 2);
            for value in values {
                let Item::Atomic(Atomic::Double(n)) = value else {
                    panic!("{token}")
                };
                assert_eq!(n.to_bits(), expected.to_bits(), "{token}");
            }
        }
    }
}

#[test]
fn json_invalid_syntax_and_serialization_errors() {
    for invalid in [
        "+1",
        "01",
        "1.",
        "1e+",
        "NaN",
        "Infinity",
        "[1,]",
        "[] false",
        r#""\u12xz""#,
        r#""\q""#,
        "\"a\nb\"",
    ] {
        for name in ["parse-json", "json-to-xml"] {
            let source = format!("{name}('{invalid}')");
            assert_eq!(
                Query::xpath(&source)
                    .unwrap()
                    .evaluate(&DynamicContext::default())
                    .unwrap_err()
                    .code,
                FOJS0001,
                "{source}"
            );
        }
    }
    for (value, code) in [
        ("xs:double('INF')", SERE0020),
        ("xs:double('NaN')", SERE0020),
        ("map{1:0,'1':1}", SERE0022),
        ("[(1,2)]", SERE0023),
    ] {
        let source = format!("serialize({value},map{{'method':'json'}})");
        assert_eq!(
            Query::xpath(&source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
}

#[test]
fn json_normalizes_keys_and_strings_before_ascii_escaping() {
    check(
        r#"serialize(map{'é':['é𝄞',()]},map{'method':'json','normalization-form':'NFC','encoding':'US-ASCII'})"#,
        &[r#"{"\u00E9":["\u00E9\uD834\uDD1E",null]}"#],
    );
}

#[test]
fn geographic_pictures_use_the_instant_and_preserve_fractional_seconds() {
    check(
        r#"for $t in ('2024-03-10T06:59:59.875Z','2024-03-10T07:00:00Z',
                      '2024-11-03T05:30:00Z','2024-11-03T06:30:00Z')
           return format-dateTime(xs:dateTime($t),'[H01]:[m]:[s].[f001] [ZN] [Z]', 'en', (), 'America/New_York')"#,
        &[
            "01:59:59.875 EST -05:00",
            "03:00:00.000 EDT -04:00",
            "01:30:00.000 EDT -04:00",
            "01:30:00.000 EST -05:00",
        ],
    );
    check(
        r#"format-dateTime(xs:dateTime('2024-01-01T00:30:00+05:30'),'[Y]-[M01]-[D01] [H01]:[m] [ZN]',(),(),'Europe/Paris'),
           format-time(xs:time('12:00:00+13:00'),'[H01]:[m] [ZN]',(),(),'America/New_York'),
           format-dateTime(xs:dateTime('2024-01-01T00:30:00'),'[H01]:[m][Z]',(),(),'America/New_York'),
           format-time(xs:time('12:00:00+05:45'),'[H01]:[m] [Z]',(),(),'Invalid/Zone')"#,
        &["2023-12-31 20:00 CET", "18:00 EST", "00:30", "12:00 +05:45"],
    );
}

#[test]
fn territory_labels_preserve_the_supplied_local_time() {
    check(
        r#"for $z in ('-10:00','-05:00','Z','+05:30','+13:00')
           return format-dateTime(xs:dateTime('2018-07-01T12:00:00' || $z),'[H01]:[m] [ZN]',(),(),'us')"#,
        &[
            "12:00 HST",
            "12:00 CDT",
            "12:00 UTC",
            "12:00 IST",
            "12:00 +13:00",
        ],
    );
}

#[test]
fn calendar_names_resolve_in_the_static_context() {
    let mut sc = StaticContext::default();
    sc.namespace("cal", "urn:custom");
    for lang in [Language::XPath, Language::XQuery] {
        for (calendar, expected) in [
            ("cal:CB", "[Calendar: AD]03"),
            ("Q{urn:custom}CB", "[Calendar: AD]03"),
            ("Q{}ISO", "03"),
        ] {
            let query = sc
                .compile(
                    lang,
                    &format!("format-date#5(xs:date('2006-03-01'),'[M01]',(),'{calendar}',())"),
                )
                .unwrap();
            assert_eq!(
                query.evaluate(&DynamicContext::default()).unwrap()[0].string_value(),
                expected
            );
        }
        for bad in ["unknown:CB", "cal:bad:name", "Q{}CB", "Q{urn:x}"] {
            let query = sc
                .compile(
                    lang,
                    &format!("format-date(xs:date('2006-03-01'),'[M01]',(),'{bad}',())"),
                )
                .unwrap();
            assert_eq!(
                query.evaluate(&DynamicContext::default()).unwrap_err().code,
                FOFD1340
            );
        }
    }
}

#[test]
fn xml_to_json_stored_nodes_subtrees_and_function_items() {
    let doc = Document::from_xml(
        r#"<?before ok?>
        <j:map xmlns:j="http://www.w3.org/2005/xpath-functions" xml:lang="en">
          <j:array key="z"><j:number> +00<!--split-->5 </j:number>
            <j:boolean>1</j:boolean><j:null/><j:map/></j:array>
          <j:string key="a"> a<?ignore x?>b/ </j:string>
        </j:map>"#,
    )
    .unwrap();
    check_in(
        r#"xml-to-json(.), xml-to-json#1(/*/fn:array),
           function-lookup(xs:QName('fn:xml-to-json'),2)(/*,map{'indent':true()}),
           xml-to-json(()), xml-to-json((),map{})"#,
        &DynamicContext::document(&doc),
        &[
            r#"{"z":[5,true,null,{}],"a":" ab\/ "}"#,
            "[5,true,null,{}]",
            "{\n  \"z\": [\n    5,\n    true,\n    null,\n    {}\n  ],\n  \"a\": \" ab\\/ \"\n}",
        ],
    );
}

#[test]
fn xml_to_json_round_trips_escapes_and_numbers() {
    check(
        r#"let $s := '{"\u0000":["\\n","\uDEAD","\t",true,null,{},[]]}'
           return xml-to-json(json-to-xml($s,map{'escape':true()})),
           xml-to-json(json-to-xml('[-0e0,1e6,-0.000001,23.0]')),
           xml-to-json(parse-xml('<fn:string xmlns:fn="http://www.w3.org/2005/xpath-functions" escaped="1">\u00aB\/"\uD834\uDD1E</fn:string>'))"#,
        &[
            r#"{"\u0000":["\\n","\uDEAD","\t",true,null,{},[]]}"#,
            "[-0,1.0E6,-0.000001,23]",
            r#""\u00aB\/\"\uD834\uDD1E""#,
        ],
    );
}

#[test]
fn xml_to_json_checks_structure_options_and_decoded_keys() {
    for (source, code) in [
        ("xml-to-json(<map/>)", FOJS0006),
        ("xml-to-json(document {<fn:null/>,<fn:null/>})", FOJS0006),
        ("xml-to-json(<fn:map><fn:null/></fn:map>)", FOJS0006),
        ("xml-to-json(<fn:array>text</fn:array>)", FOJS0006),
        ("xml-to-json(<fn:string><fn:null/></fn:string>)", FOJS0006),
        ("xml-to-json(<fn:number>1e999</fn:number>)", FOJS0006),
        ("xml-to-json(<fn:boolean>yes</fn:boolean>)", FOJS0006),
        ("xml-to-json(<fn:null bogus='1'/>)", FOJS0006),
        (
            r#"xml-to-json(<fn:map><fn:null key="𝄞"/><fn:null escaped-key="true" key="\uD834\uDD1E"/></fn:map>)"#,
            FOJS0006,
        ),
        (
            r#"xml-to-json(<fn:map><fn:null key="\x" escaped-key="1"/></fn:map>)"#,
            FOJS0007,
        ),
        (
            r#"xml-to-json(<fn:string escaped="true">\uAB</fn:string>)"#,
            FOJS0007,
        ),
        ("xml-to-json(<fn:null/>,map{'indent':()})", XPTY0004),
        ("xml-to-json((<fn:null/>,<fn:null/>))", XPTY0004),
    ] {
        assert_eq!(
            Query::xquery(source)
                .unwrap()
                .evaluate(&DynamicContext::default())
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
}

#[test]
fn xml_to_json_handles_deeply_nested_stored_arrays() {
    // The innermost null is the 1024th element, at the XML import limit.
    let depth = 1023;
    let xml = format!(
        r#"<array xmlns="http://www.w3.org/2005/xpath-functions">{}<null/>{}</array>"#,
        "<array>".repeat(depth - 1),
        "</array>".repeat(depth - 1)
    );
    let doc = Document::from_xml(&xml).unwrap();
    let expected = format!("{}null{}", "[".repeat(depth), "]".repeat(depth));
    check_in(
        "xml-to-json(.)",
        &DynamicContext::document(&doc),
        &[&expected],
    );
}

#[test]
fn document_resolution_is_opt_in_and_stable_within_an_evaluation() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let bound = Document::from_xml("<bound/>").unwrap();
    let mut ctx = DynamicContext::default();
    ctx.bind_document("urn:bound", &bound);
    let counter = calls.clone();
    ctx.set_document_resolver(move |uri| {
        counter.fetch_add(1, Ordering::Relaxed);
        match uri {
            "urn:dynamic" => Ok(Document::from_xml("<doc/>").unwrap()),
            _ => Err(FODC0002),
        }
    });
    check_in(
        "doc-available('urn:dynamic'), doc('urn:dynamic') is doc('urn:dynamic'),
        document-uri(doc('urn:dynamic')), base-uri(doc('urn:dynamic')/*),
        empty(document-uri(doc('urn:dynamic')/*)), name(doc('urn:bound')/*),
        doc-available('urn:absent'), doc-available('urn:absent')",
        &ctx,
        &[
            "true",
            "true",
            "urn:dynamic",
            "urn:dynamic",
            "true",
            "bound",
            "false",
            "false",
        ],
    );
    // check_in evaluates once per language, with fresh success and failure caches.
    assert_eq!(calls.load(Ordering::Relaxed), 4);
}

#[test]
fn text_bytes_are_decoded_per_request_in_both_languages() {
    let mut ctx = DynamicContext::default();
    ctx.bind_text_bytes("urn:latin", vec![0xe9], Some("iso-8859-1"));
    ctx.bind_text_bytes("urn:bad", vec![0xff, 0xfe, 0x00, 0xd8], None);
    ctx.bind_text_bytes("urn:nul", vec![0], None);
    ctx.bind_text_bytes(
        "urn:wide",
        "\u{feff}🍐\r\nok"
            .encode_utf16()
            .flat_map(u16::to_be_bytes)
            .collect(),
        None,
    );
    check_in(
        "unparsed-text('urn:latin'), unparsed-text-lines('urn:wide'),
         unparsed-text-available('urn:latin','utf-8'), unparsed-text-available('urn:bad'),
         unparsed-text-available('urn:nul'), unparsed-text('urn:latin','ISO-8859-1')",
        &ctx,
        &["é", "🍐", "ok", "false", "false", "false", "é"],
    );
    for (source, expected) in [
        ("unparsed-text('urn:bad')", FOUT1200),
        ("unparsed-text-lines('urn:bad','utf-16')", FOUT1190),
        ("unparsed-text('urn:latin','unknown')", FOUT1190),
        ("unparsed-text('urn:nul')", FOUT1200),
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&ctx)
                .unwrap_err()
                .code,
            expected
        );
    }
}

#[test]
fn json_fallback_preserves_literal_escapes_and_processes_keys_before_duplicates() {
    let mut ctx = DynamicContext::default();
    ctx.bind_text("urn:json", r#"{"\uDEAD":"\u0000"}"#);
    check_in(
        r#"let $prefix := '!',
               $opts := map{'fallback':function($s){$prefix || lower-case($s)}}
           return (
             parse-json('["\\uDEAD","\u005cuDEAD","\uDEAD","\uD834\uDD1E"]',$opts)?*,
             json-doc('urn:json',$opts)('!\udead'),
             string(json-to-xml('"\uFFFF"',$opts)),
             parse-json('true',map{'spec':'RFC4627','validate':true()}))"#,
        &ctx,
        &[
            r"\uDEAD", r"\uDEAD", r"!\udead", "𝄞", r"!\u0000", r"!\uffff", "true",
        ],
    );
    for (source, code) in [
        (
            r#"parse-json('{"\uDEAD":1,"x":2}',map{'duplicates':'reject','fallback':function($s){'x'}})"#,
            FOJS0003,
        ),
        (
            r#"parse-json('"\u0000"',map{'escape':true(),'fallback':lower-case#1})"#,
            FOJS0005,
        ),
        (r#"json-to-xml('[]',map{'fallback':concat#2})"#, XPTY0004),
        (r#"json-doc('urn:json',map{'fallback':'bad'})"#, XPTY0004),
        (
            r#"parse-json('"\uFFFF"',map{'fallback':function($s){42}})"#,
            XPTY0004,
        ),
        (
            r#"parse-json('["\uDEAD",]',map{'fallback':function($s){error()}})"#,
            FOJS0001,
        ),
    ] {
        assert_eq!(
            Query::xpath(source)
                .unwrap()
                .evaluate(&ctx)
                .unwrap_err()
                .code,
            code,
            "{source}"
        );
    }
    let query = Query::xquery(
        r#"try {
        parse-json('"\uDEAD"',map{'fallback':function($s){error(QName('urn:test','fail'))}})
    } catch Q{urn:test}fail { 'caught' }"#,
    )
    .unwrap();
    assert_eq!(query.evaluate_xml(&ctx).unwrap(), "caught");
}
