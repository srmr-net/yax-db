use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
    process::ExitCode,
};
use yax_db::query::{DynamicContext, Language, StaticContext};
use yax_db::{Document, Edit, Name, NewNode, NodeKind, NodeRef, ValueKind};

const HELP: &str = "Usage:
  yax-db import <input.xml|-> <output.yax>
  yax-db query <input.yax> <xpath> [prefix=URI ...]
  yax-db xquery <input.yax> <expression>
  yax-db xquery <input.yax> --file <query.xq|->
  yax-db update <input.yax> --generation N <expression>
  yax-db update <input.yax> --generation N --file <query.xq|->
  yax-db export <input.yax> [output.xml|-]
  yax-db nodes <input.yax>
  yax-db edit <input.yax> --generation N <operation>

Operations (references use UUID:ID from nodes):
  value REF STRING
  rename REF LOCAL [URI PREFIX]
  delete REF
  move REF PARENT [--before REF]
  insert PARENT [--before REF] NODE
  replace REF NODE
NODE is xml XML, text STRING, attribute LOCAL STRING [URI PREFIX],
comment STRING, or pi TARGET DATA. XML must contain one element.
Edits are experimental. Recheck nodes before retrying a failed edit.

Use - for standard input or output. Export defaults to stdout.
Query prints one string value per result. Use =URI for a default namespace.
Update commits an XQuery update and prints the resulting generation.
XQuery writes XML to stdout. Declare namespaces in the query prolog.
Import local modules with at paths inside the query directory (cwd for inline/stdin).
Import requires a new destination. Export refuses to overwrite snapshots.";

fn check_paths(input: &str, output: &str) -> io::Result<()> {
    if output == input
        || (Path::new(output).exists() && fs::canonicalize(input)? == fs::canonicalize(output)?)
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "input and output must differ",
        ));
    }
    Ok(())
}

fn file_uri(path: &Path) -> String {
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"/-._~".contains(&b) {
            uri.push(char::from(b));
        } else {
            uri.push_str(&format!("%{b:02X}"));
        }
    }
    uri
}

fn read_library(root: &Path, location: &str) -> Result<String, String> {
    let path = location
        .strip_prefix("file://")
        .filter(|s| s.starts_with('/') && !s.contains(['?', '#']))
        .ok_or("expected a local file URI without a query or fragment")?;
    let decoded = percent_encoding::percent_decode_str(path)
        .decode_utf8()
        .map_err(|_| "invalid UTF-8 path")?;
    let file = fs::canonicalize(decoded.as_ref()).map_err(|e| e.to_string())?;
    if !file.starts_with(root) || !file.is_file() {
        return Err("expected a regular module file within the query directory".into());
    }
    fs::read_to_string(file).map_err(|e| e.to_string())
}

fn open_generation(input: &str, generation: &str) -> CliResult<Document> {
    let expected = decimal(generation, "generation")?;
    let base = Document::open(input)?;
    let actual = base.metadata().generation;
    if actual != expected {
        return Err(format!("generation conflict: expected {expected}, found {actual}").into());
    }
    Ok(base)
}

fn xquery(
    doc: &Document,
    args: &[String],
    destination: Option<&Path>,
) -> Result<Vec<u8>, Box<dyn Error>> {
    let mut context = StaticContext::default();
    let mut source = String::new();
    let mut query_path = None;
    let expression = match args {
        [expr] if expr != "--file" => expr.as_str(),
        [flag, path] if flag == "--file" => {
            if path == "-" {
                io::stdin().read_to_string(&mut source)?;
            } else {
                source = fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
                query_path = Some(fs::canonicalize(path)?);
            }
            source.strip_prefix('\u{feff}').unwrap_or(&source)
        }
        _ => return Err(HELP.into()),
    };
    let (base, root) = if let Some(path) = query_path {
        (
            file_uri(&path),
            path.parent().ok_or("expected query file")?.to_owned(),
        )
    } else {
        let root = env::current_dir()?;
        (file_uri(&root.join("")), root)
    };
    context
        .set_base_uri(&base)
        .map_err(|_| "invalid query base URI")?;
    let module_root = root.clone();
    context.set_module_resolver(move |_, uri| read_library(&module_root, uri));
    let query = context.compile(Language::XQuery, expression)?;
    let mut ctx = DynamicContext::document(doc);
    ctx.set_parameter_resolver(move |uri| {
        read_library(&root, uri).map_err(|_| yax_db::query::ErrorCode::FOUT1170)
    });
    if let Some(path) = destination {
        let plan = query.plan_updates(doc, &ctx)?;
        let updated = plan.commit(path)?;
        return Ok(format!("generation {}\n", updated.metadata().generation).into_bytes());
    }
    Ok(query.evaluate_bytes(&ctx)?)
}

fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let mut out = BufWriter::new(io::stdout().lock());
    match args {
        [cmd] if matches!(cmd.as_str(), "--help" | "-h" | "help") => writeln!(out, "{HELP}")?,
        [cmd, input, output] if cmd == "import" && output != "-" => {
            let doc = if input == "-" {
                Document::from_reader(io::stdin().lock())?
            } else {
                check_paths(input, output)?;
                Document::from_reader(BufReader::new(File::open(input)?))?
            };
            doc.save_new(output)?;
        }
        [cmd, input] if cmd == "nodes" => list_nodes(&Document::open(input)?, &mut out)?,
        [cmd, input, flag, generation, operation @ ..]
            if cmd == "edit" && flag == "--generation" =>
        {
            let base = open_generation(input, generation)?;
            let next = apply_edit(&base, input, operation)?;
            writeln!(out, "generation {}", next.metadata().generation)?;
        }
        [cmd, input, flag, generation, args @ ..] if cmd == "update" && flag == "--generation" => {
            let base = open_generation(input, generation)?;
            out.write_all(&xquery(&base, args, Some(Path::new(input)))?)?;
        }
        [cmd, input, args @ ..] if cmd == "xquery" => {
            out.write_all(&xquery(&Document::open(input)?, args, None)?)?;
        }
        [cmd, input, expr, bindings @ ..] if cmd == "query" => {
            let namespaces = bindings
                .iter()
                .map(|s| s.split_once('=').ok_or("expected prefix=URI"))
                .collect::<Result<Vec<_>, _>>()?;
            let doc = Document::open(input)?;
            for item in doc.query_with_namespaces(expr, &namespaces)? {
                writeln!(out, "{item}")?;
            }
        }
        [cmd, input, rest @ ..] if cmd == "export" && rest.len() <= 1 => {
            let doc = Document::open(input)?;
            match rest.first().map(String::as_str) {
                None | Some("-") => doc.write_xml(&mut out)?,
                Some(output) => {
                    check_paths(input, output)?;
                    doc.export_xml(output)?;
                }
            }
        }
        _ => return Err(HELP.into()),
    }
    out.flush()?;
    Ok(())
}

fn main() -> ExitCode {
    match run(&env::args().skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("yax-db: {e}");
            ExitCode::FAILURE
        }
    }
}

fn list_nodes(doc: &Document, out: &mut impl Write) -> io::Result<()> {
    let meta = doc.metadata();
    writeln!(out, "generation\tref\tparent\tkind\tname\tvalue")?;
    let reference = |pre| {
        doc.node_ref(pre)
            .map(|r| format!("{}:{}", r.database_uuid, r.node_id))
            .unwrap_or_default()
    };
    for (pre, node) in doc.table().records().iter().enumerate() {
        let kind = match node.kind() {
            NodeKind::Document => "document",
            NodeKind::Element(_) => "element",
            NodeKind::Value(ValueKind::Attribute(_)) => "attribute",
            NodeKind::Value(ValueKind::Namespace(_)) => "namespace",
            NodeKind::Value(ValueKind::Text) => "text",
            NodeKind::Value(ValueKind::Comment) => "comment",
            NodeKind::Value(ValueKind::ProcessingInstruction(_)) => "pi",
        };
        let parent = doc.table().parent(pre).map(reference).unwrap_or_default();
        let name = match doc.name(pre) {
            Some(n) if !n.uri.is_empty() => format!("Q{{{}}}{}", n.uri, n.local),
            Some(n) => n.local.to_owned(),
            None => String::new(),
        };
        writeln!(
            out,
            "{}\t{}\t{parent}\t{kind}\t{name:?}\t{:?}",
            meta.generation,
            reference(pre),
            doc.value(pre).unwrap_or("")
        )?;
    }
    Ok(())
}

type CliResult<T> = Result<T, Box<dyn Error>>;

fn decimal(s: &str, field: &str) -> CliResult<u64> {
    if s.bytes().all(|b| b.is_ascii_digit())
        && let Ok(n) = s.parse()
    {
        return Ok(n);
    }
    Err(format!("invalid {field}: expected an unsigned decimal integer").into())
}

fn reference(s: &str) -> CliResult<NodeRef> {
    let (uuid, id) = s.split_once(':').ok_or("expected UUID:ID from nodes")?;
    Ok(NodeRef {
        database_uuid: uuid.parse()?,
        node_id: decimal(id, "node ID")?,
    })
}

fn anchor(args: &[String]) -> CliResult<(Option<NodeRef>, &[String])> {
    match args {
        [flag, id, rest @ ..] if flag == "--before" => Ok((Some(reference(id)?), rest)),
        _ => Ok((None, args)),
    }
}

fn name<'a>(local: &'a str, ns: &'a [String]) -> CliResult<Name<'a>> {
    match ns {
        [] => Ok(Name::unqualified(local)),
        [uri, prefix] => Ok(Name { uri, prefix, local }),
        _ => Err("expected LOCAL followed by optional URI and PREFIX".into()),
    }
}

fn apply_edit(base: &Document, path: &str, args: &[String]) -> CliResult<Document> {
    let [op, id, rest @ ..] = args else {
        return Err(HELP.into());
    };
    let target = reference(id)?;
    let source;
    let edit = match (op.as_str(), rest) {
        ("value", [value]) => Edit::Value(target, value),
        ("rename", [local, ns @ ..]) => Edit::Rename(target, name(local, ns)?),
        ("delete", []) => Edit::Delete(target),
        ("move", [parent, tail @ ..]) => {
            let (before, extra) = anchor(tail)?;
            if !extra.is_empty() {
                return Err(HELP.into());
            }
            Edit::Move {
                target,
                parent: reference(parent)?,
                before,
            }
        }
        ("insert" | "replace", tail) => {
            let (before, spec) = if op == "insert" {
                anchor(tail)?
            } else {
                (None, tail)
            };
            let node = match spec {
                [kind, xml] if kind == "xml" => {
                    source = Document::from_xml(xml)?;
                    let records = source.table().records();
                    if !matches!(records[1].kind(), NodeKind::Element(_))
                        || records[1].subtree_size() as usize != records.len() - 1
                    {
                        return Err(
                            "expected a single XML element without surrounding nodes".into()
                        );
                    }
                    NewNode::Subtree(
                        &source,
                        source.node_ref(1).ok_or("missing root element")?,
                    )
                }
                [kind, value] if kind == "text" => NewNode::Text(value),
                [kind, value] if kind == "comment" => NewNode::Comment(value),
                [kind, local, value, ns @ ..] if kind == "attribute" => {
                    NewNode::Attribute(name(local, ns)?, value)
                }
                [kind, target, value] if kind == "pi" => NewNode::Instruction(target, value),
                _ => return Err(HELP.into()),
            };
            if op == "insert" {
                Edit::Insert {
                    parent: target,
                    before,
                    node,
                }
            } else {
                Edit::Replace(target, node)
            }
        }
        _ => return Err(HELP.into()),
    };
    Ok(base.commit(path, &[edit])?)
}
