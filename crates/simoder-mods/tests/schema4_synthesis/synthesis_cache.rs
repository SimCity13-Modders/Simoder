//! Thematic Schema 4 synthesis tests: synthesis cache.

use super::*;

#[test]
fn the_cache_key_is_stable_and_changes_on_edit_or_revision() {
    let _ = common::game_data::ensure_game_data();
    let dir = synthesis_fixture(true);
    let source_a = source_tree_digest(dir.path()).expect("source digest");
    assert_eq!(source_a.len(), 64);
    assert_eq!(
        source_a,
        source_tree_digest(dir.path()).unwrap(),
        "digest is stable"
    );
    let key_a = CacheKey::for_source(source_a.clone());
    let key_digest_a = key_a.digest_hex();
    assert_eq!(key_digest_a, key_a.digest_hex());

    // Policy, dictionary and synthesizer revisions all participate in the key.
    let mut policy = key_a.clone();
    policy.raster_policy_version += 1;
    assert_ne!(policy.digest_hex(), key_digest_a);
    let mut dictionary = key_a.clone();
    dictionary.dictionary_version += 1;
    assert_ne!(dictionary.digest_hex(), key_digest_a);
    let mut synth = key_a.clone();
    synth.synthesizer_revision = "schema4-synthesis-next";
    assert_ne!(synth.digest_hex(), key_digest_a);

    // Editing one source file changes the source digest and the cache key.
    write(dir.path(), "locale/en.toml", b"title = \"Mod edited\"\n");
    let source_b = source_tree_digest(dir.path()).expect("edited source digest");
    assert_ne!(source_a, source_b);
    assert_ne!(
        CacheKey::for_source(source_b.clone()).digest_hex(),
        key_digest_a
    );
    assert_eq!(
        source_b,
        source_tree_digest(dir.path()).unwrap(),
        "edited digest is deterministic"
    );

    // Synthesis carries the same key and derived path shape.
    let region = load_region(dir.path());
    let synthesized =
        synthesize_region(dir.path(), "simoder.superflat-region", &region).expect("synthesis");
    assert_eq!(synthesized.source_digest, source_b);
    assert_eq!(
        synthesized.cache_key,
        CacheKey::for_source_with_allocation(
            source_b.clone(),
            SynthesisBinding::defaults_for(&region).cache_string()
        )
    );
    let mods = dir.path().parent().unwrap().join("mods");
    let cache_dir =
        derived_cache_directory(&mods, "simoder.superflat-region", &synthesized.cache_key)
            .expect("cache path");
    assert_eq!(
        cache_dir,
        mods.join("cache")
            .join("regions")
            .join("simoder.superflat-region")
            .join(synthesized.cache_key.digest_hex()),
        "the directory leaf is the full cache-key digest"
    );
    assert!(
        !cache_dir.exists(),
        "synthesis computes the path but writes nothing"
    );

    // A synthesis-contract change changes the directory leaf for the same unchanged source tree.
    let mut bumped = synthesized.cache_key.clone();
    bumped.synthesizer_revision = "schema4-synthesis-next";
    let bumped_dir = derived_cache_directory(&mods, "simoder.superflat-region", &bumped)
        .expect("bumped cache path");
    assert_ne!(
        bumped_dir, cache_dir,
        "a synthesis change yields a new cache directory"
    );

    assert!(matches!(
        derived_cache_directory(&mods, "../evil", &synthesized.cache_key),
        Err(SynthesisError::InvalidModId(_))
    ));
    let mut bad_digest = synthesized.cache_key.clone();
    bad_digest.source_digest = "not-a-digest".to_string();
    assert!(matches!(
        derived_cache_directory(&mods, "mod.ok", &bad_digest),
        Err(SynthesisError::SourceDigest(_))
    ));
}

#[test]
fn supplied_and_derived_artifacts_are_compared_by_digest() {
    let _ = common::game_data::ensure_game_data();
    // Pure comparison.
    let supplied = b"author-supplied-control";
    let derived = b"derived-control";
    assert_eq!(
        compare_derived_artifacts(None, None),
        DerivedComparison::Neither
    );
    assert_eq!(
        compare_derived_artifacts(Some(supplied), None),
        DerivedComparison::SuppliedOnly {
            supplied_digest: sha256_hex(supplied)
        }
    );
    assert_eq!(
        compare_derived_artifacts(None, Some(derived)),
        DerivedComparison::DerivedOnly {
            derived_digest: sha256_hex(derived)
        }
    );
    assert_eq!(
        compare_derived_artifacts(Some(supplied), Some(supplied)),
        DerivedComparison::Match {
            digest: sha256_hex(supplied)
        }
    );
    assert_eq!(
        compare_derived_artifacts(Some(supplied), Some(derived)),
        DerivedComparison::Mismatch {
            supplied_digest: sha256_hex(supplied),
            derived_digest: sha256_hex(derived),
        }
    );

    // A supplied control.png versus a derived digest recorded in a cached receipt: a mismatch
    // is reported instead of silently preferring either side.
    let dir = synthesis_fixture(true);
    let region = load_region(dir.path());
    let synthesized =
        synthesize_region(dir.path(), "simoder.superflat-region", &region).expect("synthesis");
    let supplied_control_digest = sha256_hex(
        &fs::read(
            dir.path()
                .join("regions/superflat/cities/superflat-city/control.png"),
        )
        .expect("control.png"),
    );
    let mut cached = synthesized.manifest.clone();
    assert_eq!(
        compare_supplied_with_derived(&synthesized.plan, &cached),
        Vec::new(),
        "no derived digest recorded yet means nothing to compare"
    );
    assert!(cached.record_derived_digest(
        "terrain.control",
        Some("superflat-city"),
        &sha256_hex(derived)
    ));
    assert!(!cached.record_derived_digest("terrain.unknown", None, &sha256_hex(derived)));
    let disagreements = compare_supplied_with_derived(&synthesized.plan, &cached);
    assert_eq!(disagreements.len(), 1);
    assert_eq!(disagreements[0].role, "terrain.control");
    assert_eq!(disagreements[0].city.as_deref(), Some("superflat-city"));
    assert_eq!(disagreements[0].supplied_digest, supplied_control_digest);
    assert_eq!(disagreements[0].derived_digest, sha256_hex(derived));

    // When the recorded derived digest matches the authored bytes, there is no disagreement.
    assert!(cached.record_derived_digest(
        "terrain.control",
        Some("superflat-city"),
        &supplied_control_digest
    ));
    assert!(compare_supplied_with_derived(&synthesized.plan, &cached).is_empty());
}
