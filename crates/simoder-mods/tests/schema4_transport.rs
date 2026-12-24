#![forbid(unsafe_code)]

//! Regional transport authoring contract (`routes.toml` `[[roads]]`/`[[rail]]`/`[[waterways]]`):
//! symbolic classes, global `order`, per-path `zMeters`, fail-closed validation and isolation of
//! rail/water from road connectivity, portals, edge markers and trade.

mod common;

use common::schema4::*;
use common::transport::*;
use simoder_mods::schema4::{
    DEFAULT_RAIL_Z_METERS, DEFAULT_WATERWAYS_Z_METERS, PortalSource, RailClass, RoadClass, RuleId,
    WaterClass,
};

const REGION: &str = "transport";
const EXTENT: u32 = 32_768;
const CITY: &str = "solo";

/// A minimal valid road spine through the city centre (`[-2048, 0] .. [2048, 0]`).
const SPINE: &str = r#"[[roads]]
id = "spine"
class = "highway"
points = [[-2048.0, 0.0], [2048.0, 0.0]]
"#;

/// All 7 pinned road classes plus the `connector` alias, 4 rail classes and 3 water classes.
const CLASS_ROUTES: &str = r#"[[roads]]
id = "r-highway"
class = "highway"
zMeters = -840.0
points = [[-2048.0, 0.0], [0.0, 0.0], [2048.0, 0.0]]

[[roads]]
id = "r-bridge"
class = "bridge"
points = [[0.0, 0.0], [0.0, -500.0]]

[[roads]]
id = "r-ramp"
class = "ramp"
points = [[0.0, -500.0], [-500.0, -800.0]]

[[roads]]
id = "r-access"
class = "access"
points = [[-500.0, -800.0], [-700.0, -800.0]]

[[roads]]
id = "r-stub"
class = "stub"
points = [[-700.0, -800.0], [-700.0, -900.0]]

[[roads]]
id = "r-city"
class = "city-spur"
points = [[-700.0, -900.0], [-700.0, -1000.0]]

[[roads]]
id = "r-gw"
class = "great-works-access"
points = [[-700.0, -1000.0], [-900.0, -1000.0]]

[[roads]]
id = "r-connector"
class = "connector"
points = [[0.0, 0.0], [500.0, 500.0]]

[[rail]]
id = "rail-1"
class = "rail-a"
zMeters = -850.0
points = [[-2000.0, 1000.0], [2000.0, 1000.0]]

[[rail]]
id = "rail-2"
class = "rail-b"
points = [[-2000.0, 1200.0], [2000.0, 1200.0]]

[[rail]]
id = "rail-3"
class = "rail-c"
points = [[-2000.0, 1400.0], [2000.0, 1400.0]]

[[rail]]
id = "rail-4"
class = "rail-d"
points = [[-2000.0, 1600.0], [2000.0, 1600.0]]

[[waterways]]
id = "water-1"
class = "water-a"
zMeters = -865.0
points = [[-2000.0, -1000.0], [2000.0, -1000.0]]

[[waterways]]
id = "water-2"
class = "water-b"
points = [[-2000.0, -1200.0], [2000.0, -1200.0]]

[[waterways]]
id = "water-3"
class = "water-c"
points = [[-2000.0, -1400.0], [2000.0, -1400.0]]
"#;

/// Mixed-mode global order (rail 0, water 1, road 2).
const ORDERED_ROUTES: &str = r#"[[roads]]
id = "spine"
class = "highway"
order = 2
points = [[-2048.0, 0.0], [2048.0, 0.0]]

[[rail]]
id = "r"
class = "rail-a"
order = 0
points = [[-1000.0, 1000.0], [1000.0, 1000.0]]

[[waterways]]
id = "w"
class = "water-a"
order = 1
points = [[-1000.0, -1000.0], [1000.0, -1000.0]]
"#;

/// Valid extreme `zMeters` (-4096 road, 4096 rail).
const Z_ROUTES: &str = r#"[[roads]]
id = "spine"
class = "highway"
zMeters = -4096.0
points = [[-2048.0, 0.0], [2048.0, 0.0]]

[[rail]]
id = "r"
class = "rail-a"
zMeters = 4096.0
points = [[-1000.0, 1000.0], [1000.0, 1000.0]]
"#;

/// Single-city 32 km mod with one 8 km city at the origin and the given `routes.toml` text.
fn city_mod(routes: &str) -> tempfile::TempDir {
    write_transport_mod(REGION, EXTENT, &[(CITY, 8192, 0.0, 0.0)], &[], routes)
}

#[test]
fn road_rail_and_water_classes_are_accepted_preserved_and_isolated() {
    let dir = city_mod(CLASS_ROUTES);
    let region = only_region(dir.path());
    let roads = region.roads.as_ref().expect("transport network validated");
    assert_eq!(roads.roads.len(), 8);
    assert_eq!(roads.roads_of_class(RoadClass::Highway).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Bridge).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Ramp).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Access).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Stub).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::CitySpur).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::GreatWorksAccess).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Connector).count(), 1);
    assert_eq!(roads.rail.len(), 4);
    assert_eq!(roads.rail_of_class(RailClass::RailA).count(), 1);
    assert_eq!(roads.rail_of_class(RailClass::RailB).count(), 1);
    assert_eq!(roads.rail_of_class(RailClass::RailC).count(), 1);
    assert_eq!(roads.rail_of_class(RailClass::RailD).count(), 1);
    assert_eq!(roads.waterways.len(), 3);
    assert_eq!(roads.waterways_of_class(WaterClass::WaterA).count(), 1);
    assert_eq!(roads.waterways_of_class(WaterClass::WaterB).count(), 1);
    assert_eq!(roads.waterways_of_class(WaterClass::WaterC).count(), 1);
    // Per-path elevations and `order` defaults are preserved; synthesis resolves the defaults.
    assert_eq!(roads.roads[0].z_meters, Some(-840.0));
    assert_eq!(roads.rail[0].z_meters, Some(-850.0));
    assert_eq!(roads.waterways[0].z_meters, Some(-865.0));
    assert_eq!(roads.roads[1].z_meters, None);
    assert!(roads.roads.iter().all(|path| path.order.is_none()));
    assert!(roads.rail.iter().all(|path| path.order.is_none()));
    assert!(roads.waterways.iter().all(|path| path.order.is_none()));
    // Rail/water are not road-graph roads: connectivity lists only the 8 road indices, the city
    // derives its portal on the road graph and no edge marker is derived.
    assert_eq!(roads.connectivity.component_count(), 1);
    assert_eq!(roads.connectivity.components()[0].roads.len(), 8);
    assert_eq!(roads.portals.len(), 1);
    assert_eq!(
        (roads.portals[0].x_meters, roads.portals[0].y_meters),
        (0.0, 0.0)
    );
    assert!(roads.edge_markers.is_empty());
    // Every symbolic class resolves to its pinned native entry through the one entry table.
    assert_eq!(RoadClass::Highway.entry_id(), 0x017A_430A);
    assert_eq!(RoadClass::Connector.entry_id(), 0x017A_430A);
    assert_eq!(RoadClass::Bridge.entry_id(), 0x4CB8_F48E);
    assert_eq!(RoadClass::Ramp.entry_id(), 0x5203_387D);
    assert_eq!(RoadClass::Access.entry_id(), 0x173E_62C1);
    assert_eq!(RoadClass::Stub.entry_id(), 0x7BCA_0112);
    assert_eq!(RoadClass::CitySpur.entry_id(), 0x6F3F_4505);
    assert_eq!(RoadClass::GreatWorksAccess.entry_id(), 0xBFE0_1791);
    assert_eq!(RailClass::RailA.entry_id(), 0x7B7A_0394);
    assert_eq!(RailClass::RailB.entry_id(), 0x6F14_0E38);
    assert_eq!(RailClass::RailC.entry_id(), 0xC24E_2FF4);
    assert_eq!(RailClass::RailD.entry_id(), 0x5509_DDA9);
    assert_eq!(WaterClass::WaterA.entry_id(), 0x04F9_0CCD);
    assert_eq!(WaterClass::WaterB.entry_id(), 0xF2C4_6AA3);
    assert_eq!(WaterClass::WaterC.entry_id(), 0xB6D3_0176);
    assert_eq!(DEFAULT_RAIL_Z_METERS, -858.0);
    assert_eq!(DEFAULT_WATERWAYS_Z_METERS, -863.0);
}

#[test]
fn global_order_is_optional_unique_all_or_none_and_range_checked() {
    let dir = city_mod(ORDERED_ROUTES);
    let region = only_region(dir.path());
    let roads = region.roads.as_ref().expect("ordered network");
    assert_eq!(roads.roads[0].order, Some(2));
    assert_eq!(roads.rail[0].order, Some(0));
    assert_eq!(roads.waterways[0].order, Some(1));

    // Duplicate order across modes.
    let duplicate = ORDERED_ROUTES.replace("order = 0", "order = 2");
    let rejected = single_city_rejection(&duplicate, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("rail[0].order"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("also used by roads[0]"),
        "{}",
        rejected.message()
    );
    assert!(
        rejected.message().contains("unique"),
        "{}",
        rejected.message()
    );

    // Negative and too-large orders are typed validation findings, not TOML parse failures.
    let negative = ORDERED_ROUTES.replace("order = 0", "order = -1");
    let rejected = single_city_rejection(&negative, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("rail[0].order"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("outside 0..=4095"),
        "{}",
        rejected.message()
    );
    let too_large = ORDERED_ROUTES.replace("order = 0", "order = 4096");
    let rejected = single_city_rejection(&too_large, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.message().contains("outside 0..=4095"),
        "{}",
        rejected.message()
    );

    // All-or-none: omitting `order` on one path when another declares it is rejected.
    let partial_water = ORDERED_ROUTES.replace("order = 1\n", "");
    let rejected = single_city_rejection(&partial_water, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("waterways[0].order"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected
            .message()
            .contains("all transport paths must declare"),
        "{}",
        rejected.message()
    );
    let partial_road = ORDERED_ROUTES.replace("order = 2\n", "");
    let rejected = single_city_rejection(&partial_road, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("roads[0].order"),
        "{}",
        rejected.location()
    );

    // The maximum order (4095) is accepted.
    let max = ORDERED_ROUTES.replace("order = 0", "order = 4095");
    let dir = city_mod(&max);
    let region = only_region(dir.path());
    assert_eq!(region.roads.expect("network").rail[0].order, Some(4095));

    // Duplicate order within one section is rejected at the second declaration.
    let duplicate_roads = "[[roads]]\nclass = \"highway\"\norder = 1\npoints = [[-2048.0, 0.0], [0.0, 0.0]]\n\n[[roads]]\nclass = \"highway\"\norder = 1\npoints = [[0.0, 100.0], [2048.0, 100.0]]\n";
    let rejected = single_city_rejection(duplicate_roads, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("roads[1].order"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("also used by roads[0]"),
        "{}",
        rejected.message()
    );
    let duplicate_rail = "[[roads]]\nclass = \"highway\"\norder = 0\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[rail]]\nclass = \"rail-a\"\norder = 1\npoints = [[-1000.0, 1000.0], [0.0, 1000.0]]\n\n[[rail]]\nclass = \"rail-b\"\norder = 1\npoints = [[0.0, 1200.0], [1000.0, 1200.0]]\n";
    let rejected = single_city_rejection(duplicate_rail, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("rail[1].order"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("also used by rail[0]"),
        "{}",
        rejected.message()
    );
}

#[test]
fn z_meters_is_validated_and_kept_per_path() {
    let dir = city_mod(Z_ROUTES);
    let region = only_region(dir.path());
    let roads = region.roads.expect("network");
    assert_eq!(roads.roads[0].z_meters, Some(-4096.0));
    assert_eq!(roads.rail[0].z_meters, Some(4096.0));

    for (value, needle) in [
        ("nan", "finite"),
        ("inf", "finite"),
        ("-4097.0", "outside the supported transport elevation range"),
        ("4097.0", "outside the supported transport elevation range"),
    ] {
        let routes = Z_ROUTES.replace("zMeters = 4096.0", &format!("zMeters = {value}"));
        let rejected = single_city_rejection(&routes, true);
        assert_eq!(
            rejected.rule(),
            RuleId::InvalidRoadNetwork,
            "zMeters = {value}"
        );
        assert!(
            rejected.location().ends_with("rail[0].zMeters"),
            "{}",
            rejected.location()
        );
        assert!(
            rejected.message().contains(needle),
            "{value}: {}",
            rejected.message()
        );
    }
}

#[test]
fn transport_ids_are_safe_and_unique_across_all_sections() {
    let cross_section = format!(
        "{SPINE}\n[[rail]]\nid = \"spine\"\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n"
    );
    let rejected = single_city_rejection(&cross_section, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("rail[0].id"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("used more than once"),
        "{}",
        rejected.message()
    );
    assert!(
        rejected
            .message()
            .contains("unique across roads, rail and waterways"),
        "{}",
        rejected.message()
    );

    let rail_water = format!(
        "{SPINE}\n[[rail]]\nid = \"shared\"\nclass = \"rail-b\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n\n[[waterways]]\nid = \"shared\"\nclass = \"water-b\"\npoints = [[-1000.0, -1000.0], [1000.0, -1000.0]]\n"
    );
    let rejected = single_city_rejection(&rail_water, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("waterways[0].id"),
        "{}",
        rejected.location()
    );

    let unsafe_id = format!(
        "{SPINE}\n[[rail]]\nid = \"bad id\"\nclass = \"rail-b\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n"
    );
    let rejected = single_city_rejection(&unsafe_id, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("rail[0].id"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("identifier"),
        "{}",
        rejected.message()
    );
}

#[test]
fn rail_and_water_validate_classes_points_and_geometry() {
    let cases = [
        (
            "[[roads]]\nclass = \"rail\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n".to_string(),
            "roads[0].class",
            "unknown road class 'rail'",
        ),
        (
            format!(
                "{SPINE}\n[[rail]]\nclass = \"rail-e\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n"
            ),
            "rail[0].class",
            "unknown rail class 'rail-e'",
        ),
        (
            format!("{SPINE}\n[[rail]]\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n"),
            "rail[0].class",
            "rail entry needs a class",
        ),
        (
            format!(
                "{SPINE}\n[[waterways]]\nclass = \"water-d\"\npoints = [[-1000.0, -1000.0], [1000.0, -1000.0]]\n"
            ),
            "waterways[0].class",
            "unknown waterway class 'water-d'",
        ),
        (
            format!("{SPINE}\n[[waterways]]\npoints = [[-1000.0, -1000.0], [1000.0, -1000.0]]\n"),
            "waterways[0].class",
            "waterway entry needs a class",
        ),
        (
            format!("{SPINE}\n[[rail]]\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0]]\n"),
            "rail[0].points",
            "at least two points",
        ),
        (
            format!(
                "{SPINE}\n[[rail]]\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0], [-1000.0, 1000.0]]\n"
            ),
            "rail[0].points[1]",
            "consecutive rail points must be distinct",
        ),
        (
            format!(
                "{SPINE}\n[[waterways]]\nclass = \"water-a\"\npoints = [[-1000.0, -1000.0], [40000.0, -1000.0]]\n"
            ),
            "waterways[0].points[1]",
            "outside the region",
        ),
        (
            format!("{SPINE}\n[[rail]]\nclass = \"rail-a\"\npoints = [[0.0, nan], [1.0, 0.0]]\n"),
            "rail[0].points[0]",
            "rail point must be finite",
        ),
        (
            format!(
                "{SPINE}\n[[waterways]]\nclass = \"water-a\"\npoints = [[0.0, -1000.0], [1000.0, 1000.0], [1000.0, 1000.0]]\n"
            ),
            "waterways[0].points[2]",
            "consecutive waterway points must be distinct",
        ),
    ];
    for (routes, location_suffix, message_part) in cases {
        let rejected = single_city_rejection(&routes, true);
        assert_eq!(
            rejected.rule(),
            RuleId::InvalidRoadNetwork,
            "{location_suffix}"
        );
        assert!(
            rejected.location().ends_with(location_suffix),
            "{location_suffix}: {}",
            rejected.location()
        );
        assert!(
            rejected.message().contains(message_part),
            "{message_part}: {}",
            rejected.message()
        );
    }
}

#[test]
fn rail_and_water_require_a_road_network_and_map() {
    let rail_only =
        "[[rail]]\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n";
    let rejected = single_city_rejection(rail_only, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("routes.toml:rail"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("at least one [[roads]] entry"),
        "{}",
        rejected.message()
    );
    let water_only =
        "[[waterways]]\nclass = \"water-a\"\npoints = [[-1000.0, -1000.0], [1000.0, -1000.0]]\n";
    let rejected = single_city_rejection(water_only, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("routes.toml:waterways"),
        "{}",
        rejected.location()
    );

    // Missing [map]: rail-only reports the rail section; roads+rail reports the existing roads section.
    let rejected = single_city_rejection(rail_only, false);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("routes.toml:rail"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("require [map]"),
        "{}",
        rejected.message()
    );
    let with_rail = format!(
        "{SPINE}\n[[rail]]\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n"
    );
    let rejected = single_city_rejection(&with_rail, false);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("routes.toml:roads"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("require [map]"),
        "{}",
        rejected.message()
    );
}

#[test]
fn rail_and_water_do_not_change_connectivity_portals_markers_or_trade() {
    let base = format!("{SPINE}\n[trade]\nmode = \"auto\"\n");
    let extended = format!(
        "{SPINE}\n[[rail]]\nid = \"rail-1\"\nclass = \"rail-a\"\npoints = [[-1000.0, 1000.0], [1000.0, 1000.0]]\n\n[[waterways]]\nid = \"water-1\"\nclass = \"water-a\"\npoints = [[-1000.0, -1000.0], [1000.0, -1000.0]]\n\n[trade]\nmode = \"auto\"\n"
    );
    let base_dir = city_mod(&base);
    let extended_dir = city_mod(&extended);
    let base_region = only_region(base_dir.path());
    let extended_region = only_region(extended_dir.path());
    let base_roads = base_region.roads.as_ref().expect("base roads");
    let extended_roads = extended_region.roads.as_ref().expect("extended roads");
    assert_eq!(base_roads.roads, extended_roads.roads);
    assert_eq!(base_roads.portals, extended_roads.portals);
    assert_eq!(base_roads.edge_markers, extended_roads.edge_markers);
    assert_eq!(base_roads.connectivity, extended_roads.connectivity);
    assert_eq!(base_region.trade_routes, extended_region.trade_routes);
    assert_eq!(base_roads.rail.len(), 0);
    assert_eq!(base_roads.waterways.len(), 0);
    assert_eq!(extended_roads.rail.len(), 1);
    assert_eq!(extended_roads.waterways.len(), 1);
}

#[test]
fn authored_portals_require_a_portal_attachable_road_class() {
    // `access`, `city-spur` and `great-works-access` are real road classes but cannot host a
    // portal; validation rejects the authored portal instead of letting synthesis fail on it.
    for class in ["access", "city-spur", "great-works-access"] {
        let routes = format!(
            "[[roads]]\nclass = \"{class}\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n"
        );
        let rejected = single_city_rejection(&routes, true);
        assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork, "{class}");
        assert!(
            rejected.location().ends_with("portals[0].xMeters"),
            "{class}: {}",
            rejected.location()
        );
        assert!(
            rejected
                .message()
                .contains(&format!("road class '{class}'")),
            "{class}: {}",
            rejected.message()
        );
        assert!(
            rejected.message().contains("cannot host a portal"),
            "{class}: {}",
            rejected.message()
        );
        assert!(
            rejected
                .message()
                .contains("highway, connector, bridge, ramp and stub"),
            "{class}: {}",
            rejected.message()
        );
    }
    // Every portal-attachable class still accepts the same authored portal.
    for class in ["highway", "connector", "bridge", "ramp", "stub"] {
        let routes = format!(
            "[[roads]]\nclass = \"{class}\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n"
        );
        let dir = city_mod(&routes);
        let region = only_region(dir.path());
        let roads = region.roads.expect("network");
        let portal = &roads.portals[0];
        assert_eq!(portal.source, PortalSource::Authored, "{class}");
        assert_eq!((portal.x_meters, portal.y_meters), (0.0, 0.0), "{class}");
        assert_eq!(
            roads.connectivity.city_component("solo"),
            Some(0),
            "{class}"
        );
    }
    // Authored portal within 1 m of an attachable highway is accepted even when a non-attachable
    // access road is closer (distance 0); connectivity follows the highway component synthesis
    // will attach the portal to, so validation and synthesis cannot disagree.
    let mixed = "[[roads]]\nclass = \"access\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[roads]]\nclass = \"highway\"\npoints = [[-2048.0, 0.5], [2048.0, 0.5]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n";
    let dir = city_mod(mixed);
    let region = only_region(dir.path());
    let roads = region.roads.expect("network");
    let portal = &roads.portals[0];
    assert_eq!(portal.source, PortalSource::Authored);
    assert_eq!((portal.x_meters, portal.y_meters), (0.0, 0.0));
    let component = roads
        .connectivity
        .components()
        .iter()
        .find(|component| component.cities == vec!["solo".to_string()])
        .expect("city component");
    assert_eq!(
        component.roads,
        vec![1],
        "portal attaches to the highway component, not the closer access"
    );
}

#[test]
fn derived_portals_use_only_portal_attachable_roads() {
    // No portal-attachable road authored: derivation fails closed instead of attaching to an
    // access/city-spur/great-works-access road that synthesis cannot host a portal on.
    for class in ["access", "city-spur", "great-works-access"] {
        let routes =
            format!("[[roads]]\nclass = \"{class}\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n");
        let rejected = single_city_rejection(&routes, true);
        assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork, "{class}");
        assert!(
            rejected.location().ends_with("routes.toml:portals"),
            "{class}: {}",
            rejected.location()
        );
        assert!(
            rejected.message().contains("no road within 4096 m"),
            "{class}: {}",
            rejected.message()
        );
        assert!(
            rejected
                .message()
                .contains("no portal-attachable road is authored"),
            "{class}: {}",
            rejected.message()
        );
        assert!(
            rejected.message().contains("cannot host a portal"),
            "{class}: {}",
            rejected.message()
        );
    }
    // Nearest road through the city centre is `access`; the highway 500 m north is
    // portal-attachable, so the derived portal lands on the highway and the city joins its component.
    let routes = "[[roads]]\nclass = \"access\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[roads]]\nclass = \"highway\"\npoints = [[-2048.0, 500.0], [2048.0, 500.0]]\n";
    let dir = city_mod(routes);
    let region = only_region(dir.path());
    let roads = region.roads.expect("network");
    let portal = &roads.portals[0];
    assert_eq!(portal.source, PortalSource::Derived);
    assert_eq!((portal.x_meters, portal.y_meters), (0.0, 500.0));
    let component = roads
        .connectivity
        .components()
        .iter()
        .find(|component| component.cities == vec!["solo".to_string()])
        .expect("city component");
    assert_eq!(
        component.roads,
        vec![1],
        "derived portal skips the closer access road"
    );

    // A non-attachable road within 4096 m does not satisfy derivation when the only attachable
    // road is farther than 4096 m.
    let far = "[[roads]]\nclass = \"access\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[roads]]\nclass = \"highway\"\npoints = [[-1000.0, 5000.0], [1000.0, 5000.0]]\n";
    let rejected = single_city_rejection(far, true);
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.message().contains("no road within 4096 m"),
        "{}",
        rejected.message()
    );
    assert!(
        rejected
            .message()
            .contains("nearest portal-attachable road is 5000.0 m away"),
        "{}",
        rejected.message()
    );
}
