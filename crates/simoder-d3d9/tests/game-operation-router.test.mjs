/** @summary Verify missing or conflicting offline-mode observations fail closed. */
import assert from "node:assert/strict";
import fs from "node:fs";
import vm from "node:vm";

const source = fs.readFileSync(new URL("../src/game_operation_router.js", import.meta.url), "utf8");
const values = { isLoadingFinalized: true, activeBoxId: 12, ActiveCityUID: 34, RegionID: 56 };
const window = { Client: { RequestGameData(query) {
    if (Object.hasOwn(values, query)) return values[query];
    throw new Error("unknown query");
} }, simcity: {} };
const run = vm.runInNewContext(source, { window });
/** @summary Invoke one serialized session-router operation. */
function call(op) { return JSON.parse(run(JSON.stringify(typeof op === "string" ? { op } : op))); }
assert.equal(call("observe").result.offlineMode, null);
window.simcity.gGlobalUIHandler = { mOfflineMode: 1 };
assert.equal(call("observe").result.offlineMode, true);
window.simcity.cLauncher3D = { mOfflineMode: 0 };
assert.equal(call("observe").result.offlineMode, "invalid");
window.simcity.cLauncher3D.mOfflineMode = 1;
assert.equal(call("observe").result.offlineMode, true);
window.simcity.gGlobalUIHandler.mOfflineMode = "1";
assert.equal(call("observe").result.offlineMode, "invalid");
window.simcity.gGlobalUIHandler.mOfflineMode = 0;
window.simcity.cLauncher3D.mOfflineMode = 0;
assert.equal(call("observe").result.offlineMode, false);

assert.equal(call("observe").result.nativeMode, null);
values.OnlineGameState = 1;
assert.equal(call("observe").result.nativeMode, "singlePlayer");
assert.equal(call("observe").result.offlineMode, false);
values.OnlineGameState = [{ json: 0 }];
assert.equal(call("observe").result.nativeMode, "multiplayer");
values.OnlineGameState = JSON.stringify("1");
assert.equal(call("observe").result.nativeMode, null);
values.OnlineGameState = 2;
assert.equal(call("observe").result.nativeMode, null);

window.Client.PostGameCommand = () => { throw new Error("must not dispatch"); };
const denied = JSON.parse(run(JSON.stringify({
    op: "eval-ui-bridge", method: "PostGameCommand", verb: "loadGame/12"
})));
assert.equal(denied.ok, false);
assert.match(denied.error, /read-only/);

let menuRequests = 0;
window.Client.RequestUpdaterData = (key) => {
    if (key === 2052759671) menuRequests++;
    return 2;
};
window.simcity.gUpdater = { mCurrentState: 2, mBlockPlay: true };
assert.equal(call("enter-menu").dispatched, false);
assert.equal(menuRequests, 0);
window.simcity.gUpdater.mBlockPlay = false;
assert.equal(call("enter-menu").result.queued, true);
assert.equal(menuRequests, 1);
delete window.simcity.gUpdater;
assert.equal(call("enter-menu").dispatched, false);
assert.equal(menuRequests, 1);

assert.equal(call({ op: "ui-action", action: "intro.skip", enabled: true }).dispatched, false);

values.isLoadingFinalized = false;
values.OnlineGameState = 1;
window.simcity.cLauncher3D = { mPreloadDone: true, mOfflineMode: 1 };
window.simcity.gGlobalUIHandler.mOfflineMode = 1;
const target = { regionId: 56, cityId: 12, cityUid: 34 };
const claimed = { id: 12, uid: 34, isClaimed: true };
const region = { id: 56, sandbox: true, boxes: [claimed] };
values["GetRegionDetails/56"] = region;
values.PlayingRegions = { regions: [region] };
const loads = [];
window.Client.PostGameCommand = (command) => loads.push(command);
function load() { return JSON.parse(run(JSON.stringify({ op: "load-city", target }))); }

values.OnlineGameState = 0;
assert.equal(load().dispatched, false);
values.OnlineGameState = 1;
region.sandbox = false;
assert.equal(load().dispatched, false);
region.sandbox = true;
claimed.uid = 99;
assert.equal(load().dispatched, false);
claimed.uid = 34;
region.boxes.push(claimed);
assert.equal(load().dispatched, false);
region.boxes.pop();
values.PlayingRegions.regions.push({ id: 57, boxes: [{ id: 12, uid: 35 }] });
assert.equal(load().dispatched, false);
values.PlayingRegions.regions.pop();
const requestGameData = window.Client.RequestGameData;
window.Client.RequestGameData = (key) => {
    if (key === "GetRegionDetails/56") values.OnlineGameState = 0;
    return requestGameData(key);
};
assert.equal(load().dispatched, false);
assert.equal(loads.length, 0);
window.Client.RequestGameData = requestGameData;
values.OnlineGameState = 1;
assert.equal(load().result.cityUid, "34");
assert.deepEqual(loads, ["loadGame/12"]);
const curtain = { mMoviePlaying: true, StopIntroMovie() { this.mMoviePlaying = false; } };
window.simcity.gCurtainUIHandler = curtain;
window.__simoderBaseUiAction = function (action, enabled) {
    if (action !== "intro.skip" || enabled !== true) return false;
    window.simcity.gCurtainUIHandler.StopIntroMovie();
    return true;
};
const uiAction = call({ op: "ui-action", action: "intro.skip", enabled: true });
assert.equal(uiAction.result.applied, true);
assert.equal(uiAction.result.introPlaying, false);
delete window.__simoderBaseUiAction;
assert.equal(call({ op: "ui-action", action: "intro.skip", enabled: true }).ok, false);

values.isLoadingFinalized = true;
const saves = [];
let menuReturns = 0;
let gameQuits = 0;
let saveConfirmed = false;
window.Client.RequestGameData = (key) => {
    if (key === "SaveLocalGame" || key === "SaveLocalGame/true") {
        saves.push(key);
        return { result: saveConfirmed };
    }
    return requestGameData(key);
};
window.simcity.gGlobalUIHandler.QuitToMainMenu = () => { menuReturns++; };
window.simcity.gGlobalUIHandler.QuitApp = () => { gameQuits++; };
function cityAction(op) { return JSON.parse(run(JSON.stringify({ op, target }))); }
values.ActiveCityUID = 99;
const outsideScope = cityAction("save-city");
assert.equal(outsideScope.dispatched, false);
assert.match(outsideScope.error, /active regionId=56, cityId=12, cityUid=99; configured regionId=56, cityId=12, cityUid=34/);
assert.match(outsideScope.error, /sandboxClass-only automation scope admits any claimed Sandbox city/);
const consentedMismatch = JSON.parse(run(JSON.stringify({
    op: "save-city", consentedTarget: { regionId: 56, cityId: 12, cityUid: 35 }
})));
assert.equal(consentedMismatch.dispatched, false);
assert.match(consentedMismatch.error, /consented Sandbox target \(active regionId=56, cityId=12, cityUid=99; consented regionId=56, cityId=12, cityUid=35\)/);
assert.equal(cityAction("return-to-menu").dispatched, false);
assert.equal(cityAction("close-game").dispatched, false);
assert.equal(saves.length + menuReturns + gameQuits, 0);
values.ActiveCityUID = 34;
window.simcity.cLauncher3D.mOfflineMode = 0;
assert.equal(cityAction("save-city").dispatched, false);
assert.equal(cityAction("return-to-menu").dispatched, false);
window.simcity.cLauncher3D.mOfflineMode = "1";
assert.equal(cityAction("save-before-exit").dispatched, false);
assert.equal(saves.length + menuReturns, 0);
delete window.simcity.cLauncher3D.mOfflineMode;
delete window.simcity.gGlobalUIHandler.mOfflineMode;
assert.equal(cityAction("save-city").ok, false);
assert.deepEqual(saves, ["SaveLocalGame"]);
saveConfirmed = true;
assert.equal(cityAction("save-city").result.saved, true);
assert.equal(cityAction("save-before-exit").result.saved, true);
assert.deepEqual(saves, ["SaveLocalGame", "SaveLocalGame", "SaveLocalGame/true"]);
assert.equal(cityAction("return-to-menu").result.queued, true);
assert.equal(menuReturns, 1);
assert.equal(cityAction("close-game").result.queued, true);
assert.equal(gameQuits, 1);

const cameraPose = { position: [10, 50, -12], orientation: 90 };
values.camera = cameraPose;
/** @summary Route a sampled camera move without inventing a renderer or cursor. */
function move(z, rotate) {
    return JSON.parse(run(JSON.stringify({ op: "move-camera", target, x: 10, y: 50, z, rotate })));
}
values.OnlineGameState = 0;
assert.equal(move(-12, 90).dispatched, false);
values.OnlineGameState = 1;
assert.equal(move("0/camera", 90).dispatched, false);
assert.equal(loads.length, 1);
const camera = move(-12, 90);
assert.equal(camera.result.queued, true);
assert.deepEqual(camera.result.camera, cameraPose);
assert.equal(loads.at(-1), "camera/immediate/true/move/10, 50, -12/rotate/90");
const cameraRead = JSON.parse(run(JSON.stringify({
    op: "eval-ui-bridge", method: "RequestGameData", verb: "camera"
})));
assert.deepEqual(cameraRead.result.response, cameraPose);
values.isLoadingFinalized = false;
assert.equal(move(-12, 90).dispatched, false);

values.isLoadingFinalized = true;
const roadInfo = { shouldDisplay: true, isLocked: true, isRoadTool: true };
values["tools/9001/toolInfo"] = roadInfo;
values["selectedTool/toolID"] = 782826392;
/** @summary Dispatch a host-owned tool selection fixture. */
function select(toolId, deselect = false, roadDrawType = null) {
    return JSON.parse(run(JSON.stringify({ op: "select-tool", target, toolId, deselect, roadDrawType })));
}
const commandsBeforeSelection = loads.length;
assert.equal(select(9001).dispatched, false);
roadInfo.isLocked = false;
roadInfo.shouldDisplay = false;
assert.equal(select(9001).dispatched, false);
roadInfo.shouldDisplay = true;
roadInfo.isRoadTool = false;
assert.equal(select(9001, false, 1).dispatched, false);
assert.equal(select(9001, false, "0/quit").dispatched, false);
assert.equal(loads.length, commandsBeforeSelection);
roadInfo.isRoadTool = true;
const selected = select(9001, false, 1);
assert.equal(selected.result.selectionConfirmed, null);
assert.equal(selected.result.selectedToolId, 782826392);
assert.deepEqual(loads.slice(-2), ["selectTool/9001", "RoadDrawType/1"]);
values["selectedTool/toolID"] = 9001;
assert.equal(select(9001).result.selectionConfirmed, true);
assert.equal(select(null, true).result.queued, true);
assert.equal(loads.at(-1), "deselecttool");

// World postconditions are read-only observations bound to the active city's identity.
values.units = { "1,2": { unitName: "a" }, "3,4": { unitName: "b" } };
const snapshot = call("unit-snapshot");
assert.equal(snapshot.ok, true);
assert.equal(snapshot.result.regionId, "56");
assert.equal(snapshot.result.cityId, "12");
assert.equal(snapshot.result.cityUid, "34");
assert.equal(snapshot.result.total, 2);
assert.deepEqual(snapshot.result.unitRefs, ["1,2", "3,4"]);

// The retail null sentinel is not a world unit; an unrecognized key fails the whole snapshot.
values.units = { "-1,4294967295": null, "5,6": { unitName: "c" } };
assert.deepEqual(call("unit-snapshot").result.unitRefs, ["5,6"]);
values.units = { "01,2": { unitName: "d" } };
assert.equal(call("unit-snapshot").ok, false);

// Zoning lot counts keep a stable shape even when no tool was observed yet.
const zoneLots = call("zone-lots");
assert.equal(zoneLots.ok, true);
assert.equal(zoneLots.result.regionId, "56");
assert.equal(zoneLots.result.cityId, "12");
assert.equal(zoneLots.result.cityUid, "34");
assert.equal("residential" in zoneLots.result, true);
assert.equal("commercial" in zoneLots.result, true);
assert.equal("industrial" in zoneLots.result, true);

// Front-end preload, city loading screen, and observed network fields.
values.isLoadingFinalized = false;
values.OnlineGameState = 1;
window.simcity.cLauncher3D = {
    mPreloadDone: false,
    mIsPreloadFinished: null,
    mPanels: { MY_GAMES_PANEL: { controller: {} }, PROFILE_PANEL: { controller: {} }, SIMCITYWORLD_MENU: {} },
    mPreloadTimers: { preload: 1 }
};
delete window.simcity.gLoadingScreenUIHandler;
delete window.simcity.gNetworkStateManager;
delete window.simcity.gUpdater;
const frontend = call("observe").result;
assert.equal(frontend.phase, "frontend_loading");
assert.equal(frontend.loadingScreenVisible, false);
assert.equal(frontend.launcherPreload.preloadDone, false);
assert.equal(frontend.launcherPreload.preloadFinished, null);
assert.equal(frontend.launcherPreload.completed, 2);
assert.equal(frontend.launcherPreload.total, 3);
assert.equal(frontend.launcherPreload.stage, "launcher-panels");
assert.equal(frontend.network, null);

window.simcity.gNetworkStateManager = {
    mIsNetworkOnline: true,
    mIsServerOnline: false,
    IsConnected() { return true; }
};
window.simcity.gUpdater = { mHasInternetConnection: true, mNetworkServicesOnline: false };
const netObserved = call("observe").result.network;
assert.deepEqual(netObserved, {
    networkOnline: true,
    serverOnline: false,
    connected: true,
    hasInternetConnection: true,
    servicesOnline: false
});
delete window.simcity.gUpdater;
const netPartial = call("observe").result.network;
assert.equal(netPartial.hasInternetConnection, null);
assert.equal(netPartial.servicesOnline, null);
delete window.simcity.gNetworkStateManager;

window.simcity.cLauncher3D = { mPreloadDone: true, mOfflineMode: 1 };
window.simcity.gLoadingScreenUIHandler = { mRunning: true };
const cityLoading = call("observe").result;
assert.equal(cityLoading.phase, "loading");
assert.equal(cityLoading.loadingScreenVisible, true);
window.simcity.gLoadingScreenUIHandler.mRunning = false;
const menuAgain = call("observe").result;
assert.equal(menuAgain.phase, "main_menu");
assert.equal(menuAgain.loadingScreenVisible, false);
delete window.simcity.gLoadingScreenUIHandler;
assert.equal(call("observe").result.phase, "main_menu");

// load-city precondition still requires the SinglePlayer main menu.
values.isLoadingFinalized = false;
values.OnlineGameState = 1;
window.simcity.cLauncher3D = { mPreloadDone: false, mOfflineMode: 1 };
window.simcity.gGlobalUIHandler.mOfflineMode = 1;
const loadsBefore = loads.length;
assert.equal(load().dispatched, false);
assert.equal(loads.length, loadsBefore);
window.simcity.cLauncher3D = { mPreloadDone: true, mOfflineMode: 1 };
assert.equal(load().result.cityUid, "34");
assert.equal(loads.at(-1), "loadGame/12");

// create-sandbox-region and claim-city handlers.
values.isLoadingFinalized = false;
values.OnlineGameState = 1;
window.simcity.cLauncher3D = { mPreloadDone: true, mOfflineMode: 1 };
window.simcity.gGlobalUIHandler.mOfflineMode = 1;
const regionCalls = [];
const regionState = {
    templates: { regionTemplates: { a: { key: 4096, status: "ACTIVE" }, b: { key: 4097, status: "INACTIVE" } } },
    created: { id: 90 },
    details: { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, name: "Old", isClaimed: false }] },
    afterClaim: { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, name: "New City", isClaimed: true }] }
};
window.Client.RequestGameData = (key) => {
    if (key === "RegionTemplates") return regionState.templates;
    if (key.indexOf("CreateRegion/") === 0) { regionCalls.push(key); return regionState.created; }
    if (key === "GetRegionDetails/90") return regionState.details;
    if (key.indexOf("CreateBox/") === 0) { regionCalls.push(key); regionState.details = regionState.afterClaim; return { ok: true }; }
    return requestGameData(key);
};
function createRegion(packet) { return JSON.parse(run(JSON.stringify(Object.assign({ op: "create-sandbox-region" }, packet)))); }
function claimCity(packet) { return JSON.parse(run(JSON.stringify(Object.assign({ op: "claim-city" }, packet)))); }

assert.equal(createRegion({ templateId: 4097, regionName: "My Region" }).dispatched, false);
assert.equal(createRegion({ templateId: 9999, regionName: "My Region" }).dispatched, false);
assert.equal(createRegion({ templateId: 4096, regionName: "Bad/Name" }).dispatched, false);
values.OnlineGameState = 0;
assert.equal(createRegion({ templateId: 4096, regionName: "My Region" }).dispatched, false);
values.OnlineGameState = 1;
const createdRegion = createRegion({ templateId: 4096, regionName: "My Region" });
assert.equal(createdRegion.ok, true);
assert.equal(createdRegion.result.regionId, "90");
assert.equal(createdRegion.result.sandbox, true);
assert.equal(regionCalls.at(-1), "CreateRegion/My Region/4096/true");

regionState.details = { id: 90, sandbox: false, boxes: [{ id: 201, uid: 301, isClaimed: false }] };
assert.equal(claimCity({ regionId: 90, cityId: 201, cityName: "New City" }).dispatched, false);
regionState.details = { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, isClaimed: true }] };
assert.equal(claimCity({ regionId: 90, cityId: 201, cityName: "New City" }).dispatched, false);
regionState.details = { id: 90, sandbox: true, boxes: [{ id: 202, uid: 302, isClaimed: false }] };
assert.equal(claimCity({ regionId: 90, cityId: 201, cityName: "New City" }).dispatched, false);
regionState.details = { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, isClaimed: false }] };
regionState.afterClaim = { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, name: "New City", isClaimed: true }] };
const claimedCity = claimCity({ regionId: 90, cityId: 201, cityName: "New City" });
assert.equal(claimedCity.ok, true);
assert.equal(claimedCity.result.claimed, true);
assert.equal(claimedCity.result.cityUid, "301");
assert.equal(regionCalls.at(-1), "CreateBox/90/201/New City");

regionState.details = { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, isClaimed: false }] };
regionState.afterClaim = { id: 90, sandbox: true, boxes: [{ id: 201, uid: 301, isClaimed: false }] };
const partialClaim = claimCity({ regionId: 90, cityId: 201, cityName: "New City" });
assert.equal(partialClaim.ok, false);
assert.equal(partialClaim.dispatched, true);
assert.match(partialClaim.error, /do not retry implicitly/);
