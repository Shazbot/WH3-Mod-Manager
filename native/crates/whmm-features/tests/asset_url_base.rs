//! The process-wide asset URL base: set once (the Tauri shell does it from `PlatformFacts.asset_url_base`). This is its
//! own test binary, so no other test of the crate sees the base it sets.
use whmm_features::asset_url::*;

#[test]
fn the_shell_base_applies_to_every_builder_and_the_first_non_empty_call_wins() {
    assert!(!set_base(""), "an empty base keeps the whmm scheme");
    assert_eq!(icon_asset_url(1, "ui\\a.png"), "whmm://icon/1/ui%5Ca.png");
    assert!(set_base("http://whmm.localhost/"));
    assert!(!set_base("http://other"), "a second call is ignored");
    assert_eq!(base(), "http://whmm.localhost");
    assert_eq!(icon_asset_url(3, "UI/a b.png"), "http://whmm.localhost/icon/3/ui%5Ca%20b.png");
    assert_eq!(unit_asset_url("s", "A.png"), "http://whmm.localhost/unit-asset/s/a.png");
    assert_eq!(visuals_dds_url("s", "a.dds", Some("p")), "http://whmm.localhost/visuals-dds/s/a.dds?pack=p");
    assert_eq!(map_cache_url("h", "background"), "http://whmm.localhost/map-cache/h/background.png");
}
