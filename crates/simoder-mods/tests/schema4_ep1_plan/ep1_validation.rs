//! Thematic EP1 Confluence plan tests: ep1 validation.

use super::*;

#[test]
fn confluence_plan_fails_closed_on_layout_and_geometry_changes() {
    ensure_game_data();
    let temp = tempfile::Builder::new()
        .prefix("confluence-fail-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let cases: [(&str, &[&str]); 12] = [
        ("shifted-city", &["Confluence layout", "CityBox offsets"]),
        (
            "translated-cities",
            &["Confluence layout", "translated layouts"],
        ),
        ("moved-great-work", &["Confluence geometry", "Great Work"]),
        (
            "custom-portal",
            &["Confluence geometry", "route portal", "destination hub"],
        ),
        ("changed-anchor-z", &["Confluence geometry", "anchorZ"]),
        (
            "changed-route-controller-z",
            &["Confluence geometry", "routeControllerZ"],
        ),
        ("changed-pair-z", &["Confluence geometry", "pairZ"]),
        (
            "changed-trade-family",
            &["Confluence geometry", "tradeFamily"],
        ),
        ("changed-approach", &["Confluence geometry", "approaches"]),
        ("changed-junction", &["Confluence geometry", "junctions"]),
        (
            "changed-interchange",
            &["Confluence geometry", "interchange"],
        ),
        (
            "changed-road-aux-tail",
            &["Confluence geometry", "roadAuxTail"],
        ),
    ];
    for (name, needles) in cases {
        let root = temp.path().join(name);
        let mut layout = default_layout();
        match name {
            "shifted-city" => layout.centers[2].0 += 100.0,
            "translated-cities" => {
                for center in &mut layout.centers {
                    center.0 += 100.0;
                    center.1 += 100.0;
                }
            }
            "moved-great-work" => layout.great_work.0 += 100.0,
            "custom-portal" => layout.portals[1] = SYNTHETIC_CONFLUENCE_CITY_CENTERS[1],
            _ => {}
        }
        let mod_root = write_confluence_test_mod(&root, &layout);
        let shared_plot = mod_root.join("regions/confluence-s4/shared-plot.toml");
        match name {
            "changed-anchor-z" => replace_in_file(
                &shared_plot,
                "city = \"city-1026\"\nanchorZ = -870.0",
                "city = \"city-1026\"\nanchorZ = -871.0",
            ),
            "changed-route-controller-z" => replace_in_file(
                &shared_plot,
                "city = \"city-1026\"\nanchorZ = -870.0\nrouteControllerZ = -66.875",
                "city = \"city-1026\"\nanchorZ = -870.0\nrouteControllerZ = -67.0",
            ),
            "changed-pair-z" => replace_in_file(
                &shared_plot,
                "to = \"city-1027\"\ntradeFamily = 5\npairZ = 230.0",
                "to = \"city-1027\"\ntradeFamily = 5\npairZ = 240.0",
            ),
            "changed-trade-family" => replace_in_file(
                &shared_plot,
                "from = \"city-1026\"\nto = \"city-1027\"\ntradeFamily = 5",
                "from = \"city-1026\"\nto = \"city-1027\"\ntradeFamily = 6",
            ),
            "changed-approach" => replace_in_file(
                &shared_plot,
                "position = [-4078.77, 2935.42, -587.62]",
                "position = [-4077.77, 2935.42, -587.62]",
            ),
            "changed-junction" => replace_in_file(
                &shared_plot,
                "position = [-2725.4155, 3103.8928, -725.058]",
                "position = [-2724.4155, 3103.8928, -725.058]",
            ),
            "changed-interchange" => replace_in_file(
                &shared_plot,
                "position = [2097.4954, 621.4406, -854.7467]",
                "position = [2098.4954, 621.4406, -854.7467]",
            ),
            "changed-road-aux-tail" => replace_in_file(
                &shared_plot,
                "roadAuxTail = [[-3725.9932, -2066.7197, -858.8725], [-3526.0, -2066.72, -858.7787]]",
                "roadAuxTail = [[-3725.9932, -2066.7197, -858.8725], [-3527.0, -2066.72, -858.7787]]",
            ),
            _ => {}
        }
        expect_ep1_bootstrap_error(load_plan(&mod_root), needles);
    }
}

/// Non-Confluence shared-plot fallback: four 2 km cities with the tracked declaration minus one
/// city. The generic path synthesizes city states and mask-projected anchor ratings.
#[test]
fn non_confluence_shared_plot_region_keeps_synthesized_cities_and_mask_ratings() {
    ensure_game_data();
    let temp = tempfile::Builder::new()
        .prefix("confluence-fallback-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path(), &default_layout());
    let region_dir = mod_root.join("regions/confluence-s4");
    // Drop city-1030 from the map, city folders, routes and declaration; portals at city centres.
    replace_in_file(
        &region_dir.join("region.toml"),
        "[[map.cities]]\ncity = \"city-1030\"\nxMeters = -2560\nyMeters = -1656\n",
        "",
    );
    fs::remove_dir_all(region_dir.join("cities/city-1030")).expect("remove city-1030");
    let mut routes = String::new();
    for (index, &(px, py)) in SYNTHETIC_CONFLUENCE_CITY_CENTERS.iter().take(4).enumerate() {
        let city = format!("city-{}", 1026 + index);
        let left = (px - 2500.0).max(-4000.0);
        let right = (px + 2500.0).min(4000.0);
        routes.push_str(&format!(
            "[[roads]]\nid = \"r{index}\"\nclass = \"highway\"\npoints = [[{left}, {py}], [{px}, {py}], [{right}, {py}]]\n\n\
             [[portals]]\ncity = \"{city}\"\nxMeters = {px}\nyMeters = {py}\n\n"
        ));
    }
    fs::write(region_dir.join("routes.toml"), routes).expect("write routes");
    let declaration = tracked_shared_plot_text();
    let reduced = shared_plot_without_city(&declaration, "city-1030");
    parse_shared_plot_document(&reduced, "reduced test declaration")
        .expect("reduced declaration parses");
    fs::write(region_dir.join("shared-plot.toml"), reduced).expect("write reduced shared plot");

    let loaded = load_region_mod(&mod_root).expect("4-city mod loads");
    let rejections: Vec<String> = loaded
        .rejections()
        .map(|r| format!("{} at {}: {}", r.rule(), r.location(), r.message()))
        .collect();
    assert!(
        rejections.is_empty(),
        "4-city fixture rejections: {rejections:?}"
    );
    let region = loaded
        .valid_regions()
        .next()
        .expect("4-city region")
        .clone();
    let plan = plan_region(&mod_root, &region).expect("non-Confluence shared-plot region plans");
    let ep1_states = confluence_city_states().expect("city states");
    let ep1_units: BTreeSet<usize> = ep1_states
        .iter()
        .map(|state| state.table.table.units.len())
        .collect();
    let ep1_paths: BTreeSet<usize> = ep1_states
        .iter()
        .map(|state| {
            decode_pathset_prefix(&state.path_set)
                .unwrap()
                .0
                .paths
                .len()
        })
        .collect();
    let mut cities = 0;
    for entry in &plan.entries {
        if entry.role() != "city.egb" {
            continue;
        }
        let raw = gunzip_state(&entry.data).expect("city gzip");
        let (_, maps, tail) = decode_state_prefix(&raw).expect("city prefix");
        assert_eq!(maps.len(), 33);
        let (table, table_len) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("city units");
        assert!(
            !ep1_units.contains(&table.table.units.len()),
            "fallback city state must not use EP1 bootstrap units"
        );
        let (paths, _) = decode_pathset_prefix(&raw[tail + table_len..]).expect("city paths");
        assert!(
            !ep1_paths.contains(&paths.paths.len()),
            "fallback city state must not use the EP1 bootstrap path set"
        );
        cities += 1;
    }
    assert_eq!(cities, 4, "four synthesized fallback cities");
    let region_state = plan
        .entries
        .iter()
        .find(|entry| matches!(entry.role, EntryRole::RegionState))
        .expect("region state");
    let raw = gunzip_state(&region_state.data).expect("region gzip");
    let (_, _, tail) = decode_state_prefix(&raw).expect("region prefix");
    let (table, _) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region units");
    let anchors: Vec<_> = table
        .table
        .units
        .iter()
        .filter(|unit| unit.id == SHARED_PLOT_ANCHOR_ID)
        .collect();
    assert_eq!(anchors.len(), 4, "four shared-plot anchors");
    for anchor in anchors {
        // Coal mask 20 000 projects to rating 1, not the EP1 anchor tier of the retail city.
        assert_eq!(
            bin(anchor, HAS_COAL_BIN_ID),
            Some(1),
            "fallback anchor coal rating is mask-projected"
        );
    }
}

#[test]
fn installed_confluence_mod_validates_and_plans_authentic_city_states_without_egb() {
    let Some(mod_dir) = installed_confluence_mod() else {
        eprintln!(
            "skipping installed Confluence mod test: set SIMODER_CONFLUENCE_MOD_DIR or install the mod"
        );
        return;
    };
    ensure_game_data();
    let mut egb_files = Vec::new();
    files_with_extension(&mod_dir, "egb", &mut egb_files);
    assert!(
        egb_files.is_empty(),
        "Confluence mod must not ship .egb files: {egb_files:?}"
    );
    let original = load_region_mod(&mod_dir).expect("Confluence mod loads");
    let rejection_list: Vec<String> = original
        .rejections()
        .map(|r| format!("{} at {}: {}", r.rule(), r.location(), r.message()))
        .collect();
    // The installed mod may carry the transport declaration (`order`/`ramp`), which is a later
    // base-branch extension; on such a base, plan a temporary copy with the canonical EP1
    // destination-hub portal routes. When the transport parser is present the original mod is
    // validated and planned directly (never silently skipped).
    let transport_extension = !rejection_list.is_empty()
        && rejection_list.iter().all(|rejection| {
            rejection.contains("routes.toml")
                && (rejection.contains("`order`")
                    || rejection.contains("`class`")
                    || rejection.contains("unknown field")
                    || rejection.contains("unknown variant"))
        });
    // An installed mod built before R6c still ships per-city `height.png` and
    // `[rasters] terrain.height`; the validator rejects those with `retired-city-height`. Plan a
    // migrated temp copy (retired height files and declarations removed) so the installed
    // declaration data is still validated and planned end-to-end.
    let retired_city_height = !rejection_list.is_empty()
        && rejection_list
            .iter()
            .all(|rejection| rejection.starts_with("retired-city-height "));
    let temp = tempfile::Builder::new()
        .prefix("installed-confluence-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let (plan_root, loaded) = if rejection_list.is_empty() {
        (mod_dir.clone(), original)
    } else if retired_city_height {
        eprintln!(
            "installed Confluence mod predates R6c (per-city height.png / terrain.height); planning a migrated temp copy with the retired height files and declarations removed"
        );
        let copy = temp.path().join("mod");
        copy_tree(&mod_dir, &copy);
        migrate_retired_city_height(&copy);
        let loaded = load_region_mod(&copy).expect("Confluence migrated temp copy loads");
        let rejections: Vec<String> = loaded
            .rejections()
            .map(|r| format!("{} at {}: {}", r.rule(), r.location(), r.message()))
            .collect();
        assert!(
            rejections.is_empty(),
            "Confluence migrated copy rejections: {rejections:?}"
        );
        (copy, loaded)
    } else if transport_extension {
        eprintln!(
            "installed Confluence routes.toml uses the transport extension not present on this base; planning a temp copy with canonical EP1 destination-hub portal routes"
        );
        let copy = temp.path().join("mod");
        copy_tree(&mod_dir, &copy);
        write_hub_routes(&copy.join("regions/confluence-s4/routes.toml"));
        let loaded = load_region_mod(&copy).expect("Confluence temp copy loads");
        let rejections: Vec<String> = loaded
            .rejections()
            .map(|r| format!("{} at {}: {}", r.rule(), r.location(), r.message()))
            .collect();
        assert!(
            rejections.is_empty(),
            "Confluence fallback copy rejections: {rejections:?}"
        );
        (copy, loaded)
    } else {
        panic!("Confluence mod rejections: {rejection_list:?}");
    };
    let region = loaded
        .valid_regions()
        .next()
        .expect("Confluence region validates")
        .clone();
    assert!(
        region.shared_plot.is_some(),
        "shared-plot declaration binds"
    );
    let binding = SynthesisBinding::defaults_for(&region);
    let states = confluence_city_states().expect("city states");
    let plan = plan_region(&plan_root, &region).expect("installed Confluence region plans");
    assert_confluence_plan_uses_ep1(&plan, &region, &binding, &states, using_real_game_data());
    if plan_root == mod_dir {
        // The installed transport declaration carries 81 region EcoPathSet paths (roads, rail and
        // water); the region state must keep all of them while each city keeps its EP1 path set.
        let region_state = plan
            .entries
            .iter()
            .find(|entry| matches!(entry.role, EntryRole::RegionState))
            .expect("region state");
        let raw = gunzip_state(&region_state.data).expect("region state gzip");
        let (_, _, tail) = decode_state_prefix(&raw).expect("region state prefix");
        let (_, table_len) = SparseUnitTable::parse_prefix(&raw[tail..]).expect("region units");
        let (paths, _) =
            decode_pathset_prefix(&raw[tail + table_len..]).expect("region transport path set");
        assert_eq!(
            paths.paths.len(),
            81,
            "installed transport declaration carries 81 region paths"
        );
    }
}

/// Perf baseline: first extraction cost and best-of-5 plan time on the synthetic Confluence mod.
#[test]
#[ignore = "perf baseline: run with --ignored --nocapture"]
fn bench_ep1_plan_cost() {
    ensure_game_data();
    let extract_start = std::time::Instant::now();
    let (templates, states) = simoder_mods::schema4::confluence_templates().expect("templates");
    let extract = extract_start.elapsed();
    let temp = tempfile::Builder::new()
        .prefix("confluence-bench-")
        .tempdir_in(env!("CARGO_TARGET_TMPDIR"))
        .expect("temp dir");
    let mod_root = write_confluence_test_mod(temp.path(), &default_layout());
    let loaded = load_region_mod(&mod_root).expect("mod loads");
    let region = loaded.valid_regions().next().expect("region").clone();
    let mut best = std::time::Duration::from_secs(999);
    let mut entries = 0;
    for _ in 0..5 {
        let start = std::time::Instant::now();
        let plan = plan_region(&mod_root, &region).expect("plan");
        let elapsed = start.elapsed();
        entries = plan.entries.len();
        if elapsed < best {
            best = elapsed;
        }
    }
    let city_paths = states.iter().map(|s| s.path_set.len()).sum::<usize>();
    let anchor_units = templates.confluence.table.units.len();
    println!(
        "BENCH extract={extract:?} plan_best={best:?} entries={entries} city_state_paths_bytes={city_paths} region_anchor_template_units={anchor_units}"
    );
}
