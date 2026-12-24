#![forbid(unsafe_code)]

//! Native road-curve walker contract for junction-split path sets:
//! a multi-segment path must not pass through a junction, because the engine's ring walker
//! (`0x60a0e0`) returns more than one step there and the curve builder (`0x60d640`) stops after
//! the first curve while still declaring the full count. These tests encode T/X junctions, a
//! route through two junctions, a pure closed loop, a route revisiting an interior junction twice,
//! single-polyline vs separate-arm equivalence, degree-2 joins, a closed loop with a branch and
//! Chord tangents, and simulate the native walker on the decoded result.

mod common;

use common::egb_assert::{
    assert_native_path_walk, native_path_curves_filled, native_walk_path_from, native_walk_ring,
    routes_from_pathset,
};
use simoder_mods::schema4::{
    HIGHWAY_ENTRY_ID, PathSetRoute, PathSetTangentMode, decode_pathset, encode_pathset,
};

const SPUR_ENTRY_ID: u32 = 0x1234_5678;

fn route(entry_id: u32, points: &[[f32; 3]]) -> PathSetRoute {
    PathSetRoute {
        entry_id,
        vertices: points.to_vec(),
    }
}

fn encode_smooth(routes: &[PathSetRoute]) -> simoder_mods::schema4::PathSet {
    decode_pathset(&encode_pathset(routes, PathSetTangentMode::Smooth).unwrap()).unwrap()
}

#[test]
fn t_junction_splits_through_route_into_ring_continuable_paths() {
    // dbgspur/dbgspurborder shape: a-spine with an interior T-junction at (0, 100) and a spur
    // from the junction. A single 3-segment spine path through the junction fails the native
    // ring-walk continuation test; the encoder splits it into two arms plus the spur.
    let routes = vec![
        route(
            HIGHWAY_ENTRY_ID,
            &[
                [0.0, 0.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 200.0, 0.0],
                [0.0, 300.0, 0.0],
            ],
        ),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    let encoded = encode_pathset(&routes, PathSetTangentMode::Smooth).unwrap();
    let decoded = decode_pathset(&encoded).unwrap();
    assert_eq!(decoded.points.len(), 5);
    assert_eq!(
        decoded.tangents.len(),
        7,
        "per-path Smooth tangents: 2 + 3 + 2"
    );
    assert_eq!(decoded.segments.len(), 4);
    assert_eq!(decoded.paths.len(), 3);
    // Points: 0=(0,0), 1=(0,100) junction, 2=(0,200), 3=(0,300), 4=(100,100).
    let path_words: Vec<(u32, u32, u32)> = decoded
        .paths
        .iter()
        .map(|path| (path.start_segment, path.end_segment, path.segment_count))
        .collect();
    assert_eq!(path_words, vec![(0, 0, 1), (1, 2, 2), (3, 3, 1)]);
    assert!(
        decoded
            .paths
            .iter()
            .all(|path| path.entry_id == HIGHWAY_ENTRY_ID)
    );
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1, 1, 2],
        "path_slot equals the path index and the spine arms no longer share a slot"
    );
    // Per-path Smooth tangents: south arm chord, north arm chord/central-diff/chord, spur chord.
    let expected_tangents = [
        [0.0, 100.0, 0.0],
        [0.0, 100.0, 0.0],
        [0.0, 100.0, 0.0],
        [0.0, 100.0, 0.0],
        [0.0, 100.0, 0.0],
        [100.0, 0.0, 0.0],
        [100.0, 0.0, 0.0],
    ];
    assert_eq!(decoded.tangents, expected_tangents);
    assert_eq!(
        (
            decoded.segments[0].start_tangent,
            decoded.segments[0].end_tangent
        ),
        (0, 1)
    );
    assert_eq!(
        (
            decoded.segments[1].start_tangent,
            decoded.segments[1].end_tangent
        ),
        (2, 3)
    );
    assert_eq!(
        (
            decoded.segments[2].start_tangent,
            decoded.segments[2].end_tangent
        ),
        (3, 4)
    );
    assert_eq!(
        (
            decoded.segments[3].start_tangent,
            decoded.segments[3].end_tangent
        ),
        (5, 6)
    );
    // Junction ring at point 1: [h1 (seg0 end), h2 (seg1 start), h6 (seg3 start)], head 6.
    assert_eq!(decoded.segments[0].end_ring_next, 2);
    assert_eq!(decoded.segments[1].start_ring_next, 6);
    assert_eq!(decoded.segments[3].start_ring_next, 1);
    assert_eq!(decoded.point_meta[1].head, 6);
    // The old unsplit spine path (start segment 0, count 3) fills only its first curve: the ring
    // walk from seg0 returns 2 steps, not 1.
    assert_eq!(native_walk_ring(&decoded, 0), (2, Some(3)));
    assert_eq!(
        native_walk_path_from(&decoded, 0, 3),
        1,
        "an unsplit through-junction path fills 1 of 3 curves (issue #143 trigger)"
    );
    assert_eq!(native_path_curves_filled(&decoded, 0), 1);
    assert_eq!(native_path_curves_filled(&decoded, 1), 2);
    assert_eq!(native_path_curves_filled(&decoded, 2), 1);
    assert_native_path_walk(&decoded);
    // Re-encoding the decoded graph reproduces the container byte-for-byte.
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Smooth).unwrap(),
        encoded
    );
}

#[test]
fn x_junction_splits_both_crossing_routes_and_keeps_each_route_entry_id() {
    let routes = vec![
        route(
            HIGHWAY_ENTRY_ID,
            &[[-100.0, 0.0, 0.0], [0.0, 0.0, 0.0], [100.0, 0.0, 0.0]],
        ),
        route(
            SPUR_ENTRY_ID,
            &[[0.0, -100.0, 0.0], [0.0, 0.0, 0.0], [0.0, 100.0, 0.0]],
        ),
    ];
    let decoded = encode_smooth(&routes);
    assert_eq!(decoded.points.len(), 5);
    assert_eq!(
        decoded.tangents.len(),
        8,
        "four single-segment paths, two tangents each"
    );
    assert_eq!(decoded.segments.len(), 4);
    assert_eq!(decoded.paths.len(), 4);
    assert!(
        decoded.paths.iter().all(|path| path.segment_count == 1),
        "both routes split at the degree-4 centre"
    );
    assert_eq!(
        decoded
            .paths
            .iter()
            .map(|path| path.entry_id)
            .collect::<Vec<_>>(),
        vec![
            HIGHWAY_ENTRY_ID,
            HIGHWAY_ENTRY_ID,
            SPUR_ENTRY_ID,
            SPUR_ENTRY_ID
        ],
        "split arms inherit their authored route's entry id"
    );
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1, 2, 3]
    );
    // Centre point 1 ring: [h1 (seg0 end), h2 (seg1 start), h5 (seg2 end), h6 (seg3 start)].
    assert_eq!(decoded.segments[0].end_ring_next, 2);
    assert_eq!(decoded.segments[1].start_ring_next, 5);
    assert_eq!(decoded.segments[2].end_ring_next, 6);
    assert_eq!(decoded.segments[3].start_ring_next, 1);
    assert_eq!(decoded.point_meta[1].head, 6);
    // Both old 2-segment routes through the centre fill only one curve each.
    assert_eq!(native_walk_ring(&decoded, 0).0, 3);
    assert_eq!(native_walk_path_from(&decoded, 0, 2), 1);
    assert_eq!(native_walk_path_from(&decoded, 2, 2), 1);
    assert_native_path_walk(&decoded);
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Smooth).unwrap(),
        encode_pathset(&routes, PathSetTangentMode::Smooth).unwrap()
    );
}

#[test]
fn route_through_two_junctions_splits_into_three_paths() {
    let routes = vec![
        route(
            HIGHWAY_ENTRY_ID,
            &[
                [0.0, 0.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 200.0, 0.0],
                [0.0, 300.0, 0.0],
                [0.0, 400.0, 0.0],
            ],
        ),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 300.0, 0.0], [-100.0, 300.0, 0.0]]),
    ];
    let decoded = encode_smooth(&routes);
    assert_eq!(decoded.points.len(), 7);
    assert_eq!(decoded.segments.len(), 6);
    assert_eq!(decoded.paths.len(), 5);
    assert_eq!(
        decoded.tangents.len(),
        11,
        "per-path Smooth tangents: 2 + 3 + 2 + 2 + 2"
    );
    let path_words: Vec<(u32, u32)> = decoded
        .paths
        .iter()
        .map(|path| (path.start_segment, path.segment_count))
        .collect();
    assert_eq!(path_words, vec![(0, 1), (1, 2), (3, 1), (4, 1), (5, 1)]);
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1, 1, 2, 3, 4]
    );
    // Segments 0/2 end at junctions; the middle path (segments 1-2) has only its degree-2 interior
    // point (0, 200) and traverses it in one ring step.
    assert_eq!(native_walk_ring(&decoded, 0).0, 2);
    assert_eq!(native_walk_ring(&decoded, 1), (1, Some(5)));
    assert_eq!(native_walk_ring(&decoded, 2).0, 2);
    assert_eq!(native_path_curves_filled(&decoded, 1), 2);
    assert_native_path_walk(&decoded);
}

#[test]
fn degree_two_interior_and_route_join_are_not_split() {
    // A single route with one degree-2 interior vertex stays one 2-segment path; the native walker
    // advances in one ring step and fills both curves.
    let bent = encode_smooth(&[route(
        HIGHWAY_ENTRY_ID,
        &[[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [100.0, 100.0, 0.0]],
    )]);
    assert_eq!(bent.points.len(), 3);
    assert_eq!(bent.tangents.len(), 3);
    assert_eq!(bent.segments.len(), 2);
    assert_eq!(bent.paths.len(), 1);
    assert_eq!(
        (bent.paths[0].start_segment, bent.paths[0].segment_count),
        (0, 2)
    );
    assert_eq!(native_walk_ring(&bent, 0), (1, Some(3)));
    assert_eq!(native_path_curves_filled(&bent, 0), 2);
    assert_native_path_walk(&bent);
    // Two routes meeting end-to-end at a degree-2 point are already separate paths: the encoder
    // does not split endpoints, and each single-segment path fills its curve.
    let join = encode_smooth(&[
        route(HIGHWAY_ENTRY_ID, &[[0.0, 0.0, 0.0], [0.0, 100.0, 0.0]]),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 100.0, 0.0], [0.0, 200.0, 0.0]]),
    ]);
    assert_eq!(join.points.len(), 3);
    assert_eq!(join.segments.len(), 2);
    assert_eq!(join.paths.len(), 2);
    assert_eq!(
        (join.paths[0].start_segment, join.paths[0].segment_count),
        (0, 1)
    );
    assert_eq!(
        (join.paths[1].start_segment, join.paths[1].segment_count),
        (1, 1)
    );
    assert_eq!(
        join.segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1]
    );
    // The degree-2 ring walk reaches the other route's segment in one step, but the path-slot
    // check stops continuation; a hypothetical merged 2-segment path fills only one curve.
    assert_eq!(native_walk_ring(&join, 0), (1, Some(3)));
    assert_eq!(native_walk_path_from(&join, 0, 2), 1);
    assert_native_path_walk(&join);
}

#[test]
fn closed_loop_with_branch_at_shared_vertex_walks_fully() {
    // The loop route starts and ends at the degree-3 junction, so its interior vertices are all
    // degree 2 and the loop stays one 4-segment path; the branch is a separate 1-segment path.
    let routes = vec![
        route(
            HIGHWAY_ENTRY_ID,
            &[
                [0.0, 0.0, 0.0],
                [100.0, 0.0, 0.0],
                [100.0, 100.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 0.0, 0.0],
            ],
        ),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 0.0, 0.0], [-100.0, 0.0, 0.0]]),
    ];
    let decoded = encode_smooth(&routes);
    assert_eq!(decoded.points.len(), 5);
    assert_eq!(decoded.segments.len(), 5);
    assert_eq!(decoded.paths.len(), 2);
    assert_eq!(
        (
            decoded.paths[0].start_segment,
            decoded.paths[0].segment_count
        ),
        (0, 4)
    );
    assert_eq!(
        (
            decoded.paths[1].start_segment,
            decoded.paths[1].segment_count
        ),
        (4, 1)
    );
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 0, 0, 0, 1]
    );
    // Junction point 0 ring: [h0 (seg0 start), h7 (loop end), h8 (branch start)], head 8.
    assert_eq!(decoded.segments[0].start_ring_next, 7);
    assert_eq!(decoded.segments[3].end_ring_next, 8);
    assert_eq!(decoded.segments[4].start_ring_next, 0);
    assert_eq!(decoded.point_meta[0].head, 8);
    assert_eq!(native_path_curves_filled(&decoded, 0), 4);
    assert_eq!(native_path_curves_filled(&decoded, 1), 1);
    assert_native_path_walk(&decoded);
}

#[test]
fn chord_mode_splits_at_junctions_with_two_tangents_per_segment() {
    let routes = vec![
        route(
            HIGHWAY_ENTRY_ID,
            &[
                [0.0, 0.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 200.0, 0.0],
                [0.0, 300.0, 0.0],
            ],
        ),
        route(HIGHWAY_ENTRY_ID, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    let encoded = encode_pathset(&routes, PathSetTangentMode::Chord).unwrap();
    let decoded = decode_pathset(&encoded).unwrap();
    assert_eq!(decoded.points.len(), 5);
    assert_eq!(decoded.tangents.len(), 8, "Chord: two tangents per segment");
    assert_eq!(decoded.segments.len(), 4);
    assert_eq!(decoded.paths.len(), 3);
    for (segment_index, segment) in decoded.segments.iter().enumerate() {
        assert_eq!(
            (segment.start_tangent, segment.end_tangent),
            (2 * segment_index as u32, 2 * segment_index as u32 + 1)
        );
    }
    for pair in decoded.tangents.chunks(2) {
        assert_eq!(pair[0], pair[1], "Chord stores delta twice per segment");
    }
    assert_eq!(decoded.tangents[0], [0.0, 100.0, 0.0]);
    assert_eq!(decoded.tangents[6], [100.0, 0.0, 0.0]);
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1, 1, 2]
    );
    assert_native_path_walk(&decoded);
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Chord).unwrap(),
        encoded
    );
}

#[test]
fn pure_closed_loop_is_one_path_and_walks_fully() {
    // Square loop A -> B -> C -> D -> A: start and end are the same degree-2 point, so the route
    // has no interior junction and stays one 4-segment path. The walk after the last segment
    // returns one ring step to seg0 (same path); all four curves are already written by then.
    let loop_points = [
        [0.0, 0.0, 0.0],
        [100.0, 0.0, 0.0],
        [100.0, 100.0, 0.0],
        [0.0, 100.0, 0.0],
        [0.0, 0.0, 0.0],
    ];
    let routes = vec![route(HIGHWAY_ENTRY_ID, &loop_points)];
    let encoded = encode_pathset(&routes, PathSetTangentMode::Smooth).unwrap();
    let decoded = decode_pathset(&encoded).unwrap();
    assert_eq!(decoded.points.len(), 4);
    assert_eq!(
        decoded.tangents.len(),
        5,
        "one Smooth tangent per loop vertex"
    );
    assert_eq!(decoded.segments.len(), 4);
    assert_eq!(decoded.paths.len(), 1);
    assert_eq!(
        (
            decoded.paths[0].start_segment,
            decoded.paths[0].end_segment,
            decoded.paths[0].segment_count
        ),
        (0, 3, 4)
    );
    assert!(decoded.segments.iter().all(|segment| segment.path == 0));
    // Point 0 ring: [h0 (seg0 start), h7 (seg3 end)], head 7; the loop close is degree 2.
    assert_eq!(decoded.segments[0].start_ring_next, 7);
    assert_eq!(decoded.segments[3].end_ring_next, 0);
    assert_eq!(decoded.point_meta[0].head, 7);
    // Interior corners advance in one ring step; the loop-closing end ring also resolves to the
    // path's first segment in one step, so the native walker fills all four curves.
    assert_eq!(native_walk_ring(&decoded, 0), (1, Some(3)));
    assert_eq!(native_walk_ring(&decoded, 3), (1, Some(1)));
    assert_eq!(native_path_curves_filled(&decoded, 0), 4);
    assert_native_path_walk(&decoded);
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Smooth).unwrap(),
        encoded
    );
}

#[test]
fn route_revisiting_interior_junction_splits_into_three_paths() {
    // A -> B -> C -> B -> D: the route revisits interior junction B twice. B has four incident
    // half-edges (A->B, B->C, C->B, B->D), so the route splits into A->B, B->C->B and B->D.
    let routes = vec![route(
        HIGHWAY_ENTRY_ID,
        &[
            [0.0, 0.0, 0.0],
            [100.0, 0.0, 0.0],
            [100.0, 100.0, 0.0],
            [100.0, 0.0, 0.0],
            [0.0, 100.0, 0.0],
        ],
    )];
    let encoded = encode_pathset(&routes, PathSetTangentMode::Smooth).unwrap();
    let decoded = decode_pathset(&encoded).unwrap();
    assert_eq!(decoded.points.len(), 4, "A, B, C and D weld to four points");
    assert_eq!(
        decoded.tangents.len(),
        7,
        "per-path Smooth tangents: 2 + 3 + 2"
    );
    assert_eq!(decoded.segments.len(), 4);
    assert_eq!(decoded.paths.len(), 3);
    let path_words: Vec<(u32, u32, u32)> = decoded
        .paths
        .iter()
        .map(|path| (path.start_segment, path.end_segment, path.segment_count))
        .collect();
    assert_eq!(path_words, vec![(0, 0, 1), (1, 2, 2), (3, 3, 1)]);
    assert_eq!(
        decoded
            .segments
            .iter()
            .map(|segment| segment.path)
            .collect::<Vec<_>>(),
        vec![0, 1, 1, 2]
    );
    // B ring: [h1 (seg0 end), h2 (seg1 start), h5 (seg2 end), h6 (seg3 start)], head 6.
    assert_eq!(decoded.segments[0].end_ring_next, 2);
    assert_eq!(decoded.segments[1].start_ring_next, 5);
    assert_eq!(decoded.segments[2].end_ring_next, 6);
    assert_eq!(decoded.segments[3].start_ring_next, 1);
    assert_eq!(decoded.point_meta[1].head, 6);
    // The old single 4-segment through-route fills only curve 0 at the revisited junction.
    assert_eq!(native_walk_ring(&decoded, 0), (3, Some(3)));
    assert_eq!(native_walk_path_from(&decoded, 0, 4), 1);
    // The B->C->B middle arm has a degree-2 C interior and walks both of its segments.
    assert_eq!(native_walk_ring(&decoded, 1), (1, Some(5)));
    assert_eq!(native_path_curves_filled(&decoded, 0), 1);
    assert_eq!(native_path_curves_filled(&decoded, 1), 2);
    assert_eq!(native_path_curves_filled(&decoded, 2), 1);
    assert_native_path_walk(&decoded);
    assert_eq!(
        encode_pathset(&routes_from_pathset(&decoded), PathSetTangentMode::Smooth).unwrap(),
        encoded
    );
}

#[test]
fn single_polyline_through_junction_matches_separate_arm_polylines() {
    let entry = HIGHWAY_ENTRY_ID;
    // T shape: one spine polyline passing through the junction vs two arm polylines.
    let t_single = vec![
        route(
            entry,
            &[[0.0, 0.0, 0.0], [0.0, 100.0, 0.0], [0.0, 200.0, 0.0]],
        ),
        route(entry, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    let t_arms = vec![
        route(entry, &[[0.0, 0.0, 0.0], [0.0, 100.0, 0.0]]),
        route(entry, &[[0.0, 100.0, 0.0], [0.0, 200.0, 0.0]]),
        route(entry, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    // Multi-segment arm: the split middle arm B->C->D must match the same arm authored as one
    // polyline after the A->B arm, with the spur last.
    let long_single = vec![
        route(
            entry,
            &[
                [0.0, 0.0, 0.0],
                [0.0, 100.0, 0.0],
                [0.0, 200.0, 0.0],
                [0.0, 300.0, 0.0],
            ],
        ),
        route(entry, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    let long_arms = vec![
        route(entry, &[[0.0, 0.0, 0.0], [0.0, 100.0, 0.0]]),
        route(
            entry,
            &[[0.0, 100.0, 0.0], [0.0, 200.0, 0.0], [0.0, 300.0, 0.0]],
        ),
        route(entry, &[[0.0, 100.0, 0.0], [100.0, 100.0, 0.0]]),
    ];
    for mode in [PathSetTangentMode::Smooth, PathSetTangentMode::Chord] {
        let t_bytes = encode_pathset(&t_single, mode).unwrap();
        assert_eq!(
            t_bytes,
            encode_pathset(&t_arms, mode).unwrap(),
            "T shape single polyline vs arms ({mode:?})"
        );
        let long_bytes = encode_pathset(&long_single, mode).unwrap();
        assert_eq!(
            long_bytes,
            encode_pathset(&long_arms, mode).unwrap(),
            "multi-segment arm single polyline vs arms ({mode:?})"
        );
        let t_decoded = decode_pathset(&t_bytes).unwrap();
        assert_eq!(t_decoded.paths.len(), 3);
        assert_eq!(
            t_decoded
                .segments
                .iter()
                .map(|segment| segment.path)
                .collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_native_path_walk(&t_decoded);
        let long_decoded = decode_pathset(&long_bytes).unwrap();
        assert_eq!(long_decoded.paths.len(), 3);
        assert_eq!(
            long_decoded
                .segments
                .iter()
                .map(|segment| segment.path)
                .collect::<Vec<_>>(),
            vec![0, 1, 1, 2]
        );
        assert_native_path_walk(&long_decoded);
    }
}
