"""Makes the data table the examples read rows from, through the editor's factory, filled from
JSON, since loom builds no data tables. Run by the pythonscript commandlet before the examples."""

import json

import unreal

ROWS = [
    {"Name": "First", "Tag": "Loom.First", "DevComment": "one"},
    {"Name": "Second", "Tag": "Loom.Second", "DevComment": "two"},
]

factory = unreal.DataTableFactory()
factory.set_editor_property("struct", unreal.GameplayTagTableRow.static_struct())
table = unreal.AssetToolsHelpers.get_asset_tools().create_asset("DT_LoomRows", "/Game/Loom/Tables", unreal.DataTable, factory)
if table is None:
    raise RuntimeError("could not make DT_LoomRows")
if not unreal.DataTableFunctionLibrary.fill_data_table_from_json_string(table, json.dumps(ROWS)):
    raise RuntimeError("could not fill DT_LoomRows")
if not unreal.EditorAssetLibrary.save_loaded_asset(table, False):
    raise RuntimeError("could not save DT_LoomRows")
