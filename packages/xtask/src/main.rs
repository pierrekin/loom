//! Tasks for working on Loom, run as `cargo xtask <task>`. Each works on an Unreal project, by
//! default the repo's own, `tests/project`, which holds no assets: the plugin is installed into it
//! and the examples are linked into it. The engine is `--engine`, else `$UE_ROOT`, else the
//! installed engine the project's `EngineAssociation` names.

use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand};
use serde_json::Value;

#[derive(Parser)]
#[command(about = "Tasks for working on Loom")]
struct Cli {
    #[command(subcommand)]
    task: Task,
}

#[derive(Subcommand)]
enum Task {
    /// Build the Loom plugin against the engine and install a copy of it into the project,
    /// carrying the working tree's loom and loom-mcp, with LoomInstall.json saying what it was
    /// built from. Refuses while an editor has the project open.
    Plugin {
        #[command(flatten)]
        target: Target,
        /// Also install LoomDev, the tools for working on Loom, which `inventory` needs.
        #[arg(long)]
        dev: bool,
        /// Only put loom and loom-mcp into the plugin already installed, leaving the plugin itself
        /// alone. The editor runs them afresh each time it needs them, so an open editor takes the
        /// new ones without being restarted.
        #[arg(long, conflicts_with = "dev")]
        programs: bool,
    },
    /// Build the Loom plugin against the engine as it's released for that engine, carrying
    /// release builds of loom and loom-mcp, into out/package/<the engine's BuildId>/, and describe
    /// it in package.json there. Links it into no project; `examples` and `demos` take it with
    /// --plugin.
    Package {
        #[command(flatten)]
        target: Target,
    },
    /// Build the examples into the project with LoomBuild, as any project's sources are built, and
    /// run each example's test.json with LoomTest. Then check an enum, a struct and a Blueprint
    /// made the editor's way: loom refuses to overwrite them, and uses the enum and the struct.
    Examples {
        #[command(flatten)]
        target: Target,
        /// A plugin to install into the project and test, such as one `package` made, instead of
        /// the one `plugin` installed.
        #[arg(long, value_name = "DIR")]
        plugin: Option<PathBuf>,
    },
    /// Build the Whiskerwood demos into a Whiskerwood mod kit project with LoomBuild, each where the
    /// kit keeps a mod, and run each demo's test.json with LoomTest.
    Demos {
        /// The mod kit project's folder.
        #[arg(long, value_name = "DIR")]
        project: PathBuf,
        /// The engine's root folder.
        #[arg(long, value_name = "DIR")]
        engine: Option<PathBuf>,
        /// A plugin to install into the project and test, such as one `package` made, instead of
        /// the one `plugin` installed.
        #[arg(long, value_name = "DIR")]
        plugin: Option<PathBuf>,
    },
    /// Build each demo as a player installs it, <Name>.pak and <Name>.uplugin, into
    /// out/demo-mods/<Name>/: built and tested as `demos` does, labelled, and cooked in a
    /// Whiskerwood mod kit project.
    DemoMods {
        /// The mod kit project's folder.
        #[arg(long, value_name = "DIR")]
        project: PathBuf,
        /// The engine's root folder.
        #[arg(long, value_name = "DIR")]
        engine: Option<PathBuf>,
    },
    /// List everything the editor offers that Loom may have to build or read back, every node kind
    /// with its pins and every native property, with LoomDev's LoomInventory, into
    /// out/<project>/inventory.json. The engine's node kinds, macros and component classes are
    /// also written to packages/loom/tests/inventory/engine-<version>.json, for the tests that run
    /// without Unreal.
    Inventory {
        #[command(flatten)]
        target: Target,
    },
    /// Build a Niagara component that overrides its system's data interface parameter from a
    /// source, and convert it back: the system is made with LoomDev's LoomNiagaraFixture, since no
    /// scripting can add a user parameter, so it needs `plugin --dev`.
    Niagara {
        #[command(flatten)]
        target: Target,
    },
    /// Remake packages/loom/tests/types/engine-<version>.json, the engine's own classes, structs
    /// and enums, from the test project, for the tests that run without Unreal.
    TestTypes {
        /// The engine's root folder.
        #[arg(long, value_name = "DIR")]
        engine: Option<PathBuf>,
    },
}

#[derive(clap::Args)]
struct Target {
    /// The Unreal project's folder. The repo's test project by default.
    #[arg(long, value_name = "DIR")]
    project: Option<PathBuf>,
    /// The engine's root folder.
    #[arg(long, value_name = "DIR")]
    engine: Option<PathBuf>,
}

#[cfg(target_os = "windows")]
mod platform {
    pub const NAME: &str = "Win64";
    pub const EXE: &str = ".exe";
    pub const EDITOR: &str = "Engine/Binaries/Win64/UnrealEditor-Cmd.exe";
    pub const UAT: &str = "Engine/Build/BatchFiles/RunUAT.bat";
    pub const BUILD: &str = "Engine/Build/BatchFiles/Build.bat";
    pub const PAK: &str = "Engine/Binaries/Win64/UnrealPak.exe";
    /// What a cook for this platform calls it in the names of its paks.
    pub const COOKED: &str = "Windows";
}
#[cfg(target_os = "macos")]
mod platform {
    pub const NAME: &str = "Mac";
    pub const EXE: &str = "";
    pub const EDITOR: &str = "Engine/Binaries/Mac/UnrealEditor.app/Contents/MacOS/UnrealEditor";
    pub const UAT: &str = "Engine/Build/BatchFiles/RunUAT.sh";
    pub const BUILD: &str = "Engine/Build/BatchFiles/Mac/Build.sh";
    pub const PAK: &str = "Engine/Binaries/Mac/UnrealPak";
    pub const COOKED: &str = "Mac";
}
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
mod platform {
    pub const NAME: &str = "Linux";
    pub const EXE: &str = "";
    pub const EDITOR: &str = "Engine/Binaries/Linux/UnrealEditor-Cmd";
    pub const UAT: &str = "Engine/Build/BatchFiles/RunUAT.sh";
    pub const BUILD: &str = "Engine/Build/BatchFiles/Linux/Build.sh";
    pub const PAK: &str = "Engine/Binaries/Linux/UnrealPak";
    pub const COOKED: &str = "Linux";
}

/// The programs the plugin carries.
const PROGRAMS: [&str; 2] = ["loom", "loom-mcp"];

/// The plugin's name: its folder in plugin/ and in a project's Plugins, and its descriptor's.
const PLUGIN: &str = "Loom";

/// The plugin's name before it was Loom, which an earlier install has as its folder.
const OLD_PLUGIN: &str = "LoomEditor";

fn repo() -> PathBuf {
    canonical(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).expect("the repo")
}

/// A path's canonical form, as a person types it. On Windows a canonical path starts `\\?\`,
/// which Unreal's tools can't read, so a drive path is given without it.
fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    let path = path.canonicalize()?;
    let drive = path.to_str().and_then(|p| p.strip_prefix(r"\\?\")).filter(|p| p.as_bytes().get(1) == Some(&b':'));
    Ok(drive.map(PathBuf::from).unwrap_or(path))
}

fn test_project() -> PathBuf {
    repo().join("tests/project")
}

/// A project, and the engine that opens it.
struct Unreal {
    engine: PathBuf,
    uproject: PathBuf,
}

impl Unreal {
    fn new(project: Option<PathBuf>, engine: Option<PathBuf>) -> Result<Unreal> {
        let dir = project.unwrap_or_else(test_project);
        let dir = canonical(&dir).with_context(|| format!("reading {}", dir.display()))?;
        let uprojects: Vec<PathBuf> = std::fs::read_dir(&dir)?
            .map(|entry| entry.map(|e| e.path()))
            .filter(|path| path.as_ref().is_ok_and(|p| p.extension().is_some_and(|x| x == "uproject")))
            .collect::<std::io::Result<_>>()?;
        let [uproject] = uprojects.as_slice() else {
            bail!("expected one .uproject in {}, found {}", dir.display(), uprojects.len())
        };
        let engine = match engine.or_else(|| std::env::var_os("UE_ROOT").map(PathBuf::from)) {
            Some(engine) => engine,
            None => find_engine(uproject)?,
        };
        if !engine.join(platform::EDITOR).exists() {
            bail!("{} is not a built engine: it has no {}", engine.display(), platform::EDITOR);
        }
        Ok(Unreal { engine, uproject: uproject.clone() })
    }

    fn project(&self) -> &Path {
        self.uproject.parent().unwrap()
    }

    /// A name for the project in out/, unique to its folder.
    fn project_slug(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        self.project().hash(&mut hasher);
        let name = self.project().file_name().unwrap().to_string_lossy();
        format!("{name}-{:08x}", hasher.finish() as u32)
    }

    /// A name for the project with its engine in out/, where the Blueprints it makes are. Each
    /// engine has its own, since an engine can't load what a newer one saved.
    fn slug(&self) -> String {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::hash::DefaultHasher::new();
        self.project().hash(&mut hasher);
        self.engine.hash(&mut hasher);
        let name = self.project().file_name().unwrap().to_string_lossy();
        format!("{name}-{:08x}", hasher.finish() as u32)
    }

    /// Runs one of the plugin's commandlets headless, and says what it reported of itself.
    /// Returns whether it succeeded; a run that wrote no report is an error.
    fn commandlet(&self, name: &str, out: &Path, args: &[String]) -> Result<bool> {
        if !self.project().join("Plugins").join(PLUGIN).exists() {
            bail!("{PLUGIN} is not in {}; run cargo xtask plugin", self.project().display());
        }
        let report = out.with_extension("report.json");
        let _ = std::fs::remove_file(&report);
        let mut args = args.to_vec();
        args.push(format!("-report={}", report.display()));
        let ok = self.commandlet_run(name, out, &args)?;
        if !report.exists() {
            bail!("{name} wrote no report; see {}", out.with_extension("log").display());
        }
        Ok(ok)
    }

    /// Runs a commandlet headless, logging to `out`.log, and says what it said of itself, its
    /// lines that start with its name. Runs on one project wait for each other, since two would
    /// write the same packages. Returns whether it succeeded.
    fn commandlet_run(&self, name: &str, out: &Path, args: &[String]) -> Result<bool> {
        let log = out.with_extension("log");
        std::fs::create_dir_all(out.parent().unwrap())?;
        let lock = File::create(repo().join(format!("out/.{}.lock", self.project_slug())))?;
        if lock.try_lock().is_err() {
            println!("another run is using {}; waiting", self.project().display());
            lock.lock()?;
        }
        println!("{name} on {} (log: {})", self.project().display(), log.display());
        let status = Command::new(self.engine.join(platform::EDITOR))
            .arg(&self.uproject)
            .arg(format!("-run={name}"))
            .args(args)
            .args(["-unattended", "-nosplash", "-nullrhi", "-nopause", "-stdout", "-NoLogTimes"])
            .stdout(File::create(&log)?)
            .stderr(File::create(&log)?)
            .status()
            .with_context(|| format!("running {}", self.engine.join(platform::EDITOR).display()))?;
        drop(lock);

        let text = std::fs::read_to_string(&log).unwrap_or_default();
        for line in text.lines() {
            let said = line.split_once(": ").map(|(_, rest)| rest);
            let said = said.and_then(|s| s.strip_prefix("Display: ").or_else(|| s.strip_prefix("Error: ")));
            if let Some(said) = said.filter(|s| s.starts_with(&format!("{name}:"))) {
                println!("{said}");
            }
        }
        if !status.success() {
            eprintln!("{name} exited with {status}; see {}", log.display());
        }
        Ok(status.success())
    }
}

/// The installed engine a project's EngineAssociation names: the one registered under that key, or
/// else the one engine of that version, installed by the Epic launcher or built from source and
/// registered. More than one of that version is an error, since which one is meant can't be told.
fn find_engine(uproject: &Path) -> Result<PathBuf> {
    let text = std::fs::read_to_string(uproject)?;
    let association = serde_json::from_str::<Value>(&text)?["EngineAssociation"].as_str().unwrap_or("").to_string();
    if association.is_empty() {
        bail!("{} names no engine; give one with --engine or UE_ROOT", uproject.display());
    }
    let registered = registered_engines();
    let mut found: Vec<PathBuf> = match registered.iter().find(|(key, _)| *key == association) {
        Some((_, path)) => vec![path.clone()],
        None => {
            let mut found = launcher_engines(&association);
            found.extend(registered.into_iter()
                .filter(|(_, path)| engine_version(path).as_deref() == Some(association.as_str()))
                .map(|(_, path)| path));
            found
        }
    };
    found.retain(|path| path.join(platform::EDITOR).exists());
    found.sort();
    found.dedup();
    match found.as_slice() {
        [engine] => {
            println!("engine: {}", engine.display());
            Ok(engine.clone())
        }
        [] => bail!(
            "no installed engine is {association}, which {} names; give one with --engine or UE_ROOT",
            uproject.display()
        ),
        many => bail!(
            "{} names {association}, and more than one installed engine is {association}:\n{}\ngive one with --engine or UE_ROOT",
            uproject.display(),
            many.iter().map(|path| format!("  {}", path.display())).collect::<Vec<_>>().join("\n")
        ),
    }
}

/// Engines the Epic launcher installed, by the version they are.
fn launcher_engines(version: &str) -> Vec<PathBuf> {
    let dat = if cfg!(target_os = "windows") {
        std::env::var_os("ProgramData").map(|d| PathBuf::from(d).join("Epic/UnrealEngineLauncher/LauncherInstalled.dat"))
    } else if cfg!(target_os = "macos") {
        Some(PathBuf::from("/Users/Shared/Epic Games/UnrealEngineLauncher/LauncherInstalled.dat"))
    } else {
        None
    };
    let Some(list) = dat.and_then(|d| std::fs::read_to_string(d).ok()).and_then(|t| serde_json::from_str::<Value>(&t).ok()) else {
        return Vec::new();
    };
    list["InstallationList"].as_array().into_iter().flatten()
        .filter(|entry| entry["AppName"].as_str() == Some(&format!("UE_{version}")))
        .filter_map(|entry| entry["InstallLocation"].as_str().map(PathBuf::from))
        .collect()
}

/// Engines built from source and registered in Install.ini, with their keys. Windows keeps these in
/// the registry instead, which this does not read.
fn registered_engines() -> Vec<(String, PathBuf)> {
    let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else { return Vec::new() };
    let ini = if cfg!(target_os = "macos") {
        home.join("Library/Application Support/Epic/UnrealEngine/Install.ini")
    } else {
        home.join(".config/Epic/UnrealEngine/Install.ini")
    };
    let Ok(text) = std::fs::read_to_string(ini) else { return Vec::new() };
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, path)| (key.trim().to_string(), PathBuf::from(path.trim())))
        .collect()
}

/// An engine's version, as `5.6`.
fn engine_version(engine: &Path) -> Option<String> {
    let text = std::fs::read_to_string(engine.join("Engine/Build/Build.version")).ok()?;
    let version: Value = serde_json::from_str(&text).ok()?;
    Some(format!("{}.{}", version["MajorVersion"].as_u64()?, version["MinorVersion"].as_u64()?))
}

/// What a demo cook targets. The game is a Windows build, so a mod's materials need its D3D
/// shaders. A Linux engine with the D3D shader format, as Whiskerwood's engines have, cooks for
/// Windows itself, as the kit's Cook & Install does, and stages without the project's targets,
/// which an installed engine can't build for Linux. Any other engine cooks for the host.
struct CookTarget {
    platform: &'static str,
    /// What the cook calls the platform in the names of its paks.
    cooked: &'static str,
    skip_staging_targets: bool,
}

impl CookTarget {
    fn for_engine(engine: &Path) -> CookTarget {
        let d3d = engine.join("Engine/Binaries/Linux/libUnrealEditor-ShaderFormatD3DLinux.so");
        if cfg!(target_os = "linux") && d3d.exists() {
            CookTarget { platform: "Win64", cooked: "Windows", skip_staging_targets: true }
        } else {
            CookTarget { platform: platform::NAME, cooked: platform::COOKED, skip_staging_targets: false }
        }
    }
}

/// An engine's full version, as `5.6.1`.
fn engine_full_version(engine: &Path) -> Option<String> {
    let text = std::fs::read_to_string(engine.join("Engine/Build/Build.version")).ok()?;
    let version: Value = serde_json::from_str(&text).ok()?;
    Some(format!("{}.{}.{}", version["MajorVersion"].as_u64()?, version["MinorVersion"].as_u64()?, version["PatchVersion"].as_u64()?))
}

/// Links `link` to `target`, replacing a link already there but nothing else.
fn link(target: &Path, link: &Path) -> Result<()> {
    if link.is_symlink() {
        if std::fs::read_link(link)? == target {
            return Ok(());
        }
        remove_link(link)?;
    } else if link.exists() {
        bail!("{} exists and is not a link; remove it by hand", link.display());
    }
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link)?;
    #[cfg(windows)]
    {
        let made = if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        };
        made.context("making a link, which Windows allows with Developer Mode on")?;
    }
    Ok(())
}

fn remove_link(link: &Path) -> Result<()> {
    // A link to a folder is removed as a folder on Windows, and as a file elsewhere.
    std::fs::remove_file(link).or_else(|_| std::fs::remove_dir(link))?;
    Ok(())
}

/// Builds the programs the plugin carries, as the working tree has them, as a release build or
/// not.
fn build_programs(release: bool) -> Result<()> {
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Command::new(cargo)
        .current_dir(repo())
        .args(["build", "--quiet", "--package", "loom-cli", "--package", "loom-mcp"])
        .args(if release { &["--release", "--locked"][..] } else { &[] })
        .status()?;
    if !status.success() {
        bail!("building loom and loom-mcp failed");
    }
    Ok(())
}

fn target_dir() -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR").map(PathBuf::from).unwrap_or_else(|| repo().join("target"))
}

/// Puts loom and loom-mcp into the plugin a project already has, without building the plugin and
/// without closing the editor. The editor runs both as programs of their own, each time it builds
/// or says how to connect an agent, so an open editor runs whichever is there at the time.
fn plugin_programs(unreal: &Unreal) -> Result<()> {
    build_programs(false)?;
    let binaries = unreal.project().join("Plugins").join(PLUGIN).join("Binaries/ThirdParty/Loom").join(platform::NAME);
    if !binaries.is_dir() {
        bail!("{} has no plugin installed; run `cargo xtask plugin` first", unreal.project().display());
    }
    for program in PROGRAMS {
        let file = format!("{program}{}", platform::EXE);
        // Written beside the old one and moved over it, so a run that starts midway through gets
        // one whole program or the other.
        let new = binaries.join(format!("{file}.new"));
        std::fs::copy(target_dir().join("debug").join(&file), &new)?;
        std::fs::rename(&new, binaries.join(&file))?;
    }
    println!("installed: {}", binaries.display());
    Ok(())
}

fn plugin(unreal: &Unreal, dev: bool) -> Result<()> {
    refuse_open_editor(unreal)?;
    build_programs(false)?;
    // Built in out/ and installed as a copy, so the project keeps working whatever happens to
    // out/, and has the plugin as a release installs it.
    let out = repo().join("out").join(unreal.slug()).join("plugin");
    let editor = out.join(PLUGIN);
    build_plugin(unreal, PLUGIN, &editor)?;
    let binaries = editor.join("Binaries/ThirdParty/Loom").join(platform::NAME);
    std::fs::create_dir_all(&binaries)?;
    for program in PROGRAMS {
        let file = format!("{program}{}", platform::EXE);
        std::fs::copy(target_dir().join("debug").join(&file), binaries.join(&file))?;
    }
    let stamp = working_tree_stamp(unreal, &editor)?;
    install_loom(unreal, &editor, &stamp)?;
    if dev {
        let dev = out.join("LoomDev");
        build_plugin(unreal, "LoomDev", &dev)?;
        install(unreal, &dev, "LoomDev", &stamp)?;
    } else {
        // An earlier LoomDev was built beside another Loom.
        remove_installed(&unreal.project().join("Plugins/LoomDev"))?;
    }
    Ok(())
}

/// What an install built from the working tree is: its commit, whether the tree had changes on top
/// of it, and the engine it was built for.
fn working_tree_stamp(unreal: &Unreal, plugin: &Path) -> Result<Value> {
    let git = |args: &[&str]| -> Result<String> {
        let output = Command::new("git").current_dir(repo()).args(args).output()?;
        if !output.status.success() {
            bail!("git {} failed", args.join(" "));
        }
        Ok(String::from_utf8(output.stdout)?.trim().to_string())
    };
    Ok(serde_json::json!({
        "commit": git(&["rev-parse", "HEAD"])?,
        "dirty": !git(&["status", "--porcelain"])?.is_empty(),
        "programs": "debug",
        "platform": platform::NAME,
        "build_id": read_build_id(&plugin.join("Binaries").join(platform::NAME))?,
        "engine_version": engine_full_version(&unreal.engine).context("the engine has no Build.version")?,
    }))
}

/// The file an installed plugin carries saying what it was built from, which also marks it as one
/// xtask installed and may replace.
const STAMP: &str = "LoomInstall.json";

/// Installs a built Loom plugin into the project, in place of the one xtask installed there before,
/// under either name: the old folder would load a second LoomEditor module beside the new one.
fn install_loom(unreal: &Unreal, plugin: &Path, stamp: &Value) -> Result<()> {
    refuse_open_editor(unreal)?;
    remove_installed(&unreal.project().join("Plugins").join(OLD_PLUGIN))?;
    rename_in_uproject(&unreal.uproject)?;
    install(unreal, plugin, PLUGIN, stamp)
}

/// Renames the old plugin to Loom where the project's descriptor enables it, since the editor
/// refuses to open a project that enables a plugin it cannot find.
fn rename_in_uproject(uproject: &Path) -> Result<()> {
    let names = |text: &str| -> Result<Vec<String>> {
        let descriptor: Value = serde_json::from_str(text).with_context(|| format!("reading {}", uproject.display()))?;
        Ok(descriptor["Plugins"].as_array().into_iter().flatten().filter_map(|p| p["Name"].as_str()).map(str::to_string).collect())
    };
    let text = std::fs::read_to_string(uproject)?;
    if !names(&text)?.iter().any(|name| name == OLD_PLUGIN) {
        return Ok(());
    }
    let renamed = text.replace(&format!("\"Name\": \"{OLD_PLUGIN}\""), &format!("\"Name\": \"{PLUGIN}\""));
    if names(&renamed)?.iter().any(|name| name == OLD_PLUGIN) {
        bail!("{} enables the plugin {OLD_PLUGIN}; rename it to {PLUGIN} by hand", uproject.display());
    }
    std::fs::write(uproject, renamed)?;
    println!("renamed the plugin {OLD_PLUGIN} to {PLUGIN} in {}", uproject.display());
    Ok(())
}

/// Copies a built plugin into the project's Plugins/<name>, with its stamp, in place of the one
/// xtask installed there before.
fn install(unreal: &Unreal, plugin: &Path, name: &str, stamp: &Value) -> Result<()> {
    refuse_open_editor(unreal)?;
    let to = unreal.project().join("Plugins").join(name);
    remove_installed(&to)?;
    copy_dir(plugin, &to)?;
    std::fs::write(to.join(STAMP), serde_json::to_string_pretty(stamp)? + "\n")?;
    println!("installed: {}", to.display());
    Ok(())
}

/// Removes a plugin xtask installed: a folder with its stamp, or a link from when installs were
/// links into out/. Anything else there is someone else's.
fn remove_installed(dir: &Path) -> Result<()> {
    if dir.is_symlink() {
        remove_link(dir)
    } else if dir.join(STAMP).exists() {
        Ok(std::fs::remove_dir_all(dir)?)
    } else if dir.exists() {
        bail!("{} was not installed by cargo xtask; remove it by hand", dir.display())
    } else {
        Ok(())
    }
}

fn copy_dir(from: &Path, to: &Path) -> Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let path = entry?.path();
        let target = to.join(path.file_name().unwrap());
        if path.is_dir() {
            copy_dir(&path, &target)?;
        } else {
            std::fs::copy(&path, &target)?;
        }
    }
    Ok(())
}

/// Fails while an editor or a commandlet has the project open, since installing would replace the
/// libraries it has loaded. Windows isn't asked: there the copy fails on its own, as an open
/// editor holds its libraries.
fn refuse_open_editor(unreal: &Unreal) -> Result<()> {
    if cfg!(windows) {
        return Ok(());
    }
    let ps = Command::new("ps").args(["axww", "-o", "args="]).output().context("running ps")?;
    let uproject = unreal.uproject.to_string_lossy();
    let open = String::from_utf8_lossy(&ps.stdout).lines().any(|l| l.contains("UnrealEditor") && l.contains(&*uproject));
    if open {
        bail!("an editor has {} open; close it first", unreal.uproject.display());
    }
    Ok(())
}

fn package(unreal: &Unreal) -> Result<()> {
    build_programs(true)?;
    let build_id = read_build_id(&unreal.engine.join("Engine/Binaries").join(platform::NAME))?;
    let dir = repo().join("out/package").join(&build_id);
    let out = dir.join(PLUGIN);
    build_plugin(unreal, PLUGIN, &out)?;
    let binaries = out.join("Binaries/ThirdParty/Loom").join(platform::NAME);
    std::fs::create_dir_all(&binaries)?;
    for program in PROGRAMS {
        let file = format!("{program}{}", platform::EXE);
        std::fs::copy(target_dir().join("release").join(&file), binaries.join(&file))?;
    }
    // The plugin's modules load only in an engine with the BuildId they were built with.
    let built = read_build_id(&out.join("Binaries").join(platform::NAME))?;
    if built != build_id {
        bail!("the plugin was built with BuildId {built}, but the engine's is {build_id}");
    }
    let log = std::fs::read_to_string(out.with_extension("log"))?;
    let toolchain = log.lines().map(str::trim).find(|l| l.starts_with("Using ") && l.contains("toolchain"))
        .context("the build's log names no toolchain")?;
    let commit = Command::new("git").current_dir(repo()).args(["rev-parse", "HEAD"]).output()?;
    let description = serde_json::json!({
        "loom": env!("CARGO_PKG_VERSION"),
        "commit": String::from_utf8(commit.stdout)?.trim(),
        "platform": platform::NAME,
        "build_id": build_id,
        "engine_version": engine_full_version(&unreal.engine).context("the engine has no Build.version")?,
        "toolchain": toolchain,
    });
    std::fs::write(dir.join("package.json"), serde_json::to_string_pretty(&description)? + "\n")?;
    println!("packaged for BuildId {build_id}: {}", dir.display());
    Ok(())
}

/// The BuildId of the modules in a Binaries/<platform> folder, which is the engine's when the
/// folder is the engine's own.
fn read_build_id(binaries: &Path) -> Result<String> {
    let path = binaries.join("UnrealEditor.modules");
    let text = std::fs::read_to_string(&path).with_context(|| format!("reading {}", path.display()))?;
    let modules: Value = serde_json::from_str(&text)?;
    Ok(modules["BuildId"].as_str().with_context(|| format!("{} has no BuildId", path.display()))?.to_string())
}

/// Builds one of the repo's plugins against the project's engine into `out`, as BuildPlugin
/// packages it, with no programs.
fn build_plugin(unreal: &Unreal, name: &str, out: &Path) -> Result<()> {
    if out.exists() {
        std::fs::remove_dir_all(out)?;
    }
    std::fs::create_dir_all(out.parent().unwrap())?;
    let log = out.with_extension("log");
    println!("building {name} with {} (log: {})", unreal.engine.display(), log.display());
    let status = Command::new(unreal.engine.join(platform::UAT))
        .arg("BuildPlugin")
        .arg(format!("-Plugin={}", repo().join(format!("plugin/{name}/{name}.uplugin")).display()))
        .arg(format!("-Package={}", out.display()))
        .arg(format!("-TargetPlatforms={}", platform::NAME))
        .arg("-Rocket")
        .stdout(File::create(&log)?)
        .stderr(File::create(&log)?)
        .status()?;
    if !status.success() {
        let text = std::fs::read_to_string(&log).unwrap_or_default();
        for line in text.lines().filter(|l| l.contains("error") || l.contains("FAILED")).take(30) {
            eprintln!("{line}");
        }
        bail!("building {name} failed; see {}", log.display());
    }
    // The packaged copy is the one the editor loads.
    for scratch in ["HostProject", "Intermediate"] {
        let _ = std::fs::remove_dir_all(out.join(scratch));
    }
    Ok(())
}

/// Installs a plugin into the project to be tested, in place of the one there, stamped with the
/// package.json `package` wrote beside it, if there is one.
fn use_plugin(unreal: &Unreal, plugin: &Path) -> Result<()> {
    let plugin = canonical(plugin).with_context(|| format!("reading {}", plugin.display()))?;
    if !plugin.join(format!("{PLUGIN}.uplugin")).exists() {
        bail!("{} is not the {PLUGIN} plugin: it has no {PLUGIN}.uplugin", plugin.display());
    }
    let package = plugin.parent().map(|dir| dir.join("package.json")).filter(|file| file.exists());
    let mut stamp = match package {
        Some(file) => serde_json::from_str(&std::fs::read_to_string(&file)?)?,
        None => serde_json::json!({}),
    };
    stamp["plugin"] = plugin.to_string_lossy().into();
    install_loom(unreal, &plugin, &stamp)?;
    // LoomDev was built beside another Loom.
    remove_installed(&unreal.project().join("Plugins/LoomDev"))?;
    println!("testing the plugin from {}", plugin.display());
    Ok(())
}

fn examples(unreal: &Unreal, plugin: Option<&Path>) -> Result<()> {
    if let Some(plugin) = plugin {
        use_plugin(unreal, plugin)?;
    }
    // Each example's files are linked into out/, which the project links as Content/Loom/Examples,
    // so each source sits beside its Blueprint and the Blueprints are made in out/.
    let out = repo().join("out").join(unreal.slug());
    // The checks after the examples start over each run, so none of their sources is left for the
    // examples' build.
    let foreign = out.join("foreign");
    let reorder = out.join("reorder");
    let tables = out.join("tables");
    for (dir, content) in [(&foreign, "Content/Loom/Foreign"), (&reorder, "Content/Loom/Reorder"), (&tables, "Content/Loom/Tables")] {
        if dir.exists() {
            std::fs::remove_dir_all(dir)?;
        }
        std::fs::create_dir_all(dir)?;
        link(dir, &unreal.project().join(content))?;
    }
    let content = out.join("examples");
    let mut tests = Vec::new();
    for example in sorted_dir(&repo().join("examples"))? {
        // Each example's folder starts as the example has it: its files linked, and nothing an
        // earlier run built or lifted there, since every example is built again.
        let dir = content.join(example.file_name().unwrap());
        if dir.exists() {
            for file in sorted_dir(&dir)? {
                if !file.is_symlink() {
                    std::fs::remove_file(&file)?;
                }
            }
        }
        link_files(&example, &dir)?;
        if example.join("test.json").exists() {
            tests.push(example.join("test.json"));
        }
    }
    link(&content, &unreal.project().join("Content/Loom/Examples"))?;
    make_tables(unreal, &out.join("tables-run"))?;
    // Every example is built again, so a change to how the plugin applies ops is tested even
    // before the version that records it changes.
    build_and_test(unreal, &out.join("examples-run"), true, plugin.is_none(), &tests)?;
    check_foreign(unreal, &foreign, &out.join("foreign-run"))?;
    check_reorder(unreal, &reorder, &out.join("reorder-run"))?;
    check_round_trip(unreal, &content, &out.join("round-trip-run"), &tests)
}

/// Converts every example's assets back to sources with LoomConvert, builds them all again from
/// those sources, and runs the examples' tests. It fails unless every asset converted, but for
/// those in round-trip.json, which must be refused as it says, and unless the build remade every
/// converted asset from its new source, so the tests run against what the round trip made. Then
/// it converts what the round trip built and fails unless each source comes back as the first
/// conversion wrote it: lifting what Loom built gives back the source it was built from.
fn check_round_trip(unreal: &Unreal, content: &Path, out: &Path, tests: &[PathBuf]) -> Result<()> {
    let result = round_trip(unreal, content, out, tests);
    // Pass or fail, each example's folder is left as the example has it.
    for example in sorted_dir(&repo().join("examples"))? {
        restore_example(&example, &content.join(example.file_name().unwrap()))?;
    }
    result
}

/// Links an example's files into its folder in out/, after taking out a source there that isn't a
/// link to one of them, as the round trip lifts.
fn restore_example(example: &Path, dir: &Path) -> Result<()> {
    if dir.exists() {
        for file in sorted_dir(dir)? {
            if !file.is_symlink() && file.extension().is_some_and(|e| e == "lm") {
                std::fs::remove_file(&file)?;
            }
        }
    }
    link_files(example, dir)
}

fn round_trip(unreal: &Unreal, content: &Path, out: &Path, tests: &[PathBuf]) -> Result<()> {
    let expected: Value = serde_json::from_str(include_str!("round-trip.json"))?;
    let expected = expected["refused"].as_object().context("round-trip.json has no refused")?;
    let mut assets = Vec::new();
    for dir in sorted_dir(content)? {
        let example = dir.file_name().unwrap().to_string_lossy().to_string();
        for file in sorted_dir(&dir)? {
            let name = file.file_name().unwrap().to_string_lossy().to_string();
            if name.ends_with(".lm") {
                remove_link(&file)?;
            } else if let Some(asset) = name.strip_suffix(".uasset") {
                assets.push(format!("/Game/Loom/Examples/{example}/{asset}"));
            }
        }
    }

    let convert = out.join("convert");
    unreal.commandlet("LoomConvert", &convert, &[format!("-assets={}", assets.join(","))])?;
    let report: Value = serde_json::from_str(&std::fs::read_to_string(convert.with_extension("report.json"))?)?;
    let list = |key: &str| report[key].as_array().cloned().unwrap_or_default();
    let mut wrong = Vec::new();
    for error in list("errors") {
        wrong.push(format!("error: {}", error.as_str().unwrap_or_default()));
    }
    let mut converted = std::collections::BTreeMap::new();
    for entry in list("converted") {
        converted.insert(entry["path"].as_str().unwrap_or_default().to_string(), entry["source"].as_str().unwrap_or_default().to_string());
    }
    let refused: std::collections::BTreeMap<String, String> = list("refused").iter()
        .map(|r| (r["path"].as_str().unwrap_or_default().to_string(), r["reason"].as_str().unwrap_or_default().to_string()))
        .collect();
    for asset in &assets {
        match (expected.get(asset).and_then(Value::as_str), converted.contains_key(asset), refused.get(asset)) {
            (None, true, None) => {}
            (Some(why), false, Some(reason)) if reason.contains(why) => {}
            (Some(why), _, reason) => wrong.push(format!("{asset} should be refused with \"{why}\", but {}", reason.map_or("wasn't".to_string(), |r| format!("was refused with \"{r}\"")))),
            (None, _, Some(reason)) => wrong.push(format!("{asset} was refused: {reason}")),
            (None, false, None) => wrong.push(format!("{asset} was not converted")),
        }
    }
    if !wrong.is_empty() {
        for line in &wrong {
            eprintln!("{line}");
        }
        bail!("the round trip did not convert the examples; see {}", convert.with_extension("report.json").display());
    }
    println!("converted {} of {} example assets, and refused the {} expected to be", converted.len(), assets.len(), expected.len());
    // What the first conversion wrote, which the build is made from and the second must give back.
    let mut first = std::collections::BTreeMap::new();
    for (path, source) in &converted {
        first.insert(path.clone(), std::fs::read_to_string(unreal.project().join(source)).with_context(|| format!("reading {path}'s converted source {source}"))?);
    }

    let build = out.join("build");
    if !unreal.commandlet("LoomBuild", &build, &["-force".to_string()])? {
        bail!("building the converted examples failed; see {}", build.with_extension("report.json").display());
    }
    let report: Value = serde_json::from_str(&std::fs::read_to_string(build.with_extension("report.json"))?)?;
    let built: BTreeSet<(String, String)> = report["blueprints"].as_array().into_iter().flatten()
        .filter(|b| b["status"] == "built")
        .map(|b| (b["path"].as_str().unwrap_or_default().to_string(), b["source"].as_str().unwrap_or_default().to_string()))
        .collect();
    let unbuilt: Vec<&String> = converted.iter().filter(|(path, source)| !built.contains(&((*path).clone(), (*source).clone()))).map(|(path, _)| path).collect();
    if !unbuilt.is_empty() {
        for path in &unbuilt {
            eprintln!("{path} was not built from its converted source");
        }
        bail!("the build did not remake every converted asset; see {}", build.with_extension("report.json").display());
    }

    let mut failed = Vec::new();
    let mut on_converted = 0;
    for test in tests {
        let name = test.parent().unwrap().file_name().unwrap().to_string_lossy().to_string();
        let blueprint: Value = serde_json::from_str(&std::fs::read_to_string(test)?)?;
        if blueprint["blueprint"].as_str().is_some_and(|b| converted.contains_key(b)) {
            on_converted += 1;
        }
        if !unreal.commandlet("LoomTest", &out.join("test").join(&name), &[format!("-test={}", test.display())])? {
            failed.push(name);
        }
    }
    if !failed.is_empty() {
        bail!("after the round trip, these failed their tests: {}", failed.join(", "));
    }
    println!("rebuilt {} converted assets from their sources, and {} tests passed, {on_converted} of them against converted assets", converted.len(), tests.len());
    check_stable(unreal, &first, &converted, out)
}

/// Converts the assets the round trip built from `first`, their first conversion's sources, by
/// path, which are in the project at `sources`, and fails unless each converts to the same source
/// again, but for those round-trip.json lists as unstable, which must still differ, so the list
/// stays what is known. Each that differs is written to `out`/stable/ as its two conversions, to
/// compare.
fn check_stable(unreal: &Unreal, first: &std::collections::BTreeMap<String, String>, sources: &std::collections::BTreeMap<String, String>, out: &Path) -> Result<()> {
    // LoomConvert leaves an asset that has a source alone, so the first conversion's are taken out.
    for source in sources.values() {
        std::fs::remove_file(unreal.project().join(source)).with_context(|| format!("taking out {source}"))?;
    }
    let again = out.join("convert-again");
    let assets: Vec<&str> = first.keys().map(String::as_str).collect();
    unreal.commandlet("LoomConvert", &again, &[format!("-assets={}", assets.join(","))])?;
    let report: Value = serde_json::from_str(&std::fs::read_to_string(again.with_extension("report.json"))?)?;
    let mut second = std::collections::BTreeMap::new();
    for entry in report["converted"].as_array().cloned().unwrap_or_default() {
        let path = entry["path"].as_str().unwrap_or_default().to_string();
        let source = entry["source"].as_str().unwrap_or_default().to_string();
        second.insert(path, std::fs::read_to_string(unreal.project().join(&source)).with_context(|| format!("reading the second conversion's source {source}"))?);
    }
    let stable = out.join("stable");
    if stable.exists() {
        std::fs::remove_dir_all(&stable)?;
    }
    let expected: Value = serde_json::from_str(include_str!("round-trip.json"))?;
    let unstable = expected["unstable"].as_object().context("round-trip.json has no unstable")?;
    let mut changed = Vec::new();
    let mut known = 0;
    for (path, text) in first {
        match second.get(path) {
            Some(again) if again == text => {
                if unstable.contains_key(path) {
                    changed.push(format!("{path} came back as it was built, so round-trip.json should no longer list it as unstable"));
                }
            }
            again => {
                if again.is_some() && unstable.contains_key(path) {
                    known += 1;
                }
                let name = path.rsplit('/').next().unwrap_or(path);
                std::fs::create_dir_all(&stable)?;
                std::fs::write(stable.join(format!("{name}.first.lm")), text)?;
                if let Some(again) = again {
                    std::fs::write(stable.join(format!("{name}.second.lm")), again)?;
                }
                if again.is_none() || !unstable.contains_key(path) {
                    changed.push(format!("{path}{}", if again.is_none() { ", which did not convert again" } else { " came back changed from what it built" }));
                }
            }
        }
    }
    if !changed.is_empty() {
        for line in &changed {
            eprintln!("{line}");
        }
        bail!("{} of {} converted sources are not as round-trip.json says; see {}", changed.len(), first.len(), stable.display());
    }
    println!("converted the {} rebuilt assets again: {} gave back the source each was built from, and {known} the known differences round-trip.json lists", first.len(), first.len() - known);
    Ok(())
}

/// Makes the data table the examples read rows from, which loom can't build, the editor's way.
fn make_tables(unreal: &Unreal, out: &Path) -> Result<()> {
    let script = repo().join("packages/xtask/src/tables/make.py");
    let args = [format!("-script={}", script.display()), "-EnablePlugins=PythonScriptPlugin".to_string()];
    let ran = unreal.commandlet_run("pythonscript", &out.join("make"), &args)?;
    if !ran || !std::fs::read_to_string(out.join("make.log"))?.contains("Python script executed successfully") {
        bail!("making the examples' data table failed; see {}", out.join("make.log").display());
    }
    Ok(())
}

/// Checks that an enum's values reordered while a Blueprint holding one is loaded keep what it
/// holds: in one editor, `content` is built, the enum's source reordered and built again, and the
/// Blueprint saved as it was in memory; then its test reads the value back.
fn check_reorder(unreal: &Unreal, content: &Path, out: &Path) -> Result<()> {
    let fixtures = repo().join("packages/xtask/src/reorder");
    for file in ["E_Order.lm", "BP_Order.lm"] {
        std::fs::copy(fixtures.join(file), content.join(file))?;
    }
    let script = out.join("reorder.py");
    std::fs::create_dir_all(out)?;
    let head = format!("CONTENT = {:?}\nREORDERED = {:?}\n", content.display().to_string(), fixtures.join("E_Order.reordered.lm").display().to_string());
    std::fs::write(&script, head + include_str!("reorder/reorder.py"))?;
    let args = [format!("-script={}", script.display()), "-EnablePlugins=PythonScriptPlugin".to_string()];
    let ran = unreal.commandlet_run("pythonscript", &out.join("script"), &args)?;
    if !ran || !std::fs::read_to_string(out.join("script.log"))?.contains("Python script executed successfully") {
        bail!("reordering the enum failed; see {}", out.join("script.log").display());
    }
    if !unreal.commandlet("LoomTest", &out.join("test"), &[format!("-test={}", fixtures.join("test.json").display())])? {
        bail!("a value held while its enum was reordered changed; see {}", out.join("test.log").display());
    }
    println!("a value held while its enum was reordered kept its meaning");
    Ok(())
}

/// Checks what loom does with an enum, a struct and a Blueprint it didn't make, made in `content`
/// the editor's way: a source aimed at one is refused and leaves it as it was, and a source uses
/// the enum and struct by the names the editor shows.
fn check_foreign(unreal: &Unreal, content: &Path, out: &Path) -> Result<()> {
    let fixtures = repo().join("packages/xtask/src/foreign");
    let args = [format!("-script={}", fixtures.join("make.py").display()), "-EnablePlugins=PythonScriptPlugin".to_string()];
    if !unreal.commandlet_run("pythonscript", &out.join("make"), &args)? {
        bail!("making the editor's enum, struct and Blueprint failed");
    }
    let assets = ["E_Hand", "S_Hand", "BP_Hand"];
    let read = || -> Result<Vec<Vec<u8>>> { Ok(assets.iter().map(|a| std::fs::read(content.join(format!("{a}.uasset")))).collect::<std::io::Result<_>>()?) };
    let before = read()?;

    for asset in assets {
        std::fs::copy(fixtures.join("refused").join(format!("{asset}.lm")), content.join(format!("{asset}.lm")))?;
    }
    let run = out.join("refused");
    unreal.commandlet("LoomBuild", &run, &[])?;
    for asset in assets {
        std::fs::remove_file(content.join(format!("{asset}.lm")))?;
    }
    let report: Value = serde_json::from_str(&std::fs::read_to_string(run.with_extension("report.json"))?)?;
    for asset in assets {
        let file = format!("Content/Loom/Foreign/{asset}.lm");
        let refused = report["errors"].as_array().into_iter().flatten()
            .any(|e| e["file"] == file.as_str() && e["message"].as_str().is_some_and(|m| m.contains("was not made by loom")));
        let failed = report["blueprints"].as_array().into_iter().flatten().any(|b| b["source"] == file.as_str() && b["status"] == "failed");
        if !refused || !failed {
            bail!("{file} was not refused as aimed at an asset loom didn't make; see {}", run.with_extension("report.json").display());
        }
    }
    if read()? != before {
        bail!("a refused build changed an asset loom didn't make");
    }
    println!("sources aimed at an enum, a struct and a Blueprint loom didn't make were refused");

    std::fs::copy(fixtures.join("used/BP_LoomForeign.lm"), content.join("BP_LoomForeign.lm"))?;
    build_and_test(unreal, &out.join("used"), false, false, &[fixtures.join("used/test.json")])
}

fn demos(unreal: &Unreal, plugin: Option<&Path>) -> Result<()> {
    if let Some(plugin) = plugin {
        use_plugin(unreal, plugin)?;
    }
    // Each demo's mod folder, Mods/<Name>, is linked file by file into out/, and that into the
    // kit project as Content/Mods/<Name>, where the kit keeps a mod. The Blueprints are made in
    // out/, not in the repo.
    let out = repo().join("out").join(unreal.slug());
    let mut tests = Vec::new();
    for demo in sorted_dir(&repo().join("demos"))?.into_iter().filter(|d| d.join("Mods").is_dir()) {
        for module in sorted_dir(&demo.join("Mods"))? {
            let name = module.file_name().unwrap();
            let content = out.join("demos").join(name);
            link_files(&module, &content)?;
            link(&content, &unreal.project().join("Content/Mods").join(name))?;
        }
        if demo.join("test.json").exists() {
            tests.push(demo.join("test.json"));
        }
    }
    // Not forced: the kit project holds other mods, whose Blueprints a forced build would rewrite.
    build_and_test(unreal, &out.join("demos-run"), false, plugin.is_none(), &tests)
}

/// The first pak chunk the demos' labels use, clear of the chunks other mods commonly take.
const FIRST_DEMO_CHUNK: i64 = 90;

fn demo_mods(unreal: &Unreal) -> Result<()> {
    demos(unreal, None)?;
    let out = repo().join("out").join(unreal.slug());
    let names: Vec<String> = sorted_dir(&out.join("demos"))?
        .iter()
        .map(|dir| dir.file_name().unwrap().to_string_lossy().to_string())
        .collect();

    // Each demo's folder gets its own chunk, so the cook makes a pak of it alone.
    let labels: Vec<(String, i64)> = names.iter().cloned().zip(FIRST_DEMO_CHUNK..).collect();
    let script = out.join("labels.py");
    std::fs::write(&script, format!("LABELS = {}\n{}", serde_json::to_string(&labels)?, include_str!("labels.py")))?;
    let args = [format!("-script={}", script.display()), "-EnablePlugins=PythonScriptPlugin".to_string()];
    if !unreal.commandlet_run("pythonscript", &out.join("labels"), &args)? {
        bail!("labelling the demos failed");
    }

    let cook = CookTarget::for_engine(&unreal.engine);
    // Staging needs the game's own target built once, though the demos need nothing compiled.
    let game = unreal.uproject.file_stem().unwrap().to_string_lossy().to_string();
    let receipt = unreal.project().join(format!("Binaries/{0}/{game}-{0}-Shipping.target", platform::NAME));
    if !cook.skip_staging_targets && !receipt.exists() {
        run_logged(
            Command::new(unreal.engine.join(platform::BUILD))
                .args([&game, platform::NAME, "Shipping"])
                .arg(format!("-Project={}", unreal.uproject.display()))
                .arg("-WaitMutex"),
            &out.join("game-target.log"),
            "building the game's target",
        )?;
    }
    let staged = out.join("cook/Packaged");
    run_logged(
        Command::new(unreal.engine.join(platform::UAT))
            .arg("BuildCookRun")
            .arg(format!("-project={}", unreal.uproject.display()))
            .arg(format!("-platform={}", cook.platform))
            .args(["-clientconfig=Shipping", "-cook", "-stage", "-pak", "-skipbuild", "-nocompileeditor", "-noP4"])
            .args(["-unattended", "-utf8output"])
            .args(cook.skip_staging_targets.then_some("-SkipStagingTargets"))
            .arg(format!("-stagingdirectory={}", staged.display())),
        &out.join("cook.log"),
        "cooking",
    )?;

    // Each pak must hold its demo's folder and nothing else, installed as <Name>.pak beside its
    // .uplugin, as the game loads a mod.
    let paks = staged.join(cook.cooked).join(&game).join("Content/Paks");
    for (name, chunk) in &labels {
        let pak = paks.join(format!("pakchunk{chunk}-{}.pak", cook.cooked));
        let listing = Command::new(unreal.engine.join(platform::PAK)).arg(&pak).arg("-List").output()?;
        let listing = String::from_utf8_lossy(&listing.stdout);
        let mount = format!("/{game}/Content/Mods/{name}/");
        if !listing.lines().any(|l| l.contains("mount point") && l.contains(&mount)) {
            bail!("{} doesn't hold only {name}'s folder:\n{listing}", pak.display());
        }
        let dest = repo().join("out/demo-mods").join(name);
        std::fs::create_dir_all(&dest)?;
        std::fs::copy(&pak, dest.join(format!("{name}.pak")))?;
        std::fs::copy(out.join("demos").join(name).join(format!("{name}.uplugin")), dest.join(format!("{name}.uplugin")))?;
        println!("{name}: {}", dest.display());
    }
    Ok(())
}

/// Runs a program to a log, and on failure says what it said of errors.
fn run_logged(command: &mut Command, log: &Path, what: &str) -> Result<()> {
    println!("{what} (log: {})", log.display());
    let status = command.stdout(File::create(log)?).stderr(File::create(log)?).status()?;
    if !status.success() {
        let text = std::fs::read_to_string(log).unwrap_or_default();
        for line in text.lines().filter(|l| l.contains("rror")).take(20) {
            eprintln!("{line}");
        }
        bail!("{what} failed ({status}); see {}", log.display());
    }
    Ok(())
}

/// Links each file of `from` into `to`, and removes links there to files since removed.
fn link_files(from: &Path, to: &Path) -> Result<()> {
    for file in sorted_dir(from)? {
        link(&file, &to.join(file.file_name().unwrap()))?;
    }
    for file in sorted_dir(to)? {
        if file.is_symlink() && !file.exists() {
            remove_link(&file)?;
        }
    }
    Ok(())
}

/// Builds the project's sources with LoomBuild, and runs each test with LoomTest. The programs the
/// plugin `plugin` linked carries are the working tree's, built first when `programs` is set.
fn build_and_test(unreal: &Unreal, out: &Path, force: bool, programs: bool, tests: &[PathBuf]) -> Result<()> {
    if programs {
        build_programs(false)?;
    }
    let args = if force { vec!["-force".to_string()] } else { Vec::new() };
    if !unreal.commandlet("LoomBuild", &out.join("build"), &args)? {
        bail!("the build failed");
    }
    let mut failed = Vec::new();
    for test in tests {
        let name = test.parent().unwrap().file_name().unwrap().to_string_lossy().to_string();
        if !unreal.commandlet("LoomTest", &out.join("test").join(&name), &[format!("-test={}", test.display())])? {
            failed.push(name);
        }
    }
    if !failed.is_empty() {
        bail!("these failed their tests: {}", failed.join(", "));
    }
    println!("built, and {} tests passed", tests.len());
    Ok(())
}

fn sorted_dir(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .map(|entry| entry.map(|e| e.path()))
        .collect::<std::io::Result<_>>()?;
    paths.sort();
    Ok(paths)
}

/// The modules whose Build.cs is under the engine: the engine's own, and its plugins'.
fn engine_modules(engine: &Path) -> Result<BTreeSet<String>> {
    let mut modules = BTreeSet::new();
    let mut dirs = vec![engine.join("Engine")];
    while let Some(dir) = dirs.pop() {
        for entry in std::fs::read_dir(&dir)? {
            let entry = entry?;
            let path = entry.path();
            if entry.file_type()?.is_dir() {
                dirs.push(path);
            } else if let Some(module) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".Build.cs")) {
                modules.insert(module.to_string());
            }
        }
    }
    Ok(modules)
}

/// The module a path such as `/Script/Engine.Actor` is in.
fn module_of(path: &str) -> Option<&str> {
    path.strip_prefix("/Script/")?.split('.').next()
}

/// The files that decide what `test-types` dumps: the dumper, and the test project, which names
/// the engine and the plugins it has on. The fixture keeps each one's hash, and a test says when
/// one has changed since.
const TEST_TYPES_INPUTS: &[&str] = &[
    "plugin/Loom/Source/LoomEditor/Private/LoomTypes.cpp",
    "plugin/Loom/Source/LoomEditor/Private/LoomTypesCommandlet.cpp",
    "plugin/Loom/Source/LoomEditor/Public/LoomTypes.h",
    "plugin/Loom/Source/LoomEditor/Public/LoomTypesCommandlet.h",
    "tests/project/LoomTests.uproject",
];

fn sha256(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

/// Makes a system whose user parameter is a curve data interface, builds BP_LoomCurve, whose
/// component overrides it, from its source, and converts it back. It fails unless the build made
/// the Blueprint and the conversion gives back the override.
fn niagara(unreal: &Unreal) -> Result<()> {
    if !unreal.project().join("Plugins/LoomDev").exists() {
        bail!("LoomDev is not in {}; run cargo xtask plugin --dev", unreal.project().display());
    }
    let out = repo().join("out").join(unreal.slug());
    let content = out.join("niagara");
    if content.exists() {
        std::fs::remove_dir_all(&content)?;
    }
    std::fs::create_dir_all(&content)?;
    link(&content, &unreal.project().join("Content/Loom/Niagara"))?;
    let run = out.join("niagara-run");
    if !unreal.commandlet("LoomNiagaraFixture", &run.join("system"), &["-system=/Game/Loom/Niagara/NS_LoomCurve".to_string()])? {
        bail!("making the system failed; see {}", run.join("system.log").display());
    }
    let source = include_str!("niagara/BP_LoomCurve.lm");
    std::fs::write(content.join("BP_LoomCurve.lm"), source)?;
    let build = run.join("build");
    if !unreal.commandlet("LoomBuild", &build, &[])? {
        bail!("building BP_LoomCurve failed; see {}", build.with_extension("report.json").display());
    }
    std::fs::remove_file(content.join("BP_LoomCurve.lm"))?;
    let convert = run.join("convert");
    unreal.commandlet("LoomConvert", &convert, &["-assets=/Game/Loom/Niagara/BP_LoomCurve".to_string()])?;
    let report: Value = serde_json::from_str(&std::fs::read_to_string(convert.with_extension("report.json"))?)?;
    let Some(converted) = report["converted"].as_array().and_then(|c| c.first()).and_then(|c| c["source"].as_str()) else {
        bail!("BP_LoomCurve did not convert; see {}", convert.with_extension("report.json").display());
    };
    let back = std::fs::read_to_string(unreal.project().join(converted))?;
    if !back.contains("TemplateParameterOverrides: NS_LoomCurve(Curve: NiagaraDataInterfaceCurve(bUseLUT: false))") {
        bail!("BP_LoomCurve converted without its curve override:\n{back}");
    }
    println!("built a component that overrides a curve data interface parameter, and converted it back:\n{back}");
    Ok(())
}

fn test_types(unreal: &Unreal) -> Result<()> {
    let out = repo().join("out").join(unreal.slug()).join("types");
    if !unreal.commandlet("LoomTypes", &out, &[])? {
        bail!("dumping the types failed");
    }
    let dump: Value = serde_json::from_str(&std::fs::read_to_string(out.with_extension("report.json"))?)?;
    let modules = engine_modules(&unreal.engine)?;
    let is_engine = |path: &str| module_of(path).is_some_and(|m| modules.contains(m));

    // Only the types under /Script/<an engine module>, such as nothing of the plugin's own, and
    // none of the project's settings.
    let mut kept = serde_json::Map::new();
    for kind in ["classes", "structs", "enums"] {
        let Value::Object(entries) = dump[kind].clone() else { bail!("the dump's {kind} is not an object") };
        kept.insert(kind.to_string(), Value::Object(entries.into_iter().filter(|(path, _)| is_engine(path)).collect()));
    }
    // The dump marks each property exposed on spawn, so one it does not mark is not.
    if dump["marks_expose_on_spawn"] == Value::Bool(true) {
        kept.insert("marks_expose_on_spawn".to_string(), Value::Bool(true));
    }
    let Some(version) = engine_full_version(&unreal.engine) else { bail!("{} says no version", unreal.engine.display()) };
    let mut files = serde_json::Map::new();
    for file in TEST_TYPES_INPUTS {
        let bytes = std::fs::read(repo().join(file)).with_context(|| format!("reading {file}"))?;
        files.insert(file.to_string(), Value::String(sha256(&bytes)));
    }
    kept.insert("inputs".to_string(), serde_json::json!({ "engine": version, "files": files }));
    let kept = Value::Object(kept);

    // Anything left that names a type outside the engine would not resolve.
    let mut leaks = BTreeSet::new();
    find_leaks(&kept, &is_engine, &mut leaks);
    if !leaks.is_empty() {
        let some: Vec<_> = leaks.into_iter().take(5).collect();
        bail!("the engine's types refer to types outside it, such as: {}", some.join(", "));
    }

    let minor = version.rsplit_once('.').map_or(version.as_str(), |(minor, _)| minor);
    let path = repo().join(format!("packages/loom/tests/types/engine-{minor}.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&sorted(kept))? + "\n")?;
    let count = |kind: &str| path_count(&path, kind);
    println!(
        "{}: {} classes, {} structs, {} enums, from {}",
        path.display(), count("classes")?, count("structs")?, count("enums")?, unreal.engine.display()
    );
    Ok(())
}

fn inventory(unreal: &Unreal) -> Result<()> {
    if !unreal.project().join("Plugins/LoomDev").exists() {
        bail!("LoomDev is not in {}; run cargo xtask plugin --dev", unreal.project().display());
    }
    let out = repo().join("out").join(unreal.slug()).join("inventory");
    if !unreal.commandlet("LoomInventory", &out, &[])? {
        bail!("the inventory failed");
    }
    let path = out.with_extension("json");
    std::fs::rename(out.with_extension("report.json"), &path)?;
    println!("{}", path.display());

    let dump: Value = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
    let modules = engine_modules(&unreal.engine)?;
    let is_engine = |path: &str| module_of(path).is_some_and(|m| modules.contains(m));
    // A pin a source may give: an input, shown, that is not the flow of execution.
    let inputs = |pins: &Value| -> Vec<String> {
        let mut inputs: Vec<String> = pins.as_array().into_iter().flatten()
            .filter(|p| p["direction"] == "in" && p["hidden"] != true && p["type"] != "exec")
            .map(|p| format!("{}: {}", p["name"].as_str().unwrap_or_default(), p["type"].as_str().unwrap_or_default()))
            .collect();
        inputs.sort();
        inputs
    };
    let mut nodes = serde_json::Map::new();
    let Value::Object(all) = &dump["nodes"] else { bail!("the inventory's nodes are not an object") };
    for (class, node) in all.iter().filter(|(class, _)| is_engine(class)) {
        let shapes: BTreeSet<Vec<String>> = node["variants"].as_array().into_iter().flatten().map(|v| inputs(&v["pins"])).collect();
        let mut entry = serde_json::json!({
            "module": node["module"],
            "palette": node["field_entries"].as_u64().unwrap_or(0) > 0 || !shapes.is_empty(),
            "inputs": shapes,
        });
        if node["deprecated"] == true {
            entry["deprecated"] = Value::Bool(true);
        }
        nodes.insert(class.clone(), entry);
    }
    let macros: serde_json::Map<String, Value> = dump["macros"].as_object().into_iter().flatten()
        .filter(|(path, _)| path.starts_with("/Engine/"))
        .map(|(path, pins)| (path.clone(), Value::from(inputs(pins))))
        .collect();
    let components: Vec<&Value> = dump["components"].as_array().into_iter().flatten().filter(|c| c.as_str().is_some_and(is_engine)).collect();
    let version = engine_full_version(&unreal.engine).with_context(|| format!("{} says no version", unreal.engine.display()))?;
    let minor = version.rsplit_once('.').map_or(version.as_str(), |(minor, _)| minor);
    let fixture = serde_json::json!({ "engine": version, "nodes": nodes, "macros": macros, "components": components });
    let path = repo().join(format!("packages/loom/tests/inventory/engine-{minor}.json"));
    std::fs::create_dir_all(path.parent().unwrap())?;
    std::fs::write(&path, serde_json::to_string_pretty(&sorted(fixture))? + "\n")?;
    println!("{}: {} node kinds, {} macros, {} component classes", path.display(), nodes.len(), macros.len(), components.len());
    Ok(())
}

fn find_leaks(value: &Value, is_engine: &dyn Fn(&str) -> bool, leaks: &mut BTreeSet<String>) {
    match value {
        Value::String(s) if s.starts_with("/Game/") || (s.starts_with("/Script/") && !is_engine(s)) => {
            leaks.insert(s.clone());
        }
        Value::Array(items) => items.iter().for_each(|v| find_leaks(v, is_engine, leaks)),
        Value::Object(fields) => fields.values().for_each(|v| find_leaks(v, is_engine, leaks)),
        _ => {}
    }
}

/// A value with every object's keys in order, so a new dump shows as a diff of what changed.
fn sorted(value: Value) -> Value {
    match value {
        Value::Object(fields) => {
            let mut fields: Vec<_> = fields.into_iter().collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(fields.into_iter().map(|(k, v)| (k, sorted(v))).collect())
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn path_count(path: &Path, kind: &str) -> Result<usize> {
    let value: Value = serde_json::from_str(&std::fs::read_to_string(path)?)?;
    Ok(value[kind].as_object().map_or(0, |o| o.len()))
}

fn main() -> Result<()> {
    match Cli::parse().task {
        Task::Plugin { target, dev, programs } => {
            let unreal = Unreal::new(target.project, target.engine)?;
            if programs { plugin_programs(&unreal) } else { plugin(&unreal, dev) }
        }
        Task::Package { target } => package(&Unreal::new(target.project, target.engine)?),
        Task::Examples { target, plugin } => examples(&Unreal::new(target.project, target.engine)?, plugin.as_deref()),
        Task::Demos { project, engine, plugin } => demos(&Unreal::new(Some(project), engine)?, plugin.as_deref()),
        Task::DemoMods { project, engine } => demo_mods(&Unreal::new(Some(project), engine)?),
        Task::Inventory { target } => inventory(&Unreal::new(target.project, target.engine)?),
        Task::TestTypes { engine } => test_types(&Unreal::new(None, engine)?),
        Task::Niagara { target } => niagara(&Unreal::new(target.project, target.engine)?),
    }
}
