//! The plugins are released as they are in the repository, so they name the workspace's version.

use std::path::Path;

#[test]
fn the_plugins_name_the_workspace_version() {
    for name in ["Loom", "LoomDev"] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../plugin/{name}/{name}.uplugin"));
        let plugin: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(
            plugin["VersionName"],
            env!("CARGO_PKG_VERSION"),
            "{} names another version than Cargo.toml: raise VersionName with the workspace's version",
            path.display()
        );
    }
}
