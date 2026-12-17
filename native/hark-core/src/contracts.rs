//! Deserializes and count-checks the three executed-truth fixtures in `native/contracts/`.
//!
//! Every loader returns an error naming the file and field when a declared count disagrees
//! with its list length; a mismatched fixture must fail loudly, never silently coerce.

use std::collections::BTreeMap;
use std::path::Path;

use serde::Deserialize;

/// Route inventory from executing the Python router: counts plus the route/tool string lists.
#[derive(Debug, Deserialize)]
pub struct RouteInventory {
    pub api_count: usize,
    pub static_count: usize,
    pub total_count: usize,
    pub api_routes: Vec<String>,
    pub static_routes: Vec<String>,
    pub tool_count: usize,
    pub tools: Vec<String>,
}

/// Settings schema snapshot: all default keys, writability flag, and enum value groups.
#[derive(Debug, Deserialize)]
pub struct SettingsSchema {
    pub keys: Vec<String>,
    pub writable_is_all_default_keys: bool,
    pub enum_settings: BTreeMap<String, Vec<String>>,
}

/// Tool catalog fixture: tool names plus the api route triples (method, path, repr).
#[derive(Debug, Deserialize)]
pub struct Catalog {
    pub route_count: usize,
    #[serde(default)]
    pub routes: Vec<Vec<String>>,
    pub tool_count: usize,
    pub tools: Vec<String>,
}

/// Reads `dir/routes.inventory.json`, failing when any declared count mismatches its list.
pub fn load_routes(dir: &Path) -> Result<RouteInventory, String> {
    let inv: RouteInventory = read_json(dir, "routes.inventory.json")?;
    check("routes.inventory.json", "api_count", inv.api_count, inv.api_routes.len())?;
    check("routes.inventory.json", "static_count", inv.static_count, inv.static_routes.len())?;
    check("routes.inventory.json", "tool_count", inv.tool_count, inv.tools.len())?;
    let want_total = inv.api_count + inv.static_count;
    if inv.total_count != want_total {
        return Err(format!(
            "routes.inventory.json: 'total_count'={} must equal api_count+static_count={want_total}",
            inv.total_count
        ));
    }
    Ok(inv)
}

/// Reads `dir/settings.schema.json`; keys and enum groups are used as captured, no counts to check.
pub fn load_settings(dir: &Path) -> Result<SettingsSchema, String> {
    read_json(dir, "settings.schema.json")
}

/// Reads `dir/catalog.fixture.json`, failing when `tool_count` mismatches the tools list.
pub fn load_catalog(dir: &Path) -> Result<Catalog, String> {
    let catalog: Catalog = read_json(dir, "catalog.fixture.json")?;
    check("catalog.fixture.json", "tool_count", catalog.tool_count, catalog.tools.len())?;
    check("catalog.fixture.json", "route_count", catalog.route_count, catalog.routes.len())?;
    Ok(catalog)
}

/// Parses one fixture file, returning an error that names the file when reading or parsing fails.
fn read_json<T: for<'de> Deserialize<'de>>(dir: &Path, name: &str) -> Result<T, String> {
    let path = dir.join(name);
    let text = std::fs::read_to_string(&path)
        .map_err(|e| format!("{}: cannot read {}: {e}", name, path.display()))?;
    serde_json::from_str(&text).map_err(|e| format!("{name}: invalid JSON: {e}"))
}

/// Fails when a declared count field disagrees with the length of the list it describes.
fn check(file: &str, field: &str, declared: usize, actual: usize) -> Result<(), String> {
    if declared != actual {
        return Err(format!("{file}: '{field}'={declared} does not match list length {actual}"));
    }
    Ok(())
}
