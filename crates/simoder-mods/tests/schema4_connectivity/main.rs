//! Regional road network, portal, edge-marker and connectivity tests: Fixture A (3 disconnected
//! pairs + 2 Great Works), Fixture B (central ring +
//! chord + 3 Great Works), the B2 detached-spine negative control, derived defaults and fail-closed
//! road-network validation.

#[path = "../common/mod.rs"]
mod common;

use common::game_data::ensure_game_data;

use common::schema4::*;

use simoder_mods::schema4::{
    EdgeMarkerSource, PortalSource, RegionRoads, RoadClass, RuleId, plan_region,
};

const REGION: &str = "connectivity";

/// Build a 32 km region.toml with `[map]`, `[[map.cities]]` and optional Great Works.
fn region_32km(region: &str, cities: &[(&str, f64, f64)], great_works: &str) -> String {
    let mut text = region_toml(region)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    text.push_str("\n[map]\n");
    for (name, x, y) in cities {
        text.push_str(&format!(
            "[[map.cities]]\ncity = \"{name}\"\nxMeters = {x:.1}\nyMeters = {y:.1}\n"
        ));
    }
    text.push_str(great_works);
    text
}

/// Write a complete synthesizable mod: manifest, region.toml text, 8 km cities with 1024² height
/// rasters, shared artwork and an optional `routes.toml`.
fn write_mod(
    region: &str,
    region_text: &str,
    cities: &[(&str, f64, f64)],
    routes: Option<&str>,
) -> tempfile::TempDir {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[region]).as_bytes());
    write(
        root,
        &format!("regions/{region}/region.toml"),
        region_text.as_bytes(),
    );
    let png = grayscale16_png(1, 1);
    for image in [
        "images/icon.png",
        "images/thumb.png",
        "images/map.png",
        "images/city.png",
    ] {
        write(root, image, &png);
    }
    for (city, _, _) in cities {
        write(
            root,
            &format!("regions/{region}/cities/{city}/city.toml"),
            city_toml(city).as_bytes(),
        );
    }
    if let Some(routes) = routes {
        write(
            root,
            &format!("regions/{region}/routes.toml"),
            routes.as_bytes(),
        );
    }
    dir
}

const FIXTURE_A_CITIES: [(&str, f64, f64); 6] = [
    ("a1", -12288.0, 12288.0),
    ("a2", -12288.0, 4096.0),
    ("b1", 4096.0, 12288.0),
    ("b2", 4096.0, 4096.0),
    ("c1", -4096.0, -4096.0),
    ("c2", -4096.0, -12288.0),
];

const FIXTURE_A_GREAT_WORKS: &str = "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = -4096.0\nyMeters = 4096.0\n\n[[map.greatWorks]]\nid = \"gw2\"\nxMeters = 4096.0\nyMeters = -12288.0\n";

const FIXTURE_A_ROADS: &str = "[[roads]]
id = \"a-spine\"
points = [[-10240.0, -16384.0], [-10240.0, 16384.0]]

[[roads]]
id = \"b-spine\"
points = [[6144.0, 0.0], [6144.0, 4096.0], [6144.0, 16384.0]]

[[roads]]
id = \"b-gw1-spur\"
points = [[6144.0, 4096.0], [-4096.0, 4096.0]]

[[roads]]
id = \"c-spine\"
points = [[-2048.0, -16384.0], [-2048.0, -12288.0], [-2048.0, 0.0]]

[[roads]]
id = \"c-gw2-spur\"
points = [[-2048.0, -12288.0], [4096.0, -12288.0]]
";

const FIXTURE_A_PORTALS: &str = "[[portals]]
city = \"a1\"
xMeters = -10240.0
yMeters = 12288.0

[[portals]]
city = \"a2\"
xMeters = -10240.0
yMeters = 4096.0

[[portals]]
city = \"b1\"
xMeters = 6144.0
yMeters = 12288.0

[[portals]]
city = \"b2\"
xMeters = 6144.0
yMeters = 4096.0

[[portals]]
city = \"c1\"
xMeters = -2048.0
yMeters = -4096.0

[[portals]]
city = \"c2\"
xMeters = -2048.0
yMeters = -12288.0
";

fn fixture_a_routes(trade: &str, portals: bool) -> String {
    let mut text = String::from(FIXTURE_A_ROADS);
    if portals {
        text.push('\n');
        text.push_str(FIXTURE_A_PORTALS);
    }
    if !trade.is_empty() {
        text.push('\n');
        text.push_str(trade);
    }
    text
}

fn fixture_a_mod(trade: &str) -> tempfile::TempDir {
    write_mod(
        REGION,
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&fixture_a_routes(trade, true)),
    )
}

const FIXTURE_B_CITIES: [(&str, f64, f64); 6] = [
    ("b1", -8192.0, -8192.0),
    ("b2", 0.0, -8192.0),
    ("b3", 8192.0, -8192.0),
    ("t1", -8192.0, 8192.0),
    ("t2", 0.0, 8192.0),
    ("t3", 8192.0, 8192.0),
];

const FIXTURE_B_GREAT_WORKS: &str = "\n[[map.greatWorks]]\nid = \"gw1\"\nxMeters = -8192.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw2\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[map.greatWorks]]\nid = \"gw3\"\nxMeters = 8192.0\nyMeters = 0.0\n";

/// Fixture B roads: central ring, chord through the three Great Works, six city spines.
/// `t2_top` controls the T2 upper spine: `None` (full 2600..12288), `Some((4096.0, 12288.0))` for
/// the B2 detached-spine negative control.
fn fixture_b_routes(t2_top: Option<(f64, f64)>) -> String {
    let (t2_start, t2_end) = t2_top.unwrap_or((2600.0, 12288.0));
    format!(
        "[[roads]]
id = \"ring-north\"
points = [[-12288.0, 2600.0], [12288.0, 2600.0]]

[[roads]]
id = \"ring-south\"
points = [[-12288.0, -2600.0], [12288.0, -2600.0]]

[[roads]]
id = \"ring-west\"
points = [[-12288.0, -2600.0], [-12288.0, 0.0], [-12288.0, 2600.0]]

[[roads]]
id = \"ring-east\"
points = [[12288.0, -2600.0], [12288.0, 0.0], [12288.0, 2600.0]]

[[roads]]
id = \"chord\"
points = [[-16384.0, 0.0], [-12288.0, 0.0], [0.0, 0.0], [12288.0, 0.0], [16384.0, 0.0]]

[[roads]]
id = \"t1-spine\"
points = [[-6144.0, 2600.0], [-6144.0, 12288.0]]

[[roads]]
id = \"t2-spine\"
points = [[2048.0, {t2_start:.1}], [2048.0, {t2_end:.1}]]

[[roads]]
id = \"t3-spine\"
points = [[10240.0, 2600.0], [10240.0, 12288.0]]

[[roads]]
id = \"b1-spine\"
points = [[-6144.0, -12288.0], [-6144.0, -2600.0]]

[[roads]]
id = \"b2-spine\"
points = [[2048.0, -12288.0], [2048.0, -2600.0]]

[[roads]]
id = \"b3-spine\"
points = [[10240.0, -12288.0], [10240.0, -2600.0]]

[[portals]]
city = \"t1\"
xMeters = -6144.0
yMeters = 8192.0

[[portals]]
city = \"t2\"
xMeters = 2048.0
yMeters = 8192.0

[[portals]]
city = \"t3\"
xMeters = 10240.0
yMeters = 8192.0

[[portals]]
city = \"b1\"
xMeters = -6144.0
yMeters = -8192.0

[[portals]]
city = \"b2\"
xMeters = 2048.0
yMeters = -8192.0

[[portals]]
city = \"b3\"
xMeters = 10240.0
yMeters = -8192.0
"
    )
}

fn fixture_b_mod(t2_top: Option<(f64, f64)>) -> tempfile::TempDir {
    write_mod(
        REGION,
        &region_32km(REGION, &FIXTURE_B_CITIES, FIXTURE_B_GREAT_WORKS),
        &FIXTURE_B_CITIES,
        Some(&fixture_b_routes(t2_top)),
    )
}

fn roads_of(region: &simoder_mods::schema4::RegionSource) -> &RegionRoads {
    region.roads.as_ref().expect("road network")
}

fn portal_coords(roads: &RegionRoads, city: &str) -> (f64, f64, PortalSource) {
    let portal = roads
        .portal_for(city)
        .unwrap_or_else(|| panic!("portal for {city}"));
    (portal.x_meters, portal.y_meters, portal.source)
}

/// 32 km region with one centred 8 km city and a verbatim `routes.toml`; `map` controls whether
/// `[map]`/`[[map.cities]]` is authored.
fn single_city_routes(routes: &str, with_map: bool) -> tempfile::TempDir {
    ensure_game_data();
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    let mut region = region_toml(REGION)
        .replace("widthMeters = 8192", "widthMeters = 32768")
        .replace("heightMeters = 8192", "heightMeters = 32768");
    if with_map {
        region.push_str("\n[map]\n[[map.cities]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n");
    }
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region.as_bytes(),
    );
    write(
        root,
        &format!("regions/{REGION}/cities/solo/city.toml"),
        city_toml("solo").as_bytes(),
    );
    write(
        root,
        &format!("regions/{REGION}/routes.toml"),
        routes.as_bytes(),
    );
    dir
}

fn road_rejection(routes: &str) -> (RuleId, String, String) {
    let dir = single_city_routes(routes, true);
    let rejected = rejection(dir.path());
    (
        rejected.rule(),
        rejected.location().to_string(),
        rejected.message().to_string(),
    )
}

mod connectivity_fixtures;
mod connectivity_roads;
