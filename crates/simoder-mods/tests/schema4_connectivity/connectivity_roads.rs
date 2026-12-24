//! Thematic regional road-network and connectivity tests: connectivity roads.

use super::*;

#[test]
fn derived_portals_and_auto_edge_markers_work_without_explicit_tables() {
    // Fixture A roads and Great Works, no [[portals]] and no [[edgeMarkers]].
    let routes = format!("{FIXTURE_A_ROADS}\n[trade]\nmode = \"auto\"\npairScope = \"all\"\n");
    let dir = write_mod(
        REGION,
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&routes),
    );
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    // b2's GW1 spur runs through the city box; the derived default lands on the spur at the city
    // centre (a fixture wanting DESIGN's spine portal authors [[portals]] explicitly).
    for (city, expected) in [
        ("a1", (-10240.0, 12288.0)),
        ("a2", (-10240.0, 4096.0)),
        ("b1", (6144.0, 12288.0)),
        ("b2", (4096.0, 4096.0)),
        ("c1", (-2048.0, -4096.0)),
        ("c2", (-2048.0, -12288.0)),
    ] {
        let (x, y, source) = portal_coords(roads, city);
        assert_eq!((x, y), expected, "{city} derived portal");
        assert_eq!(source, PortalSource::Derived);
    }
    assert_eq!(roads.connectivity.component_count(), 3);
    assert_eq!(roads.connectivity.reachable_city_pairs().len(), 3);
    assert_eq!(roads.edge_markers.len(), 4);
    assert!(
        roads
            .edge_markers
            .iter()
            .all(|marker| matches!(marker.source, EdgeMarkerSource::RoadEndpoint { .. }))
    );

    // An authored edge marker on a derived endpoint replaces the derived entry (no duplicate).
    let routes = fixture_a_routes("", false).replace(
        "[[roads]]\nid = \"a-spine\"",
        "[[edgeMarkers]]\nxMeters = -10240.0\nyMeters = -16384.0\n\n[[roads]]\nid = \"a-spine\"",
    );
    let dir = write_mod(
        REGION,
        &region_32km(REGION, &FIXTURE_A_CITIES, FIXTURE_A_GREAT_WORKS),
        &FIXTURE_A_CITIES,
        Some(&routes),
    );
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    assert_eq!(roads.edge_markers.len(), 4);
    assert_eq!(roads.edge_markers[0].source, EdgeMarkerSource::Authored);
    assert_eq!(
        (
            roads.edge_markers[0].x_meters,
            roads.edge_markers[0].y_meters
        ),
        (-10240.0, -16384.0)
    );
    // The authored marker still marks component A as external.
    assert!(roads.connectivity.city_reaches_external("a1"));
}

#[test]
fn connector_road_class_is_accepted_and_preserved() {
    let dir = write_mod(
        REGION,
        &region_32km(REGION, &[("solo", 0.0, 0.0)], ""),
        &[("solo", 0.0, 0.0)],
        Some(
            "[[roads]]\nid = \"spine\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[roads]]\nid = \"link\"\nclass = \"connector\"\npoints = [[0.0, 0.0], [0.0, 1024.0]]\n",
        ),
    );
    let region = only_region(dir.path());
    let roads = roads_of(&region);
    assert_eq!(roads.roads_of_class(RoadClass::Highway).count(), 1);
    assert_eq!(roads.roads_of_class(RoadClass::Connector).count(), 1);
    // Both classes participate in connectivity: the connector joins the spine at the city centre.
    assert_eq!(roads.connectivity.component_count(), 1);
    assert_eq!(
        portal_coords(roads, "solo"),
        (0.0, 0.0, PortalSource::Derived)
    );
}

#[test]
fn implicit_t_junctions_and_crossings_are_split_geometrically() {
    // The format graph splits road segments at T-junctions and X-crossings even when the author
    // omits the junction vertices (fixtures author explicit vertices so EGB's weld-only graph
    // agrees; this test pins the format-side robustness).
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path();
    write(root, "mod.toml", manifest(&[REGION]).as_bytes());
    let cities = [("west", -8192.0, -4096.0), ("east", 8192.0, 4096.0)];
    write(
        root,
        &format!("regions/{REGION}/region.toml"),
        region_32km(REGION, &cities, "").as_bytes(),
    );
    for (city, _, _) in cities {
        write(
            root,
            &format!("regions/{REGION}/cities/{city}/city.toml"),
            city_toml(city).as_bytes(),
        );
    }
    write(
        root,
        &format!("regions/{REGION}/routes.toml"),
        "[[roads]]
id = \"horizontal\"
points = [[-12000.0, 0.0], [12000.0, 0.0]]

[[roads]]
id = \"branch\"
points = [[8192.0, 0.0], [8192.0, 4096.0]]

[[roads]]
id = \"crossing\"
points = [[-4096.0, -2000.0], [-4096.0, 2000.0]]
"
        .as_bytes(),
    );
    let region = only_region(root);
    let roads = roads_of(&region);
    let connectivity = &roads.connectivity;
    // branch meets horizontal at an interior T-junction (8192, 0); crossing cuts horizontal at
    // (-4096, 0). Both connect without a shared input vertex -> one component with all 3 roads.
    assert_eq!(connectivity.component_count(), 1);
    assert_eq!(connectivity.components()[0].roads, vec![0, 1, 2]);
    assert_eq!(
        connectivity.reachable_city_pairs(),
        vec![("east".to_string(), "west".to_string())]
    );
    // west's portal is the perpendicular foot on the horizontal; east's is the branch endpoint.
    assert_eq!(
        portal_coords(roads, "west"),
        (-8192.0, 0.0, PortalSource::Derived)
    );
    assert_eq!(
        portal_coords(roads, "east"),
        (8192.0, 4096.0, PortalSource::Derived)
    );
}

#[test]
fn road_network_validation_rejects_malformed_and_off_graph_authoring() {
    // Single-point road.
    let (rule, location, message) = road_rejection("[[roads]]\npoints = [[0.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("roads[0].points"), "{location}");
    assert!(message.contains("at least two points"), "{message}");

    // Consecutive duplicate points.
    let (rule, location, message) =
        road_rejection("[[roads]]\npoints = [[0.0, 0.0], [0.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("roads[0].points[1]"), "{location}");
    assert!(message.contains("distinct"), "{message}");

    // Non-finite point.
    let (rule, _, message) = road_rejection("[[roads]]\npoints = [[0.0, nan], [1.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(message.contains("finite"), "{message}");

    // Unknown road class.
    let (rule, location, message) =
        road_rejection("[[roads]]\nclass = \"rail\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("roads[0].class"), "{location}");
    assert!(message.contains("unknown road class 'rail'"), "{message}");

    // Duplicate road id.
    let (rule, location, message) = road_rejection(
        "[[roads]]\nid = \"r\"\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[roads]]\nid = \"r\"\npoints = [[-2048.0, 100.0], [2048.0, 100.0]]\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("roads[1].id"), "{location}");
    assert!(message.contains("used more than once"), "{message}");

    // Point outside the region.
    let (rule, _, _) = road_rejection("[[roads]]\npoints = [[-2048.0, 0.0], [20000.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);

    // Unknown portal city.
    let (rule, location, message) = road_rejection(
        "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[portals]]\ncity = \"ghost\"\nxMeters = 0.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("portals[0].city"), "{location}");
    assert!(message.contains("not a city of this region"), "{message}");

    // Duplicate portal city.
    let (rule, location, message) = road_rejection(
        "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n\n[[portals]]\ncity = \"solo\"\nxMeters = 100.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("portals[1].city"), "{location}");
    assert!(
        message.contains("more than one [[portals]] entry"),
        "{message}"
    );

    // Authored portals must lie on the road graph within 1 m (matching the EGB RoadPortal attach
    // tolerance): every portal off the road by more than 1 m is refused, including the old
    // 1..512 m band that validation used to accept while synthesis rejected it.
    for off_road in [2.0, 100.0, 511.0, 512.0, 5000.0] {
        let (rule, location, message) = road_rejection(&format!(
            "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = {off_road}\n"
        ));
        assert_eq!(
            rule,
            RuleId::InvalidRoadNetwork,
            "portal {off_road} m off road"
        );
        assert!(location.ends_with("portals[0].xMeters"), "{location}");
        assert!(message.contains("from the nearest road"), "{message}");
        assert!(message.contains("within 1 m"), "{message}");
    }

    // Portal outside the region.
    let (rule, location, message) = road_rejection(
        "[[roads]]\npoints = [[15000.0, 0.0], [16000.0, 0.0]]\n\n[[portals]]\ncity = \"solo\"\nxMeters = 20000.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("portals[0].xMeters"), "{location}");
    assert!(message.contains("outside the region"), "{message}");

    // Edge marker outside the 0.96 border band (|x| = 10000 < 15728.64 and |y| = 0).
    let (rule, location, message) = road_rejection(
        "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n\n[[edgeMarkers]]\nxMeters = 1000.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("edgeMarkers[0].xMeters"), "{location}");
    assert!(message.contains("0.96 border band"), "{message}");

    // Edge marker in the band but 6000 m from the road graph.
    let (rule, location, message) = road_rejection(
        "[[roads]]\npoints = [[-10000.0, 0.0], [10000.0, 0.0]]\n\n[[edgeMarkers]]\nxMeters = 16000.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("edgeMarkers[0].xMeters"), "{location}");
    assert!(message.contains("from the nearest road"), "{message}");

    // Duplicate edge marker.
    let (rule, _, message) = road_rejection(
        "[[roads]]\npoints = [[-16000.0, 0.0], [-1000.0, 0.0]]\n\n[[edgeMarkers]]\nxMeters = -16000.0\nyMeters = 0.0\n\n[[edgeMarkers]]\nxMeters = -16000.0\nyMeters = 0.0\n",
    );
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(message.contains("duplicate edge marker"), "{message}");

    // Portals / edge markers without any road.
    let (rule, location, message) =
        road_rejection("[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 0.0\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("portals"), "{location}");
    assert!(
        message.contains("at least one [[roads]] entry"),
        "{message}"
    );
    let (rule, location, message) =
        road_rejection("[[edgeMarkers]]\nxMeters = 16000.0\nyMeters = 0.0\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("edgeMarkers"), "{location}");
    assert!(
        message.contains("at least one [[roads]] entry"),
        "{message}"
    );

    // City with no road within 4096 m of its map-box centre: road 10 km away.
    let (rule, location, message) =
        road_rejection("[[roads]]\npoints = [[10000.0, 0.0], [12000.0, 0.0]]\n");
    assert_eq!(rule, RuleId::InvalidRoadNetwork);
    assert!(location.ends_with("portals"), "{location}");
    assert!(message.contains("no road within 4096 m"), "{message}");
    assert!(message.contains("city 'solo'"), "{message}");

    // Roads authored without [map]: region-page coordinates have no city frame to validate.
    let dir = single_city_routes(
        "[[roads]]\npoints = [[-2048.0, 0.0], [2048.0, 0.0]]\n",
        false,
    );
    let rejected = rejection(dir.path());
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
fn authored_portals_are_validated_on_road_and_plan_accepts_the_same_band() {
    // One centred 8 km city in a 32 km region, a horizontal road through it and an authored
    // portal. Validation and EGB synthesis now accept the same set: the portal must lie on the
    // road within 1 m (EGB's RoadPortal attach tolerance).
    let region_text = region_32km(REGION, &[("solo", 0.0, 0.0)], "");
    let cities = [("solo", 0.0, 0.0)];
    let road = "[[roads]]\npoints = [[-10000.0, 0.0], [10000.0, 0.0]]\n";

    // 100 m off-road: previously accepted by validation (512 m tolerance) but rejected by
    // synthesis; it is now refused at validation with the same 1 m contract.
    let off_road =
        format!("{road}\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = 100.0\n");
    let dir = write_mod(REGION, &region_text, &cities, Some(&off_road));
    let rejected = rejection(dir.path());
    assert_eq!(rejected.rule(), RuleId::InvalidRoadNetwork);
    assert!(
        rejected.location().ends_with("portals[0].xMeters"),
        "{}",
        rejected.location()
    );
    assert!(
        rejected.message().contains("within 1 m"),
        "{}",
        rejected.message()
    );

    // On-road (0 m) and inside EGB's 1 m attach tolerance (0.5 m, 1.0 m): validation accepts and
    // plan synthesis succeeds, so validation never accepts a portal that mount would refuse.
    for y in [0.0, 0.5, 1.0] {
        let routes =
            format!("{road}\n[[portals]]\ncity = \"solo\"\nxMeters = 0.0\nyMeters = {y}\n");
        let dir = write_mod(REGION, &region_text, &cities, Some(&routes));
        let region = only_region(dir.path());
        let portal = &region.roads.as_ref().expect("roads").portals[0];
        assert_eq!(
            (portal.x_meters, portal.y_meters, portal.source),
            (0.0, y, PortalSource::Authored)
        );
        plan_region(dir.path(), &region)
            .unwrap_or_else(|error| panic!("portal {y} m off the road must plan: {error}"));
    }
}

#[test]
fn dangling_routes_toml_symlink_is_rejected_like_any_other_manifest() {
    let dir = single_city_routes("", true);
    let routes = dir.path().join(format!("regions/{REGION}/routes.toml"));
    std::fs::remove_file(&routes).expect("remove placeholder routes.toml");
    let missing = dir.path().join("missing-routes-target.toml");
    #[cfg(windows)]
    let created = std::os::windows::fs::symlink_file(&missing, &routes).is_ok();
    #[cfg(not(windows))]
    let created = std::os::unix::fs::symlink(&missing, &routes).is_ok();
    if !created || std::fs::symlink_metadata(&routes).is_err() {
        eprintln!("skipping dangling routes.toml symlink assertion: cannot create a symlink here");
        return;
    }
    // A dangling symlink is a present-but-non-regular routes.toml: the strict mod-level loader
    // rejects the unsafe path before region outcomes are produced.
    let error = simoder_mods::load_region_mod(dir.path())
        .expect_err("dangling routes.toml symlink must be rejected at mod level");
    assert_eq!(error.rule(), RuleId::UnsafePath);
    assert!(
        error.location().ends_with("routes.toml"),
        "{}",
        error.location()
    );
    assert!(
        error.message().contains("symlink") || error.message().contains("reparse"),
        "{}",
        error.message()
    );
}
