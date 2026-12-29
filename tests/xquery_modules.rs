use yax_db::{
    Document,
    query::{Atomic, DynamicContext, ErrorCode::*, Item, Language, QName, Query, StaticContext},
};

fn library() -> StaticContext {
    let mut sc = StaticContext::default();
    sc.register_module(
        "urn:books",
        "https://example.org/lib/books.xqm",
        r#"
        xquery version "3.1";
        module namespace b="urn:books";
        declare namespace x="urn:input";
        declare %private variable $b:prefix := "Title: ";
        declare variable $b:entry := <entry/>;
        declare %private function b:label($book) { $b:prefix || string($book/x:title) };
        declare %public function b:titles($books as element()*) as element()* {
            for $book in $books return <book>{b:label($book)}</book>
        };
        declare function b:uri() { static-base-uri() };
        declare function b:entry() { $b:entry };
    "#,
    )
    .unwrap();
    sc
}

#[test]
fn library_uses_its_own_namespace_base_and_variables() {
    let sc = library();
    let q = sc
        .compile(
            Language::XQuery,
            r#"
        import module namespace lib="urn:books";
        declare namespace x="urn:caller";
        let $lib:prefix := "wrong"
        return (lib:titles(/books/item),lib:uri(),$lib:entry is lib:entry())
    "#,
        )
        .unwrap();
    let doc =
        Document::from_xml("<books><item><title xmlns='urn:input'>Rust</title></item></books>")
            .unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::document(&doc)).unwrap(),
        "<book>Title: Rust</book>https://example.org/lib/books.xqm true"
    );
}

#[test]
fn private_declarations_are_invisible_to_importers() {
    let sc = library();
    for (body, code) in [
        ("m:label(1)", XPST0017),
        ("m:label#1", XPST0017),
        ("$m:prefix", XPST0008),
        ("declare function m:uri(){1}; 1", XQST0034),
        ("declare variable $m:entry:=2; 1", XQST0049),
    ] {
        let src = format!("import module namespace m='urn:books'; {body}");
        assert_eq!(
            sc.compile(Language::XQuery, &src).unwrap_err().code,
            code,
            "{body}"
        );
    }
    let q = sc
        .compile(
            Language::XQuery,
            "import module 'urn:books';
        (empty(function-lookup(QName('urn:books','label'),1)),Q{urn:books}uri())",
        )
        .unwrap();
    assert_eq!(
        q.evaluate_xml(&DynamicContext::default()).unwrap(),
        "true https://example.org/lib/books.xqm"
    );
}

#[test]
fn resolver_compiles_dependencies_once_and_retains_escaped_functions() {
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };
    let calls = Arc::new(AtomicUsize::new(0));
    let mut sc = StaticContext::default();
    sc.set_base_uri("https://example.org/main.xq").unwrap();
    sc.set_module_resolver({
        let calls=calls.clone();
        move |_,location| {
            calls.fetch_add(1,Ordering::Relaxed);
            Ok(match location {
                "https://example.org/lib/a.xqm"=>"module namespace a='a'; import module namespace b='b' at '../b.xqm'; declare function a:run(){b:f()};",
                "https://example.org/b.xqm"=>"module namespace b='b'; declare function b:f(){42};",
                _=>return Err(location.into())
            }.into())
        }
    });
    let q=sc.compile(Language::XQuery,"import module namespace a='a' at 'lib/a.xqm'; import module namespace b='b' at 'b.xqm'; a:run#0").unwrap();
    for _ in 0..2 {
        let items = q.evaluate(&DynamicContext::default()).unwrap();
        let Item::Function(f) = &items[0] else {
            panic!()
        };
        assert_eq!(f.invoke(vec![]).unwrap()[0].string_value(), "42");
    }
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn recursive_imports_share_globals_but_reject_circular_values() {
    let mut sc = StaticContext::default();
    sc.register_module(
        "a",
        "urn:lib:a",
        "module namespace a='a'; import module namespace b='b';
        declare function a:even($n){if ($n=0) then true() else b:odd($n - 1)};
        declare variable $a:x := $b:y;",
    )
    .unwrap();
    sc.register_module(
        "b",
        "urn:lib:b",
        "module namespace b='b'; import module namespace a='a';
        declare function b:odd($n){if ($n=0) then false() else a:even($n - 1)};
        declare variable $b:y := $a:x;",
    )
    .unwrap();
    let q = sc
        .compile(
            Language::XQuery,
            "import module namespace a='a'; a:even(10)",
        )
        .unwrap();
    assert_eq!(q.evaluate_xml(&DynamicContext::default()).unwrap(), "true");
    let q = sc
        .compile(Language::XQuery, "import module namespace a='a'; $a:x")
        .unwrap();
    assert_eq!(
        q.evaluate(&DynamicContext::default()).unwrap_err().code,
        XQDY0054
    );
    assert_eq!(
        sc.compile(
            Language::XQuery,
            "import module namespace a='a'; Q{b}odd(1)"
        )
        .unwrap_err()
        .code,
        XPST0017
    );
}

#[test]
fn split_modules_share_exports_and_external_values_are_per_evaluation() {
    let mut sc = StaticContext::default();
    sc.register_module("m","urn:one","module namespace m='m'; declare variable $m:v as xs:integer external; declare function m:f(){ $m:v };").unwrap();
    sc.register_module(
        "m",
        "urn:two",
        "module namespace m='m'; declare function m:f($x){$x+1};",
    )
    .unwrap();
    let q = sc
        .compile(
            Language::XQuery,
            "import module namespace m='m'; m:f(m:f())",
        )
        .unwrap();
    let mut ctx = DynamicContext::default();
    assert_eq!(q.evaluate(&ctx).unwrap_err().code, XPDY0002);
    for n in [7, 42] {
        ctx.bind(
            QName {
                uri: "m".into(),
                local: "v".into(),
            },
            vec![Item::Atomic(Atomic::Integer(n))],
        );
        assert_eq!(q.evaluate_xml(&ctx).unwrap(), (n + 1).to_string());
    }
}

#[test]
fn same_namespace_imports_link_siblings_without_reimporting_local_exports() {
    let mut sc = StaticContext::default();
    sc.register_module(
        "urn:m",
        "urn:one",
        "module namespace m='urn:m'; import module namespace other='urn:m';
         declare function m:read(){ $other:value };",
    )
    .unwrap();
    sc.register_module(
        "urn:m",
        "urn:two",
        "module namespace m='urn:m'; import module namespace m='urn:m';
         declare variable $m:value := 42;
         declare variable $m:result := m:read();",
    )
    .unwrap();
    let query = sc
        .compile(
            Language::XQuery,
            "import module namespace m='urn:m'; $m:result",
        )
        .unwrap();
    assert_eq!(
        query.evaluate_xml(&DynamicContext::default()).unwrap(),
        "42"
    );
}

#[test]
fn invalid_imports_and_library_bodies_are_rejected() {
    for (lib, code) in [
        ("module namespace m='other';", XQST0059),
        (
            "module namespace m='m'; import module namespace m='other';",
            XQST0033,
        ),
        ("module namespace m='m'; declare namespace m='m';", XQST0033),
        ("module namespace m='m'; 42", XPST0003),
        (
            "module namespace m='m'; declare function local:wrong(){1};",
            XQST0048,
        ),
        (
            "module namespace m='m'; declare variable $x := 2;",
            XQST0048,
        ),
        (
            "module namespace m='m'; declare %public %private function m:f(){1};",
            XQST0106,
        ),
        (
            "module namespace m='m'; declare %private %private variable $m:x := 1;",
            XQST0116,
        ),
    ] {
        let mut sc = StaticContext::default();
        sc.register_module("m", "urn:library", lib).unwrap();
        assert_eq!(
            sc.compile(Language::XQuery, "import module 'm'; 1")
                .unwrap_err()
                .code,
            code,
            "{lib}"
        );
    }
    assert_eq!(
        Query::xquery("import module 'missing' at 'file:///no.xqm'; 1")
            .unwrap_err()
            .code,
        XQST0059
    );
    assert_eq!(
        Query::xquery("import module 'm'; import module 'm'; 1")
            .unwrap_err()
            .code,
        XQST0047
    );
    assert_eq!(
        Query::xquery("import module ''; 1").unwrap_err().code,
        XQST0088
    );
    assert!(Query::xpath("import module 'm'; 1").is_err());
}

#[test]
fn function_items_in_lazy_exported_globals_retain_dependencies() {
    let mut sc = StaticContext::default();
    sc.register_module(
        "a",
        "urn:a",
        "module namespace a='a'; import module namespace b='b';
        declare variable $a:callback := function(){ b:value() };
        declare variable $a:values := for $i in 1 to 2 return b:value() + $i;",
    )
    .unwrap();
    sc.register_module(
        "b",
        "urn:b",
        "module namespace b='b'; declare function b:value(){42};",
    )
    .unwrap();
    let ctx = DynamicContext::default();
    let q = sc
        .compile(
            Language::XQuery,
            "import module namespace m='a'; $m:callback",
        )
        .unwrap();
    let result = q.evaluate(&ctx).unwrap();
    let Item::Function(f) = &result[0] else {
        panic!()
    };
    assert_eq!(f.invoke(vec![]).unwrap()[0].string_value(), "42");
    let q = sc
        .compile(Language::XQuery, "import module namespace m='a'; $m:values")
        .unwrap();
    let values = q
        .evaluate_iter(&ctx)
        .map(|v| v.unwrap().string_value())
        .collect::<Vec<_>>();
    assert_eq!(values, ["43", "44"]);
}
