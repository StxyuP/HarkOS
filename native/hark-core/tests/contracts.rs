//! Loads the three executed-truth contract fixtures from `native/contracts/` and
//! asserts that each declared count matches its list length.
//!
//! Expected values are hard-coded literals from the captured fixtures at HEAD
//! `eb941c0` (71 api + 8 static = 79 total routes, 19 tools, 71 settings keys).

use hark_core::contracts_dir;

fn load_all() -> (hark_core::contracts::RouteInventory, hark_core::contracts::SettingsSchema, hark_core::contracts::Catalog) {
    let dir = contracts_dir();
    let routes = hark_core::contracts::load_routes(&dir).expect("routes fixture must load");
    let settings = hark_core::contracts::load_settings(&dir).expect("settings fixture must load");
    let catalog = hark_core::contracts::load_catalog(&dir).expect("catalog fixture must load");
    (routes, settings, catalog)
}

#[test]
fn routes_counts_match_executed_truth() {
    let (routes, _, _) = load_all();
    assert_eq!(routes.api_count, 71);
    assert_eq!(routes.static_count, 8);
    assert_eq!(routes.total_count, 79);
    assert_eq!(routes.api_routes.len(), 71);
    assert_eq!(routes.static_routes.len(), 8);
    assert_eq!(routes.tool_count, 19);
    assert_eq!(routes.tools.len(), 19);
}

#[test]
fn settings_counts_match_executed_truth() {
    let (_, settings, _) = load_all();
    assert_eq!(settings.keys.len(), 71);
    assert!(settings.writable_is_all_default_keys);
    assert_eq!(settings.enum_settings.len(), 17);
}

#[test]
fn catalog_counts_match_executed_truth() {
    let (_, _, catalog) = load_all();
    assert_eq!(catalog.tool_count, 19);
    assert_eq!(catalog.tools.len(), 19);
    assert_eq!(catalog.route_count, 71);
    assert_eq!(catalog.routes.len(), 71);
}
