//! Shared Fixture A/B builders for the EGB synthesis integration tests.
//!
//! Fixture A: six cities in three two-city clusters (A1/A2, B1/B2, C1/C2), two Great Works
//! (GW0 attached to cluster B, GW1 to cluster C). Fixture B: six cities in one component with
//! three Great Works attached. Coordinates and road layouts are fixed synthetic fixtures.

use simoder_mods::schema4::{
    CITY_BOX_HALF_METERS, ConnectivitySummary, EdgeMarkerLocal, EdgeMarkerSpec, GreatWorkPlacement,
    PathSet, RegionCityPlacement, RegionalEgbInput, RegionalPortal, RoadClass, RoadSpec,
    UnitOptions,
};

/// Road elevation for every fixture road and ground-level unit (metres).
pub const Z: f32 = -846.0;
/// First allocated binding uid (city uids are `0x534D0000..5`; Great-Work uids follow).
pub const CITY_UID_BASE: u32 = 0x534D_0000;
/// Region page extent used by both fixtures (32 km × 32 km).
pub const REGION_EXTENT: [f64; 2] = [32768.0, 32768.0];

/// Fixture A city origins (A1, A2, B1, B2, C1, C2), in binding order.
pub const ORIGINS_A: [[f32; 2]; 6] = [
    [-12288.0, 12288.0],
    [-12288.0, 4096.0],
    [4096.0, 12288.0],
    [4096.0, 4096.0],
    [-4096.0, -4096.0],
    [-4096.0, -12288.0],
];
/// Fixture A Great-Work centres (GW0 attached to cluster B, GW1 to cluster C).
pub const WORKS_A: [[f32; 2]; 2] = [[-4096.0, 4096.0], [4096.0, -12288.0]];
/// Fixture B city origins (T1, T2, T3, B1, B2, B3), in binding order.
pub const ORIGINS_B: [[f32; 2]; 6] = [
    [-8192.0, 8192.0],
    [0.0, 8192.0],
    [8192.0, 8192.0],
    [-8192.0, -8192.0],
    [0.0, -8192.0],
    [8192.0, -8192.0],
];
/// Fixture B Great-Work centres along the central chord (all in the single road component).
pub const WORKS_B: [[f32; 2]; 3] = [[-8192.0, 0.0], [0.0, 0.0], [8192.0, 0.0]];
/// Every fixture portal is at city-local `(2048, 0)`; Fixture B top/bottom spurs are at those
/// absolute X coordinates while Fixture A portals sit on the spine at `origin + (2048, 0)`.
pub const PORTAL_LOCAL: [f32; 2] = [2048.0, 0.0];
/// Fixture B portal region X coordinates (T1..B3); Y is the city origin Y.
pub const PORTAL_X_B: [f32; 6] = [-6144.0, 2048.0, 10240.0, -6144.0, 2048.0, 10240.0];
/// Fixture A expected edge-marker locals: A1/A2/B1/C1 north border, B2/C2 south border.
pub const MARKER_LOCAL_A: [[f32; 2]; 6] = [
    [2048.0, 4016.0],
    [2048.0, 4016.0],
    [2048.0, 4016.0],
    [2048.0, -4016.0],
    [2048.0, 4016.0],
    [2048.0, -4016.0],
];
/// Fixture B expected edge-marker locals: top row north border, bottom row south border.
pub const MARKER_LOCAL_B: [[f32; 2]; 6] = [
    [2048.0, 4016.0],
    [2048.0, 4016.0],
    [2048.0, 4016.0],
    [2048.0, -4016.0],
    [2048.0, -4016.0],
    [2048.0, -4016.0],
];
/// Identity rotation (`+Y` outward).
pub const ROT_IDENTITY: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
/// Negated X/Y rotation (`-Y` outward, `diag(-1,-1,1)`).
pub const ROT_NEGATED: [f32; 9] = [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0];

/// Fixture A roads. The B crossbar and C horizontal are authored as `Connector` to exercise the
/// class metadata; both classes encode as `0x017A430A`.
pub fn roads_a() -> Vec<RoadSpec> {
    let specs: &[(RoadClass, &[(f64, f64)])] = &[
        (
            RoadClass::Highway,
            &[
                (-10240.0, -16384.0),
                (-10240.0, 4096.0),
                (-10240.0, 12288.0),
                (-10240.0, 16384.0),
            ],
        ),
        (
            RoadClass::Highway,
            &[
                (6144.0, 0.0),
                (6144.0, 4096.0),
                (6144.0, 12288.0),
                (6144.0, 16384.0),
            ],
        ),
        (RoadClass::Connector, &[(6144.0, 4096.0), (-4096.0, 4096.0)]),
        (
            RoadClass::Highway,
            &[
                (-2048.0, -16384.0),
                (-2048.0, -12288.0),
                (-2048.0, -4096.0),
                (-2048.0, 0.0),
            ],
        ),
        (
            RoadClass::Connector,
            &[(-2048.0, -12288.0), (4096.0, -12288.0)],
        ),
    ];
    specs
        .iter()
        .map(|&(class, points)| RoadSpec {
            class,
            points: points.iter().map(|&(x, y)| [x, y]).collect(),
            order: None,
            z_meters: None,
        })
        .collect()
}

/// Fixture B roads: two spines, two ring sides, central chord (with GW vertices) and six spurs.
pub fn roads_b() -> Vec<RoadSpec> {
    let specs: &[(RoadClass, &[(f64, f64)])] = &[
        (
            RoadClass::Highway,
            &[
                (-12288.0, 2600.0),
                (-6144.0, 2600.0),
                (2048.0, 2600.0),
                (10240.0, 2600.0),
                (12288.0, 2600.0),
            ],
        ),
        (
            RoadClass::Highway,
            &[
                (-12288.0, -2600.0),
                (-6144.0, -2600.0),
                (2048.0, -2600.0),
                (10240.0, -2600.0),
                (12288.0, -2600.0),
            ],
        ),
        (
            RoadClass::Connector,
            &[(-12288.0, -2600.0), (-12288.0, 0.0), (-12288.0, 2600.0)],
        ),
        (
            RoadClass::Highway,
            &[(12288.0, -2600.0), (12288.0, 0.0), (12288.0, 2600.0)],
        ),
        (
            RoadClass::Highway,
            &[
                (-16384.0, 0.0),
                (-12288.0, 0.0),
                (-8192.0, 0.0),
                (0.0, 0.0),
                (8192.0, 0.0),
                (12288.0, 0.0),
                (16384.0, 0.0),
            ],
        ),
        (
            RoadClass::Highway,
            &[(-6144.0, 2600.0), (-6144.0, 8192.0), (-6144.0, 12288.0)],
        ),
        (
            RoadClass::Highway,
            &[(2048.0, 2600.0), (2048.0, 8192.0), (2048.0, 12288.0)],
        ),
        (
            RoadClass::Highway,
            &[(10240.0, 2600.0), (10240.0, 8192.0), (10240.0, 12288.0)],
        ),
        (
            RoadClass::Highway,
            &[(-6144.0, -12288.0), (-6144.0, -8192.0), (-6144.0, -2600.0)],
        ),
        (
            RoadClass::Highway,
            &[(2048.0, -12288.0), (2048.0, -8192.0), (2048.0, -2600.0)],
        ),
        (
            RoadClass::Highway,
            &[(10240.0, -12288.0), (10240.0, -8192.0), (10240.0, -2600.0)],
        ),
    ];
    specs
        .iter()
        .map(|&(class, points)| RoadSpec {
            class,
            points: points.iter().map(|&(x, y)| [x, y]).collect(),
            order: None,
            z_meters: None,
        })
        .collect()
}

fn cities(origins: &[[f32; 2]]) -> Vec<RegionCityPlacement> {
    origins
        .iter()
        .enumerate()
        .map(|(index, &[x, y])| RegionCityPlacement {
            uid: CITY_UID_BASE + index as u32,
            x_meters: x,
            y_meters: y,
            anchor_z: Z,
            box_half_meters: [CITY_BOX_HALF_METERS; 2],
            deposit_ratings: None,
        })
        .collect()
}

fn works(centres: &[[f32; 2]], first_uid: u32) -> Vec<GreatWorkPlacement> {
    centres
        .iter()
        .enumerate()
        .map(|(index, &[x, y])| GreatWorkPlacement {
            site_uid: first_uid + index as u32,
            x_meters: x,
            y_meters: y,
        })
        .collect()
}

/// Complete Fixture A input; `options` selects minimal (Tier R1 / core city) or full (R1+R2+C2).
pub fn fixture_a(options: UnitOptions) -> RegionalEgbInput {
    super::game_data::ensure_game_data();
    let cities = cities(&ORIGINS_A);
    let great_works = works(&WORKS_A, CITY_UID_BASE + ORIGINS_A.len() as u32);
    let portals = ORIGINS_A
        .iter()
        .enumerate()
        .map(|(index, &[x, y])| RegionalPortal {
            city_index: index,
            x_meters: f64::from(x) + f64::from(PORTAL_LOCAL[0]),
            y_meters: f64::from(y) + f64::from(PORTAL_LOCAL[1]),
        })
        .collect();
    let edge_markers = ORIGINS_A
        .iter()
        .enumerate()
        .map(|(index, &[x, y])| EdgeMarkerSpec {
            x_meters: f64::from(x) + f64::from(MARKER_LOCAL_A[index][0]),
            y_meters: f64::from(y) + f64::from(MARKER_LOCAL_A[index][1]),
        })
        .collect();
    RegionalEgbInput {
        region_extent: REGION_EXTENT,
        cities,
        great_works,
        roads: roads_a(),
        portals,
        edge_markers,
        connectivity: ConnectivitySummary {
            city_components: vec![0, 0, 1, 1, 2, 2],
            great_work_components: vec![Some(1), Some(2)],
            city_reaches_external: vec![true; 6],
            great_work_reaches_external: vec![true; 2],
        },
        options,
        road_elevation: Z,
        internal_unit_uid_base: None,
        rail: Vec::new(),
        waterways: Vec::new(),
    }
}

/// Complete Fixture B input; `options` selects minimal or full.
pub fn fixture_b(options: UnitOptions) -> RegionalEgbInput {
    super::game_data::ensure_game_data();
    let cities = cities(&ORIGINS_B);
    let great_works = works(&WORKS_B, CITY_UID_BASE + ORIGINS_B.len() as u32);
    let portals = ORIGINS_B
        .iter()
        .enumerate()
        .map(|(index, &[_x, y])| RegionalPortal {
            city_index: index,
            x_meters: f64::from(PORTAL_X_B[index]),
            y_meters: f64::from(y) + f64::from(PORTAL_LOCAL[1]),
        })
        .collect();
    let edge_markers = ORIGINS_B
        .iter()
        .enumerate()
        .map(|(index, &[_x, y])| EdgeMarkerSpec {
            x_meters: f64::from(PORTAL_X_B[index])
                + f64::from(MARKER_LOCAL_B[index][0] - PORTAL_LOCAL[0]),
            y_meters: f64::from(y) + f64::from(MARKER_LOCAL_B[index][1]),
        })
        .collect();
    RegionalEgbInput {
        region_extent: REGION_EXTENT,
        cities,
        great_works,
        roads: roads_b(),
        portals,
        edge_markers,
        connectivity: ConnectivitySummary {
            city_components: vec![0; 6],
            great_work_components: vec![Some(0); 3],
            city_reaches_external: vec![true; 6],
            great_work_reaches_external: vec![true; 3],
        },
        options,
        road_elevation: Z,
        internal_unit_uid_base: None,
        rail: Vec::new(),
        waterways: Vec::new(),
    }
}

/// Expected edge-marker placement for one city: city-local position and rotation.
pub fn expected_marker(local: [f32; 2]) -> EdgeMarkerLocal {
    EdgeMarkerLocal {
        position: [local[0], local[1], Z],
        rotation: if local[1] < 0.0 {
            ROT_NEGATED
        } else {
            ROT_IDENTITY
        },
    }
}

/// Expected city-local edge-marker locals for Fixture A (A1..C2).
pub fn expected_marker_locals_a() -> [[f32; 2]; 6] {
    MARKER_LOCAL_A
}

/// Expected city-local edge-marker locals for Fixture B (T1..B3).
pub fn expected_marker_locals_b() -> [[f32; 2]; 6] {
    MARKER_LOCAL_B
}

/// Expected RoadPortal rotation for Fixture A: all six portals are identity (`+Y` outward).
pub const PORTAL_ROTATION_A: [[f32; 9]; 6] = [ROT_IDENTITY; 6];
/// Expected RoadPortal rotation for Fixture B: top row identity, bottom row `diag(-1,-1,1)`.
pub const PORTAL_ROTATION_B: [[f32; 9]; 6] = [
    ROT_IDENTITY,
    ROT_IDENTITY,
    ROT_IDENTITY,
    ROT_NEGATED,
    ROT_NEGATED,
    ROT_NEGATED,
];

/// Minimum distance from a point to any segment of a decoded path set (metres).
pub fn distance_to_path_set(point: [f32; 2], pathset: &PathSet) -> f32 {
    let mut best = f32::INFINITY;
    for segment in &pathset.segments {
        let a = pathset.points[segment.start_point as usize];
        let b = pathset.points[segment.end_point as usize];
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let length_squared = dx * dx + dy * dy;
        let t = if length_squared <= 1e-12 {
            0.0
        } else {
            (((point[0] - a[0]) * dx + (point[1] - a[1]) * dy) / length_squared).clamp(0.0, 1.0)
        };
        let distance = (point[0] - (a[0] + t * dx)).hypot(point[1] - (a[1] + t * dy));
        best = best.min(distance);
    }
    best
}
