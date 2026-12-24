//! Region-property extraction failure tests (EGB removal).
//!
//! Neutral region properties are extracted at runtime from installed game data; there is no
//! embedded fallback. These tests pin the fail-closed contract: `try_patched_region_props` and
//! `plan_region` return a typed error naming the missing TGIs and the scanned package directory.

mod common;

use common::schema4::write_complete_mod;
use common::symbols::type_id;
use simoder_core::Tgi;
use simoder_formats::build_resource_overlay;
use simoder_mods::schema4::{
    REGION_PROP_GAME_DATA_INSTANCES, REGION_PROP_GROUP, RegionPropError, RetailTemplate,
    StateError, SynthesisError, configure_game_data_dir, load_region_mod, plan_region,
    try_patched_region_props,
};

/// Every required `type.prop` CapeTrinity group `<instance>` TGI string, in extraction order.
fn required_tgis() -> Vec<String> {
    let prop_type = type_id("type.prop");
    REGION_PROP_GAME_DATA_INSTANCES
        .iter()
        .map(|instance| format!("{prop_type:08X}:{REGION_PROP_GROUP:08X}:{instance:08X}"))
        .collect()
}

#[test]
fn region_props_fail_closed_naming_the_missing_tgis_and_package_directory() {
    let root = tempfile::tempdir().expect("temp dir");
    let mod_root = write_complete_mod(root.path(), "simoder.region-props", &["superflat"]);
    let loaded = load_region_mod(&mod_root).expect("mod loads");
    let region = loaded
        .valid_regions()
        .next()
        .expect("one valid region")
        .clone();
    let retail = RetailTemplate::for_region(&region.name);
    let expected_tgis = required_tgis();

    // A readable package directory that carries no region properties: extraction must fail closed
    // (never fall back to embedded bytes) and name every missing TGI plus the scanned directory.
    let data_dir = root.path().join("SimCityData");
    std::fs::create_dir_all(&data_dir).expect("SimCityData dir");
    let unrelated = build_resource_overlay(&[(
        Tgi {
            type_id: 0x1234_5678,
            group: 0x0000_0001,
            instance: 1,
        },
        vec![1_u8, 2, 3],
    )])
    .expect("unrelated DBPF package");
    std::fs::write(data_dir.join("Unrelated.package"), unrelated).expect("write package");
    configure_game_data_dir(&data_dir);

    let error = try_patched_region_props(&retail, 8192, None).expect_err("missing props fail");
    let hint = format!("{:08X}:{:08X}", type_id("type.prop"), REGION_PROP_GROUP);
    let RegionPropError::Unavailable(message) = error else {
        panic!("expected RegionPropError::Unavailable, got {error:?}");
    };
    assert!(
        message.contains("missing region property resource(s)"),
        "error names the missing-resource condition: {message}"
    );
    assert!(
        message.contains(&data_dir.display().to_string()),
        "error names the scanned SimCityData directory: {message}"
    );
    for tgi in &expected_tgis {
        assert!(
            message.contains(tgi),
            "error names missing TGI {tgi}: {message}"
        );
    }
    assert!(
        message.contains(&hint),
        "error names the region group: {message}"
    );

    // The plan path fails closed before synthesis: state-template extraction needs the same
    // configured game data and reports the missing EP1 state TGIs (if it ever runs after region
    // props, the typed `RegionProps` error names the region TGIs instead).
    let plan_error = plan_region(&mod_root, &region).expect_err("plan fails closed");
    let plan_message = match plan_error {
        SynthesisError::RegionProps(message) => {
            for tgi in &expected_tgis {
                assert!(
                    message.contains(tgi),
                    "plan error names missing region TGI {tgi}: {message}"
                );
            }
            message
        }
        SynthesisError::State(StateError::GameDataUnavailable(message)) => {
            assert!(
                message.contains("missing state-template EGB state resource(s)"),
                "plan error names the missing state-template resources: {message}"
            );
            message
        }
        other => panic!("expected a fail-closed missing-game-data error, got {other:?}"),
    };
    assert!(
        plan_message.contains(&data_dir.display().to_string()),
        "plan error names the scanned directory: {plan_message}"
    );

    // An absent package directory fails closed as unavailable before any TGI lookup.
    let missing_dir = root.path().join("AbsentSimCityData");
    configure_game_data_dir(&missing_dir);
    let error = try_patched_region_props(&retail, 8192, None).expect_err("absent dir fails");
    let RegionPropError::Unavailable(message) = error else {
        panic!("expected RegionPropError::Unavailable, got {error:?}");
    };
    assert!(
        message.contains(&missing_dir.display().to_string()),
        "unavailable error names the directory: {message}"
    );
}
