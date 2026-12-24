//! Retail TGI parity tests for the Schema 4 synthesis identity table.
//! The expected TGIs are the shipped SuperFlat package anchors
//! (`superflat.package`, 713 entries) and the OpenSCP authoring formulas.

use simoder_core::fnv1_name_hash;
use simoder_mods::schema4::{
    EntryRole, RegionIdentityError, RetailTemplate, fnv1a_32, region_identities, sanitize_slug,
};

fn tag(tgi: &simoder_core::Tgi) -> String {
    format!("{:08X}:{:08X}:{:08X}", tgi.type_id, tgi.group, tgi.instance)
}

#[test]
fn the_retail_table_reproduces_the_shipped_superflat_package_anchors() {
    // Shipped package built by OpenSCP as `OpenSCPHalfCoast` with region numeric id `1840525230`.
    let retail = RetailTemplate::new("OpenSCPHalfCoast", "openscp_halfcoast", "1840525230");
    assert_eq!(retail.region_group(), 0x6BEC_5DFF);
    assert_eq!(retail.catalog_group(), 0x77FA_899E);
    assert_eq!(retail.city_environment_group(), 0xE11F_2425);
    assert_eq!(retail.city_list_group(), 0xA53A_3CF6);
    assert_eq!(retail.binding_instance(), 0xC10F_5D9E);

    // Exact TGI anchors from the shipped SuperFlat package.
    for (actual, expected, label) in [
        (
            retail.template_metadata(),
            "0A98EAF0:77FA899E:4529F96F",
            "template metadata",
        ),
        (
            retail.city_state(),
            "08068AED:77FA899E:031BDB87",
            "city state (EGB)",
        ),
        (
            retail.region_state(),
            "08068AED:77FA899E:7439CB9C",
            "region state (site 0)",
        ),
        (retail.routes(), "08068AEE:77FA899E:F9B19BD3", "routes"),
        (
            retail.city_height(),
            "03E421F0:E11F2425:8238C400",
            "city F0 height",
        ),
        (
            retail.bindings(),
            "00B1B104:95F4AEF0:C10F5D9E",
            "template binding",
        ),
        (
            retail.city_list(),
            "00B1B104:A53A3CF6:2B9C480C",
            "city list",
        ),
        (
            retail.city_environment(),
            "00B1B104:E11F2425:494F8678",
            "city environment prop",
        ),
        (
            retail.region_environment(),
            "00B1B104:6BEC5DFF:494F8678",
            "region environment prop",
        ),
        (
            retail.region_descriptor(),
            "00B1B104:6BEC5DFF:51E7A18D",
            "region descriptor",
        ),
        (
            retail.locale_table(),
            "0A98EAF0:02FABF01:477A301C",
            "locale table",
        ),
    ] {
        assert_eq!(tag(&actual), expected, "{label}");
    }
    for (slot, expected) in [
        ("ui.isometricMap", "2F7D0004:00000000:473C0D98"),
        ("ui.loadingBackdrop", "2F7D0004:00000000:F7011803"),
        ("ui.browseSellSheet", "2F7D0004:00000000:5803C18E"),
        ("ui.thumb", "2F7D0004:00000000:21F2F3A5"),
    ] {
        let tgi = retail.ui_artwork(slot).unwrap_or_else(|| panic!("{slot}"));
        assert_eq!(tag(&tgi), expected, "{slot}");
    }
    assert!(retail.ui_artwork("ui.unknown").is_none());
    assert!(retail.ui_artwork("region.icon").is_none());
    // The claim-card city image: retail `<template>_<uid>_Zoom` UI PNG (`CapeTrinity_1026_Zoom`
    // = `2F7D0004:00000000:6C4E0B2B`, 350×245, the city picture behind the Claim City popup).
    assert_eq!(
        tag(&RetailTemplate::for_region("CapeTrinity").city_zoom(1026)),
        "2F7D0004:00000000:6C4E0B2B"
    );
    assert_eq!(
        tag(&RetailTemplate::for_region("CapeTrinity").city_zoom(1027)),
        "2F7D0004:00000000:3CEE1E14"
    );
}

#[test]
fn retail_identities_apply_only_when_the_role_and_region_are_pinned() {
    let retail = RetailTemplate::for_region("superflat");
    assert_eq!(retail.template(), "superflat");
    assert_eq!(retail.slug(), "superflat");
    let numeric = fnv1a_32(b"superflat").to_string();
    assert_eq!(retail.region_numeric_id(), numeric);
    // Region-scope group is the derived numeric-id hash (`fnv1_lower("3877869323")` = 0x99305B2D),
    // the per-region environment retail uses for F0/ED/props and the site-0 EGB header. It must
    // not be the fixed donor group `0x6BEC5DFF`: every Schema 4 region sharing that group collided
    // and the first mounted flat package shadowed the active region's terrain.
    assert_eq!(retail.region_group(), 0x9930_5B2D);
    assert_eq!(retail.region_group(), fnv1_name_hash(&numeric));
    assert_ne!(retail.region_group(), 0x6BEC_5DFF);
    assert_eq!(
        retail.city_list_group(),
        fnv1_name_hash(&format!("00000000_citylist_{numeric}")) | 0x8000_0000
    );
    assert_eq!(
        retail.ui_artwork("ui.thumb").map(|tgi| tgi.instance),
        Some(fnv1_name_hash("thumb-superflat"))
    );
    assert_eq!(
        retail.city_zoom(1397555206).instance,
        fnv1_name_hash("superflat_1397555206_Zoom")
    );

    let city = "superflat-city".to_string();
    // Region-scoped and template-scoped roles are pinned for any region.
    assert!(
        retail
            .retail_identity(&EntryRole::RegionDeclaration, false)
            .is_some()
    );
    assert!(
        retail
            .retail_identity(
                &EntryRole::UiImage {
                    role: "ui.isometricMap".to_string(),
                    city: None,
                },
                false
            )
            .is_some()
    );
    // City-scoped roles are emitted per city: the F0 instance is the constant `8238C400`
    // under the allocated environment, the state TGI is the pinned pool (the plan overrides the
    // instance for multi-city), and the binding/city-list/city-environment entries carry every
    // city. `single_city` no longer gates the retail identity.
    for single_city in [true, false] {
        assert_eq!(
            retail.retail_identity(
                &EntryRole::TerrainHeight { city: city.clone() },
                single_city
            ),
            Some(retail.city_height())
        );
        assert_eq!(
            retail.retail_identity(&EntryRole::OpaqueEgb { city: city.clone() }, single_city),
            Some(retail.city_state())
        );
        assert_eq!(
            retail.retail_identity(
                &EntryRole::CityEnvironment { city: city.clone() },
                single_city
            ),
            Some(retail.city_environment())
        );
        assert_eq!(
            retail.retail_identity(&EntryRole::TemplateBinding, single_city),
            Some(retail.bindings())
        );
        assert_eq!(
            retail.retail_identity(&EntryRole::CityList, single_city),
            Some(retail.city_list())
        );
    }

    // Roles without a standalone pinned retail TGI keep the SMRW/SMOD placeholder.
    // Pinned roles: merged locale table, the region F0 tiles and the region state.
    assert_eq!(
        retail.retail_identity(&EntryRole::RegionState, false),
        Some(retail.region_state())
    );
    assert_eq!(
        retail.retail_identity(
            &EntryRole::LocaleTable {
                locale: "en".to_string()
            },
            false
        ),
        Some(retail.locale_table())
    );
    assert_eq!(
        retail
            .retail_identity(
                &EntryRole::RegionTerrain {
                    instance: 0x473C_0D98,
                    level: 4,
                    x: 0,
                    y: 0
                },
                false
            )
            .map(|tgi| tgi.instance),
        Some(0x473C_0D98)
    );

    // Roles without a standalone pinned retail TGI keep the SMRW/SMOD placeholder.
    for role in [
        EntryRole::CityDeclaration { city: city.clone() },
        EntryRole::TerrainControl { city: city.clone() },
        EntryRole::UiImage {
            role: "region.icon".to_string(),
            city: None,
        },
        EntryRole::UiImage {
            role: "city.icon".to_string(),
            city: None,
        },
        EntryRole::UiImage {
            role: "ui.unknown".to_string(),
            city: None,
        },
    ] {
        assert!(
            retail.retail_identity(&role, true).is_none(),
            "role should keep placeholder: {role:?}"
        );
    }
}

#[test]
fn slug_and_region_id_allocation_is_deterministic_and_collision_checked() {
    assert_eq!(sanitize_slug("SuperFlat"), "superflat");
    assert_eq!(sanitize_slug("My.Region-1"), "my_region_1");
    assert_eq!(sanitize_slug("a--b..c"), "a_b_c");
    assert_eq!(sanitize_slug("___"), "region");
    assert_eq!(fnv1a_32(b""), 0x811C_9DC5);

    let identities = region_identities(&["Alpha", "beta-2"]).expect("unique names");
    assert_eq!(identities.len(), 2);
    assert_eq!(identities[0].template, "Alpha");
    assert_eq!(identities[0].slug, "alpha");
    assert_eq!(
        identities[0].region_numeric_id,
        fnv1a_32(b"alpha").to_string()
    );
    assert_eq!(identities[1].slug, "beta_2");
    assert_eq!(
        identities[0].template().catalog_group(),
        identities[0].catalog_group()
    );
    assert_eq!(
        identities[0].template().region_group(),
        identities[0].region_group()
    );
    // Deterministic repeat.
    assert_eq!(region_identities(&["Alpha", "beta-2"]), Ok(identities));

    // Two names that sanitize to the same slug collide across the batch.
    assert_eq!(
        region_identities(&["My.Region", "my-region"]),
        Err(RegionIdentityError::SlugCollision {
            first: "My.Region".to_string(),
            second: "my-region".to_string(),
            slug: "my_region".to_string(),
        })
    );
    assert_eq!(
        region_identities(&["a-b", "a_b"]),
        Err(RegionIdentityError::SlugCollision {
            first: "a-b".to_string(),
            second: "a_b".to_string(),
            slug: "a_b".to_string(),
        })
    );
}

/// / pinned multi-city state-instance pool (`SimCityDataEP1.package` bindings).
#[test]
fn multi_city_city_state_instances_are_pinned_from_the_retail_bindings() {
    use simoder_mods::schema4::{
        RETAIL_CITY_F0_INSTANCE, RETAIL_CITY_STATE_INSTANCE, RETAIL_CITY_STATE_INSTANCES,
        RETAIL_REGION_STATE_INSTANCE, RetailTemplate, city_state_instances,
    };
    // Region state is constant; per-city F0 instance is constant (`8238C400` for every city env).
    assert_eq!(RETAIL_REGION_STATE_INSTANCE, 0x7439_CB9C);
    assert_eq!(RETAIL_CITY_F0_INSTANCE, 0x8238_C400);
    // The shipped single-city SuperFlat state uses pool[0] (`031BDB87`).
    assert_eq!(RETAIL_CITY_STATE_INSTANCE, 0x031B_DB87);
    assert_eq!(RETAIL_CITY_STATE_INSTANCES[0], RETAIL_CITY_STATE_INSTANCE);

    // Exact order pinned from EP1 binding key arrays (`prop.binding.state_keys`):
    // [region state, pool[0..N]] for N = 2, 8 and 16 cities; the prefix is identical per region.
    let expected: [u32; 16] = [
        0x031B_DB87,
        0x031B_DB86,
        0x031B_DB89,
        0x031B_DB88,
        0x021B_DA2E,
        0x021B_DA2F,
        0x021B_DA2C,
        0x021B_DA2D,
        0x021B_DA2A,
        0x021B_DA2B,
        0x021B_DA28,
        0x021B_DA29,
        0x021B_DA26,
        0x021B_DA27,
        0x051B_DEE7,
        0x051B_DEE6,
    ];
    assert_eq!(RETAIL_CITY_STATE_INSTANCES, expected);
    // The pool is unique (no city may collide on a state instance).
    let mut unique = expected.to_vec();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        unique.len(),
        expected.len(),
        "state instance pool must be unique"
    );

    // Two-city, eight-city and sixteen-city prefixes match the observed EP1 binding arrays.
    assert_eq!(city_state_instances(2).unwrap(), &expected[..2]);
    assert_eq!(city_state_instances(8).unwrap(), &expected[..8]);
    assert_eq!(city_state_instances(16).unwrap(), &expected);
    assert!(city_state_instances(0).is_none());
    assert!(city_state_instances(17).is_none());

    // The first two EP1 binding key arrays (2-city, 8-city) literally begin with the region state
    // followed by this pool prefix; the shipped single-city binding begins [region, 031BDB87].
    let retail = RetailTemplate::new("OpenSCPHalfCoast", "openscp_halfcoast", "1840525230");
    assert_eq!(retail.city_state().instance, expected[0]);
    assert_eq!(retail.region_state().instance, RETAIL_REGION_STATE_INSTANCE);
    assert_eq!(retail.city_height().instance, RETAIL_CITY_F0_INSTANCE);
}
