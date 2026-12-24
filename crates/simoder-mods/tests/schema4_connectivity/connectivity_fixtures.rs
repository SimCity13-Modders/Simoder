//! Thematic regional road-network and connectivity tests: connectivity fixtures.

use super::*;

#[test]
fn fixture_a_has_three_road_clusters_and_expected_reachability() {
    let dir = fixture_a_mod("[trade]\nmode = \"auto\"\npairScope = \"all\"\n");
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    assert_eq!(roads.roads.len(), 5);
    assert_eq!(roads.roads_of_class(RoadClass::Highway).count(), 5);
    assert_eq!(roads.roads_of_class(RoadClass::Connector).count(), 0);
    assert_eq!(
        roads
            .roads
            .iter()
            .map(|road| road.id.as_deref())
            .collect::<Vec<_>>(),
        vec![
            Some("a-spine"),
            Some("b-spine"),
            Some("b-gw1-spur"),
            Some("c-spine"),
            Some("c-gw2-spur")
        ]
    );
    let connectivity = &roads.connectivity;
    assert_eq!(connectivity.component_count(), 3);
    for (city, expected) in [
        ("a1", (-10240.0, 12288.0)),
        ("a2", (-10240.0, 4096.0)),
        ("b1", (6144.0, 12288.0)),
        ("b2", (6144.0, 4096.0)),
        ("c1", (-2048.0, -4096.0)),
        ("c2", (-2048.0, -12288.0)),
    ] {
        let (x, y, source) = portal_coords(roads, city);
        assert_eq!((x, y), expected, "{city} portal");
        assert_eq!(source, PortalSource::Authored);
    }

    // Three components: {a1,a2}, {b1,b2} + GW1, {c1,c2} + GW2.
    assert_eq!(
        connectivity.city_component("a1"),
        connectivity.city_component("a2")
    );
    assert_eq!(
        connectivity.city_component("b1"),
        connectivity.city_component("b2")
    );
    assert_eq!(
        connectivity.city_component("c1"),
        connectivity.city_component("c2")
    );
    assert_ne!(
        connectivity.city_component("a1"),
        connectivity.city_component("b1")
    );
    assert_ne!(
        connectivity.city_component("b1"),
        connectivity.city_component("c1")
    );
    assert_eq!(
        connectivity.reachable_city_pairs(),
        vec![
            ("a1".to_string(), "a2".to_string()),
            ("b1".to_string(), "b2".to_string()),
            ("c1".to_string(), "c2".to_string()),
        ]
    );
    assert_eq!(
        connectivity.cities_reachable_from("a1"),
        vec!["a2".to_string()]
    );
    assert_eq!(
        connectivity.cities_reachable_from("b2"),
        vec!["b1".to_string()]
    );
    assert_eq!(
        connectivity.connected_cities_of_great_work(0),
        vec!["b1".to_string(), "b2".to_string()]
    );
    assert_eq!(
        connectivity.connected_cities_of_great_work(1),
        vec!["c1".to_string(), "c2".to_string()]
    );
    assert_eq!(
        connectivity.great_works_reachable_from("a1"),
        Vec::<usize>::new()
    );
    assert_eq!(connectivity.great_works_reachable_from("b1"), vec![0]);
    assert_eq!(connectivity.great_works_reachable_from("b2"), vec![0]);
    assert_eq!(connectivity.great_works_reachable_from("c2"), vec![1]);
    assert_eq!(
        connectivity.great_work_component(0),
        Some(connectivity.city_component("b1").unwrap())
    );
    assert_eq!(
        connectivity.great_work_component(1),
        Some(connectivity.city_component("c1").unwrap())
    );
    assert!(!connectivity.great_work_reaches_city(0, "a1"));
    assert!(connectivity.great_work_reaches_city(0, "b1"));
    assert!(!connectivity.great_work_reaches_great_work(0, 1));

    // Each cluster reaches the border: A via its spine's two ends, B via its north end, C via its
    // south end; the GW spurs add no border markers.
    for city in ["a1", "a2", "b1", "b2", "c1", "c2"] {
        assert!(connectivity.city_reaches_external(city), "{city} external");
    }
    assert!(connectivity.great_work_reaches_external(0));
    assert!(connectivity.great_work_reaches_external(1));
    let markers: Vec<(f64, f64, EdgeMarkerSource)> = roads
        .edge_markers
        .iter()
        .map(|marker| (marker.x_meters, marker.y_meters, marker.source))
        .collect();
    assert_eq!(
        markers,
        vec![
            (
                -10240.0,
                -16384.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 0,
                    end_index: 0
                }
            ),
            (
                -10240.0,
                16384.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 0,
                    end_index: 1
                }
            ),
            (
                6144.0,
                16384.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 1,
                    end_index: 2
                }
            ),
            (
                -2048.0,
                -16384.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 3,
                    end_index: 0
                }
            ),
        ]
    );

    // Component contents: A has one road, B and C each have spine + spur.
    type ComponentRoads = (usize, Vec<usize>, Vec<String>, Vec<usize>);
    let mut component_roads: Vec<ComponentRoads> = connectivity
        .components()
        .iter()
        .map(|component| {
            (
                0,
                component.roads.clone(),
                component.cities.clone(),
                component.great_works.clone(),
            )
        })
        .collect();
    component_roads.sort_by_key(|(_, roads, ..)| roads.clone());
    assert_eq!(
        component_roads
            .iter()
            .map(|(_, roads, cities, works)| (roads.clone(), cities.clone(), works.clone()))
            .collect::<Vec<_>>(),
        vec![
            (vec![0], vec!["a1".to_string(), "a2".to_string()], vec![]),
            (
                vec![1, 2],
                vec!["b1".to_string(), "b2".to_string()],
                vec![0]
            ),
            (
                vec![3, 4],
                vec!["c1".to_string(), "c2".to_string()],
                vec![1]
            ),
        ]
    );
}

#[test]
fn fixture_b_ring_and_chord_connect_every_city_and_great_work() {
    let dir = fixture_b_mod(None);
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    assert_eq!(roads.roads.len(), 11);
    let connectivity = &roads.connectivity;
    assert_eq!(connectivity.component_count(), 1);
    let component = &connectivity.components()[0];
    assert_eq!(component.roads.len(), 11);
    assert_eq!(component.cities.len(), 6);
    assert_eq!(component.great_works, vec![0, 1, 2]);
    assert!(component.has_external);

    assert_eq!(connectivity.reachable_city_pairs().len(), 15);
    for city in ["t1", "t2", "t3", "b1", "b2", "b3"] {
        for work in 0..3 {
            assert!(
                connectivity.city_reaches_great_work(city, work),
                "{city} -> GW{work}"
            );
            assert!(connectivity.great_work_reaches_city(work, city));
            assert!(connectivity.city_reaches_external(city), "{city} external");
        }
        assert_eq!(connectivity.cities_reachable_from(city).len(), 5);
        assert_eq!(connectivity.great_works_reachable_from(city), vec![0, 1, 2]);
    }
    for (left, right) in [(0, 1), (0, 2), (1, 2)] {
        assert!(connectivity.great_work_reaches_great_work(left, right));
    }
    assert_eq!(
        connectivity.connected_cities_of_great_work(0),
        vec!["b1", "b2", "b3", "t1", "t2", "t3"]
    );

    // Portals at the city centres on their spines.
    for (city, expected) in [
        ("t1", (-6144.0, 8192.0)),
        ("t2", (2048.0, 8192.0)),
        ("t3", (10240.0, 8192.0)),
        ("b1", (-6144.0, -8192.0)),
        ("b2", (2048.0, -8192.0)),
        ("b3", (10240.0, -8192.0)),
    ] {
        let (x, y, source) = portal_coords(roads, city);
        assert_eq!((x, y), expected, "{city} portal");
        assert_eq!(source, PortalSource::Authored);
    }

    // Only the chord reaches the border: markers at (-16384, 0) and (+16384, 0).
    let markers: Vec<(f64, f64, EdgeMarkerSource)> = roads
        .edge_markers
        .iter()
        .map(|marker| (marker.x_meters, marker.y_meters, marker.source))
        .collect();
    assert_eq!(
        markers,
        vec![
            (
                -16384.0,
                0.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 4,
                    end_index: 0
                }
            ),
            (
                16384.0,
                0.0,
                EdgeMarkerSource::RoadEndpoint {
                    road_index: 4,
                    end_index: 4
                }
            ),
        ]
    );
}

#[test]
fn b2_detached_t2_spine_isolates_t2_from_cities_great_works_and_border() {
    // DESIGN §4.4 negative control: the T2 top connector (x=+2048, y 2600..4096) is removed, so
    // T2's portal (on the remaining spine y 4096..12288) is a separate road component.
    let dir = fixture_b_mod(Some((4096.0, 12288.0)));
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    let connectivity = &roads.connectivity;
    assert_eq!(connectivity.component_count(), 2);
    let t2 = connectivity
        .city_component("t2")
        .expect("t2 attached to its detached spine");
    for other in ["t1", "t3", "b1", "b2", "b3"] {
        assert_ne!(
            connectivity.city_component(other),
            Some(t2),
            "{other} stays on the ring component"
        );
        assert!(!connectivity.city_reaches_city("t2", other));
        assert!(!connectivity.city_reaches_city(other, "t2"));
    }
    for work in 0..3 {
        assert!(
            !connectivity.city_reaches_great_work("t2", work),
            "t2 -> GW{work}"
        );
        assert!(connectivity.great_work_component(work).is_some());
        for city in ["t1", "t3", "b1", "b2", "b3"] {
            assert!(
                connectivity.city_reaches_great_work(city, work),
                "{city} -> GW{work}"
            );
        }
    }
    assert!(!connectivity.city_reaches_external("t2"));
    for city in ["t1", "t3", "b1", "b2", "b3"] {
        assert!(connectivity.city_reaches_external(city));
    }
    assert_eq!(connectivity.reachable_city_pairs().len(), 10);
    // The remaining T2 spine has no edge marker (endpoints 4096 and 12288 are inside the band).
    assert_eq!(roads.edge_markers.len(), 2);
    let t2_component = &connectivity.components()[t2];
    assert_eq!(
        t2_component.roads.len(),
        1,
        "only the detached T2 top spine"
    );
    assert_eq!(t2_component.cities, vec!["t2".to_string()]);
    assert!(t2_component.great_works.is_empty());
    assert!(!t2_component.has_external);
}
