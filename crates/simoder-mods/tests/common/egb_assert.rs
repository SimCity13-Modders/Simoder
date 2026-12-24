#![forbid(unsafe_code)]

//! Shared assertions for the EGB fixture integration tests: unit-table
//! template/map/uid checks, path-set graph contract checks, and the core city-unit layout check.

use std::collections::BTreeMap;

use simoder_mods::schema4::{
    CITY_UNIT_MAP_HALF, HIGHWAY_ENTRY_ID, IDENTITY_ROTATION, PathSet, PathSetRoute,
    SCHEMATIC_UNIT_Z, SITE_UID_BIN_KEY, UnitRecord, UnitTable, decode_pathset, sha256_hex,
    template,
};

use super::egb_fixtures::{CITY_UID_BASE, Z, expected_marker};

/// Compare a synthesized record against its Caspiar template, ignoring the patched id and site bin.
pub fn template_fields_match(unit: &UnitRecord, family: u32, variant: u32) {
    let template = template(family, variant).unwrap();
    assert_eq!(unit.graphics_group, template.graphics_group);
    assert_eq!(unit.graphics_state, template.graphics_state);
    assert_eq!(unit.flags, template.flags);
    assert_eq!(unit.scale, template.scale);
    assert_eq!(unit.control16, template.control16);
    let non_site = |bins: &[(u32, i32)]| -> Vec<(u32, i32)> {
        bins.iter()
            .copied()
            .filter(|(key, _)| *key != SITE_UID_BIN_KEY)
            .collect()
    };
    assert_eq!(
        non_site(&unit.bins),
        non_site(&template.bins),
        "non-site bins for 0x{family:08X}/{variant} uid 0x{:08X}",
        unit.uid
    );
}

/// Compare a record against its template, including the unpatched family id.
pub fn template_matches(unit: &UnitRecord, family: u32, variant: u32) {
    assert_eq!(unit.id, family, "id for 0x{family:08X}/{variant}");
    template_fields_match(unit, family, variant);
}

pub fn assert_map_xy(unit: &UnitRecord, map_half: f32) {
    assert_eq!(
        unit.map_x,
        (unit.position[0] + map_half) / (2.0 * map_half),
        "map_x uid 0x{:08X}",
        unit.uid
    );
    assert_eq!(
        unit.map_y,
        (unit.position[1] + map_half) / (2.0 * map_half),
        "map_y uid 0x{:08X}",
        unit.uid
    );
}

pub fn assert_unique_uids(table: &UnitTable) {
    let mut uids: Vec<u32> = table.units.iter().map(|unit| unit.uid).collect();
    uids.sort_unstable();
    let count = uids.len();
    uids.dedup();
    assert_eq!(uids.len(), count, "unit uids must be unique");
    assert_eq!(table.next_uid(), uids.last().copied().unwrap_or(0) + 1);
}

pub fn degree_histogram(points: usize, pathset: &PathSet) -> BTreeMap<usize, usize> {
    let mut degrees = vec![0usize; points];
    for segment in &pathset.segments {
        degrees[segment.start_point as usize] += 1;
        degrees[segment.end_point as usize] += 1;
    }
    let mut histogram = BTreeMap::new();
    for degree in degrees {
        *histogram.entry(degree).or_insert(0) += 1;
    }
    histogram
}

pub fn component_sizes(pathset: &PathSet) -> Vec<usize> {
    let count = pathset.points.len();
    let mut parent: Vec<usize> = (0..count).collect();
    fn find(parent: &mut [usize], mut node: usize) -> usize {
        while parent[node] != node {
            parent[node] = parent[parent[node]];
            node = parent[node];
        }
        node
    }
    for segment in &pathset.segments {
        let a = find(&mut parent, segment.start_point as usize);
        let b = find(&mut parent, segment.end_point as usize);
        if a != b {
            parent[a] = b;
        }
    }
    let mut sizes: BTreeMap<usize, usize> = BTreeMap::new();
    for node in 0..count {
        *sizes.entry(find(&mut parent, node)).or_insert(0) += 1;
    }
    let mut sizes: Vec<usize> = sizes.into_values().collect();
    sizes.sort_unstable();
    sizes
}

/// Walk the half-edge ring from `segment`'s **end** half-edge, mirroring native `0x60a0e0` as
/// called by the road-curve builder (`dir = 1`, `flip = 1`, `max = 1`).
///
/// Returns `(steps, first_exit)` where `steps` is the native `eax` count (number of ring-advance
/// steps until the walk reaches a half-edge of `segment` again, or `0` when the end half-edge is
/// self-linked) and `first_exit` is the first exit half-edge written to the `max = 1` output slot:
/// `(segment << 1) | (direction ^ 1)` for the first foreign segment met. The native road-curve
/// builder accepts a continuation only when `steps == 1` and the exit segment belongs to the same
/// path slot.
///
/// # Panics
///
/// Panics when a ring link points at a segment slot that does not exist.
pub fn native_walk_ring(pathset: &PathSet, segment: u32) -> (u32, Option<u32>) {
    let ring_next = |half_edge: u32| -> u32 {
        let slot = pathset
            .segments
            .get((half_edge >> 1) as usize)
            .unwrap_or_else(|| panic!("ring link targets missing segment slot {}", half_edge >> 1));
        if half_edge & 1 == 0 {
            slot.start_ring_next
        } else {
            slot.end_ring_next
        }
    };
    let mut half_edge = ring_next(segment * 2 + 1);
    let mut current = half_edge >> 1;
    let mut direction = half_edge & 1;
    if current == segment {
        return (0, None);
    }
    // `max = 1` keeps only the first exit event, which is what the native caller reads back.
    let first_exit = (current << 1) | (direction ^ 1);
    let mut steps = 0_u32;
    loop {
        half_edge = ring_next((current << 1) | direction);
        current = half_edge >> 1;
        direction = half_edge & 1;
        steps += 1;
        if current == segment {
            break;
        }
        assert!(
            steps <= pathset.segments.len() as u32 * 2,
            "ring walk from segment {segment} does not return to its starting segment"
        );
    }
    (steps, Some(first_exit))
}

/// Count how many curves native `0x60d640` writes for an arbitrary path record `(start_segment,
/// segment_count)` under the ring-walk contract (`path_slot` equality is checked against the
/// continuation segment's own `path` word).
///
/// This is the raw walker primitive behind [`native_path_curves_filled`]; tests use it to show that
/// an unsplit through-junction path record would stop after its first curve.
///
/// # Panics
///
/// Panics when the start or a continuation segment points outside the segment array.
pub fn native_walk_path_from(pathset: &PathSet, start_segment: u32, segment_count: u32) -> u32 {
    let mut segment = start_segment;
    let mut filled = 0_u32;
    for _ in 0..segment_count {
        let current = pathset
            .segments
            .get(segment as usize)
            .unwrap_or_else(|| panic!("path references missing segment {segment}"));
        filled += 1;
        let (steps, exit) = native_walk_ring(pathset, segment);
        if steps != 1 {
            break;
        }
        let Some(exit) = exit else { break };
        let next = exit >> 1;
        let Some(next_segment) = pathset.segments.get(next as usize) else {
            break;
        };
        if next_segment.path != current.path {
            break;
        }
        segment = next;
    }
    filled
}

/// Count how many curves native `0x60d640` writes for `path_slot` under the ring-walk contract.
///
/// The native builder computes a path's curve vector from the declared segment count, then walks
/// `start_segment` through the ring, advancing only when the ring walk returns `eax == 1` and the
/// next segment has the same `path_slot`. A mismatch stops curve writing early while the function
/// still returns the declared count, so the engine's curve sampler later reads uninitialized
/// curves (the NaN/hang). This returns the number of curves actually written: equal
/// the path's `segment_count` only when every continuation succeeds.
///
/// # Panics
///
/// Panics when the path record's start or continuation segment points outside the segment array.
pub fn native_path_curves_filled(pathset: &PathSet, path_slot: usize) -> u32 {
    let path = pathset.paths[path_slot];
    native_walk_path_from(pathset, path.start_segment, path.segment_count)
}

/// Rebuild one [`PathSetRoute`] per decoded path: the path's entry id plus its segments' vertices
/// in traversal order. Re-encoding the result exercises the encoder round-trip contract.
pub fn routes_from_pathset(pathset: &PathSet) -> Vec<PathSetRoute> {
    pathset
        .paths
        .iter()
        .map(|path| {
            let first = pathset.segments[path.start_segment as usize];
            let mut vertices = vec![pathset.points[first.start_point as usize]];
            for offset in 0..path.segment_count {
                let segment = pathset.segments[(path.start_segment + offset) as usize];
                vertices.push(pathset.points[segment.end_point as usize]);
            }
            PathSetRoute {
                entry_id: path.entry_id,
                vertices,
            }
        })
        .collect()
}

/// Assert every path fills all its declared curves under the native road-curve walker contract.
///
/// This is the regression check: a multi-segment path that passes through a
/// junction (a point whose ring has more than two half-edges) fails the `eax == 1` continuation
/// test after its first curve, so the native builder leaves the remaining curves uninitialized and
/// the engine sampler spins on NaNs. Encoding must split routes at junctions so this holds for
/// every path in every generated path set.
pub fn assert_native_path_walk(pathset: &PathSet) {
    for (path_slot, path) in pathset.paths.iter().enumerate() {
        assert!(
            path.segment_count >= 1,
            "path {path_slot} declares no segments"
        );
        let filled = native_path_curves_filled(pathset, path_slot);
        assert_eq!(
            filled, path.segment_count,
            "native road-curve walker fills {filled} of {} declared curves for path {path_slot} \
             (start segment {}, entry 0x{:08X}); the sampler would read uninitialized curves (issue #143)",
            path.segment_count, path.start_segment, path.entry_id
        );
    }
}

/// Assert the decoded path-set graph contract: expected counts, entry ids, degrees, components,
/// total length, shared-tangent count, contiguous per-path segment chains, ring links, and the
/// native road-curve walker contract ([`assert_native_path_walk`]).
pub fn assert_graph_contract(
    pathset: &PathSet,
    lengths: (usize, usize, usize, usize),
    expected_degrees: &[(usize, usize)],
    expected_components: &[usize],
    expected_length: f32,
    expected_shared_tangent_points: usize,
) {
    assert_eq!(
        (
            pathset.points.len(),
            pathset.tangents.len(),
            pathset.segments.len(),
            pathset.paths.len()
        ),
        lengths
    );
    assert_native_path_walk(pathset);
    assert!(
        pathset
            .segments
            .iter()
            .all(|segment| pathset.paths[segment.path as usize].entry_id == HIGHWAY_ENTRY_ID)
    );
    let histogram = degree_histogram(pathset.points.len(), pathset);
    let expected: BTreeMap<usize, usize> = expected_degrees.iter().copied().collect();
    assert_eq!(histogram, expected);
    assert_eq!(component_sizes(pathset), expected_components);
    for (path_slot, path) in pathset.paths.iter().enumerate() {
        assert_eq!(path.entry_id, HIGHWAY_ENTRY_ID);
        assert_eq!(path.reserved, [u32::MAX, u32::MAX]);
        let start = path.start_segment as usize;
        let count = path.segment_count as usize;
        assert_eq!(path.end_segment as usize, start + count - 1);
        for offset in 0..count {
            let segment = pathset.segments[start + offset];
            assert_eq!(segment.path as usize, path_slot);
            assert!(segment.start_point < pathset.points.len() as u32);
            assert!(segment.end_point < pathset.points.len() as u32);
            assert!(segment.start_tangent < pathset.tangents.len() as u32);
            assert!(segment.end_tangent < pathset.tangents.len() as u32);
            assert!(segment.start_ring_next < (pathset.segments.len() * 2) as u32);
            assert!(segment.end_ring_next < (pathset.segments.len() * 2) as u32);
            if offset > 0 {
                assert_eq!(
                    pathset.segments[start + offset - 1].end_point,
                    segment.start_point
                );
            }
        }
    }
    // At every degree-2 vertex the two incident half-edges ring-link to each other; when both belong
    // to the same authored road (a road-interior vertex) they also reference one shared smooth
    // tangent. At a joint between two roads each road keeps its own smooth tangent.
    let mut incident: Vec<Vec<(u32, u32, bool)>> = vec![Vec::new(); pathset.points.len()];
    for (slot, segment) in pathset.segments.iter().enumerate() {
        incident[segment.start_point as usize].push((slot as u32, segment.start_tangent, false));
        incident[segment.end_point as usize].push((slot as u32, segment.end_tangent, true));
    }
    let mut shared_tangent_points = 0usize;
    for (point, half_edges) in incident.iter().enumerate() {
        if half_edges.len() == 2 {
            let first = half_edges[0];
            let second = half_edges[1];
            let first_segment = pathset.segments[first.0 as usize];
            let second_segment = pathset.segments[second.0 as usize];
            if first_segment.path == second_segment.path {
                shared_tangent_points += 1;
                assert_eq!(
                    half_edges[0].1, half_edges[1].1,
                    "degree-2 point {point} must share one tangent"
                );
            }
            let first_next = if first.2 {
                first_segment.end_ring_next
            } else {
                first_segment.start_ring_next
            };
            let second_next = if second.2 {
                second_segment.end_ring_next
            } else {
                second_segment.start_ring_next
            };
            let first_half_edge = first.0 * 2 + u32::from(first.2);
            let second_half_edge = second.0 * 2 + u32::from(second.2);
            assert_eq!(first_next, second_half_edge, "ring link at point {point}");
            assert_eq!(second_next, first_half_edge, "ring link at point {point}");
        }
    }
    assert_eq!(shared_tangent_points, expected_shared_tangent_points);
    let total: f32 = pathset
        .segments
        .iter()
        .map(|segment| {
            let a = pathset.points[segment.start_point as usize];
            let b = pathset.points[segment.end_point as usize];
            (b[0] - a[0]).hypot(b[1] - a[1])
        })
        .sum();
    assert!(
        (total - expected_length).abs() < 0.05,
        "total road length {total} vs {expected_length}"
    );
}

/// Assert a translated city path set matches the region path set (points shifted by `origin`,
/// everything else identical) and satisfies the native curve-walker contract.
pub fn assert_city_path_translation(
    region: &PathSet,
    city_bytes: &[u8],
    expected_len: usize,
    origin: [f32; 2],
    expected_sha: &str,
) {
    assert_eq!(city_bytes.len(), expected_len);
    assert_eq!(sha256_hex(city_bytes), expected_sha);
    let city = decode_pathset(city_bytes).unwrap();
    assert_eq!(city.points.len(), region.points.len());
    for (index, point) in city.points.iter().enumerate() {
        let source = region.points[index];
        assert_eq!(
            *point,
            [source[0] - origin[0], source[1] - origin[1], source[2]]
        );
    }
    assert_eq!(city.tangents, region.tangents);
    assert_eq!(city.segments, region.segments);
    assert_eq!(city.point_meta, region.point_meta);
    assert_eq!(city.paths, region.paths);
    assert_native_path_walk(&city);
}

// ---------------------------------------------------------------- city unit helpers

pub const PARTNERS_A: [usize; 6] = [1, 0, 3, 2, 5, 4];
pub const PARTNERS_B: [usize; 6] = [1, 2, 3, 4, 5, 0];
pub const LINK_IDS_A: [[u32; 4]; 6] = [
    [0x4109_A3CE, 0x4109_A3CF, 0x4109_A3C8, 0x4109_A3C9],
    [0x4109_A3CF, 0x4109_A3CE, 0x4109_A3C9, 0x4109_A3C8],
    [0x4109_A3CE, 0x4109_A3CF, 0x4109_A3CA, 0x4109_A3CB],
    [0x4109_A3CF, 0x4109_A3CE, 0x4109_A3CB, 0x4109_A3CA],
    [0x4109_A3C8, 0x4109_A3C9, 0x4109_A3CA, 0x4109_A3CB],
    [0x4109_A3C9, 0x4109_A3C8, 0x4109_A3CB, 0x4109_A3CA],
];
pub const LINK_IDS_B: [[u32; 4]; 6] = [[0x4109_A3CE, 0x4109_A3CF, 0x4109_A3C8, 0x4109_A3C9]; 6];

#[allow(clippy::too_many_arguments)]
pub fn assert_city_core(
    table: &UnitTable,
    city_index: usize,
    origins: &[[f32; 2]; 6],
    works: &[[f32; 2]],
    attached: &[usize],
    portal_rotation: [f32; 9],
    marker: [f32; 2],
    partner: usize,
    link_ids: Option<&[u32; 4]>,
    expected_next_uid: u32,
) {
    assert_eq!(table.next_uid(), expected_next_uid);
    assert_unique_uids(table);
    for unit in &table.units {
        assert_map_xy(unit, CITY_UNIT_MAP_HALF);
    }
    let origin = origins[city_index];
    let first_allocated = CITY_UID_BASE + 6 + works.len() as u32;
    let mut cursor = 0usize;
    assert_eq!(table.units[cursor].id, 0x484E_6E46);
    assert_eq!(table.units[cursor].flags, 12);
    assert_eq!(table.units[cursor].position, [0.0, 0.0, 0.0]);
    assert_eq!(table.units[cursor].uid, first_allocated);
    cursor += 1;
    assert_eq!(table.units[cursor].id, 0xE970_8DA6);
    assert_eq!(table.units[cursor].flags, 8);
    assert_eq!(table.units[cursor].uid, first_allocated + 1);
    cursor += 1;
    for (target, &[x, y]) in origins.iter().enumerate() {
        let unit = &table.units[cursor];
        assert_eq!(unit.id, 0xEAD3_8A03);
        assert_eq!(unit.position, [x - origin[0], y - origin[1], Z]);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.site_uid(), Some(CITY_UID_BASE + target as u32));
        assert_eq!(unit.uid, CITY_UID_BASE + target as u32);
        assert!(unit.connections.is_empty());
        cursor += 1;
    }
    let proxy_base = cursor;
    for (work_index, &[x, y]) in works.iter().enumerate() {
        let unit = &table.units[proxy_base + work_index];
        assert_eq!(unit.id, 0x3232_4E80);
        template_matches(unit, 0x3232_4E80, 0);
        assert_eq!(unit.position, [x - origin[0], y - origin[1], Z]);
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.site_uid(), Some(CITY_UID_BASE + 6 + work_index as u32));
        assert_eq!(unit.uid, CITY_UID_BASE + 6 + work_index as u32);
    }
    cursor += works.len();
    let linked: Vec<usize> = (0..works.len())
        .filter(|index| attached.contains(index))
        .collect();
    let link_base = cursor;
    for (offset, &work_index) in linked.iter().enumerate() {
        let unit = &table.units[link_base + offset];
        assert_eq!(unit.id, 0x8C21_4A11);
        template_matches(unit, 0x8C21_4A11, 0);
        assert_eq!(
            unit.position,
            [
                works[work_index][0] - origin[0],
                works[work_index][1] - origin[1],
                Z
            ]
        );
        assert_eq!(unit.rotation, IDENTITY_ROTATION);
        assert_eq!(unit.site_uid(), Some(CITY_UID_BASE + 6 + work_index as u32));
        assert_eq!(unit.connections, vec![(proxy_base + work_index) as u32]);
    }
    for (work_index, _) in works.iter().enumerate() {
        let expected = linked
            .iter()
            .position(|&index| index == work_index)
            .map(|offset| vec![(link_base + offset) as u32])
            .unwrap_or_default();
        assert_eq!(
            table.units[proxy_base + work_index].connections,
            expected,
            "proxy conns for GW {work_index}"
        );
    }
    cursor += linked.len();
    assert_eq!(table.units[cursor].id, 0xFDC1_2539);
    assert_eq!(table.units[cursor].position, [0.0, 0.0, -200.0]);
    cursor += 1;
    assert_eq!(table.units[cursor].id, 0xF9CB_4467);
    assert_eq!(table.units[cursor].position, [0.0, -4000.0, -55.3]);
    cursor += 1;
    assert_eq!(table.units[cursor].id, 0xC557_A5D1);
    assert_eq!(table.units[cursor].position, [0.0, 4000.0, -55.3]);
    cursor += 1;
    assert_eq!(table.units[cursor].id, 0x9085_E5AC);
    // The DATA_VIEW unit is region-spaced at the own city's region centre (R6c/EP1 convention).
    assert_eq!(table.units[cursor].position, [origin[0], origin[1], Z]);
    cursor += 1;
    let hub_slot = cursor;
    let hub = &table.units[hub_slot];
    assert_eq!(hub.id, 0x4109_A3CD);
    assert_eq!(hub.position, [2048.0, 1024.0, SCHEMATIC_UNIT_Z]);
    assert_eq!(hub.site_uid(), Some(CITY_UID_BASE + partner as u32));
    assert_eq!(
        hub.connections,
        vec![
            (hub_slot + 1) as u32,
            (hub_slot + 2) as u32,
            (hub_slot + 3) as u32,
            (hub_slot + 4) as u32
        ]
    );
    let road = &table.units[hub_slot + 1];
    assert_eq!(road.id, 0xA70F_D2CA);
    assert_eq!(road.position, [2048.0, 0.0, Z]);
    assert_eq!(road.rotation, portal_rotation);
    assert_eq!(road.connections, vec![hub_slot as u32]);
    assert_eq!(road.site_uid(), Some(0));
    let rail = &table.units[hub_slot + 2];
    assert_eq!(rail.id, 0xA30B_4F58);
    assert_eq!(rail.position, [2112.0, -4032.0, Z]);
    assert_eq!(rail.connections, vec![hub_slot as u32]);
    let boat = &table.units[hub_slot + 3];
    assert_eq!(boat.id, 0xB942_6ECA);
    assert_eq!(boat.position, [-1024.0, 0.0, -863.0]);
    assert_eq!(boat.connections, vec![hub_slot as u32]);
    let air = &table.units[hub_slot + 4];
    assert_eq!(air.id, 0xC069_767C);
    assert_eq!(air.position, [2048.0, 3800.0, -155.3]);
    assert_eq!(air.connections, vec![hub_slot as u32]);
    cursor += 5;
    let non_site_before_links = cursor - 6 - works.len();
    match link_ids {
        None => {
            assert_eq!(
                table.units.len(),
                cursor + 1,
                "minimal city: one marker after the core"
            );
        }
        Some(ids) => {
            let targets: Vec<usize> = (0..6)
                .filter(|&index| index != city_index && index != partner)
                .collect();
            assert_eq!(targets.len(), ids.len());
            for (offset, (&target, &id)) in targets.iter().zip(ids).enumerate() {
                let slot = cursor + 3 * offset;
                let link = &table.units[slot];
                let delta = [
                    origins[target][0] - origin[0],
                    origins[target][1] - origin[1],
                ];
                let expected_uid =
                    first_allocated + non_site_before_links as u32 + 3 * offset as u32;
                assert_eq!(link.id, id, "city {city_index} -> target {target}");
                template_fields_match(link, 0x4109_A3C8, 0);
                assert_eq!(
                    link.position,
                    [delta[0] * 0.1, delta[1] * 0.1, SCHEMATIC_UNIT_Z]
                );
                assert_eq!(link.rotation, IDENTITY_ROTATION);
                assert_eq!(link.site_uid(), Some(CITY_UID_BASE + target as u32));
                assert_eq!(link.uid, expected_uid);
                assert_eq!(link.connections, vec![(slot + 1) as u32, (slot + 2) as u32]);
                let remote_boat = &table.units[slot + 1];
                assert_eq!(remote_boat.id, 0xB942_6ECA);
                assert_eq!(remote_boat.position, [delta[0], delta[1], -863.0]);
                assert_eq!(remote_boat.connections, vec![slot as u32]);
                assert_eq!(remote_boat.uid, expected_uid + 1);
                let remote_air = &table.units[slot + 2];
                assert_eq!(remote_air.id, 0xC069_767C);
                assert_eq!(remote_air.position, [delta[0], delta[1], -155.3]);
                assert_eq!(remote_air.connections, vec![slot as u32]);
                assert_eq!(remote_air.uid, expected_uid + 2);
            }
            cursor += 3 * ids.len();
            assert_eq!(
                table.units.len(),
                cursor + 1,
                "full city: one marker after the links"
            );
        }
    }
    let marker_unit = &table.units[cursor];
    assert_eq!(marker_unit.id, 0x22DD_0345);
    assert_eq!(marker_unit.position, [marker[0], marker[1], Z]);
    assert_eq!(marker_unit.rotation, expected_marker(marker).rotation);
    assert_eq!(marker_unit.flags, 14);
    assert_eq!(marker_unit.site_uid(), None);
    assert!(marker_unit.connections.is_empty());
    assert_eq!(marker_unit.uid, expected_next_uid - 1);
}
