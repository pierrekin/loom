//! Project-level Loom settings (`loom.json`, with optional `loom.local.json` overrides) and
//! Unreal content-mount resolution (`/Game` <-> `Content`, `/<Plugin>` <-> `Plugins/.../Content`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use serde::Deserialize;

/// A project's Loom configuration, read from `<project>/loom.json` and optionally overridden per
/// field by `<project>/loom.local.json`.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ProjectConfig {
    /// Content roots Loom scans, builds, watches, and converts. Each entry may be a mount or
    /// subpath (`/Game`, `/Game/Mods`, `/MyMod`), a project-relative directory (`Content`,
    /// `Plugins/MyMod/Content`), or `Plugins/*/Content` for every project plugin with a `Content`
    /// directory. Defaults to `["/Game"]` when omitted.
    #[serde(default)]
    pub roots: Option<Vec<String>>,
    /// Package prefixes (`/SN2ModLib`) or project-relative directories
    /// (`Plugins/SN2ModLib/Content`) to exclude from scanning, watching, and converting.
    #[serde(default)]
    pub exclude: Option<Vec<String>>,
    /// Blueprint class instancing policy. When present, overrides `InstancedClassPaths` from
    /// `Config/DefaultLoom.ini`.
    #[serde(default)]
    pub instancing: Option<InstancingConfig>,
}

#[derive(Debug, Default, Clone, Deserialize)]
pub struct InstancingConfig {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

/// An Unreal content mount discovered in the project (`/Game` or `/<PluginName>`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mount {
    /// Leading-slash mount name without trailing slash, e.g. `/Game` or `/TestPluginMod`.
    pub name: String,
    /// Absolute path to the mount's `Content` directory.
    pub content_dir: PathBuf,
    /// Project-relative path to the mount's `Content` directory, using `/` separators.
    pub rel_content_dir: String,
}

/// A resolved directory to scan for `.lm` sources, paired with the mount it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScanRoot {
    pub mount: Mount,
    /// Absolute directory to walk (equal to `mount.content_dir` or a subdirectory of it).
    pub dir: PathBuf,
    /// Package prefix covered by this scan root, e.g. `/Game/Mods` or `/TestPluginMod`.
    pub package_prefix: String,
}

impl ProjectConfig {
    /// Loads `<root>/loom.json` and overlays `<root>/loom.local.json` if present. Missing files
    /// yield the default config.
    pub fn load(root: &Path) -> Result<ProjectConfig> {
        let mut config = read_optional(&root.join("loom.json"))?;
        let local = read_optional(&root.join("loom.local.json"))?;
        if local.roots.is_some() {
            config.roots = local.roots;
        }
        if local.exclude.is_some() {
            config.exclude = local.exclude;
        }
        if local.instancing.is_some() {
            config.instancing = local.instancing;
        }
        Ok(config)
    }

    /// Configured roots, defaulting to `["/Game"]`.
    pub fn effective_roots(&self) -> Vec<String> {
        self.roots.clone().unwrap_or_else(|| vec!["/Game".to_string()])
    }

    /// Resolves all configured roots against the project's mounts, returning the directories to
    /// scan and the normalized package prefixes to exclude.
    pub fn resolve(&self, project_root: &Path) -> Result<(Vec<ScanRoot>, Vec<String>)> {
        let mounts = discover_mounts(project_root)?;
        let excludes = self
            .exclude
            .as_deref()
            .unwrap_or(&[])
            .iter()
            .map(|entry| normalize_package_prefix(entry, &mounts))
            .collect::<Result<Vec<_>>>()?;

        let mut scan_roots = Vec::new();
        for entry in self.effective_roots() {
            let trimmed = entry.trim().trim_end_matches('/');
            if trimmed == "Plugins/*/Content" || trimmed == "Plugins/*" {
                for mount in mounts.values() {
                    if mount.name != "/Game" && mount.content_dir.is_dir() {
                        push_unique_root(&mut scan_roots, ScanRoot {
                            package_prefix: mount.name.clone(),
                            dir: mount.content_dir.clone(),
                            mount: mount.clone(),
                        });
                    }
                }
                continue;
            }
            let prefix = normalize_package_prefix(trimmed, &mounts)?;
            let (mount, subpath) = split_mount(&prefix, &mounts)?;
            let dir = if subpath.is_empty() {
                mount.content_dir.clone()
            } else {
                mount.content_dir.join(subpath)
            };
            push_unique_root(&mut scan_roots, ScanRoot {
                mount: mount.clone(),
                dir,
                package_prefix: prefix,
            });
        }
        Ok((scan_roots, excludes))
    }
}

fn push_unique_root(list: &mut Vec<ScanRoot>, root: ScanRoot) {
    if !list.iter().any(|existing| existing.package_prefix == root.package_prefix) {
        list.push(root);
    }
}

fn read_optional(path: &Path) -> Result<ProjectConfig> {
    match std::fs::read_to_string(path) {
        Ok(text) => serde_json::from_str(&text).with_context(|| format!("reading {}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(ProjectConfig::default()),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

/// Discovers `/Game` and every project plugin under `Plugins/` (identified by a `.uplugin` file).
pub fn discover_mounts(project_root: &Path) -> Result<BTreeMap<String, Mount>> {
    let mut mounts = BTreeMap::new();
    mounts.insert(
        "/Game".to_string(),
        Mount {
            name: "/Game".to_string(),
            content_dir: project_root.join("Content"),
            rel_content_dir: "Content".to_string(),
        },
    );
    let plugins_dir = project_root.join("Plugins");
    if plugins_dir.is_dir() {
        find_plugin_mounts(project_root, &plugins_dir, &mut mounts)?;
    }
    Ok(mounts)
}

fn find_plugin_mounts(project_root: &Path, dir: &Path, mounts: &mut BTreeMap<String, Mount>) -> Result<()> {
    let mut subdirs = Vec::new();
    let mut plugin_name = None;
    for entry in std::fs::read_dir(dir).with_context(|| format!("reading {}", dir.display()))? {
        let path = entry?.path();
        if path.is_file() && path.extension().is_some_and(|e| e == "uplugin") {
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                plugin_name = Some(stem.to_string());
            }
        } else if path.is_dir() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if !matches!(name, "Binaries" | "Intermediate" | "Saved" | "Source" | "Content" | "Resources" | "Config" | ".git") {
                    subdirs.push(path);
                }
            }
        }
    }
    if let Some(name) = plugin_name {
        let content_dir = dir.join("Content");
        let rel = content_dir
            .strip_prefix(project_root)
            .unwrap_or(&content_dir)
            .to_string_lossy()
            .replace('\\', "/");
        let mount_name = format!("/{name}");
        mounts.insert(
            mount_name.clone(),
            Mount { name: mount_name, content_dir, rel_content_dir: rel },
        );
        return Ok(());
    }
    for sub in subdirs {
        find_plugin_mounts(project_root, &sub, mounts)?;
    }
    Ok(())
}

/// Converts a mount path (`/Game/Mods`, `/MyPlugin`) or project-relative disk path
/// (`Content/Mods`, `Plugins/MyPlugin/Content/BP`) into a normalized package prefix without a
/// trailing slash.
fn normalize_package_prefix(raw: &str, mounts: &BTreeMap<String, Mount>) -> Result<String> {
    let trimmed = raw.trim().replace('\\', "/");
    let trimmed = trimmed.trim_end_matches('/');
    if trimmed.starts_with('/') {
        return Ok(trimmed.to_string());
    }
    for mount in mounts.values() {
        if trimmed == mount.rel_content_dir {
            return Ok(mount.name.clone());
        }
        if let Some(rest) = trimmed.strip_prefix(&format!("{}/", mount.rel_content_dir)) {
            return Ok(format!("{}/{rest}", mount.name));
        }
    }
    bail!("unknown content root {raw:?}: expected a mount path like /Game or /MyPlugin, or a Content directory")
}

/// Splits a package path like `/Game/Mods/BP_A` or `/TestPluginMod/BP_A` into its mount and the
/// relative path under that mount's `Content` directory.
pub fn split_mount<'a>(package: &'a str, mounts: &'a BTreeMap<String, Mount>) -> Result<(&'a Mount, &'a str)> {
    let trimmed = package.trim_end_matches('/');
    let rest = trimmed.strip_prefix('/').with_context(|| format!("{package} is not a package path"))?;
    let (head, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let key = format!("/{head}");
    let mount = mounts.get(&key).with_context(|| format!("{package} is not under /Game or a project plugin"))?;
    Ok((mount, tail))
}

/// Maps an Unreal package path (`/Game/X/BP_A` or `/MyPlugin/X/BP_A`) to its project-relative `.lm`
/// source path and full disk path.
pub fn package_to_source(project_root: &Path, package: &str) -> Result<(String, PathBuf)> {
    let mounts = discover_mounts(project_root)?;
    let (mount, tail) = split_mount(package, &mounts)?;
    if tail.is_empty() {
        bail!("{package} names a mount root, not an asset");
    }
    let rel = format!("{}/{tail}.lm", mount.rel_content_dir);
    let abs = mount.content_dir.join(format!("{tail}.lm"));
    Ok((rel, abs))
}

/// Whether `package` is equal to or inside `prefix` on a path-segment boundary.
pub fn package_is_under(package: &str, prefix: &str) -> bool {
    let prefix = prefix.trim_end_matches('/');
    package == prefix || package.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/'))
}
