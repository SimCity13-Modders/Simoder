//! Authoritative static tables of verified Simoder symbols.
//!
//! Every entry is sourced from evidence already pinned in this repository. No SimCityPak SQLite
//! data is imported or bundled, no hex identity is guessed, and an identity without a verified
//! property type or semantics is deliberately absent instead of being approximated.

use simoder_core::Tgi;

use crate::sc_properties::PropType;

use super::types::{
    DepositSymbol, FileTypeSymbol, PropertySymbol, ResourceSymbol, Schema4NativeIdentity,
    Schema4RoleEntry, Schema4RoleKind, SymbolProvenance,
};

/// Verified native deposit state-map instance IDs shared by [`DEPOSIT_SYMBOLS`] and
/// [`SCHEMA4_ROLES`].
pub const DEPOSIT_COAL_INSTANCE: u32 = 0xD779_C976;
/// Ore deposit-state instance ID (`kMapIDOreDeposit`).
pub const DEPOSIT_ORE_INSTANCE: u32 = 0xD74A_F22B;
/// Oil deposit-state instance ID.
pub const DEPOSIT_OIL_INSTANCE: u32 = 0x76D1_0FF2;
/// Water deposit-state instance ID.
pub const DEPOSIT_WATER_INSTANCE: u32 = 0x0F92_DC56;

/// Retail PROP type ID (`Property File`, `0x00B1B104`).
pub const PROP_TYPE_ID: u32 = 0x00B1_B104;
/// CapeTrinity base-game region group (`0xC2A9C48F`), the neutral region-prop source read by
/// Runtime extraction from `SimCity_RegionTerrain0.package`.
pub const CAPE_TRINITY_REGION_GROUP: u32 = 0xC2A9_C48F;
/// Fourteen CapeTrinity region-property instances sorted by instance, the extraction order of
/// `SimCity_RegionTerrain0.package` and the Schema 4 `REGION_PROP_GAME_DATA_INSTANCES` table.
pub const CAPE_TRINITY_PROP_INSTANCES: [u32; 14] = [
    0x0284_3A04, // prop.resource.cape_trinity.ore_brushes
    0x06F0_82FB, // prop.resource.cape_trinity.forest_brushes
    0x0A20_698B, // prop.resource.cape_trinity.terrain_editor
    0x196F_C73D, // prop.resource.cape_trinity.soil_brushes
    0x277B_D429, // prop.resource.cape_trinity.desirability_brushes
    0x2FFD_7EED, // prop.resource.cape_trinity.tessendorf_water
    0x3BAB_B8DB, // prop.resource.cape_trinity.heightmap_brushes
    0x51E7_A18D, // prop.resource.cape_trinity.region_descriptor
    0x5950_4252, // prop.resource.cape_trinity.forest_map_min_max
    0x6682_666B, // prop.resource.cape_trinity.desirability_two_brushes
    0x9B2B_B418, // prop.resource.cape_trinity.oil_brushes
    0xAD03_BA05, // prop.resource.cape_trinity.coal_brushes
    0xAE71_A653, // prop.resource.cape_trinity.water_table_brushes
    0xFD3D_2ED9, // prop.resource.cape_trinity.grass
];
/// Retail PNG artwork type ID (`2F7D0004`).
pub const PNG_TYPE_ID: u32 = 0x2F7D_0004;
/// Retail JSON/metadata and locale table type ID (`0A98EAF0`).
pub const JSON_TYPE_ID: u32 = 0x0A98_EAF0;
/// Retail RenderWare 4 mesh/texture container type ID (`2F4E681B`).
pub const RW4_TYPE_ID: u32 = 0x2F4E_681B;
/// Retail EGB city/region state type ID (`08068AED`).
pub const EGB_STATE_TYPE_ID: u32 = 0x0806_8AED;
/// Retail routes / EcoPathSet entry type ID (`08068AEE`).
pub const ROUTES_TYPE_ID: u32 = 0x0806_8AEE;
/// Retail city/region height-field F0 type ID (`03E421F0`).
pub const RASTER16_TYPE_ID: u32 = 0x03E4_21F0;
/// Retail ED ground-field tile type ID (`03E421ED`).
pub const RASTER32_TYPE_ID: u32 = 0x03E4_21ED;
/// Retail JavaScript/UI-registry type ID (`67771F5C`).
pub const JAVASCRIPT_TYPE_ID: u32 = 0x6777_1F5C;
/// Retail environment PROP instance (`494F8678`), shared by the region and city environment
/// props and the `prop.resource.region_environment` source resource.
pub const ENVIRONMENT_PROP_INSTANCE: u32 = 0x494F_8678;
/// Retail region descriptor PROP instance (`51E7A18D`).
pub const REGION_DESCRIPTOR_PROP_INSTANCE: u32 = 0x51E7_A18D;
/// Retail region water-bounds PROP instance (`6E741C4C`).
pub const WATER_BOUNDS_PROP_INSTANCE: u32 = 0x6E74_1C4C;
/// `prop.region.visible_size` descriptor property hash (`5E3D16DF`).
pub const REGION_VISIBLE_SIZE_PROPERTY_ID: u32 = 0x5E3D_16DF;
/// `prop.region.numeric_id` descriptor property hash (`4EE97F5B`).
pub const REGION_NUMERIC_ID_PROPERTY_ID: u32 = 0x4EE9_7F5B;
/// `prop.region.water_bounds` property hash (`C7394CF1`).
pub const REGION_WATER_BOUNDS_PROPERTY_ID: u32 = 0xC739_4CF1;
/// `prop.city_environment.value` property hash (`1B53D525`).
pub const CITY_ENVIRONMENT_INDEX_PROPERTY_ID: u32 = 0x1B53_D525;
/// `prop.region_environment.name` String8 property hash (`00B2CCCA`).
pub const REGION_ENVIRONMENT_NAME_PROPERTY_ID: u32 = 0x00B2_CCCA;
/// `prop.region_environment.region_flag` Boolean property hash (`0E276F5D`).
pub const REGION_ENVIRONMENT_REGION_FLAG_PROPERTY_ID: u32 = 0x0E27_6F5D;
/// `prop.environment.descriptor_key` Key property hash (`C1949C4D`).
pub const ENVIRONMENT_DESCRIPTOR_KEY_PROPERTY_ID: u32 = 0xC194_9C4D;
/// `prop.region_brush.effect_keys` property hash (`02A907B5`).
pub const REGION_BRUSH_EFFECT_KEYS_PROPERTY_ID: u32 = 0x02A9_07B5;
/// `prop.region_brush.effect_transforms` property hash (`02A907B6`).
pub const REGION_BRUSH_EFFECT_TRANSFORMS_PROPERTY_ID: u32 = 0x02A9_07B6;
/// `prop.region_brush.effect_time` property hash (`03A23F97`).
pub const REGION_BRUSH_EFFECT_TIME_PROPERTY_ID: u32 = 0x03A2_3F97;
/// `prop.region_brush.effect_intensity` property hash (`03DD8E5A`).
pub const REGION_BRUSH_EFFECT_INTENSITY_PROPERTY_ID: u32 = 0x03DD_8E5A;
/// The four instance-scoped region-brush array hashes cleared by neutral region-prop extraction.
pub const REGION_BRUSH_CLEARED_ARRAY_PROPERTY_IDS: [u32; 4] = [
    REGION_BRUSH_EFFECT_KEYS_PROPERTY_ID,
    REGION_BRUSH_EFFECT_TRANSFORMS_PROPERTY_ID,
    REGION_BRUSH_EFFECT_TIME_PROPERTY_ID,
    REGION_BRUSH_EFFECT_INTENSITY_PROPERTY_ID,
];

/// Preserved Schema 4 resource roles, identical to resource dictionary v1.
pub const SCHEMA4_ROLES: [Schema4RoleEntry; 11] = [
    schema4_role(
        "terrain.height",
        Schema4RoleKind::TerrainRaster,
        Schema4NativeIdentity::SynthesisOwned,
        "authored city height field",
    ),
    schema4_role(
        "terrain.water",
        Schema4RoleKind::TerrainRaster,
        Schema4NativeIdentity::SynthesisOwned,
        "terrain water raster slot",
    ),
    schema4_role(
        "terrain.pollution",
        Schema4RoleKind::TerrainRaster,
        Schema4NativeIdentity::SynthesisOwned,
        "terrain pollution raster slot",
    ),
    schema4_role(
        "city.deposits.coal",
        Schema4RoleKind::DepositMap,
        Schema4NativeIdentity::DepositMap {
            instance: DEPOSIT_COAL_INSTANCE,
        },
        "coal deposit map state layer",
    ),
    schema4_role(
        "city.deposits.ore",
        Schema4RoleKind::DepositMap,
        Schema4NativeIdentity::DepositMap {
            instance: DEPOSIT_ORE_INSTANCE,
        },
        "ore deposit map state layer",
    ),
    schema4_role(
        "city.deposits.oil",
        Schema4RoleKind::DepositMap,
        Schema4NativeIdentity::DepositMap {
            instance: DEPOSIT_OIL_INSTANCE,
        },
        "oil deposit map state layer",
    ),
    schema4_role(
        "city.deposits.water",
        Schema4RoleKind::DepositMap,
        Schema4NativeIdentity::DepositMap {
            instance: DEPOSIT_WATER_INSTANCE,
        },
        "water deposit map state layer",
    ),
    schema4_role(
        "ui.thumb",
        Schema4RoleKind::UiImage,
        Schema4NativeIdentity::SynthesisOwned,
        "region thumbnail artwork slot",
    ),
    schema4_role(
        "ui.isometricMap",
        Schema4RoleKind::UiImage,
        Schema4NativeIdentity::SynthesisOwned,
        "region isometric map artwork slot",
    ),
    schema4_role(
        "ui.loadingBackdrop",
        Schema4RoleKind::UiImage,
        Schema4NativeIdentity::SynthesisOwned,
        "loading backdrop artwork slot",
    ),
    schema4_role(
        "ui.browseSellSheet",
        Schema4RoleKind::UiImage,
        Schema4NativeIdentity::SynthesisOwned,
        "browse/sell sheet artwork slot",
    ),
];

/// Canonical deposit symbols (`deposit.*`) pinned by the retail schema-4 state evidence.
pub const DEPOSIT_SYMBOLS: [DepositSymbol; 4] = [
    deposit(
        "deposit.coal",
        DEPOSIT_COAL_INSTANCE,
        "coal deposit state-map layer (`kMapIDCoalDeposit`)",
    ),
    deposit(
        "deposit.ore",
        DEPOSIT_ORE_INSTANCE,
        "ore deposit state-map layer (`kMapIDOreDeposit`)",
    ),
    deposit(
        "deposit.oil",
        DEPOSIT_OIL_INSTANCE,
        "oil deposit state-map layer",
    ),
    deposit(
        "deposit.water",
        DEPOSIT_WATER_INSTANCE,
        "water deposit state-map layer",
    ),
];

/// Canonical DBPF file type symbols (`type.*`) verified in the repository.
pub const FILE_TYPE_SYMBOLS: [FileTypeSymbol; 13] = [
    file_type("type.prop", PROP_TYPE_ID, "Property File (`0x00B1B104`)"),
    file_type("type.png", PNG_TYPE_ID, "PNG File (`0x2F7D0004`)"),
    file_type(
        "type.json",
        JSON_TYPE_ID,
        "JSON File (`0x0A98EAF0`); metadata and locale tables",
    ),
    file_type("type.rw4", RW4_TYPE_ID, "RW4 container (`0x2F4E681B`)"),
    file_type("type.raster", 0x2F4E_681C, "Raster (`0x2F4E681C`)"),
    file_type(
        "type.raster8",
        0x03E4_21EC,
        "8-bit greyscale map (`0x03E421EC`)",
    ),
    file_type(
        "type.raster16",
        RASTER16_TYPE_ID,
        "16-bit greyscale map (`0x03E421F0`); F0 terrain tiles",
    ),
    file_type(
        "type.raster32",
        RASTER32_TYPE_ID,
        "32-bit greyscale map (`0x03E421ED`); ED terrain material tiles",
    ),
    file_type(
        "type.javascript",
        JAVASCRIPT_TYPE_ID,
        "Javascript File (`0x67771F5C`); UI registries",
    ),
    file_type("type.er2", 0x0806_8AEB, "ER2 rule library (`0x08068AEB`)"),
    file_type(
        "type.egb_state",
        EGB_STATE_TYPE_ID,
        "EGB city/region state (`0x08068AED`)",
    ),
    file_type(
        "type.routes",
        ROUTES_TYPE_ID,
        "region route-map table (`0x08068AEE`)",
    ),
    file_type(
        "type.cpp",
        0x0469_A3F7,
        "C++ File / RenderScript (`0x0469A3F7`)",
    ),
];

/// Canonical PROP resource TGIs pinned by verified tests, Schema 4 synthesis, and runtime
/// extraction.
///
/// The `prop.resource.cape_trinity.*` entries are the fourteen neutral region-property resources
/// Extracts from `SimCity_RegionTerrain0.package` (`00B1B104:0xC2A9C48F:<instance>`); the
/// group is the retail CapeTrinity region group and the descriptions record each verified payload
/// role. The two other CapeTrinity region properties (`494F8678` environment, `6E741C4C` water
/// bounds) are generated, not extracted, and are carried by the existing derived-group symbols
/// above.
pub const RESOURCE_SYMBOLS: [ResourceSymbol; 19] = [
    resource(
        "building.water_tower",
        Tgi {
            type_id: PROP_TYPE_ID,
            group: 0x40E0_C000,
            instance: 0xBBF2_40B9,
        },
        "WaterTower building definition PROP resource",
        SymbolProvenance::PropHostTests,
    ),
    resource(
        "building.sanitizer",
        Tgi {
            type_id: PROP_TYPE_ID,
            group: 0x61EF_C000,
            instance: 0x7194_36BD,
        },
        "Sanitizer building definition PROP resource",
        SymbolProvenance::PropHostTests,
    ),
    resource(
        "prop.resource.region_descriptor",
        Tgi {
            type_id: PROP_TYPE_ID,
            group: 0x6BEC_5DFF,
            instance: REGION_DESCRIPTOR_PROP_INSTANCE,
        },
        "retail region descriptor PROP resource",
        SymbolProvenance::Schema4Synthesis,
    ),
    resource(
        "prop.resource.region_environment",
        Tgi {
            type_id: PROP_TYPE_ID,
            group: 0x6BEC_5DFF,
            instance: ENVIRONMENT_PROP_INSTANCE,
        },
        "retail region environment PROP resource",
        SymbolProvenance::Schema4Synthesis,
    ),
    resource(
        "prop.resource.region_water_bounds",
        Tgi {
            type_id: PROP_TYPE_ID,
            group: 0x6BEC_5DFF,
            instance: WATER_BOUNDS_PROP_INSTANCE,
        },
        "retail region water-bounds PROP resource",
        SymbolProvenance::Schema4Synthesis,
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.ore_brushes",
        CAPE_TRINITY_PROP_INSTANCES[0],
        "CapeTrinity ore EcoMap brush list (`00B2CCCA = oreEcoMapBrushes`, target `oreheightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.forest_brushes",
        CAPE_TRINITY_PROP_INSTANCES[1],
        "CapeTrinity forest EcoMap brush list (`forestEcoMapBrushes`, target `forestheightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.terrain_editor",
        CAPE_TRINITY_PROP_INSTANCES[2],
        "CapeTrinity Terrain Editor layer property (`00B2CCCA = terrainEditor`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.soil_brushes",
        CAPE_TRINITY_PROP_INSTANCES[3],
        "CapeTrinity soil EcoMap brush list (`soilEcoMapBrushes`, target `soilheightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.desirability_brushes",
        CAPE_TRINITY_PROP_INSTANCES[4],
        "CapeTrinity desirability EcoMap brush list (`desirabilityEcoMapBrushes`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.tessendorf_water",
        CAPE_TRINITY_PROP_INSTANCES[5],
        "CapeTrinity Tessendorf water parameter property (`00B2CCCA = tessendorfWater`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.heightmap_brushes",
        CAPE_TRINITY_PROP_INSTANCES[6],
        "CapeTrinity base heightmap brush list (`00B2CCCA = brushes`, target `heightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.region_descriptor",
        CAPE_TRINITY_PROP_INSTANCES[7],
        "CapeTrinity region descriptor PROP (`00B2CCCA = region`; numeric id, size, subresource keys)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.forest_map_min_max",
        CAPE_TRINITY_PROP_INSTANCES[8],
        "CapeTrinity forest map min/max Vector2 table (`EFE654C7`, 341 entries)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.desirability_two_brushes",
        CAPE_TRINITY_PROP_INSTANCES[9],
        "CapeTrinity secondary desirability EcoMap brush list (`desirabilityTwoEcoMapBrushes`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.oil_brushes",
        CAPE_TRINITY_PROP_INSTANCES[10],
        "CapeTrinity oil EcoMap brush list (`oilEcoMapBrushes`, target `oilheightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.coal_brushes",
        CAPE_TRINITY_PROP_INSTANCES[11],
        "CapeTrinity coal EcoMap brush list (`coalEcoMapBrushes`, target `coalheightmap`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.water_table_brushes",
        CAPE_TRINITY_PROP_INSTANCES[12],
        "CapeTrinity water-table EcoMap brush list (`waterTableEcoMapBrushes`)",
    ),
    cape_trinity_prop(
        "prop.resource.cape_trinity.grass",
        CAPE_TRINITY_PROP_INSTANCES[13],
        "CapeTrinity grass palette/settings property (`00B2CCCA = grass`)",
    ),
];

/// Canonical `0x00B1B104` PROP property hashes pinned with verified semantics and types.
pub const PROPERTY_SYMBOLS: [PropertySymbol; 32] = [
    property(
        "prop.upkeep_cost",
        0x09AE_19D7,
        PropType::Float,
        "unit maintenance / operating cost (`kPropSCUnitMaintenanceCost`)",
        SymbolProvenance::PropHostTests,
    ),
    property(
        "prop.water.min_output",
        0x0CD9_C693,
        PropType::Float,
        "water producer minimum amount (`kPropWaterProducer_Amount_Minimum`)",
        SymbolProvenance::PropHostTests,
    ),
    property(
        "prop.water.production",
        0x0CD9_C695,
        PropType::Float,
        "water producer amount per step / production (`kPropWaterProducer_Amount_PerStep`)",
        SymbolProvenance::PropHostTests,
    ),
    property(
        "prop.region.numeric_id",
        REGION_NUMERIC_ID_PROPERTY_ID,
        PropType::String8,
        "region descriptor decimal region numeric ID",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.region.visible_size",
        REGION_VISIBLE_SIZE_PROPERTY_ID,
        PropType::Int32,
        "region descriptor visible size in meters",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.region.water_bounds",
        REGION_WATER_BOUNDS_PROPERTY_ID,
        PropType::Vector2,
        "region F0 water-bounds table (341 Vector2 entries)",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.region_environment.name",
        REGION_ENVIRONMENT_NAME_PROPERTY_ID,
        PropType::String8,
        "String8 name field (`environment`, `region`, `grass`, `*EcoMapBrushes` list names)",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.region_environment.region_flag",
        REGION_ENVIRONMENT_REGION_FLAG_PROPERTY_ID,
        PropType::Bool,
        "region environment Boolean flag (false on the retail region record)",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.environment.descriptor_key",
        ENVIRONMENT_DESCRIPTOR_KEY_PROPERTY_ID,
        PropType::Key,
        "region/city environment key referencing the region descriptor",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_environment.value",
        CITY_ENVIRONMENT_INDEX_PROPERTY_ID,
        PropType::Int32,
        "city environment record 0-based city index used as the terrain map index (retail Confluence 0..4)",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_list.uids",
        0x0543_BC96,
        PropType::String8,
        "city-list city UID strings",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_list.environments",
        0x16B7_B1EF,
        PropType::UInt32,
        "city-list per-city environment groups",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_list.constant_key",
        0x9F2F_9B65,
        PropType::Key,
        "city-list pinned donor constant key",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_list.zero_float",
        0xC0B1_3E7E,
        PropType::Float,
        "city-list zero Float placeholder",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.city_list.positions",
        0xF01D_E4B1,
        PropType::Vector2,
        "city-list region-map position Vector2 entries",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.binding.routes",
        0x19F5_C77C,
        PropType::Key,
        "template-binding routes TGI key",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.binding.state_keys",
        0x4606_6280,
        PropType::Key,
        "template-binding region/city state TGI key array",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.binding.city_uids",
        0x4606_6281,
        PropType::Int32,
        "template-binding city UID Int32 array",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.binding.template_metadata",
        0xF240_A8CA,
        PropType::Key,
        "template-binding template metadata TGI key",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.binding.sentinel_key",
        0xF9F3_E7BE,
        PropType::Key,
        "template-binding catalog-group sentinel key",
        SymbolProvenance::Schema4Synthesis,
    ),
    property(
        "prop.region_brush.effect_keys",
        REGION_BRUSH_EFFECT_KEYS_PROPERTY_ID,
        PropType::Key,
        "terrain brush effect key array (`RunScriptBrushes` effect IDs, cleared by T3 neutral extraction)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.effect_transforms",
        REGION_BRUSH_EFFECT_TRANSFORMS_PROPERTY_ID,
        PropType::Transform,
        "terrain brush effect transform array (world placement, cleared by T3 neutral extraction)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.effect_time",
        REGION_BRUSH_EFFECT_TIME_PROPERTY_ID,
        PropType::Float,
        "terrain brush effect time array (cleared by T3 neutral extraction)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.effect_seed",
        0x03DD_8E59,
        PropType::UInt32,
        "terrain brush effect seed array (empty on the neutral CapeTrinity brush lists)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.effect_intensity",
        REGION_BRUSH_EFFECT_INTENSITY_PROPERTY_ID,
        PropType::Float,
        "terrain brush effect intensity array (cleared by T3 neutral extraction)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.target_heightmap",
        0x0DBA_3A9C,
        PropType::String8,
        "target height-map basename (`heightmap`, `soilheightmap`, `watertableheightmap`, ...)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.resolution",
        0x0DC0_97E3,
        PropType::UInt32,
        "target height-map resolution (256 for the base heightmap, 128 for EcoMap layers)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region_brush.map_type",
        0x0DE4_3899,
        PropType::UInt32,
        "typed height-map index (soil=1, watertable=2, forest=3, oil=4, coal=5, ore=6, desirability=8/9)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region.height_half_range",
        0x00FE_AAB3,
        PropType::Float,
        "region terrain height half-range in metres (1024.0 on the CapeTrinity descriptor)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region.sea_level",
        0x0E16_BE1A,
        PropType::Float,
        "region sea level in metres (-870.0 on the CapeTrinity descriptor)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region.full_extent",
        0xB0AA_B5B1,
        PropType::Int32,
        "region background terrain full extent in metres (32768 on the CapeTrinity descriptor)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
    property(
        "prop.region.forest_map_min_max",
        0xEFE6_54C7,
        PropType::Vector2,
        "region forest map min/max Vector2 table (341 entries; CapeTrinity all zero)",
        SymbolProvenance::T3RuntimeExtraction,
    ),
];

/// Construct one Schema 4 role table entry.
const fn schema4_role(
    symbol: &'static str,
    kind: Schema4RoleKind,
    identity: Schema4NativeIdentity,
    description: &'static str,
) -> Schema4RoleEntry {
    Schema4RoleEntry {
        symbol,
        kind,
        identity,
        description,
        provenance: SymbolProvenance::Schema4Dictionary,
    }
}

/// Construct one deposit symbol table entry.
const fn deposit(symbol: &'static str, instance: u32, description: &'static str) -> DepositSymbol {
    DepositSymbol {
        symbol,
        instance,
        description,
        provenance: SymbolProvenance::Schema4Dictionary,
    }
}

/// Construct one file type symbol table entry.
const fn file_type(
    symbol: &'static str,
    type_id: u32,
    description: &'static str,
) -> FileTypeSymbol {
    FileTypeSymbol {
        symbol,
        type_id,
        description,
        provenance: SymbolProvenance::RegionFormatReference,
    }
}

/// Construct one PROP resource symbol table entry.
const fn resource(
    symbol: &'static str,
    tgi: Tgi,
    description: &'static str,
    provenance: SymbolProvenance,
) -> ResourceSymbol {
    ResourceSymbol {
        symbol,
        tgi,
        description,
        provenance,
    }
}

/// Construct one CapeTrinity region-prop resource symbol entry (extraction source group).
const fn cape_trinity_prop(
    symbol: &'static str,
    instance: u32,
    description: &'static str,
) -> ResourceSymbol {
    resource(
        symbol,
        Tgi {
            type_id: PROP_TYPE_ID,
            group: CAPE_TRINITY_REGION_GROUP,
            instance,
        },
        description,
        SymbolProvenance::T3RuntimeExtraction,
    )
}

/// Construct one PROP property symbol table entry.
const fn property(
    symbol: &'static str,
    property_id: u32,
    prop_type: PropType,
    description: &'static str,
    provenance: SymbolProvenance,
) -> PropertySymbol {
    PropertySymbol {
        symbol,
        property_id,
        prop_type,
        description,
        provenance,
    }
}
