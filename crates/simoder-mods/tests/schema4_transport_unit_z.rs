#![forbid(unsafe_code)]

//! Portal and edge-marker unit elevations resolve from their attached road paths: a RoadPortal
//! takes the `z` of the portal-attachable path at the portal, a city edge marker the `z` of its
//! exit-trail path at the marker, while CityBoxes keep `road_elevation` and the region plot
//! anchor takes the city's region terrain (F0 centre) height.

mod common;

use common::game_data::ensure_game_data;
use common::schema4::*;
use common::transport::*;
use simoder_mods::schema4::{
    CITY_BOX_ID, EDGE_MARKER_UNIT_ID, ROAD_PORTAL_ID, SHARED_PLOT_ANCHOR_ID, UnitTable,
    gunzip_state, plan_region,
};

const REGION: &str = "transport-unit-z";
const CITY: &str = "solo";
const EXTENT: u32 = 32_768;

/// One 8 km city at the origin, a highway through the outside portal at (5000, 0) and an entry
/// city-spur that crosses the city border (x = 4096) to a dead end at (3800, 0). Portals attach to
/// the highway; the edge marker lands 80 m inside the border at (4016, 0) on the spur.
const ROUTES_PATHS: &str = r#"[[roads]]
id = "highway"
class = "highway"
zMeters = -860.0
points = [[5000.0, -4000.0], [5000.0, 0.0], [5000.0, 4000.0]]

[[roads]]
id = "entry"
class = "city-spur"
zMeters = -864.0
points = [[5000.0, 0.0], [4100.0, 0.0], [3800.0, 0.0]]

[[portals]]
city = "solo"
xMeters = 5000.0
yMeters = 0.0
"#;

/// The same network without `zMeters`: both units fall back to the road elevation (-846).
const ROUTES_DEFAULT: &str = r#"[[roads]]
id = "highway"
class = "highway"
points = [[5000.0, -4000.0], [5000.0, 0.0], [5000.0, 4000.0]]

[[roads]]
id = "entry"
class = "city-spur"
points = [[5000.0, 0.0], [4100.0, 0.0], [3800.0, 0.0]]

[[portals]]
city = "solo"
xMeters = 5000.0
yMeters = 0.0
"#;

/// Synthesize the mod and return the region site-0 and city unit tables.
fn planned_tails(routes: &str) -> (UnitTable, UnitTable) {
    let dir = write_transport_mod(REGION, EXTENT, &[(CITY, 8192, 0.0, 0.0)], &[], routes);
    let region = only_region(dir.path());
    let plan = plan_region(dir.path(), &region).expect("plan");
    let region_raw =
        gunzip_state(&plan_entry(&plan, "region.state", None).data).expect("region gzip");
    let (region_units, _) = state_tails(&region_raw);
    let city_raw =
        gunzip_state(&plan_entry(&plan, "city.egb", Some(CITY)).data).expect("city gzip");
    let (city_units, _) = state_tails(&city_raw);
    (region_units, city_units)
}

/// Position of the single unit with `id`, failing when the family is absent.
fn unit_position(units: &UnitTable, id: u32) -> [f32; 3] {
    units
        .units
        .iter()
        .find(|unit| unit.id == id)
        .unwrap_or_else(|| panic!("missing unit 0x{id:08X}"))
        .position
}

#[test]
fn portal_and_edge_marker_z_follow_attached_road_paths() {
    ensure_game_data();
    let (region_units, city_units) = planned_tails(ROUTES_PATHS);
    assert_eq!(
        unit_position(&region_units, SHARED_PLOT_ANCHOR_ID)[2],
        -1024.0,
        "region plot anchor uses the region-terrain F0 centre (zero fixture word -> -1024), not road_elevation"
    );
    let portal = unit_position(&city_units, ROAD_PORTAL_ID);
    assert_eq!((portal[0], portal[1]), (5000.0, 0.0));
    assert_eq!(
        portal[2], -860.0,
        "road portal z follows the attached highway path"
    );
    let marker = unit_position(&city_units, EDGE_MARKER_UNIT_ID);
    assert_eq!((marker[0], marker[1]), (4016.0, 0.0));
    assert_eq!(
        marker[2], -864.0,
        "edge marker z follows the city-spur exit trail"
    );
    let boxes: Vec<_> = city_units
        .units
        .iter()
        .filter(|unit| unit.id == CITY_BOX_ID)
        .collect();
    assert_eq!(boxes.len(), 1, "one CityBox for the single region city");
    assert!(
        boxes.iter().all(|unit| unit.position[2] == -846.0),
        "CityBox keeps road_elevation"
    );
}

#[test]
fn portal_and_edge_marker_z_fall_back_to_road_elevation_without_z_meters() {
    ensure_game_data();
    let (_region_units, city_units) = planned_tails(ROUTES_DEFAULT);
    assert_eq!(
        unit_position(&city_units, ROAD_PORTAL_ID)[2],
        -846.0,
        "road portal falls back to road_elevation"
    );
    assert_eq!(
        unit_position(&city_units, EDGE_MARKER_UNIT_ID)[2],
        -846.0,
        "edge marker falls back to road_elevation"
    );
}
