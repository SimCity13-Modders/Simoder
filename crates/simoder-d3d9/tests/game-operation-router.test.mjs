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
function call(op) { return JSON.parse(run(JSON.stringify({ op }))); }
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

assert.equal(call("skip-intro").dispatched, false);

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
assert.equal(call("skip-intro").result.introPlaying, false);
assert.equal(call("skip-intro").dispatched, false);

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
assert.equal(cityAction("save-city").dispatched, false);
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
