use std::{
    env,
    error::Error,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Write},
    path::Path,
    process::ExitCode,
};
use yax_db::Document;

const HELP: &str = "Usage:
  yax-db import <input.xml|-> <output.yax>
  yax-db query <input.yax> <xpath> [prefix=URI ...]
  yax-db export <input.yax> [output.xml|-]

Use - for standard input or output. Export defaults to stdout.
Query prints one string value per result. Use =URI for a default namespace.
Import and export replace existing output files.";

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
            doc.save(output)?;
        }
        [cmd, input, expr, bindings @ ..] if cmd == "query" => {
            let namespaces = bindings
                .iter()
                .map(|s| s.split_once('=').ok_or("expected prefix=URI"))
                .collect::<Result<Vec<_>, _>>()?;
            let mut xpath = Document::open(input)?.xpath()?;
            for item in xpath.query_with_namespaces(expr, &namespaces)? {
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
