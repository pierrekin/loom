# Changelog

## 0.3.1 · 2026-12-10

### Fixed

- Building a Loom Blueprint that inherits from or references a cooked Blueprint no longer fails

## 0.3.0 · 2026-12-10

### Added

- Loom works inside your project's Unreal plugins, not just under `Content/`
- [Project settings](/reference/project/) to configure:
  - which project and plugin folders Loom uses
  - folders Loom should skip
  - which Blueprint classes can be used as components or widgets

### Fixed

- **Convert to Loom** no longer fails on Blueprints compiled in the Unreal editor
- **Convert to Loom** skips Blueprints whose components hold subobjects in arrays or structs instead of writing invalid code
- **Convert to Loom** reports when the Loom compiler is missing from the plugin
- **Convert to Loom** no longer tries to convert Blueprint Macro Libraries
- Loom no longer adds duplicate entries to the Message Log

## 0.2.0 · 2026-12-04

### Added

- `loom --version` and `loom-mcp --version`
- [`ref` parameters in event handlers](/reference/events/#values-passed-by-reference), such as `on OnPaint(context: ref PaintContext)`
- [`const ref` parameters of a dispatcher or a custom event](/reference/members/#dispatchers)
- [`const fn`](/reference/members/#const-functions), for functions a const event such as `OnPaint` can call
- [`get_row`](/reference/builtins/#get_row), [`format`](/reference/builtins/#format) and [`add_component`](/reference/builtins/#add_component)
- [`create_widget`](/reference/builtins/#create_widget) with an owning player
- [`name()`, `string()` and `text()` of an enum](/reference/builtins/#conversions), and `text()` of a number, `bool`, `name` or object
- [Literals that set any saved property](/reference/members/#what-a-value-can-set), including fixed-size arrays and integers such as `uint16`
- `none` in literals, and arrays of a subclass [where its base is expected](/reference/types/#containers)
- A struct's field passed to a `ref` parameter
- [Convert to Loom](/guides/convert/), on the Content Browser's menu, writes a source for a Blueprint, struct or enum

### Changed

- [`x.load()` and `x.valid()`](/reference/builtins/#load) are now `load(x)` and `valid(x)`
- A literal no longer sets a property that isn't saved, such as one marked `Transient`
- A [`ref` parameter](/reference/members/#functions) of an engine function or another Blueprint's function takes exactly its type

### Removed

- `implements(x, I)`; use `KismetSystemLibrary.DoesImplementInterface`

## 0.1.0 · 2026-09-29

Initial release.
