use yax_db::{
    Document,
    query::{DynamicContext, ErrorCode::*, Item, Query},
};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let values = query
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_or_else(|e| panic!("{source}: {e}"));
        assert_eq!(
            values.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn xpath_patterns_flags_and_quantifiers() {
    check(
        "matches('ſ','S','i'),matches('i','İ','qi'),matches('K','k','i')",
        &["true", "false", "true"],
    );
    check(
        r"matches('Éclair','^é','i'),matches('xy','x.y','q'),matches('x.y','x.y','q'),
       matches('ab','a b','x'),matches('abc','[a-z-[aeiou]]'),matches('ää','^(\p{L})\1$'),
       matches((),'^$'),matches('a
b','^b','m'), matches('a
b','a.b','s')",
        &[
            "true", "false", "true", "true", "true", "true", "true", "true", "true",
        ],
    );
    check(
        r"(every $s in tokenize('123,456',',') satisfies matches($s,'^\d+$')),
        (some $a in ('x','a'), $b in ('y','b') satisfies matches(concat($a,$b),'ab')),
        (every $x in () satisfies error()), (some $x in () satisfies error())",
        &["true", "true", "true", "false"],
    );
}

#[test]
fn captures_replacements_and_token_boundaries() {
    check(
        r"replace('ab cd','(\w)(\w)','$2$1'),replace('a.b','.','$1','q'),
           replace('💡42','\d+','\$$0'),tokenize(',a,,b,',','), tokenize('  red   green  '),tokenize(())",
        &[
            "ba dc", "a$1b", "💡$42", "", "a", "", "b", "", "red", "green",
        ],
    );
    let doc = Document::from_xml("<r><a>HELLO</a><a>no</a></r>").unwrap();
    assert_eq!(
        doc.query_typed("/r/a[matches(.,'^hello$','i')]").unwrap()[0].string_value(),
        "HELLO"
    );
}

#[test]
fn analyze_returns_navigable_transient_elements() {
    check(
        r"let $a := analyze-string('a12!','(a(\d+))') return
       ($a, $a/fn:match/fn:group/@nr, $a//fn:group[@nr='2'], $a/fn:non-match,
        empty($a/parent::node()), $a is $a, $a is analyze-string('a12!','(a(\d+))'))",
        &["a12!", "1", "12", "!", "true", "true", "false"],
    );
    check(
        "analyze-string('a(b','(','q')/fn:match, count(analyze-string((),'a')/*)",
        &["(", "0"],
    );
    let doc = Document::from_xml("<r/>").unwrap();
    let result = doc.query_typed("analyze-string('é','.')/fn:match").unwrap();
    let Item::Node(node) = &result[0] else {
        panic!()
    };
    assert_eq!(node.reference(), None);
    assert_eq!(node.string_value(), "é");
}

#[test]
fn regex_errors_are_standard_and_located() {
    for (source, expected) in [
        ("matches('a')", XPST0017),
        ("matches('a',())", XPTY0004),
        ("matches('a','a',';g')", FORX0001),
        ("matches('a','[')", FORX0002),
        ("tokenize('', 'a*')", FORX0003),
        ("replace('x', 'x?', '')", FORX0003),
        ("analyze-string('a','^')", FORX0003),
        ("replace('x','y','$bad')", FORX0004),
        (r"replace('a','a','\x')", FORX0004),
    ] {
        let err = Query::xpath(source)
            .and_then(|q| q.evaluate(&DynamicContext::default()))
            .unwrap_err();
        assert_eq!((err.code, err.column), (expected, 1), "{source}");
    }
}

#[test]
fn multiline_end_and_repeated_captures() {
    check(
        r"matches('b','^(?:(a)|b)\1$'), matches('b','^(a)*b\1$')",
        &["true", "true"],
    );
    check(
        r"matches(concat('a',codepoints-to-string(10)), '\n$', 'm'),
          matches(concat('a',codepoints-to-string(10)), '\n$'),
          matches(concat('a',codepoints-to-string((10,10))), '\n$', 'm'),
          matches('abc','c$','m'), matches('','^$','m')",
        &["false", "true", "true", "true", "true"],
    );
    check(
        r"matches('aaaba','^(a)*b\1$'), matches('aaab','^(a)*b\1$'),
          matches('abcb','^([ab])+c\1$'), matches('abca','^([ab])+c\1$'),
          replace('aaaba','(a)+b\1','[$1]')",
        &["true", "false", "true", "false", "[a]"],
    );
}
