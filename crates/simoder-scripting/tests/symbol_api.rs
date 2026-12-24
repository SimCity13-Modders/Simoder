//! Luau and QuickJS parity tests for the frozen read-only symbol namespace API.

mod common;

use simoder_scripting::{AggregateMemoryPool, PropHostAccess, ScriptVm};

use common::{js_def, luau_def, mod_id};

const LUAU_SYMBOL_API: &str = r#"
local sym = simoder.symbols
assert(sym ~= nil, "simoder.symbols missing")
assert(sym.version == 2, "version")
assert(sym.buildings.water_tower == "building.water_tower", "building water_tower")
assert(sym.buildings.sanitizer == "building.sanitizer", "building sanitizer")
assert(sym.resources.region_descriptor == "prop.resource.region_descriptor", "resource")
assert(sym.props.upkeep_cost == "prop.upkeep_cost", "prop upkeep")
assert(sym.props.water.production == "prop.water.production", "prop water production")
assert(sym.props.water.min_output == "prop.water.min_output", "prop water min")
assert(sym.deposits.coal == "deposit.coal", "deposit")
assert(sym.types.prop == "type.prop", "type")
assert(sym.schema4.terrain.height == "terrain.height", "schema4 terrain")
assert(sym.schema4.city.deposits.coal == "city.deposits.coal", "schema4 deposits")
assert(sym.schema4.ui.thumb == "ui.thumb", "schema4 ui")

local resource = sym.resolve("building.water_tower")
assert(resource ~= nil, "resolve resource")
assert(resource.symbol == "building.water_tower", "resource symbol")
assert(resource.category == "resource", "resource category")
assert(resource.tgi == "00B1B104:40E0C000:BBF240B9", "resource tgi")
assert(type(resource.provenance) == "string" and #resource.provenance > 0, "provenance")
assert(type(resource.description) == "string" and #resource.description > 0, "description")

local property = sym.resolve("prop.upkeep_cost")
assert(property ~= nil, "resolve property")
assert(property.category == "property", "property category")
assert(property.propertyId == 0x09AE19D7, "property id")
assert(property.propType == "float", "property type")

local deposit = sym.resolve("deposit.coal")
assert(deposit.category == "deposit" and deposit.instance == 0xD779C976, "deposit descriptor")
local file_type = sym.resolve("type.prop")
assert(file_type.category == "file_type" and file_type.typeId == 0x00B1B104, "type descriptor")
local role = sym.resolve("terrain.height")
assert(role.category == "schema4_role", "schema4 descriptor")
local deposit_role = sym.resolve("city.deposits.coal")
assert(deposit_role.category == "schema4_role" and deposit_role.instance == 0xD779C976, "role instance")
assert(sym.resolve("building.unknown") == nil, "unknown resolve")

assert(sym.describeTgi("00B1B104:40E0C000:BBF240B9").symbol == "building.water_tower", "describe tgi")
assert(sym.describeTgi("00B1B104:40E0C000:00000000BBF240B9").symbol == "building.water_tower", "authoring tgi")
assert(sym.describeTgi("00B1B104:12345678:9ABCDEF0") == nil, "unknown tgi")
local ok_bad_tgi = pcall(function() return sym.describeTgi("not-a-tgi") end)
assert(not ok_bad_tgi, "malformed tgi must error")

assert(sym.describeProperty("0x09AE19D7").symbol == "prop.upkeep_cost", "describe property hex")
assert(sym.describeProperty(0x09AE19D7).symbol == "prop.upkeep_cost", "describe property number")
assert(sym.describeProperty("12345678") == nil, "unknown property hex")
assert(sym.describeProperty(0x12345678) == nil, "unknown property number")
local ok_bad_hex = pcall(function() return sym.describeProperty("not-hex") end)
assert(not ok_bad_hex, "malformed hex must error")
local ok_oor = pcall(function() return sym.describeProperty(0x100000000) end)
assert(not ok_oor, "out-of-range property must error")
local ok_negative = pcall(function() return sym.describeProperty(-1) end)
assert(not ok_negative, "negative property must error")

local all = sym.list()
assert(type(all) == "table" and #all > 0, "list all")
local resources = sym.list("resource")
local saw_resource = false
for _, name in ipairs(resources) do
    if name == "building.water_tower" then saw_resource = true end
end
assert(saw_resource, "list resource")
assert(#sym.list("property") > 0, "list property")
assert(#sym.list("file_type") > 0, "list file_type")
assert(#sym.list("deposit") > 0, "list deposit")
assert(#sym.list("schema4_role") > 0, "list schema4_role")
local ok_bad_category = pcall(function() return sym.list("bogus") end)
assert(not ok_bad_category, "unknown category must fail closed")

assert(not pcall(function() sym.version = 99 end) or sym.version == 2, "root frozen")
assert(not pcall(function() sym.buildings.water_tower = "x" end), "namespace frozen")
assert(not pcall(function() resource.symbol = "x" end), "descriptor frozen")
assert(not pcall(function() all[1] = "x" end), "list frozen")
return {}
"#;

const JS_SYMBOL_API: &str = r#"
function check(condition, message) {
    if (!condition) throw new Error(message);
}
const sym = simoder.symbols;
check(!!sym, "simoder.symbols missing");
check(sym.version === 2, "version");
check(sym.buildings.water_tower === "building.water_tower", "building");
check(sym.buildings.sanitizer === "building.sanitizer", "sanitizer");
check(sym.resources.region_descriptor === "prop.resource.region_descriptor", "resource");
check(sym.props.upkeep_cost === "prop.upkeep_cost", "prop upkeep");
check(sym.props.water.production === "prop.water.production", "prop production");
check(sym.props.water.min_output === "prop.water.min_output", "prop min");
check(sym.deposits.coal === "deposit.coal", "deposit");
check(sym.types.prop === "type.prop", "type");
check(sym.schema4.terrain.height === "terrain.height", "schema4 terrain");
check(sym.schema4.city.deposits.coal === "city.deposits.coal", "schema4 deposits");
check(sym.schema4.ui.thumb === "ui.thumb", "schema4 ui");

const resource = sym.resolve("building.water_tower");
check(!!resource, "resolve resource");
check(resource.symbol === "building.water_tower", "resource symbol");
check(resource.category === "resource", "resource category");
check(resource.tgi === "00B1B104:40E0C000:BBF240B9", "resource tgi");
check(typeof resource.provenance === "string" && resource.provenance.length > 0, "provenance");
check(typeof resource.description === "string" && resource.description.length > 0, "description");
check(Object.isFrozen(resource), "descriptor frozen");
const property = sym.resolve("prop.upkeep_cost");
check(property.category === "property" && property.propertyId === 0x09AE19D7, "property id");
check(property.propType === "float", "property type");
const deposit = sym.resolve("deposit.coal");
check(deposit.category === "deposit" && deposit.instance === 0xD779C976, "deposit descriptor");
const fileType = sym.resolve("type.prop");
check(fileType.category === "file_type" && fileType.typeId === 0x00B1B104, "type descriptor");
check(sym.resolve("terrain.height").category === "schema4_role", "role descriptor");
check(sym.resolve("city.deposits.coal").instance === 0xD779C976, "role instance");
check(sym.resolve("building.unknown") === null, "unknown resolve");

check(sym.describeTgi("00B1B104:40E0C000:BBF240B9").symbol === "building.water_tower", "describe tgi");
check(sym.describeTgi("00B1B104:40E0C000:00000000BBF240B9").symbol === "building.water_tower", "authoring tgi");
check(sym.describeTgi("00B1B104:12345678:9ABCDEF0") === null, "unknown tgi");
let badTgi = false;
try { sym.describeTgi("not-a-tgi"); } catch (error) { badTgi = String(error).length > 0; }
check(badTgi, "malformed tgi must throw");

check(sym.describeProperty("0x09AE19D7").symbol === "prop.upkeep_cost", "describe property hex");
check(sym.describeProperty(0x09AE19D7).symbol === "prop.upkeep_cost", "describe property number");
check(sym.describeProperty("12345678") === null, "unknown property hex");
check(sym.describeProperty(0x12345678) === null, "unknown property number");
let badHex = false;
try { sym.describeProperty("not-hex"); } catch (error) { badHex = String(error).length > 0; }
check(badHex, "malformed hex must throw");
let outOfRange = false;
try { sym.describeProperty(0x100000000); } catch (error) { outOfRange = String(error).length > 0; }
check(outOfRange, "out-of-range property must throw");
let negative = false;
try { sym.describeProperty(-1); } catch (error) { negative = String(error).length > 0; }
check(negative, "negative property must throw");

const all = sym.list();
check(Array.isArray(all) && all.length > 0 && Object.isFrozen(all), "list all");
check(sym.list("resource").includes("building.water_tower"), "list resource");
check(sym.list("property").length > 0, "list property");
check(sym.list("file_type").length > 0, "list file_type");
check(sym.list("deposit").length > 0, "list deposit");
check(sym.list("schema4_role").length > 0, "list schema4_role");
let badCategory = false;
try { sym.list("bogus"); } catch (error) { badCategory = String(error).length > 0; }
check(badCategory, "unknown category must fail closed");

check(Object.isFrozen(sym), "root frozen");
check(Object.isFrozen(sym.buildings), "namespace frozen");
check(Object.isFrozen(sym.props.water), "nested namespace frozen");
let mutationRejected = false;
try { sym.buildings.water_tower = "x"; } catch (error) { mutationRejected = true; }
check(mutationRejected && sym.buildings.water_tower === "building.water_tower", "frozen write");
module.exports = {};
"#;

#[test]
fn luau_vm_exposes_frozen_symbol_api() {
    let pool = AggregateMemoryPool::new();
    let mut def = luau_def("author.luau-symbols", LUAU_SYMBOL_API, vec![]);
    def.limits.budget_ms = 20;
    let vm = ScriptVm::spawn(
        mod_id("author.luau-symbols", 1),
        &def,
        PropHostAccess::Detached,
        &pool,
    )
    .expect("Luau symbol API assertions pass");
    vm.commit().expect("commit");
}

#[test]
fn js_vm_exposes_frozen_symbol_api() {
    let pool = AggregateMemoryPool::new();
    let mut def = js_def("author.js-symbols", JS_SYMBOL_API, vec![]);
    def.limits.budget_ms = 20;
    let vm = ScriptVm::spawn(
        mod_id("author.js-symbols", 1),
        &def,
        PropHostAccess::Detached,
        &pool,
    )
    .expect("JS symbol API assertions pass");
    vm.commit().expect("commit");
}
