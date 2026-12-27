// Shared with XPath, which also has the numeric union type.
pub(crate) fn atomic_parent(actual: &str) -> Option<&'static str> {
    Some(match actual {
        "byte" => "short",
        "short" => "int",
        "int" => "long",
        "unsignedByte" => "unsignedShort",
        "unsignedShort" => "unsignedInt",
        "unsignedInt" => "unsignedLong",
        "positiveInteger" | "unsignedLong" => "nonNegativeInteger",
        "negativeInteger" => "nonPositiveInteger",
        "long" | "nonPositiveInteger" | "nonNegativeInteger" => "integer",
        "integer" => "decimal",
        "decimal" | "double" | "float" => "numeric",
        "ID" | "IDREF" | "ENTITY" => "NCName",
        "NCName" => "Name",
        "NMTOKEN" | "Name" | "language" => "token",
        "token" => "normalizedString",
        "normalizedString" => "string",
        "dateTimeStamp" => "dateTime",
        "yearMonthDuration" | "dayTimeDuration" => "duration",
        _ => return None,
    })
}
