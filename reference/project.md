---
title: Project settings
description: Configure how Loom works with your Unreal project.
sidebar:
  order: 11
---

Add a `loom.json` file next to your project's `.uproject` file to configure how Loom works with
your project. Every field is optional, and omitted fields keep their defaults.

```json
{
  "roots": [
    "/Game/Mods",
    "Plugins/*/Content"
  ],
  "exclude": [
    "Plugins/SharedLib/Content"
  ],
  "instancing": {
    "deny": ["/Game"],
    "allow": ["/Game/Mods"]
  }
}
```

## Folders and plugins

By default, Loom only looks in your project's `Content` folder (`/Game`). Set `roots` to use Loom
in other folders or in your project's Unreal plugins.

Each entry can be:

- An Unreal asset path, such as `"/Game"`, `"/Game/Mods"`, or `"/MyMod/Blueprints"`.
- A folder path relative to your project, such as `"Content/Mods"` or `"Plugins/MyMod/Content"`.
- `"Plugins/*/Content"` to include every project plugin that has a `Content` folder. Code-only
  plugins without a `Content` folder are skipped.

Each `.lm` file's `at` path must match where the file sits on disk:

| File | Header path |
| --- | --- |
| `Content/Mods/BP_A.lm` | `at /Game/Mods/BP_A` |
| `Plugins/MyMod/Content/BP_A.lm` | `at /MyMod/BP_A` |

## Skipping folders

Set `exclude` to make Loom ignore specific folders, even if they fall inside one of your `roots`.
This is useful when you include `"Plugins/*/Content"` but want to leave a shared library plugin or
an examples folder alone.

Entries can be Unreal asset paths (`"/SharedLib"`, `"/Game/Mods/Example"`) or project-relative
folder paths (`"Plugins/SharedLib/Content"`).

## Component and widget classes

In most Unreal projects, a Loom Blueprint can use any Blueprint class as a component or widget. In
a mod kit, the game's Blueprints are often stand-ins whose real definitions only exist in the
shipped game, so a mod should only create components or widgets from its own Blueprints.

`instancing` controls which Blueprint classes are allowed. Native C++ classes (`/Script/...`) are
always allowed. Setting `instancing` in `loom.json` replaces **Instanced Class Paths** from
**Project Settings › Plugins › Loom**.

- **Allow only specific folders:** set `allow` and leave `deny` empty. Only Blueprint classes
  under those folders are allowed.
- **Block folders with exceptions:** set `deny`, and optionally `allow`. For any Blueprint class,
  the most specific matching folder wins. If both match the same folder, `allow` wins; anything
  matching neither is allowed.

For example, denying `"/Game"` while allowing `"/Game/Mods"` blocks the game's stand-in Blueprints
under `/Game`, while allowing `/Game/Mods` and every mod plugin without listing each plugin by
name.

## Personal overrides

To use different settings on your own machine—for example, to work on a single plugin without
changing the shared project file—put a `loom.local.json` file next to `loom.json` and keep it out
of version control.

Any field set in `loom.local.json` replaces that field from `loom.json`; omitted fields still come
from `loom.json`.
