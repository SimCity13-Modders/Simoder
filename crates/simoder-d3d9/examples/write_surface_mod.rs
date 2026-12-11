//! Dev-only generator for a Schema 3 `simoder.raw-resources` mod that activates the compiled
//! `0x0469A3F7` surface lane on a *local* retail install.
//!
//! The shipped runtime never writes `.package` files and never bundles retail bytes: a Schema 3 mod
//! must deliver the **decompressed retail** payloads for the twelve compiled surface identities
//! (`TYPE 0x0469A3F7`; groups `0x40212004`, `0x40212005`, `0x40212015`; instances `0..=3`), and the
//! in-memory mount substitutes the patched bytes for the active custom city profile. Because those
//! bytes are retail content, the mod cannot be redistributed; this example builds it locally from
//! the user's own `SimCity_App.package`.
//!
//! Use it with the game closed:
//!
//! ```text
//! cargo run -p simoder-d3d9 --example write_surface_mod -- ^
//!   --package C:\Games\SimCity\SimCityData\SimCity_App.package ^
//!   --out C:\Games\SimCity\mods\simoder.retail-surface
//! ```
//!
//! `--dry-run` validates the package against the pinned digests and the transformation without
//! writing anything. The written mod is re-loaded through the real `simoder-mods` validator before
//! the tool reports success.
//!
//! This example is developer tooling: it contains no retail bytes, is not part of the release
//! distribution (the shipped artifact is the single `d3d9.dll`), and it is never compiled into it.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use dbpf::{Package, ResourceId};
use simoder_core::{Digest, Sha256, hex};
use simoder_d3d9::{
    CityDimensionProfile, SURFACE_RENDERSCRIPT_TYPE_ID, SURFACE_RESOURCE_ENTRIES,
    SurfaceResourceEntry, substitute_surface_resource, verify_surface_source_digest,
};

/// Environment variable naming the retail package when `--package` is omitted.
const PACKAGE_ENV: &str = "SIMODER_RETAIL_APP_PACKAGE";

/// Mod ID the generated manifest claims.
const DEFAULT_MOD_ID: &str = "simoder.retail-surface";

/// Directory under the mod root that holds the compressed-free payloads.
const ASSETS_SUBDIR: &str = "assets/surface";

/// Parsed command line.
struct Options {
    /// Absolute path of the retail `SimCity_App.package`.
    package: PathBuf,
    /// Exact mod directory to create (`<game_root>\mods\<mod-id>`).
    out: PathBuf,
    /// Profile the transformation is validated against; it does not change the written bytes.
    profile: CityDimensionProfile,
    /// Mod ID written into `[metadata]`.
    mod_id: String,
    /// Validate only; write nothing.
    dry_run: bool,
    /// Replace an existing `mod.toml` in `--out`.
    force: bool,
}

/// One extracted compiled payload and its verification results.
struct CarriedSurface {
    /// Static table row the payload belongs to.
    entry: &'static SurfaceResourceEntry,
    /// Decompressed retail payload exactly as the mod declares it.
    bytes: Vec<u8>,
    /// Lowercase SHA-256 of `bytes` (the pinned digest the lane verifies at mount).
    sha256: String,
    /// Digest of the transformed payload, printed as evidence that the local package transforms.
    patched_sha256: String,
    /// Number of bytes the transformation changes for `profile`.
    changed: usize,
}

fn main() -> Result<(), Box<dyn Error>> {
    let Some(options) = parse_args()? else {
        print_help();
        return Ok(());
    };

    let package = Package::open(&options.package).map_err(|error| {
        format!(
            "cannot open retail package '{}': {error}",
            options.package.display()
        )
    })?;
    println!(
        "retail package: {} ({} entries)",
        options.package.display(),
        package.entries().len()
    );

    let carried = extract_and_verify(&package, &options.profile)?;
    print_summary(&carried, &options.profile);

    if options.dry_run {
        println!("\n--dry-run: nothing written.");
        print_next_steps(&options.mod_id, &options.profile);
        return Ok(());
    }

    write_mod(&options, &carried)?;
    println!(
        "\nwrote mod '{}' to {} (validated through simoder-mods)",
        options.mod_id,
        options.out.display()
    );
    print_next_steps(&options.mod_id, &options.profile);
    Ok(())
}

/// Read the twelve compiled payloads, verify their digests, and run the transformation for `profile`.
fn extract_and_verify(
    package: &Package,
    profile: &CityDimensionProfile,
) -> Result<Vec<CarriedSurface>, String> {
    let mut carried = Vec::with_capacity(SURFACE_RESOURCE_ENTRIES.len());
    for entry in &SURFACE_RESOURCE_ENTRIES {
        let id = ResourceId {
            type_id: SURFACE_RENDERSCRIPT_TYPE_ID,
            group: entry.group,
            instance: entry.instance,
        };
        let record = package
            .entry(id)
            .ok_or_else(|| format!("retail package has no resource {id}"))?;
        let bytes = package
            .read(record)
            .map_err(|error| format!("retail resource {id} is unreadable: {error}"))?;
        verify_surface_source_digest(entry, &bytes)?;
        let patched = substitute_surface_resource(entry, &bytes, profile)?;
        carried.push(CarriedSurface {
            entry,
            sha256: hex::encode(Sha256::digest(&bytes)),
            patched_sha256: hex::encode(Sha256::digest(&patched)),
            changed: changed_bytes(&bytes, &patched),
            bytes,
        });
    }
    Ok(carried)
}

/// Number of differing bytes between two equal-length payloads.
fn changed_bytes(left: &[u8], right: &[u8]) -> usize {
    if left.len() != right.len() {
        return usize::MAX;
    }
    left.iter().zip(right).filter(|(a, b)| a != b).count()
}

/// Print the per-identity evidence and the profile the transformation was validated against.
fn print_summary(carried: &[CarriedSurface], profile: &CityDimensionProfile) {
    println!(
        "\nvalidated {} compiled surface payloads for a {} m city \
         (control={} px, eco={} px, physics={} px)",
        carried.len(),
        profile.side_meters(),
        profile.control_rt_side(),
        profile.eco_side(),
        profile.physics_face()
    );
    for carried in carried {
        println!(
            "  {:08X}:{:08X}:{:016X} kind={:?} {} B sha256={} patched={} changed={}",
            SURFACE_RENDERSCRIPT_TYPE_ID,
            carried.entry.group,
            carried.entry.instance,
            carried.entry.kind,
            carried.bytes.len(),
            carried.sha256,
            carried.patched_sha256,
            carried.changed
        );
    }
}

/// Write `assets/surface/*.bin` and then the `mod.toml` manifest, and validate the result.
fn write_mod(options: &Options, carried: &[CarriedSurface]) -> Result<(), String> {
    let manifest_path = options.out.join("mod.toml");
    if manifest_path.exists() && !options.force {
        return Err(format!(
            "'{}' already exists; pass --force to replace it",
            manifest_path.display()
        ));
    }
    fs::create_dir_all(options.out.join(ASSETS_SUBDIR))
        .map_err(|error| format!("cannot create '{}': {error}", options.out.display()))?;

    // Payloads first, manifest last: an interrupted write leaves no manifest that claims them.
    let mut manifest = String::new();
    for carried in carried {
        let file_name = format!(
            "{:08X}-{:08X}-{:016X}.bin",
            SURFACE_RENDERSCRIPT_TYPE_ID, carried.entry.group, carried.entry.instance
        );
        let relative_path = format!("{ASSETS_SUBDIR}/{file_name}");
        fs::write(options.out.join(&relative_path), &carried.bytes)
            .map_err(|error| format!("cannot write '{relative_path}': {error}"))?;
        manifest.push_str(&format!(
            "\n[[resources]]\nid = \"{:08X}:{:08X}:{:016X}\"\noperation = \"replace\"\n\
             sha256 = \"{}\"\nsize = {}\npayload = \"{relative_path}\"\n",
            SURFACE_RENDERSCRIPT_TYPE_ID,
            carried.entry.group,
            carried.entry.instance,
            carried.sha256,
            carried.bytes.len()
        ));
    }

    let header = format!(
        "# Generated locally by `cargo run -p simoder-d3d9 --example write_surface_mod`.\n\
         # Carries decompressed RETAIL compiled surface payloads; the loader substitutes the\n\
         # patched programs at mount for the active custom city profile. Do not redistribute.\n\
         schemaVersion = 3\ncontract = \"simoder.raw-resources\"\n\
         requiredCapabilities = [\"resource.replace\"]\n\n\
         [metadata]\nid = \"{}\"\nname = \"Simoder retail compiled surface carrier\"\n\
         version = \"1.0.0\"\nauthor = \"Simoder local generated mod\"\n\
         description = \"Local-only carrier for the 0x0469A3F7 compiled surface lane; substitutes \
         patched control-map/terrain programs at mount for the active custom city profile.\"\n",
        options.mod_id
    );
    fs::write(&manifest_path, header + &manifest)
        .map_err(|error| format!("cannot write '{}': {error}", manifest_path.display()))?;

    let definition = simoder_mods::load_mod_definition(&options.out)
        .map_err(|error| format!("generated mod does not validate: {error}"))?;
    let resources = definition
        .raw_resources()
        .ok_or("generated mod is not a Schema 3 raw-resources mod")?;
    if resources.resources.len() != SURFACE_RESOURCE_ENTRIES.len() {
        return Err(format!(
            "generated mod declares {} resources, expected {}",
            resources.resources.len(),
            SURFACE_RESOURCE_ENTRIES.len()
        ));
    }
    Ok(())
}

/// Print how to make the generated mod activate the lane.
fn print_next_steps(mod_id: &str, profile: &CityDimensionProfile) {
    println!(
        "\nnext steps (game closed while generating):\n\
         1. enable mod '{mod_id}' in the Simoder mod UI (discovery: <game_root>\\mods\\<mod-id>);\n\
         2. run a build with the `surface-lane-probe` feature so the lane logs its verdicts;\n\
         3. load a city whose region profile is this {} m environment;\n\
         4. the mount log line must read: surface-lane: profile=custom side={} m control={} px \
         eco={} px; declared=... compiled=12 substituted=12 copied=0 rejected=0; ...\n\
         A `compiled=0` or `compiled=12 ... rejected=...` line means the lane is not substituting.",
        profile.side_meters(),
        profile.side_meters(),
        profile.control_rt_side(),
        profile.eco_side()
    );
}

/// Parse the command line; `Ok(None)` means `--help` was requested.
fn parse_args() -> Result<Option<Options>, String> {
    let mut package = std::env::var_os(PACKAGE_ENV).map(PathBuf::from);
    let mut out = None;
    let mut profile = CityDimensionProfile::new(8192, 512, 1024, 512, 2048)
        .map_err(|error| format!("default 8192 m profile is invalid: {error}"))?;
    let mut mod_id = DEFAULT_MOD_ID.to_string();
    let mut dry_run = false;
    let mut force = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => return Ok(None),
            "--package" => {
                package = Some(PathBuf::from(
                    args.next().ok_or("--package requires a path")?,
                ));
            }
            "--out" => {
                out = Some(PathBuf::from(args.next().ok_or("--out requires a path")?));
            }
            "--dimensions" => {
                let raw = args.next().ok_or("--dimensions requires a value")?;
                profile = parse_dimensions(&raw)?;
            }
            "--id" => {
                mod_id = args.next().ok_or("--id requires a value")?;
            }
            "--dry-run" => dry_run = true,
            "--force" => force = true,
            other => return Err(format!("unknown argument '{other}'")),
        }
    }

    let package = package.ok_or_else(|| {
        format!("--package is required (or set {PACKAGE_ENV} to the retail SimCity_App.package)")
    })?;
    let out = match out {
        Some(out) => out,
        None if dry_run => PathBuf::new(),
        None => {
            return Err(
                "--out is required (e.g. C:\\Games\\SimCity\\mods\\simoder.retail-surface)".into(),
            );
        }
    };
    Ok(Some(Options {
        package,
        out,
        profile,
        mod_id,
        dry_run,
        force,
    }))
}

/// Parse `side,eco,f0,physics,control` into a validated profile.
fn parse_dimensions(raw: &str) -> Result<CityDimensionProfile, String> {
    let values: Vec<u32> = raw
        .split(',')
        .map(|part| {
            part.trim()
                .parse::<u32>()
                .map_err(|error| format!("invalid dimension in '{raw}': {error}"))
        })
        .collect::<Result<_, _>>()?;
    let [side, eco, f0, physics, control] = values.as_slice() else {
        return Err(format!(
            "--dimensions must be side,eco,f0,physics,control; got '{}'",
            raw
        ));
    };
    CityDimensionProfile::new(*side, *eco, *f0, *physics, *control)
        .map_err(|error| format!("invalid dimensions '{raw}': {error}"))
}

/// Print the usage contract.
fn print_help() {
    println!(
        "write_surface_mod - generate a local Schema 3 mod that activates the 0x0469A3F7 surface lane\n\
         \n\
         usage:\n\
         \x20 write_surface_mod --package <SimCity_App.package> --out <mods\\mod-id> [options]\n\
         \n\
         options:\n\
         \x20 --package <path>     retail SimCity_App.package (or ${PACKAGE_ENV})\n\
         \x20 --out <path>         mod directory to create, e.g. <game_root>\\mods\\<mod-id>\n\
         \x20 --dimensions <list>  side,eco,f0,physics,control used to validate the transform\n\
         \x20                      (default 8192,512,1024,512,2048)\n\
         \x20 --id <mod-id>        metadata.id written to mod.toml (default {DEFAULT_MOD_ID})\n\
         \x20 --dry-run            verify the package and transforms; write nothing\n\
         \x20 --force              replace an existing mod.toml in --out\n\
         \x20 --help               this text\n\
         \n\
         The mod carries the decompressed RETAIL payloads; the runtime substitutes the patched\n\
         programs at mount for the active custom profile, so keep the directory local."
    );
}
