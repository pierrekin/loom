//! An Unreal project's Loom sources: every `.lm` under `Content`, each built into the Blueprint or
//! enum beside it, against the types the plugin last saved. The plugin asks for the sources with
//! `loom sources` and compiles them with `loom build`, and `loom check` and `loom types` read the
//! project the same way, without Unreal.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Serialize;
use serde_json::Value;

use crate::{config, lower, ops, syntax, types};

pub struct Project {
    pub root: PathBuf,
}

pub struct Source {
    /// The full path.
    pub path: PathBuf,
    /// Relative to the project, as errors name it.
    pub file: String,
    /// Where its Blueprint or enum must be: the file's own place under /Game.
    pub package: String,
}

impl Source {
    /// The folders it uses, for whatever loads the types to load before building it. A source that
    /// doesn't parse uses none, and building it says why.
    pub fn uses(&self) -> Vec<String> {
        syntax::parse_file(&self.path).map(|source| source.uses()).unwrap_or_default()
    }
}

/// What is wrong with a project's sources, and where. The fields are those of the plugin's report.
#[derive(Serialize)]
pub struct Error {
    pub file: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<u32>,
    pub message: String,
}

impl Error {
    pub fn new(file: &str, message: impl Into<String>) -> Error {
        Error { file: file.to_string(), line: None, column: None, message: message.into() }
    }

    /// From the compiler's own error, whose message starts with its place, `4:18: ...`, when it
    /// has one.
    fn from_compiler(file: &str, error: &anyhow::Error) -> Error {
        let text = format!("{error:#}");
        let mut parts = text.splitn(3, ':');
        if let (Some(line), Some(column), Some(message)) = (parts.next(), parts.next(), parts.next()) {
            if let (Ok(line), Ok(column)) = (line.parse(), column.parse()) {
                return Error { file: file.to_string(), line: Some(line), column: Some(column), message: message.trim_start().to_string() };
            }
        }
        Error::new(file, text)
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if !self.file.is_empty() {
            write!(f, "{}:", self.file)?;
            if let (Some(line), Some(column)) = (self.line, self.column) {
                write!(f, "{line}:{column}:")?;
            }
            write!(f, " ")?;
        }
        write!(f, "{}", self.message)
    }
}

#[derive(Serialize)]
pub struct Check {
    pub ok: bool,
    pub sources: usize,
    pub errors: Vec<Error>,
    /// Names and paths the compile looked up as types and the types don't have, when it failed:
    /// what the plugin may load, save in the types and compile again with.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
}

/// A compile of every source: what is wrong, or when nothing is, each asset's ops.
pub struct Compiled {
    pub check: Check,
    /// Each Blueprint's or enum's name, its class or enum, and its ops.
    pub blueprints: Vec<(String, String, ops::Document)>,
}

impl Compiled {
    /// Writes each Blueprint's build plan to a file named after its package, which no other
    /// Blueprint shares: `/Game/X/BP_A` to `Game/X/BP_A.json`. Then `build.json`: the version of
    /// Loom that made them, and those files in the order to apply them. Nothing is written when
    /// there is
    /// nothing to build.
    pub fn write(&self, out_dir: &Path) -> Result<()> {
        if self.blueprints.is_empty() {
            return Ok(());
        }
        let file_of = |class: &str| {
            let package = class.split_once('.').map_or(class, |(package, _)| package);
            format!("{}.json", package.trim_start_matches('/'))
        };
        let docs: Vec<(&str, String)> = self.blueprints.iter().map(|(_, class, doc)| (class.as_str(), doc.to_json())).collect();
        for (class, ops) in &docs {
            let out = out_dir.join(file_of(class));
            std::fs::create_dir_all(out.parent().unwrap())?;
            std::fs::write(&out, ops.clone() + "\n").with_context(|| format!("writing {}", out.display()))?;
        }

        // A Blueprint uses another, or an enum, when its ops name the other's class or the enum.
        // Each is applied after those it uses, since its nodes refer to them.
        let mut order: Vec<String> = Vec::new();
        let mut done: Vec<&str> = Vec::new();
        while done.len() < docs.len() {
            let next = docs.iter().find(|(class, ops)| {
                !done.contains(class) && docs.iter().all(|(other, _)| other == class || done.contains(other) || !ops.contains(*other))
            });
            if let Some((class, _)) = next {
                done.push(class);
                order.push(file_of(class));
                continue;
            }
            // Blueprints that use each other, as the editor lets them, are built in steps, as
            // the editor makes them: each class first, then each one's members, which may be of
            // the others' classes, and only then each one's graphs, which may use the others'
            // members. Whatever uses them is built with them.
            let left: Vec<usize> = (0..docs.len()).filter(|&i| !done.contains(&docs[i].0)).collect();
            let (blueprints, others): (Vec<usize>, Vec<usize>) = left.iter().partition(|&&i| matches!(self.blueprints[i].2.ops.first(), Some(ops::Op::Blueprint { .. })));
            for (step, keep) in [("class", declares_class as fn(&ops::Op) -> bool), ("members", declares_member)] {
                for &i in &blueprints {
                    let (class, doc) = (&docs[i].0, &self.blueprints[i].2);
                    let part = ops::Document { version: doc.version, ops: doc.ops.iter().filter(|op| keep(op)).cloned().collect() };
                    let file = file_of(class).replace(".json", &format!(".{step}.json"));
                    let out = out_dir.join(&file);
                    std::fs::write(&out, part.to_json() + "\n").with_context(|| format!("writing {}", out.display()))?;
                    order.push(file);
                }
                if step == "class" {
                    order.extend(others.iter().map(|&i| file_of(docs[i].0)));
                }
            }
            order.extend(blueprints.iter().map(|&i| file_of(docs[i].0)));
            done.extend(left.iter().map(|&i| docs[i].0));
        }
        let manifest = serde_json::json!({
            "version": env!("CARGO_PKG_VERSION"),
            "order": order,
        });
        std::fs::write(out_dir.join("build.json"), serde_json::to_string_pretty(&manifest)? + "\n")?;
        Ok(())
    }
}

/// The ops that make a Blueprint's class and nothing in it, for the first step of building
/// Blueprints that use each other.
fn declares_class(op: &ops::Op) -> bool {
    matches!(op, ops::Op::Blueprint { .. } | ops::Op::Compile | ops::Op::Save)
}

/// The ops that make a Blueprint's members, which others' graphs may use, without its graphs. A
/// custom event's node is one, since it makes the function another's call of the event is made
/// from.
fn declares_member(op: &ops::Op) -> bool {
    declares_class(op)
        || matches!(
            op,
            ops::Op::Implement { .. } | ops::Op::Widget { .. } | ops::Op::Variable { .. } | ops::Op::Component { .. } | ops::Op::Dispatcher { .. } | ops::Op::Function { .. }
                | ops::Op::Node { kind: ops::NodeKind::CustomEvent { .. }, .. }
        )
}

impl Check {
    pub fn text(&self) -> String {
        let mut out: String = self.errors.iter().map(|e| format!("{e}\n")).collect();
        out += &match (self.ok, self.sources, self.errors.len()) {
            (true, 1, _) => "1 source, ok\n".to_string(),
            (true, n, _) => format!("{n} sources, ok\n"),
            (false, _, 1) => "1 error\n".to_string(),
            (false, _, n) => format!("{n} errors\n"),
        };
        out
    }
}

impl Project {
    /// The project holding a folder: the nearest folder up from it with a .uproject. The folder's
    /// symlinks are not followed, so a source a project's Content links to is that project's.
    pub fn find(from: &Path) -> Result<Project> {
        let from = std::path::absolute(from).with_context(|| format!("reading {}", from.display()))?;
        for dir in from.ancestors() {
            let has_uproject = std::fs::read_dir(dir)
                .with_context(|| format!("reading {}", dir.display()))?
                .any(|entry| entry.is_ok_and(|e| e.path().extension().is_some_and(|x| x == "uproject")));
            if has_uproject {
                return Ok(Project { root: dir.to_path_buf() });
            }
        }
        bail!("{} is not in an Unreal project: no folder up from it has a .uproject", from.display())
    }

    /// The types the plugin saved at its last build: the project's classes, structs and enums,
    /// without the Blueprints its own sources build.
    pub fn types_path(&self) -> PathBuf {
        self.root.join("Intermediate/Loom/types.json")
    }

    /// The project's Loom settings from `loom.json` (and optional `loom.local.json`).
    pub fn config(&self) -> Result<config::ProjectConfig> {
        config::ProjectConfig::load(&self.root)
    }

    /// The types the plugin saved, read, with `loom.json` instancing rules applied if configured.
    pub fn type_db(&self) -> Result<types::TypeDb> {
        let mut db = types::TypeDb::parse(&self.types_text()?)
            .with_context(|| format!("reading {}", self.types_path().display()))?;
        if let Some(instancing) = self.config()?.instancing {
            db.apply_instancing(instancing.allow, instancing.deny);
        }
        Ok(db)
    }

    fn types_text(&self) -> Result<String> {
        let path = self.types_path();
        match std::fs::read_to_string(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => bail!(
                "no types yet: the Loom plugin saves them to {} when it builds, and this project hasn't built. \
                 Build it once: with the project open in the editor, choose Tools › Rebuild All Blueprints, \
                 or run UnrealEditor-Cmd \"{}\" -run=LoomBuild -unattended -nullrhi, from the engine the project uses",
                path.display(),
                self.uproject()?.display()
            ),
            read => read.with_context(|| format!("reading {}", path.display())),
        }
    }

    /// The project's .uproject file.
    fn uproject(&self) -> Result<PathBuf> {
        for entry in std::fs::read_dir(&self.root).with_context(|| format!("reading {}", self.root.display()))? {
            let path = entry?.path();
            if path.extension().is_some_and(|x| x == "uproject") {
                return Ok(path);
            }
        }
        bail!("{} has no .uproject", self.root.display())
    }

    /// Every `.lm` under the project's configured content roots (defaulting to `/Game`, i.e.
    /// `Content`), in order, excluding any configured `exclude` prefixes.
    pub fn sources(&self) -> Result<Vec<Source>> {
        let (scan_roots, excludes) = self.config()?.resolve(&self.root)?;
        let mut sources = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for root in scan_roots {
            if !root.dir.is_dir() {
                continue;
            }
            let mut found = Vec::new();
            find_sources(&root.dir, &mut found)?;
            for path in found {
                if !seen.insert(path.clone()) {
                    continue;
                }
                let relative = path
                    .strip_prefix(&root.mount.content_dir)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                let package = format!("{}/{}", root.mount.name, relative.strip_suffix(".lm").unwrap());
                if excludes.iter().any(|excl| config::package_is_under(&package, excl)) {
                    continue;
                }
                let file = format!("{}/{relative}", root.mount.rel_content_dir);
                sources.push(Source { file, package, path });
            }
        }
        sources.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(sources)
    }

    /// Compiles every source, writing nothing.
    pub fn check(&self) -> Result<Check> {
        Ok(self.compile()?.check)
    }

    /// Compiles every source as [`Project::compile_with`] does, writing nothing.
    pub fn check_with(&self, unsaved: &HashMap<PathBuf, String>) -> Result<Check> {
        Ok(self.compile_with(unsaved)?.check)
    }

    /// Compiles every source, each into the Blueprint beside it. The ops name each source as the
    /// project does, `Content/...`.
    pub fn compile(&self) -> Result<Compiled> {
        self.compile_with(&HashMap::new())
    }

    /// Compiles every source as [`Project::compile`] does, but takes the text of a source whose
    /// full path, as [`Project::sources`] gives it, is in `unsaved` from there rather than from
    /// the file: an editor's text that isn't saved yet.
    pub fn compile_with(&self, unsaved: &HashMap<PathBuf, String>) -> Result<Compiled> {
        let sources = self.sources()?;
        let mut errors = Vec::new();
        let mut blueprints = Vec::new();
        let finish = |errors: Vec<Error>, blueprints, missing: Vec<String>| {
            let ok = errors.is_empty();
            let check = Check { ok, sources: sources.len(), errors, missing: if ok { Vec::new() } else { missing } };
            Ok(Compiled { blueprints: if check.ok { blueprints } else { Vec::new() }, check })
        };
        if sources.is_empty() {
            return finish(errors, blueprints, Vec::new());
        }
        let mut db = self.type_db()?;

        let mut files = Vec::new();
        for source in &sources {
            let parsed = match unsaved.get(&source.path) {
                Some(text) => syntax::parse_text(text, &source.path),
                None => syntax::parse_file(&source.path),
            };
            match parsed {
                Ok(file) if file.path() != source.package => errors.push(Error {
                    line: Some(1),
                    column: Some(1),
                    ..Error::new(
                        &source.file,
                        format!(
                            "its header says the {} is at {}, but the file is at {}; a source must be beside what it builds",
                            file.kind(),
                            file.path(),
                            source.package
                        ),
                    )
                }),
                Ok(file) => files.push((source, file)),
                Err(error) => errors.push(Error::from_compiler(&source.file, &error)),
            }
        }
        // Each source is declared to the others, so all of them must have parsed.
        if !errors.is_empty() {
            return finish(errors, blueprints, db.missing());
        }
        let parsed: Vec<syntax::Source> = files.iter().map(|(_, f)| f.clone()).collect();
        if let Err(declare) = lower::declare(&parsed, &mut db) {
            return finish(vec![Error::from_compiler(&files[declare.file].0.file, &declare.error)], blueprints, db.missing());
        }
        for (source, file) in &files {
            match lower::lower_source(file, &source.file, &db).and_then(|doc| Ok((lower::asset_path(file)?, doc))) {
                Ok((class, doc)) => blueprints.push((file.name().to_string(), class, doc)),
                Err(error) => errors.push(Error::from_compiler(&source.file, &error)),
            }
        }
        let missing = db.missing();
        finish(errors, blueprints, missing)
    }

    /// What the project's types say about a class, struct or enum, by its name or path, or a
    /// function, as `Class.Function`.
    pub fn types(&self, name: &str) -> Result<String> {
        lookup(&self.types_dump()?, name)
    }

    /// The types the plugin saved, read whole, for [`lookup`] to look up many names in.
    pub fn types_dump(&self) -> Result<Value> {
        serde_json::from_str(&self.types_text()?).with_context(|| format!("reading {}", self.types_path().display()))
    }
}

fn find_sources(dir: &Path, found: &mut Vec<PathBuf>) -> Result<()> {
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_dir() {
            find_sources(&path, found)?;
        } else if path.extension().is_some_and(|e| e == "lm") {
            found.push(path);
        }
    }
    Ok(())
}

/// The name source calls a type by: a Blueprint's class, /Game/X/Name.Name_C, by its Blueprint's.
fn short_name(path: &str) -> &str {
    let Some((package, name)) = path.rsplit_once('.') else { return path };
    let asset = package.rsplit('/').next().unwrap_or(package);
    name.strip_suffix("_C").filter(|stem| *stem == asset).unwrap_or(name)
}

const KINDS: [(&str, &str); 3] = [("classes", "class"), ("structs", "struct"), ("enums", "enum")];

/// What [`Project::types`] says about a name, in types already read.
pub fn lookup(dump: &Value, name: &str) -> Result<String> {
    let entries = |kind: &str| dump[kind].as_object().into_iter().flatten();
    let matches = |path: &str| path == name || short_name(path).eq_ignore_ascii_case(name);

    let mut out = String::new();
    for (kind, label) in KINDS {
        for (path, entry) in entries(kind).filter(|(path, _)| matches(path)) {
            out += &format!("{label} {path}");
            if kind == "classes" {
                let mut chain = Vec::new();
                let mut next = entry["super"].as_str();
                while let Some(parent) = next {
                    chain.push(short_name(parent));
                    next = dump["classes"][parent]["super"].as_str();
                }
                if !chain.is_empty() {
                    out += &format!(" : {}", chain.join(" : "));
                }
            }
            out += &format!("\n{}\n\n", serde_json::to_string_pretty(entry)?);
        }
    }

    // Class.Function, looked for in the class and then each class it derives from.
    if let Some((class, function)) = name.rsplit_once('.').filter(|_| !name.starts_with('/')) {
        for (path, _) in entries("classes").filter(|(path, _)| short_name(path).eq_ignore_ascii_case(class)) {
            let mut next = Some(path.as_str());
            while let Some(owner) = next {
                let found = dump["classes"][owner]["functions"].as_object().into_iter().flatten()
                    .find(|(name, _)| name.eq_ignore_ascii_case(function));
                if let Some((function, entry)) = found {
                    out += &format!("function {owner}.{function}\n{}\n\n", serde_json::to_string_pretty(entry)?);
                    break;
                }
                next = dump["classes"][owner]["super"].as_str();
            }
        }
    }

    if out.is_empty() {
        let wanted = name.to_lowercase();
        let mut similar: Vec<&str> = KINDS
            .iter()
            .flat_map(|(kind, _)| entries(kind).map(|(path, _)| short_name(path)))
            .filter(|short| short.to_lowercase().contains(&wanted))
            .collect();
        similar.sort();
        similar.dedup();
        if similar.is_empty() {
            bail!("the project's types have nothing named {name}");
        }
        let more = similar.len().saturating_sub(20);
        similar.truncate(20);
        let mut list = similar.join(", ");
        if more > 0 {
            list += &format!(", and {more} more");
        }
        bail!("the project's types have nothing named {name}; names that hold it: {list}");
    }
    Ok(out.trim_end().to_string() + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dump() -> Value {
        serde_json::from_str(crate::fixtures::engine()).unwrap()
    }

    #[test]
    fn looks_up_a_class_by_its_short_name() {
        let text = lookup(&dump(), "actor").unwrap();
        assert!(text.starts_with("class /Script/Engine.Actor : Object"), "{text}");
    }

    #[test]
    fn looks_up_an_inherited_function() {
        let text = lookup(&dump(), "Pawn.K2_DestroyActor").unwrap();
        assert!(text.starts_with("function /Script/Engine.Actor.K2_DestroyActor"), "{text}");
    }

    #[test]
    fn suggests_names_that_hold_what_was_asked() {
        let error = lookup(&dump(), "DestroyAct").unwrap_err().to_string();
        assert!(error.contains("nothing named DestroyAct"), "{error}");
    }

    #[test]
    fn counts_errors() {
        let check = |n| Check { ok: n == 0, sources: 2, errors: (0..n).map(|_| Error::new("", "wrong")).collect(), missing: Vec::new() };
        assert!(check(1).text().ends_with("\n1 error\n"));
        assert!(check(2).text().ends_with("\n2 errors\n"));
        assert!(check(0).text().ends_with("2 sources, ok\n"));
    }

    #[test]
    fn a_project_without_types_says_how_to_build_it() {
        let project = project("untyped", &[]);
        std::fs::remove_file(project.types_path()).unwrap();
        let error = format!("{:#}", project.type_db().err().unwrap());
        let uproject = project.root.join("Test.uproject");
        assert!(error.contains("Tools › Rebuild All Blueprints"), "{error}");
        assert!(error.contains(&format!(r#"UnrealEditor-Cmd "{}" -run=LoomBuild"#, uproject.display())), "{error}");
        assert!(!error.contains("No such file"), "{error}");
    }

    /// A project on disk with the test types and these sources, by their paths under Content.
    fn project(name: &str, sources: &[(&str, &str)]) -> Project {
        let root = std::env::temp_dir().join(format!("loom-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("Intermediate/Loom")).unwrap();
        std::fs::write(root.join("Test.uproject"), "{}").unwrap();
        std::fs::write(root.join("Intermediate/Loom/types.json"), crate::fixtures::SMALL).unwrap();
        for (path, text) in sources {
            let file = root.join("Content").join(path);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, text).unwrap();
        }
        Project { root }
    }

    #[cfg(unix)]
    #[test]
    fn a_source_linked_into_content_belongs_to_the_project() {
        let project = project("linked", &[]);
        let outside = std::env::temp_dir().join(format!("loom-test-linked-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("BP_A.lm"), "blueprint BP_A : Actor at /Game/Linked/BP_A\n").unwrap();
        std::fs::create_dir_all(project.root.join("Content")).unwrap();
        std::os::unix::fs::symlink(&outside, project.root.join("Content/Linked")).unwrap();
        let found = Project::find(&project.root.join("Content/Linked")).unwrap();
        assert_eq!(found.root, project.root);
        assert!(Project::find(&outside).is_err());
    }

    #[test]
    fn an_ambiguous_name_is_an_error_of_the_source_that_wrote_it() {
        let project = project("ambiguous", &[
            ("One/BP_A.lm", "blueprint BP_A : Actor at /Game/One/BP_A\n"),
            ("Two/BP_A.lm", "blueprint BP_A : Actor at /Game/Two/BP_A\n"),
            ("Three/BP_Other.lm", "blueprint BP_Other : Actor at /Game/Three/BP_Other\nvar Thing: BP_A\n"),
        ]);
        let check = project.check().unwrap();
        let _ = std::fs::remove_dir_all(&project.root);
        assert_eq!(check.errors.len(), 1, "{}", check.text());
        assert_eq!(check.errors[0].file, "Content/Three/BP_Other.lm", "{}", check.text());
        assert!(check.errors[0].message.contains("BP_A is ambiguous"), "{}", check.text());
    }

    #[test]
    fn a_source_lists_the_folders_it_uses() {
        let project = project("uses", &[
            ("X/BP_A.lm", "blueprint BP_A : Actor at /Game/X/BP_A\nuse /Game/Lib\nuse /Game/Shop/Items\n"),
            ("X/BP_B.lm", "blueprint BP_B : Actor at /Game/X/BP_B\nvar\n"),
        ]);
        let uses: Vec<Vec<String>> = project.sources().unwrap().iter().map(Source::uses).collect();
        let _ = std::fs::remove_dir_all(&project.root);
        assert_eq!(uses, [vec!["/Game/Lib".to_string(), "/Game/Shop/Items".to_string()], vec![]]);
    }

    #[test]
    fn a_failed_check_names_the_types_it_could_not_find() {
        let project = project("missing", &[
            ("X/BP_A.lm", "blueprint BP_A : Actor at /Game/X/BP_A\nvar Row: HudQuestEntry\n"),
        ]);
        let check = project.check().unwrap();
        let _ = std::fs::remove_dir_all(&project.root);
        assert!(!check.ok);
        assert!(check.missing.contains(&"HudQuestEntry".to_string()), "{:?}", check.missing);
    }

    #[test]
    fn blueprints_that_use_each_other_are_built_in_steps() {
        // Each class first, then each one's members, then each one's graphs.
        let project = project("cycle", &[
            ("X/BP_A.lm", "blueprint BP_A : Actor at /Game/X/BP_A\nvar Other: BP_B\n"),
            ("X/BP_B.lm", "blueprint BP_B : Actor at /Game/X/BP_B\nvar Other: BP_A\n"),
            ("X/BP_C.lm", "blueprint BP_C : Actor at /Game/X/BP_C\n"),
        ]);
        let compiled = project.compile().unwrap();
        assert!(compiled.check.ok, "{}", compiled.check.text());
        let out = project.root.join("ops");
        compiled.write(&out).unwrap();
        let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join("build.json")).unwrap()).unwrap();
        let order: Vec<String> = manifest["order"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
        let class_step = std::fs::read_to_string(out.join("Game/X/BP_A.class.json")).unwrap();
        let members_step = std::fs::read_to_string(out.join("Game/X/BP_A.members.json")).unwrap();
        let _ = std::fs::remove_dir_all(&project.root);
        let at = |file: &str| order.iter().position(|f| f == file).unwrap_or_else(|| panic!("{file} not in {order:?}"));
        for step in ["class", "members"] {
            for other in ["BP_A", "BP_B"] {
                assert!(at(&format!("Game/X/{other}.{step}.json")) < at("Game/X/BP_A.json"), "{order:?}");
            }
        }
        assert!(at("Game/X/BP_A.class.json") < at("Game/X/BP_B.members.json"), "{order:?}");
        assert!(!order.iter().any(|f| f.starts_with("Game/X/BP_C.c") || f.starts_with("Game/X/BP_C.m")), "{order:?}");
        assert!(!class_step.contains("\"variable\""), "{class_step}");
        assert!(members_step.contains("\"variable\""), "{members_step}");
    }

    #[test]
    fn a_custom_event_is_a_member_of_blueprints_that_use_each_other() {
        // Its node makes the function the other's graphs call, so it is there before they are built.
        let project = project("cycle-event", &[
            ("X/BP_A.lm", "blueprint BP_A : Actor at /Game/X/BP_A\nvar Other: BP_B\nevent Told(n: int) {\n}\nfn Tell() {\n    Other.Heard()\n}\n"),
            ("X/BP_B.lm", "blueprint BP_B : Actor at /Game/X/BP_B\nvar Other: BP_A\nevent Heard() {\n    Other.Told(1)\n}\n"),
        ]);
        let compiled = project.compile().unwrap();
        assert!(compiled.check.ok, "{}", compiled.check.text());
        let out = project.root.join("ops");
        compiled.write(&out).unwrap();
        let members_step = std::fs::read_to_string(out.join("Game/X/BP_B.members.json")).unwrap();
        let _ = std::fs::remove_dir_all(&project.root);
        assert!(members_step.contains("\"custom_event\""), "{members_step}");
        assert!(!members_step.contains("\"call\""), "{members_step}");
    }

    #[test]
    fn blueprints_of_one_name_are_written_and_ordered_apart() {
        let project = project("write", &[
            ("One/BP_A.lm", "blueprint BP_A : Actor at /Game/One/BP_A\n"),
            ("One/BP_B.lm", "blueprint BP_B : Actor at /Game/One/BP_B\nvar Thing: BP_A\n"),
            ("Two/BP_A.lm", "blueprint BP_A : Actor at /Game/Two/BP_A\n"),
        ]);
        let compiled = project.compile().unwrap();
        assert!(compiled.check.ok, "{}", compiled.check.text());
        let out = project.root.join("ops");
        compiled.write(&out).unwrap();
        let manifest: Value = serde_json::from_str(&std::fs::read_to_string(out.join("build.json")).unwrap()).unwrap();
        let order: Vec<&str> = manifest["order"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
        let files: Vec<bool> = order.iter().map(|f| out.join(f).exists()).collect();
        let _ = std::fs::remove_dir_all(&project.root);
        assert_eq!(order.len(), 3, "{order:?}");
        assert!(files.iter().all(|f| *f), "{order:?}");
        let at = |file: &str| order.iter().position(|f| *f == file).unwrap_or_else(|| panic!("{file} not in {order:?}"));
        assert!(at("Game/One/BP_A.json") < at("Game/One/BP_B.json"), "{order:?}");
        at("Game/Two/BP_A.json");
    }

    #[test]
    fn unsaved_text_is_compiled_in_place_of_the_file() {
        let project = project("unsaved", &[
            ("X/BP_A.lm", "blueprint BP_A : Actor at /Game/X/BP_A\nvar Count: int\n"),
            ("X/BP_B.lm", "blueprint BP_B : Actor at /Game/X/BP_B\nvar Other: BP_A\n"),
        ]);
        let a = project.root.join("Content/X/BP_A.lm");
        let broken = HashMap::from([(a.clone(), "blueprint BP_A : Actor at /Game/X/BP_A\nvar Count int\n".to_string())]);
        let with_broken = project.check_with(&broken);
        let fixed = HashMap::from([(a.clone(), "blueprint BP_A : Actor at /Game/X/BP_A\nvar Count: float\n".to_string())]);
        let with_fixed = project.check_with(&fixed);
        let on_disk = project.check().unwrap();
        let _ = std::fs::remove_dir_all(&project.root);

        let check = with_broken.unwrap();
        assert_eq!(check.errors.len(), 1, "{}", check.text());
        let error = &check.errors[0];
        assert_eq!((error.file.as_str(), error.line, error.column), ("Content/X/BP_A.lm", Some(2), Some(11)), "{}", check.text());
        assert!(with_fixed.unwrap().ok);
        assert!(on_disk.ok, "{}", on_disk.text());
    }

    #[test]
    fn reads_an_error_place() {
        let error = Error::from_compiler("Content/A.lm", &anyhow::anyhow!("4:18: expected a name, found '('"));
        assert_eq!(error.to_string(), "Content/A.lm:4:18: expected a name, found '('");
    }

    #[test]
    fn loom_json_discovers_plugin_content_roots_and_respects_excludes() {
        let project = project("plugin-roots", &[
            ("Mods/BP_GameMod.lm", "blueprint BP_GameMod : Actor at /Game/Mods/BP_GameMod\n"),
            ("Ignored/BP_Stub.lm", "blueprint BP_Stub : Actor at /Game/Ignored/BP_Stub\n"),
        ]);
        // Two content plugins + one code-only stub plugin with no Content directory.
        let mod_a = project.root.join("Plugins/ModA");
        std::fs::create_dir_all(mod_a.join("Content/Blueprints")).unwrap();
        std::fs::write(mod_a.join("ModA.uplugin"), "{}").unwrap();
        std::fs::write(
            mod_a.join("Content/Blueprints/BP_A.lm"),
            "blueprint BP_A : Actor at /ModA/Blueprints/BP_A\n",
        )
        .unwrap();

        let lib = project.root.join("Plugins/SN2ModLib");
        std::fs::create_dir_all(lib.join("Content")).unwrap();
        std::fs::write(lib.join("SN2ModLib.uplugin"), "{}").unwrap();
        std::fs::write(lib.join("Content/BP_Lib.lm"), "blueprint BP_Lib : Actor at /SN2ModLib/BP_Lib\n").unwrap();

        let stub = project.root.join("Plugins/UWEStub");
        std::fs::create_dir_all(&stub).unwrap();
        std::fs::write(stub.join("UWEStub.uplugin"), "{}").unwrap();

        std::fs::write(
            project.root.join("loom.json"),
            r#"{"roots": ["/Game/Mods", "Plugins/*/Content"], "exclude": ["Plugins/SN2ModLib/Content"]}"#,
        )
        .unwrap();

        let sources = project.sources().unwrap();
        let packages: Vec<&str> = sources.iter().map(|s| s.package.as_str()).collect();
        let files: Vec<&str> = sources.iter().map(|s| s.file.as_str()).collect();
        assert_eq!(packages, vec!["/Game/Mods/BP_GameMod", "/ModA/Blueprints/BP_A"]);
        assert_eq!(files, vec!["Content/Mods/BP_GameMod.lm", "Plugins/ModA/Content/Blueprints/BP_A.lm"]);

        // loom.local.json overrides roots per user without touching loom.json.
        std::fs::write(project.root.join("loom.local.json"), r#"{"roots": ["/ModA"]}"#).unwrap();
        let local_sources = project.sources().unwrap();
        let local_packages: Vec<&str> = local_sources.iter().map(|s| s.package.as_str()).collect();
        assert_eq!(local_packages, vec!["/ModA/Blueprints/BP_A"]);

        // package_to_source maps plugin packages to Plugins/<Name>/Content/...
        let (rel, abs) = config::package_to_source(&project.root, "/ModA/Blueprints/BP_A").unwrap();
        assert_eq!(rel, "Plugins/ModA/Content/Blueprints/BP_A.lm");
        assert_eq!(abs, mod_a.join("Content/Blueprints/BP_A.lm"));

        let check = project.check().unwrap();
        let _ = std::fs::remove_dir_all(&project.root);
        assert!(check.ok, "{}", check.text());
    }
}
