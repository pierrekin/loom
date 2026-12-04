use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use loom::{docs, ops, project};

mod lsp;

#[derive(Parser)]
#[command(name = "loom", version, about = "Compile loom source to Unreal Blueprints")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Show the Loom reference.
    Docs {
        /// A page, or `search` followed by words.
        #[arg(num_args = 0..)]
        args: Vec<String>,
    },
    /// Look up a class, struct, enum or function in the project's types.
    Types {
        /// A class, struct or enum by name, or a function as `Class.Function`.
        name: String,
        #[command(flatten)]
        project: ProjectArg,
    },
    /// List the project's sources and what each builds.
    Sources {
        #[command(flatten)]
        project: ProjectArg,
        /// Print them as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Compile the project's sources without Unreal.
    Check {
        #[command(flatten)]
        project: ProjectArg,
        /// Print the result as JSON, with the fields of the plugin's report.
        #[arg(long)]
        json: bool,
        /// Check a build plan instead.
        #[arg(long, value_name = "OPS")]
        ops: Option<PathBuf>,
    },
    /// Compile the project's sources to a build plan.
    Build {
        /// Where to write the build plans: <Blueprint>.json for each, and build.json, which lists
        /// them in the order to apply them: each comes after every Blueprint and enum it uses.
        #[arg(short, long)]
        out_dir: PathBuf,
        #[command(flatten)]
        project: ProjectArg,
        /// Print the result as JSON, with the fields of the plugin's report.
        #[arg(long)]
        json: bool,
    },
    /// Lift cooked assets back to sources.
    Lift {
        /// The loom.cooked files.
        #[arg(required = true)]
        inputs: Vec<PathBuf>,
        #[command(flatten)]
        project: ProjectArg,
        /// Also write what was lifted and what was not as JSON: {"lifted": [{path, source}],
        /// "refused": [{path, kind, what, reason}]}, each source relative to the project: `what`
        /// is what was refused and where, and `reason` the whole error.
        #[arg(long, value_name = "FILE")]
        report: Option<PathBuf>,
        /// Also draw each Blueprint's graphs straight from its bytecode, as the nodes that compiled
        /// to it, and write the build plan for each into this folder, with build.json, as `loom
        /// build` writes them: the event graph with each event as an entry, a node for each of the
        /// compiler's temporaries however often it is read, and no functions of loom's own.
        #[arg(long, value_name = "DIR")]
        graphs: Option<PathBuf>,
    },
    /// Run the language server.
    Lsp,
}

#[derive(clap::Args)]
struct ProjectArg {
    /// The project, or a folder in it. The current folder by default.
    #[arg(long = "project", value_name = "DIR", default_value = ".")]
    dir: PathBuf,
}

impl ProjectArg {
    fn find(&self) -> Result<project::Project> {
        project::Project::find(&self.dir)
    }
}

/// Prints a project's check, as text or JSON, and exits with 1 when it failed. As JSON, an error
/// that stopped it is one of its errors, so whatever reads it has one thing to read.
fn report(check: Result<project::Check>, json: bool) -> Result<()> {
    let check = match check {
        Ok(check) => check,
        Err(error) if json => project::Check {
            ok: false,
            sources: 0,
            errors: vec![project::Error::new("", format!("{error:#}"))],
            missing: Vec::new(),
        },
        Err(error) => return Err(error),
    };
    if json {
        println!("{}", serde_json::to_string_pretty(&check)?);
    } else {
        print!("{}", check.text());
    }
    if !check.ok {
        std::process::exit(1);
    }
    Ok(())
}

/// Lifts the inputs' assets into the project's Content, saying what it wrote and what it could not
/// lift, and exits with 1 when any could not be lifted.
fn lift(inputs: &[PathBuf], project: &project::Project, report: Option<&Path>, graphs: Option<&Path>) -> Result<()> {
    let db = project.type_db()?;
    let mut read = Vec::new();
    for path in inputs {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let input = loom_cooked::Input::parse(&text).map_err(anyhow::Error::msg).with_context(|| format!("reading {}", path.display()))?;
        read.extend(input.assets);
    }
    let mut failed = std::collections::BTreeMap::new();
    let mut written = Vec::new();
    let mut refused = Vec::new();
    let assets = read.clone();
    for lifted in loom::lift::lift(&db, read)? {
        let relative = lifted.path.strip_prefix("/Game/").with_context(|| format!("{} is not under /Game", lifted.path))?;
        let file = project.root.join("Content").join(format!("{relative}.lm"));
        match lifted.source {
            Ok(source) => {
                std::fs::create_dir_all(file.parent().unwrap())?;
                std::fs::write(&file, source).with_context(|| format!("writing {}", file.display()))?;
                println!("wrote {}", file.display());
                written.push(serde_json::json!({"path": lifted.path, "source": format!("Content/{relative}.lm")}));
            }
            Err(err) => {
                // An error that is not a refusal is a fault in the lifter.
                let kind = match loom::lift::Refused::of(&err).map(|r| r.kind) {
                    Some(loom::lift::Refusal::Inexpressible) => "loom cannot express",
                    Some(loom::lift::Refusal::NotYet) => "not lifted yet",
                    Some(loom::lift::Refusal::Unexpected) => "unexpected input",
                    Some(loom::lift::Refusal::Missing) => "the project lacks it",
                    None => "a fault in the lifter",
                };
                *failed.entry(kind).or_insert(0) += 1;
                eprintln!("could not lift {}: {err:#}", lifted.path);
                // What was refused, in the functions or variables around it, leaving out the asset,
                // which is the entry's path, and the bytecode offset, which is the reason's; a fault
                // has only the whole error.
                let what = match loom::lift::Refused::of(&err) {
                    Some(r) => {
                        let around: Vec<String> = err.chain().skip(1).take_while(|e| e.downcast_ref::<loom::lift::Refused>().is_none()).map(|e| e.to_string()).filter(|e| !e.starts_with("at offset")).collect();
                        if around.is_empty() { r.what.clone() } else { format!("{}, in {}", r.what, around.join(", ")) }
                    }
                    None => format!("{err:#}"),
                };
                refused.push(serde_json::json!({"path": lifted.path, "kind": kind, "what": what, "reason": format!("{err:#}")}));
            }
        }
    }
    if let Some(report) = report {
        let text = serde_json::to_string_pretty(&serde_json::json!({"lifted": written, "refused": refused}))?;
        std::fs::write(report, text + "\n").with_context(|| format!("writing {}", report.display()))?;
    }
    if let Some(out_dir) = graphs {
        draw(project, &db, assets, out_dir)?;
    }
    if !failed.is_empty() {
        let counts: Vec<String> = failed.iter().map(|(kind, n)| format!("{n} {kind}")).collect();
        eprintln!("{} not lifted: {}", failed.values().sum::<usize>(), counts.join(", "));
        std::process::exit(1);
    }
    Ok(())
}

/// Builds the project's sources, as `loom build` does, and writes each lifted Blueprint's ops
/// with its graphs drawn from its bytecode in place of those its source makes.
fn draw(project: &project::Project, db: &loom::types::TypeDb, assets: Vec<loom_cooked::Asset>, out_dir: &Path) -> Result<()> {
    let mut compiled = project.compile()?;
    if !compiled.check.ok {
        anyhow::bail!("the lifted sources do not compile, so their graphs are not drawn:\n{}", compiled.check.text());
    }
    let mut failed = 0;
    for (class, graphs) in loom::lift::graphs(db, assets)? {
        let Some((_, _, doc)) = compiled.blueprints.iter_mut().find(|(_, c, _)| *c == class) else { continue };
        match graphs {
            Ok(graphs) => loom::lift::with_graphs(doc, graphs),
            Err(err) => {
                eprintln!("could not draw {class}: {err:#}");
                failed += 1;
            }
        }
    }
    compiled.write(out_dir)?;
    println!("drew graphs into {}", out_dir.display());
    if failed > 0 {
        eprintln!("{failed} not drawn; their ops are as their sources build them");
    }
    Ok(())
}

fn main() -> Result<()> {
    // A graph drawn from bytecode is drawn by following its wires, as deep as its longest chain
    // of nodes, which a long function makes deeper than the main thread's stack.
    std::thread::Builder::new().stack_size(1 << 30).spawn(run)?.join().unwrap_or_else(|_| Err(anyhow::anyhow!("loom panicked")))
}

fn run() -> Result<()> {
    match Cli::parse().command {
        Command::Docs { args } => match args.split_first() {
            None => print!("{}", docs::list()),
            Some((first, words)) if first == "search" => print!("{}", docs::search(&words.join(" "))),
            Some((page, [])) => print!("{}", docs::page(page)?),
            Some(_) => anyhow::bail!("loom docs takes one page, or `search` and some words"),
        },
        Command::Types { name, project } => print!("{}", project.find()?.types(&name)?),
        Command::Sources { project, json } => {
            let sources = project.find()?.sources()?;
            if json {
                let list: Vec<_> = sources.iter().map(|s| serde_json::json!({ "file": s.file, "package": s.package, "uses": s.uses() })).collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
            } else {
                for source in &sources {
                    println!("{}  {}", source.file, source.package);
                }
            }
        }
        Command::Check { ops: Some(ops), .. } => {
            let text = std::fs::read_to_string(&ops).with_context(|| format!("reading {}", ops.display()))?;
            let doc = ops::Document::parse(&text).with_context(|| format!("checking {}", ops.display()))?;
            println!("{}: {} ops, ok", ops.display(), doc.ops.len());
        }
        Command::Check { project, json, ops: None } => report(project.find().and_then(|p| p.check()), json)?,
        Command::Build { out_dir, project, json } => {
            let built = project.find().and_then(|p| {
                let compiled = p.compile()?;
                compiled.write(&out_dir)?;
                Ok(compiled.check)
            });
            report(built, json)?
        }
        Command::Lift { inputs, project, report, graphs } => lift(&inputs, &project.find()?, report.as_deref(), graphs.as_deref())?,
        Command::Lsp => lsp::run()?,
    }
    Ok(())
}
