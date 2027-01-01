//! W3C XSLT 3.0 catalog adapter. Inventory never counts fixture discovery as a pass.
use super::*;
use std::io::Write;
use std::process::Stdio;

mod native;
mod results;
#[cfg(test)]
mod tests;

const NS: &str = "http://www.w3.org/2012/10/xslt-test-catalog";

pub fn load(path: &Path, name: &str) -> Result<Element> {
    let tree = catalog::parse(&fs::read_to_string(path)?)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if tree.name != name || tree.get("xmlns") != NS {
        return Err(format!("unexpected XSLT {name} in {}", path.display()).into());
    }
    Ok(tree)
}

fn skip(reason: impl Into<String>) -> (&'static str, String) {
    ("SKIP", reason.into())
}
fn fail(reason: impl Into<String>) -> (&'static str, String) {
    ("FAIL", reason.into())
}

fn dependencies<'a>(set: &'a Element, case: &'a Element) -> impl Iterator<Item = &'a Element> {
    [set, case]
        .into_iter()
        .flat_map(|e| e.named("dependencies"))
        .flat_map(|e| &e.children)
}

// Optional numbering repertoires supported by the native formatter.
fn numbering_dependency(set: &Element, d: &Element) -> bool {
    let value = d.get("value");
    match d.name.as_str() {
        "languages_for_numbering" => matches!(value, "de" | "en" | "it"),
        "ordinal_scheme_name" => matches!(value, "CLDR" | "inflection"),
        // Numbering rounds to arbitrary-precision integers. General decimal
        // arithmetic has a separate, bounded precision.
        "maximum_number_of_decimal_digits" => {
            set.get("name") == "number" && value.parse::<usize>().is_ok()
        }
        "combinations_for_numbering" => {
            let (min, max) = match value {
                "GREEK SMALL LETTER ALPHA (TRADITIONAL)"
                | "GREEK SMALL LETTER ALPHA (ALPHABETIC)" => return d.attr("range").is_none(),
                "CIRCLED DIGIT ONE" => (0, 50),
                "PARENTHESIZED DIGIT ONE" => (1, 20),
                "DIGIT ONE FULL STOP" | "DINGBAT NEGATIVE CIRCLED DIGIT ONE" => (0, 20),
                "DINGBAT CIRCLED SANS-SERIF DIGIT ONE"
                | "DINGBAT NEGATIVE CIRCLED SANS-SERIF DIGIT ONE" => (0, 10),
                "DOUBLE CIRCLED DIGIT ONE"
                | "PARENTHESIZED IDEOGRAPH ONE"
                | "CIRCLED IDEOGRAPH ONE"
                | "AEGEAN NUMBER ONE"
                | "COPTIC EPACT DIGIT ONE"
                | "RUMI DIGIT ONE"
                | "BRAHMI NUMBER ONE"
                | "SINHALA ARCHAIC DIGIT ONE" => (1, 10),
                "COUNTING ROD UNIT DIGIT ONE" | "MENDE KIKAKUI DIGIT ONE" => (1, 9),
                "DIGIT ONE COMMA" => (0, 9),
                _ => return false,
            };
            d.get("range").split_once(" to ").is_some_and(|(a,b)| {
                matches!((a.parse::<u32>(),b.parse::<u32>()),(Ok(a),Ok(b)) if min <= a && a <= b && b <= max)
            })
        }
        _ => false,
    }
}

fn eligible(set: &Element, case: &Element, opt: &Options) -> Check<()> {
    let mut unmet = None;
    for d in dependencies(set, case) {
        let value = d.get("value");
        let required = !matches!(d.get("satisfied"), "false" | "0");
        if d.name == "spec" {
            let matches = value
                .split_whitespace()
                .any(|v| matches!(v, "XSLT10+" | "XSLT20+" | "XSLT30" | "XSLT30+"));
            if matches != required {
                return Err(("NA", format!("spec {value}")));
            }
        } else if opt.native
            && (d.name == "enable_assertions" || required && numbering_dependency(set, d))
        {
            continue;
        } else if d.name != "feature" || opt.features.contains(value) != required {
            unmet.get_or_insert_with(|| {
                skip(
                    format!(
                        "{} {} {value}",
                        if required { "requires" } else { "excludes" },
                        d.name
                    )
                    .trim_end(),
                )
            });
        }
    }
    unmet.map_or(Ok(()), Err)
}

fn environment<'a>(set: &'a Element, case: &'a Element) -> Check<Option<&'a Element>> {
    let env = case.child("environment");
    let Some(id) = env.and_then(|e| e.attr("ref")) else {
        return Ok(env);
    };
    set.named("environment")
        .find(|e| e.get("name") == id)
        .map(Some)
        .ok_or_else(|| fail(format!("unknown environment {id}")))
}

// Never use catalog paths as command-line arguments or output destinations.
fn fixture(root: &Path, dir: &Path, file: &str) -> Check<PathBuf> {
    let path = dir
        .join(file)
        .canonicalize()
        .map_err(|_| skip(format!("missing fixture {file}")))?;
    if !path.starts_with(root) || !path.is_file() {
        return Err(skip("invalid fixture path"));
    }
    Ok(path)
}

fn metadata(el: &Element) -> Value {
    json!({"name":el.name,"attributes":el.attributes.iter().cloned().collect::<BTreeMap<_,_>>(),
        "text":el.text,"children":el.children.iter().map(metadata).collect::<Vec<_>>()})
}

fn process(program: &str, request: &Value) -> Check<Value> {
    let mut child = Command::new(program)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .map_err(|e| fail(format!("start processor: {e}")))?;
    let write = child
        .stdin
        .take()
        .unwrap()
        .write_all(request.to_string().as_bytes());
    let output = child
        .wait_with_output()
        .map_err(|e| fail(format!("wait for processor: {e}")))?;
    if !output.status.success() {
        return Err(fail(format!("processor exited with {}", output.status)));
    }
    write.map_err(|e| fail(format!("send processor request: {e}")))?;
    serde_json::from_slice(&output.stdout)
        .map_err(|e| fail(format!("invalid processor response: {e}")))
}

pub fn run(
    set: &execute::Set<'_>,
    case: &Element,
    opt: &Options,
    details: &mut BTreeMap<String, Value>,
) -> Check<()> {
    let test = case.child("test").ok_or_else(|| fail("missing test"))?;
    let result = case.child("result").ok_or_else(|| fail("missing result"))?;
    let env = environment(set.set, case)?;
    let resources = env.into_iter().flat_map(|e| &e.children);
    let principal = test.children.iter().chain(resources.clone()).find(|e| {
        matches!(e.name.as_str(), "stylesheet" | "package") && e.get("role") != "secondary"
    });
    let key = format!("{}/{}", set.set.get("name"), case.get("name"));
    let entry = test
        .children
        .iter()
        .find(|e| e.name.starts_with("initial-"));
    if opt.report.is_some() {
        details.insert(
            key.clone(),
            json!({
                "environment": env.and_then(|e|e.attr("name")),
                "stylesheet":principal.and_then(|e|e.attr("file")),
                "kind":principal.map_or("embedded",|e|e.name.as_str()),
                "entry":entry.map(metadata),
                "dependencies":dependencies(set.set,case).map(metadata).collect::<Vec<_>>(),
                "assertions":result.children.iter().map(|e|&e.name).collect::<Vec<_>>(),
            }),
        );
    }
    eligible(set.set, case, opt)?;
    for e in test.children.iter().chain(resources) {
        if matches!(
            e.name.as_str(),
            "stylesheet" | "package" | "source" | "schema" | "resource"
        ) && let Some(file) = e.attr("file")
        {
            if file == "#absent" {
                continue;
            }
            if file.contains("://") {
                return Err(skip("remote fixture"));
            }
            fixture(set.root, set.dir, file)?;
        }
    }
    if opt.native {
        let streaming = opt.features.contains("streaming")
            && dependencies(set.set, case).any(|d| {
                d.name == "feature"
                    && d.get("value") == "streaming"
                    && !matches!(d.get("satisfied"), "false" | "0")
            });
        // Retain execution evidence even on a comparison without --report.
        if streaming {
            details.entry(key.clone()).or_insert_with(|| json!({}))["streaming_required"] =
                json!(true);
        }
        return native::run(
            set,
            case,
            env,
            test,
            result,
            streaming,
            details.get_mut(&key),
        );
    }
    let Some(program) = opt.processor.as_deref() else {
        return Err((
            "UNSUPPORTED",
            "inventory only (no processor selected)".into(),
        ));
    };
    let request = json!({"version":1,"case":key,"root":set.root,"directory":set.dir,
        "set_file":set.filename,"scan":set.scan,"features":opt.features,
        "environment":env.map(metadata),"test":metadata(test),
        "dependencies":dependencies(set.set,case).map(metadata).collect::<Vec<_>>(),
        "serialization":assertions::needs_output(result)});
    let response = process(program, &request)?;
    results::verify(set, case, result, &response)
}
