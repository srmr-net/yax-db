use yax_db::query::{DynamicContext, ErrorCode::*, Item, Query};

fn check(source: &str, expected: &[&str]) {
    for query in [Query::xpath(source), Query::xquery(source)] {
        let items = query.unwrap().evaluate(&DynamicContext::default()).unwrap();
        assert_eq!(
            items.iter().map(Item::string_value).collect::<Vec<_>>(),
            expected,
            "{source}"
        );
    }
}

#[test]
fn local_calendar_shifts_clamp_and_preserve_offsets() {
    check(
        "xs:date('2024-02-29Z') + xs:yearMonthDuration('P1Y'),
           xs:yearMonthDuration('P1M') + xs:dateTime('2024-01-31T23:30:00-04:30'),
           xs:date('2020-03-01') - xs:dayTimeDuration('PT0.1S'),
           xs:time('00:00:00.1Z') + xs:dayTimeDuration('-P2DT0.2S'),
           xs:dateTime('1999-12-31T23:59:59.999') + xs:dayTimeDuration('PT0.001S')",
        &[
            "2025-02-28Z",
            "2024-02-29T23:30:00-04:30",
            "2020-02-29",
            "23:59:59.9Z",
            "2000-01-01T00:00:00",
        ],
    );
}

#[test]
fn comparisons_and_subtraction_use_context_only_for_missing_offsets() {
    let mut ctx = DynamicContext::default();
    ctx.set_implicit_timezone(330).unwrap();
    assert!(ctx.set_implicit_timezone(-841).is_err());
    let values = Query::xpath(
        "xs:dateTimeStamp('2023-12-31T18:30:00Z') eq xs:dateTime('2024-01-01T00:00:00'),
        xs:time('01:00:00') - xs:time('00:00:00Z'),
        xs:date('2024-01-01+14:00') - xs:date('2023-12-31-10:00'),
        xs:gMonthDay('--02-29Z') eq xs:gMonthDay('--02-29+00:00'),
        xs:untypedAtomic('2020-02-29') < xs:date('2020-03-01')",
    )
    .unwrap()
    .evaluate(&ctx)
    .unwrap();
    assert_eq!(
        values.iter().map(Item::string_value).collect::<Vec<_>>(),
        ["true", "-PT4H30M", "PT0S", "true", "true"]
    );
}

#[test]
fn duration_units_ratios_and_rounding() {
    check(
        "xs:duration('P1Y') eq xs:yearMonthDuration('P12M'),
           xs:dayTimeDuration('PT0S') eq xs:yearMonthDuration('P0M'),
           xs:duration('P1M') ne xs:duration('P30D'),
           xs:dayTimeDuration('-PT0.2S') lt xs:dayTimeDuration('-PT0.1S'),
           xs:dayTimeDuration('PT0.1S') + xs:dayTimeDuration('PT0.2S'),
           xs:yearMonthDuration('P1Y') - xs:yearMonthDuration('P13M'),
           -0.5 * xs:yearMonthDuration('P3M'),
           xs:yearMonthDuration('P3M') div 2,
           xs:dayTimeDuration('P1D') div xs:dayTimeDuration('PT16H'),
           xs:dayTimeDuration('PT1S') div 1e308",
        &[
            "true", "true", "true", "true", "PT0.3S", "-P1M", "-P1M", "P2M", "1.5", "PT0S",
        ],
    );
}

#[test]
fn invalid_temporal_operations_have_standard_errors() {
    for (source, code) in [
        (
            "xs:time('10:00:00') + xs:yearMonthDuration('P1M')",
            XPTY0004,
        ),
        ("xs:gYear('2020') lt xs:gYear('2021')", XPTY0004),
        ("xs:duration('P1D') gt xs:dayTimeDuration('PT1H')", XPTY0004),
        (
            "xs:yearMonthDuration('P1Y') div xs:yearMonthDuration('P0M')",
            FOAR0001,
        ),
        ("xs:dayTimeDuration('PT1S') div 0", FODT0002),
        (
            "xs:dateTime('2008-05-12T12:59:00') + xs:yearMonthDuration('P4026720960Y')",
            FODT0002,
        ),
        ("xs:dayTimeDuration('PT1S') * xs:double('NaN')", FOCA0005),
        ("xs:dayTimeDuration('PT1S') * xs:double('INF')", FODT0002),
        (
            "xs:date('2020-01-01') + xs:yearMonthDuration('P999999Y')",
            FODT0001,
        ),
    ] {
        let err = Query::xpath(source)
            .unwrap()
            .evaluate(&DynamicContext::default())
            .unwrap_err();
        assert_eq!(err.code, code, "{source}");
    }
}
