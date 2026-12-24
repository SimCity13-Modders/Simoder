#![forbid(unsafe_code)]

//! EcoPathSet v6 encoder/decoder for arbitrary region road networks.
//!
//! [`encode_pathset`] validates and welds authored road polylines, splits them into
//! junction-delimited paths, and delegates the v6 wire encoding to the upstream `sc-map` crate
//! (`sc_map::transport::encode_paths_smooth` for [`PathSetTangentMode::Smooth`], `encode_paths`
//! for [`PathSetTangentMode::Chord`]), pinned to public `fluffy-open-scp` rev
//! `0a5b3f8a31ec41c0fe7c1cb16f140da6d348af02`. The shipped 8 km states use one
//! straight highway corridor: [`super::state_tail::encode_highway_path_set`] derives that corridor
//! route from OpenSCP `bootstrap.rs:58-115` and delegates to [`encode_pathset`].
//!
//! Each authored route is split into **paths** at every interior vertex whose welded point degree
//! is not 2: the native road-curve construction (`0x60d640` with ring walker `0x60a0e0`)
//! requires each multi-segment path to be a chain whose interior points have exactly two
//! ring half-edges, and `sc-map` rejects a path that crosses a junction
//! (`map.routes.splitAtJunction`). A route passing through a T/X junction is therefore emitted as
//! separate paths meeting at the junction (entry id may repeat; `path_slot` is the path index).
//! `sc-map` owns the wire layout, point welding and rings, tangent generation and authoring limits
//! (4,096 paths, 65,536 route vertices, at most four incident half-edges per point); this module
//! keeps input validation with route/vertex locations, the junction split and the decoder used
//! for round-trip reads.
//!
//! # Layout
//!
//! - points: `count`, `free_n`, free slots, then `count x (x,y,z)` f32;
//! - tangents: same slot header, `count x (x,y,z)` f32;
//! - segments: same slot header, `count x 7` u32 `[start_point, end_point, start_tangent,
//!   end_tangent, start_ring_next, end_ring_next, path_slot]`;
//! - point metadata: `points`, then `points` ring-head words, then `points x (entry, group, next)`;
//! - paths: `count`, `free_n`, free slots, then `count x 6` u32 `[entry_id, start_segment,
//!   end_segment, segment_count, 0xFFFFFFFF, 0xFFFFFFFF]`;
//! - path groups: `[0, 0]`.
//!
//! Shared vertices are first canonicalised within each transport mode by 2D `(x, y)` bit equality
//! (the first occurrence's `z` wins), then the upstream `sc-map` point table welds exact 3D
//! `(x, y, z)` `f32` bit equality across all emitted paths (`-0.0` normalized to `+0.0`). A
//! half-edge is `2 * segment + d` (`d = 0` start, `1` end); at each point the incident half-edges
//! form a ring in segment insertion order, `segment[4 + d]` is the next half-edge in that ring
//! (self-link at degree 1), and `head` is the ring's last element. Segments stay in route order
//! (each route's segments remain contiguous); path records are emitted in path-slot order, one per
//! junction-delimited chain, with `path_slot == path record index` and the chain's first/last
//! segment slots and segment count. A route with no interior junction (including the shipped
//! corridor) stays a single path.
//!
//! `sc-map` generates tangents with the retail C1 rule (`encode_paths_smooth`): one tangent per
//! `(emitted path, vertex)`, chord at path endpoints and `(P[i+1] - P[i-1]) / 2` at interior
//! vertices; segment `i` of the path references tangents `i` and `i + 1`. Splitting at a junction
//! therefore also starts fresh chord tangents for each arm (retail Caspiar tangents are per path:
//! `tangents == segments + paths`). [`PathSetTangentMode::Chord`] (`encode_paths`) emits
//! two chord tangents per segment, which reproduces the shipped 8 km region corridor byte-for-byte
//! (`encode_highway_path_set(..., per_point_tangents = false)`); [`PathSetTangentMode::Smooth`]
//! reproduces the shipped 8 km city corridor (`per_point_tangents = true`). Both corridor modes go
//! through [`encode_pathset`]; the donor byte anchors in `tests/schema4_egb_pathset.rs` and
//! `tests/schema4_state_tail.rs` pin the result.
//!
//! The decoder supports the empty free lists present in every donor and Caspiar state; a non-empty
//! free list is rejected explicitly ([`PathSetError::FreeSlots`]).

use std::collections::HashMap;

use thiserror::Error;

use crate::schema4::transport::{TransportMode, transport_mode_for_entry_id};

/// EcoPathSet container version word (`6`).
pub const PATH_SET_VERSION: u32 = 6;
/// Invalid slot marker used in path records (`u32::MAX`).
pub const INVALID_SLOT: u32 = u32::MAX;

/// Maximum road half-edges incident on one welded point supported by the native/map-editor
/// contract (`sc-map` rejects a fifth with `mapEditor.tooManyBranches`).
const MAX_POINT_DEGREE: usize = 4;
/// Maximum emitted paths accepted by `sc-map::transport::encode_paths[_smooth]`
/// (`map.routes.limitExceeded`).
const SC_MAP_MAX_PATHS: usize = 4_096;
/// Maximum route vertices (summed across emitted paths) accepted by `sc-map`
/// (`map.routes.limitExceeded`).
const SC_MAP_MAX_VERTICES: usize = 65_536;

/// Tangent generation mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathSetTangentMode {
    /// One shared tangent per `(emitted path, vertex)`: chord at path endpoints, Catmull-Rom
    /// central difference at interior vertices (retail C1, the encoder default for authored roads).
    /// Paths are the junction-delimited chains produced by [`encode_pathset`].
    Smooth,
    /// One chord tangent pair per segment (`delta, delta`); matches the shipped 8 km region
    /// corridor and the [`super::state_tail::encode_highway_path_set`] non-per-point mode.
    Chord,
}

/// One authored transport polyline (road, rail or waterway). [`encode_pathset`] emits it as one EcoPathSet path per
/// junction-delimited chain: the route is split at every interior vertex whose welded point degree
/// is not 2, and all resulting paths keep `entry_id` (their `path_slot` differs). A route without
/// interior junctions is one path.
///
/// Shared 2D vertices weld **within one transport mode** (derived from `entry_id` through
/// [`crate::schema4::transport::TRANSPORT_ENTRIES`]; unknown ids are treated as road): the first
/// occurrence's `z` wins, so per-path elevations never disconnect a junction and rail/water paths
/// never join the road graph through an XY crossing. Rail/water and road paths still share the
/// upstream `sc-map` point table if they use the exact same 3D coordinate.
#[derive(Debug, Clone, PartialEq)]
pub struct PathSetRoute {
    /// Native EcoPathSet path entry id (word 0 of each emitted path record), e.g. `0x017A430A`
    /// highway ground, `0x7B7A0394` rail ground, `0x04F90CCD` water.
    pub entry_id: u32,
    /// Polyline vertices in the state's coordinate frame (at least two). Shared vertices within
    /// one mode must be bit-identical in `(x, y)`; the first occurrence's `z` wins.
    pub vertices: Vec<[f32; 3]>,
}

/// One decoded segment record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathSetSegment {
    /// Start point slot.
    pub start_point: u32,
    /// End point slot.
    pub end_point: u32,
    /// Tangent slot at the start point.
    pub start_tangent: u32,
    /// Tangent slot at the end point.
    pub end_tangent: u32,
    /// Next half-edge in the start point's ring.
    pub start_ring_next: u32,
    /// Next half-edge in the end point's ring.
    pub end_ring_next: u32,
    /// Path slot that owns this segment.
    pub path: u32,
}

/// One decoded per-point metadata entry (ring head plus path-group links).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathSetPointMeta {
    /// Ring head half-edge of this point.
    pub head: u32,
    /// Path-group entry word (`0` when not grouped).
    pub entry: u32,
    /// Path-group slot (`0xFFFFFFFF` when not grouped).
    pub group: u32,
    /// Next point in the same path group (`0xFFFFFFFF` when not grouped).
    pub next: u32,
}

/// One decoded path record.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PathSetPath {
    /// Path entry id.
    pub entry_id: u32,
    /// First segment slot in traversal order.
    pub start_segment: u32,
    /// Last segment slot in traversal order.
    pub end_segment: u32,
    /// Number of segments in the path.
    pub segment_count: u32,
    /// Reserved words (`[0xFFFFFFFF, 0xFFFFFFFF]` in donor/Caspiar states).
    pub reserved: [u32; 2],
}

/// Decoded EcoPathSet v6 (empty free lists; no path groups).
#[derive(Debug, Clone, PartialEq)]
pub struct PathSet {
    /// Point slots `(x, y, z)` in metres.
    pub points: Vec<[f32; 3]>,
    /// Tangent slots `(x, y, z)` in metres (derivative vectors).
    pub tangents: Vec<[f32; 3]>,
    /// Segment slots in storage order.
    pub segments: Vec<PathSetSegment>,
    /// Per-point metadata in point-slot order.
    pub point_meta: Vec<PathSetPointMeta>,
    /// Path slots in path-slot order.
    pub paths: Vec<PathSetPath>,
}

/// Path-set encoding/decoding failure.
#[derive(Debug, Error)]
pub enum PathSetError {
    /// A route has fewer than two vertices.
    #[error("path-set route {route} has {vertices} vertices; at least 2 are required")]
    RouteTooShort {
        /// Route index in the input list.
        route: usize,
        /// Supplied vertex count.
        vertices: usize,
    },
    /// A route uses the reserved zero entry id.
    #[error("path-set route {route} has entry id 0")]
    ZeroEntryId {
        /// Route index in the input list.
        route: usize,
    },
    /// A vertex is not finite after conversion to `f32`.
    #[error("path-set route {route} vertex {vertex} is not a finite f32 coordinate")]
    NonFinite {
        /// Route index in the input list.
        route: usize,
        /// Vertex index inside the route.
        vertex: usize,
    },
    /// Two consecutive vertices coincide, producing a zero-length segment.
    #[error("path-set route {route} segment {segment} has zero length")]
    ZeroLengthSegment {
        /// Route index in the input list.
        route: usize,
        /// Segment index inside the route.
        segment: usize,
    },
    /// A slot count exceeds the `u32` range.
    #[error("path-set {field} count exceeds the u32 slot range")]
    CountOverflow {
        /// Counted collection.
        field: &'static str,
    },
    /// More than the supported four road half-edges meet at one welded point.
    #[error(
        "path-set point {point} has {degree} incident road half-edges; at most 4 are supported"
    )]
    TooManyBranches {
        /// Welded point slot where the limit is exceeded.
        point: usize,
        /// Incident segment half-edge count at that point.
        degree: usize,
    },
    /// Junction splitting produced more paths or route vertices than `sc-map` accepts.
    #[error(
        "path-set has {routes} emitted paths over {vertices} route vertices; sc-map supports at most 4096 paths and 65536 vertices"
    )]
    LimitExceeded {
        /// Emitted path count after junction splitting.
        routes: usize,
        /// Sum of vertices across emitted paths (junction vertices repeat per arm).
        vertices: usize,
    },
    /// `sc-map` rejected the route set with an authoring error code local validation did not catch
    /// (for example `map.routes.invalidTangent` when finite coordinates overflow a tangent).
    #[error("sc-map rejected the path-set routes: {code}")]
    ScMapRejected {
        /// Upstream authoring error code.
        code: &'static str,
    },
    /// The container version word is not 6.
    #[error("path-set decode: expected version 6, got {0}")]
    Version(u32),
    /// The buffer ended before the declared structure.
    #[error("path-set decode: truncated at byte {offset}")]
    Truncated {
        /// First byte past the available buffer.
        offset: usize,
    },
    /// A non-empty free list was encountered (unsupported by this decoder).
    #[error("path-set decode: {field} free list has {count} entries; free slots are unsupported")]
    FreeSlots {
        /// Slot array name.
        field: &'static str,
        /// Declared free-slot count.
        count: usize,
    },
    /// Point metadata count disagrees with the point count.
    #[error("path-set decode: point metadata count {actual} does not match point count {expected}")]
    PointMetadataCount {
        /// Point slot count.
        expected: u32,
        /// Point metadata count word.
        actual: u32,
    },
    /// Path groups are non-empty (unsupported by this decoder).
    #[error("path-set decode: path groups are non-empty ({count} slots)")]
    PathGroups {
        /// Declared group slot count.
        count: usize,
    },
    /// Bytes remain after the path-group array.
    #[error("path-set decode: {0} trailing bytes after the path-group array")]
    TrailingBytes(usize),
}

/// Normalize `-0.0` to `+0.0` and return the bits used for 2D canonicalisation and 3D weld keys.
fn normalized_bits(value: f32) -> u32 {
    if value == 0.0 { 0 } else { value.to_bits() }
}

/// One emitted EcoPathSet path: a contiguous vertex range of one authored route.
///
/// Routes are split at interior vertices whose welded point degree is not 2, so every emitted path
/// is a chain whose interior points are degree-2 and can be followed by the native curve walker
/// (ring steps == 1, same `path_slot`).
struct PathChunk {
    /// Index into the encoder's input routes.
    route: usize,
    /// First vertex index in the route's welded point slots.
    first_vertex: usize,
    /// Last vertex index (inclusive) in the route's welded point slots.
    last_vertex: usize,
}

/// Count the segment half-edges incident on each welded point across all routes.
fn point_degrees(route_points: &[Vec<u32>], point_count: usize) -> Vec<usize> {
    let mut degrees = vec![0_usize; point_count];
    for slots in route_points {
        for pair in slots.windows(2) {
            degrees[pair[0] as usize] += 1;
            degrees[pair[1] as usize] += 1;
        }
    }
    degrees
}

/// Split each route into emitted paths at every interior vertex whose welded point degree is not 2.
///
/// A junction (degree 3 or more, e.g. a T/X crossing) or any other non-degree-2 interior point is a
/// path boundary. Each emitted path's interior points therefore have exactly two ring half-edges
/// (its own), which is what the native ring walker requires to advance to the next segment; a path
/// ending at a junction is harmless because the walker stops after the path's declared segment
/// count. Routes without interior junctions stay one path; paths are emitted in route order and
/// vertex order, so their start segments ascend.
fn split_routes_into_paths(route_points: &[Vec<u32>], degrees: &[usize]) -> Vec<PathChunk> {
    let mut chunks = Vec::new();
    for (route, slots) in route_points.iter().enumerate() {
        let last = slots.len() - 1;
        let mut first = 0usize;
        for vertex in 1..last {
            if degrees[slots[vertex] as usize] != 2 {
                chunks.push(PathChunk {
                    route,
                    first_vertex: first,
                    last_vertex: vertex,
                });
                first = vertex;
            }
        }
        chunks.push(PathChunk {
            route,
            first_vertex: first,
            last_vertex: last,
        });
    }
    chunks
}

/// Reject a welded point with more than the native/map-editor maximum of four incident half-edges.
fn check_point_degree(degrees: &[usize]) -> Result<(), PathSetError> {
    for (point, &degree) in degrees.iter().enumerate() {
        if degree > MAX_POINT_DEGREE {
            return Err(PathSetError::TooManyBranches { point, degree });
        }
    }
    Ok(())
}

/// Map an upstream `sc-map` authoring error code to a stable static code; unknown codes collapse to
/// `map.routes.unknown` so [`PathSetError::ScMapRejected`] never borrows a temporary `String`.
fn sc_map_rejection_code(code: &str) -> &'static str {
    match code {
        "map.routes.limitExceeded" => "map.routes.limitExceeded",
        "mapEditor.tooManyBranches" => "mapEditor.tooManyBranches",
        "map.routes.invalidRoute" => "map.routes.invalidRoute",
        "map.routes.zeroLength" => "map.routes.zeroLength",
        "map.routes.invalidTangent" => "map.routes.invalidTangent",
        _ => "map.routes.unknown",
    }
}

/// Encode authored transport polylines (roads, rail, waterways) as an EcoPathSet v6 container.
///
/// Routes are canonicalised within each mode by 2D `(x, y)` bit equality (first occurrence's `z`
/// wins), then welded by exact 3D `f32` bit equality and emitted in input order. Each route is split
/// into paths at every interior vertex whose welded point degree is not 2 (T/X junctions or any
/// other branch): all resulting paths keep the route's `entry_id`, get consecutive `path_slot`s in
/// emission order, and are passed to the upstream `sc-map` encoder as separate routes
/// (`PathSetTangentMode::Smooth` uses `encode_paths_smooth`, `PathSetTangentMode::Chord` uses
/// `encode_paths`). This matches the native road-curve walker (`0x60d640`/`0x60a0e0`)
/// and `sc-map`'s `map.routes.splitAtJunction` rule: a multi-segment path must not pass through a
/// junction, because a junction ring has at least three half-edges and the end-ring walk then
/// returns more than one step (the walker stops after the first curve while still returning the
/// declared path count). A route that needs a junction with another road must list the junction
/// vertex explicitly. Tangents follow `mode` and `sc-map` emits them per emitted path (not per
/// input route).
///
/// # Errors
///
/// Returns [`PathSetError::RouteTooShort`] for fewer than two vertices,
/// [`PathSetError::ZeroEntryId`] for entry id 0, [`PathSetError::NonFinite`] for a non-finite
/// coordinate, [`PathSetError::ZeroLengthSegment`] for coincident consecutive vertices,
/// [`PathSetError::TooManyBranches`] when more than four half-edges meet at one welded point,
/// [`PathSetError::LimitExceeded`] when junction splitting yields more than 4,096 paths or 65,536
/// route vertices, and [`PathSetError::ScMapRejected`] when the upstream encoder rejects the route
/// set for another reason (for example a tangent overflowing to a non-finite `f32`).
pub fn encode_pathset(
    routes: &[PathSetRoute],
    mode: PathSetTangentMode,
) -> Result<Vec<u8>, PathSetError> {
    // Canonicalise shared 2D vertices within one transport mode: the first occurrence's z wins,
    // so a per-path elevation never splits a junction and rail/water paths never weld to roads
    // through a shared XY coordinate with a different elevation.
    let mut canonical_routes: Vec<Vec<[f32; 3]>> = Vec::with_capacity(routes.len());
    let mut first_by_mode_xy: HashMap<(TransportMode, u32, u32), [f32; 3]> = HashMap::new();
    for (route_index, route) in routes.iter().enumerate() {
        if route.entry_id == 0 {
            return Err(PathSetError::ZeroEntryId { route: route_index });
        }
        if route.vertices.len() < 2 {
            return Err(PathSetError::RouteTooShort {
                route: route_index,
                vertices: route.vertices.len(),
            });
        }
        let transport_mode = transport_mode_for_entry_id(route.entry_id);
        let mut vertices = Vec::with_capacity(route.vertices.len());
        let mut previous_key: Option<[u32; 3]> = None;
        for (vertex_index, vertex) in route.vertices.iter().enumerate() {
            if !vertex.iter().all(|value| value.is_finite()) {
                return Err(PathSetError::NonFinite {
                    route: route_index,
                    vertex: vertex_index,
                });
            }
            let xy_key = (
                transport_mode,
                normalized_bits(vertex[0]),
                normalized_bits(vertex[1]),
            );
            let canonical = *first_by_mode_xy.entry(xy_key).or_insert(*vertex);
            let key = [
                normalized_bits(canonical[0]),
                normalized_bits(canonical[1]),
                normalized_bits(canonical[2]),
            ];
            if previous_key == Some(key) {
                return Err(PathSetError::ZeroLengthSegment {
                    route: route_index,
                    segment: vertex_index - 1,
                });
            }
            previous_key = Some(key);
            vertices.push(canonical);
        }
        canonical_routes.push(vertices);
    }
    let mut point_index: HashMap<[u32; 3], u32> = HashMap::new();
    let mut point_count = 0_usize;
    let mut route_points: Vec<Vec<u32>> = Vec::with_capacity(routes.len());
    for vertices in &canonical_routes {
        let mut slots = Vec::with_capacity(vertices.len());
        for vertex in vertices {
            let key = [
                normalized_bits(vertex[0]),
                normalized_bits(vertex[1]),
                normalized_bits(vertex[2]),
            ];
            let slot = match point_index.get(&key) {
                Some(&slot) => slot,
                None => {
                    let slot = u32::try_from(point_count)
                        .map_err(|_| PathSetError::CountOverflow { field: "point" })?;
                    point_count += 1;
                    point_index.insert(key, slot);
                    slot
                }
            };
            slots.push(slot);
        }
        route_points.push(slots);
    }

    let degrees = point_degrees(&route_points, point_count);
    check_point_degree(&degrees)?;
    let chunks = split_routes_into_paths(&route_points, &degrees);
    let mut sc_routes = Vec::with_capacity(chunks.len());
    let mut route_vertices = 0_usize;
    for chunk in &chunks {
        let source = &routes[chunk.route];
        let vertices =
            canonical_routes[chunk.route][chunk.first_vertex..=chunk.last_vertex].to_vec();
        route_vertices += vertices.len();
        sc_routes.push(sc_map::transport::Route {
            entry_id: source.entry_id,
            vertices,
        });
    }
    if sc_routes.len() > SC_MAP_MAX_PATHS || route_vertices > SC_MAP_MAX_VERTICES {
        return Err(PathSetError::LimitExceeded {
            routes: sc_routes.len(),
            vertices: route_vertices,
        });
    }
    let encoded = match mode {
        PathSetTangentMode::Smooth => sc_map::transport::encode_paths_smooth(&sc_routes),
        PathSetTangentMode::Chord => sc_map::transport::encode_paths(&sc_routes),
    };
    encoded.map_err(|code| PathSetError::ScMapRejected {
        code: sc_map_rejection_code(&code),
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl<'a> Cursor<'a> {
    /// Start a cursor at the beginning of `bytes`.
    fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, position: 0 }
    }

    /// Number of bytes left after the current cursor position.
    fn remaining(&self) -> usize {
        self.bytes.len() - self.position
    }

    /// Read one big-endian `u32`, advancing the cursor or returning [`PathSetError::Truncated`].
    fn read_u32(&mut self) -> Result<u32, PathSetError> {
        let end = self.position + 4;
        let chunk = self
            .bytes
            .get(self.position..end)
            .ok_or(PathSetError::Truncated { offset: end })?;
        self.position = end;
        Ok(u32::from_be_bytes(chunk.try_into().expect("four bytes")))
    }

    /// Read one big-endian `f32` (bit-exact) via [`Self::read_u32`].
    fn read_f32(&mut self) -> Result<f32, PathSetError> {
        Ok(f32::from_bits(self.read_u32()?))
    }

    /// Read one `(x, y, z)` vertex as three bit-exact `f32` values.
    fn read_vec3(&mut self) -> Result<[f32; 3], PathSetError> {
        Ok([self.read_f32()?, self.read_f32()?, self.read_f32()?])
    }

    /// Read a `count, free_n, free...` slot header and require an empty free list.
    fn read_slot_header(&mut self, field: &'static str) -> Result<usize, PathSetError> {
        let count = self.read_u32()? as usize;
        let free_count = self.read_u32()? as usize;
        if free_count != 0 {
            return Err(PathSetError::FreeSlots {
                field,
                count: free_count,
            });
        }
        Ok(count)
    }

    /// Require that `count` elements of `stride` bytes remain, without consuming anything.
    fn ensure_room(&self, count: usize, stride: usize) -> Result<(), PathSetError> {
        let needed = count.checked_mul(stride).ok_or(PathSetError::Truncated {
            offset: self.bytes.len(),
        })?;
        if needed > self.remaining() {
            return Err(PathSetError::Truncated {
                offset: self.bytes.len(),
            });
        }
        Ok(())
    }
}

/// Decode an EcoPathSet v6 container written without free slots and without path groups.
///
/// This is the exact layout emitted by [`encode_pathset`] and present in every shipped 8 km and
/// Caspiar state; non-empty free lists and path groups are rejected explicitly.
///
/// # Errors
///
/// Returns [`PathSetError::Version`] for a non-v6 container, [`PathSetError::Truncated`] for a
/// short buffer, [`PathSetError::FreeSlots`]/[`PathSetError::PathGroups`] for unsupported
/// non-empty slot arrays, [`PathSetError::PointMetadataCount`] when metadata count disagrees with
/// the point count, and [`PathSetError::TrailingBytes`] when bytes follow the path-group array.
pub fn decode_pathset(bytes: &[u8]) -> Result<PathSet, PathSetError> {
    let (path_set, consumed) = decode_pathset_prefix(bytes)?;
    if consumed != bytes.len() {
        return Err(PathSetError::TrailingBytes(bytes.len() - consumed));
    }
    Ok(path_set)
}

/// Decode one EcoPathSet v6 container from the start of `bytes` and return it with the bytes
/// consumed.
///
/// Used by the structural EGB state walker when the path set is followed by the zone section and
/// zones stock; trailing bytes after the path-group array are allowed and reported through the
/// returned length.
///
/// # Errors
///
/// Returns the same structural errors as [`decode_pathset`] except
/// [`PathSetError::TrailingBytes`].
pub fn decode_pathset_prefix(bytes: &[u8]) -> Result<(PathSet, usize), PathSetError> {
    let mut cursor = Cursor::new(bytes);
    let version = cursor.read_u32()?;
    if version != PATH_SET_VERSION {
        return Err(PathSetError::Version(version));
    }
    let point_count = cursor.read_slot_header("point")?;
    cursor.ensure_room(point_count, 12)?;
    let mut points = Vec::with_capacity(point_count);
    for _ in 0..point_count {
        points.push(cursor.read_vec3()?);
    }
    let tangent_count = cursor.read_slot_header("tangent")?;
    cursor.ensure_room(tangent_count, 12)?;
    let mut tangents = Vec::with_capacity(tangent_count);
    for _ in 0..tangent_count {
        tangents.push(cursor.read_vec3()?);
    }
    let segment_count = cursor.read_slot_header("segment")?;
    cursor.ensure_room(segment_count, 28)?;
    let mut segments = Vec::with_capacity(segment_count);
    for _ in 0..segment_count {
        segments.push(PathSetSegment {
            start_point: cursor.read_u32()?,
            end_point: cursor.read_u32()?,
            start_tangent: cursor.read_u32()?,
            end_tangent: cursor.read_u32()?,
            start_ring_next: cursor.read_u32()?,
            end_ring_next: cursor.read_u32()?,
            path: cursor.read_u32()?,
        });
    }
    let meta_count = cursor.read_u32()?;
    if meta_count != point_count as u32 {
        return Err(PathSetError::PointMetadataCount {
            expected: point_count as u32,
            actual: meta_count,
        });
    }
    cursor.ensure_room(point_count, 4)?;
    let mut heads = Vec::with_capacity(point_count);
    for _ in 0..point_count {
        heads.push(cursor.read_u32()?);
    }
    cursor.ensure_room(point_count, 12)?;
    let mut point_meta = Vec::with_capacity(point_count);
    for head in heads {
        point_meta.push(PathSetPointMeta {
            head,
            entry: cursor.read_u32()?,
            group: cursor.read_u32()?,
            next: cursor.read_u32()?,
        });
    }
    let path_count = cursor.read_slot_header("path")?;
    cursor.ensure_room(path_count, 24)?;
    let mut paths = Vec::with_capacity(path_count);
    for _ in 0..path_count {
        paths.push(PathSetPath {
            entry_id: cursor.read_u32()?,
            start_segment: cursor.read_u32()?,
            end_segment: cursor.read_u32()?,
            segment_count: cursor.read_u32()?,
            reserved: [cursor.read_u32()?, cursor.read_u32()?],
        });
    }
    let group_count = cursor.read_u32()? as usize;
    let group_free = cursor.read_u32()? as usize;
    if group_count != 0 || group_free != 0 {
        return Err(PathSetError::PathGroups { count: group_count });
    }
    let consumed = cursor.position;
    Ok((
        PathSet {
            points,
            tangents,
            segments,
            point_meta,
            paths,
        },
        consumed,
    ))
}
