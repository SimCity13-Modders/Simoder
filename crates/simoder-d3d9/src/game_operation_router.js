/** @summary Run admitted session and observation operations against the game’s EAWebKit bindings.
 * @param packetText JSON-encoded command packet `{ op, ... }`.
 * @return JSON string `{ ok: true, operation, result }` or `{ ok: false, error }`.
 */
(function (packetText) {
    "use strict";
    var dispatched = false;
    try {
        var packet = JSON.parse(packetText);
        var client = window.Client;
        var game = window.simcity;
        if (!client || !game) {
            throw new Error("The game UI Client is not ready.");
        }

        /** @summary Preserve native JSON errors and unwrap the response envelope used by the game UI. */
        var data = function (query) {
            if (typeof client.RequestGameData !== "function") {
                throw new Error("Game data bindings are not ready.");
            }
            var value = client.RequestGameData(query);
            if (typeof value === "string") {
                value = JSON.parse(value);
            }
            if (
                value &&
                Object.prototype.toString.call(value) === "[object Array]" &&
                value.length === 1 &&
                value[0] &&
                value[0].json !== undefined
            ) {
                value = value[0];
            }
            if (value && value.json !== undefined) {
                value = value.json;
            }
            if (value === undefined || value === null) {
                throw new Error("The native query returned no result: " + query);
            }
            if (
                value.error ||
                (value.errorCode !== undefined && Number(value.errorCode) !== 0)
            ) {
                throw new Error(
                    "Native query failed: " +
                        query +
                        " (" +
                        String(value.errorCode || value.error) +
                        ")"
                );
            }
            return value;
        };

        /** @summary Best-effort RequestGameData that returns null rather than aborting inspection loops. */
        var tryData = function (query) {
            try {
                return data(query);
            } catch (_e) {
                return null;
            }
        };

        /** @summary Validate a decimal native identifier without allowing query path injection. */
        var id = function (value) {
            var text = String(value);
            if (!/^[1-9][0-9]{0,9}$/.test(text) || Number(text) > 4294967295) {
                throw new Error("Invalid native identifier.");
            }
            return text;
        };

        /** @summary Extract numeric instance ID from a raw u32, numeric string, or `{ instance }` key object. */
        var keyInstance = function (entry) {
            if (entry === null || entry === undefined) {
                return null;
            }
            if (typeof entry === "number" && isFinite(entry)) {
                return Math.floor(entry) >>> 0;
            }
            if (typeof entry === "string" && /^[0-9]{1,10}$/.test(entry)) {
                return Number(entry) >>> 0;
            }
            if (typeof entry === "object" && entry.instance !== undefined) {
                var n = Number(entry.instance);
                return isFinite(n) ? (Math.floor(n) >>> 0) : null;
            }
            return null;
        };

        /** @summary Format a key entry into canonical string form for `properties/<key>/...` queries. */
        var keyString = function (entry) {
            if (window.scrui && typeof window.scrui.RequestStringFromKey === "function") {
                try {
                    var formatted = window.scrui.RequestStringFromKey(entry);
                    if (formatted) {
                        return formatted;
                    }
                } catch (_e) {}
            }
            if (typeof entry === "string") {
                return entry;
            }
            if (entry && typeof entry === "object" && entry.instance !== undefined) {
                var groupHex = Number(entry.group || 0).toString(16);
                var typeHex = Number(entry.type || 0).toString(16);
                var instHex = Number(entry.instance || 0).toString(16);
                return "0x" + instHex + "!0x" + groupHex + "!0x" + typeHex;
            }
            return String(entry);
        };

        /** @summary Pure ES5 lowercase FNV-1 32-bit fallback matching `EA::StdC::FNV1_String8(..., kCharCaseLower)`. */
        var fnv1Lower = function (raw) {
            var s = String(raw).toLowerCase();
            if (window.scrui && typeof window.scrui.IDFromName === "function") {
                return Number(window.scrui.IDFromName(raw)) >>> 0;
            }
            var h = 0x811c9dc5;
            for (var i = 0; i < s.length; i++) {
                var hi = (h >>> 16) & 0xffff;
                var lo = h & 0xffff;
                h = ((lo * 0x01000193) + (((hi * 0x0193) & 0xffff) << 16)) >>> 0;
                h = (h ^ s.charCodeAt(i)) >>> 0;
            }
            return h >>> 0;
        };

        /** @summary Read the UI flags, distinguishing unavailable state from invalid or conflicting evidence. */
        var offlineMode = function () {
            var owners = [game.gGlobalUIHandler, game.cLauncher3D];
            var mode = null;
            for (var i = 0; i < owners.length; i++) {
                if (!owners[i] || owners[i].mOfflineMode === undefined || owners[i].mOfflineMode === null) { continue; }
                var value = owners[i].mOfflineMode;
                if (value !== 0 && value !== 1) { return "invalid"; }
                if (mode !== null && mode !== value) { return "invalid"; }
                mode = value;
            }
            return mode === null ? null : mode === 1;
        };

        /** @summary Read the engine's OnlineGameState independently of the UI's stored flags. */
        var nativeMode = function () {
            var value = tryData("OnlineGameState");
            if (Object.prototype.toString.call(value) === "[object Array]" && value.length === 1) {
                value = value[0];
            }
            if (value === 1) { return "singlePlayer"; }
            if (value === 0) { return "multiplayer"; }
            return null;
        };

        /** @summary Read launcher preload progress from observed launcher fields only.
         * @return Object or null when `game.cLauncher3D` is absent.
         */
        var readLauncherPreload = function () {
            var launcher = game.cLauncher3D;
            if (!launcher) {
                return null;
            }
            var preloadDone = launcher.mPreloadDone === true;
            var preloadFinished = typeof launcher.mIsPreloadFinished === "boolean" ? launcher.mIsPreloadFinished : null;
            var completed = null;
            var total = null;
            var stage = null;
            var loader = launcher.mLoader;
            if (loader && typeof loader.mPreloadId === "number" && loader.mPreloadId > 0) {
                var entries = loader.mPreloadEntries;
                var pending = loader.mToPreload;
                if (
                    Object.prototype.toString.call(entries) === "[object Array]" &&
                    Object.prototype.toString.call(pending) === "[object Array]" &&
                    entries.length === pending.length &&
                    entries.length >= 1 &&
                    entries.length <= 64
                ) {
                    var count = 0;
                    var valid = true;
                    for (var i = 0; i < entries.length; i++) {
                        var entry = entries[i];
                        var slot = pending[i];
                        if (entry === null || typeof entry !== "object") {
                            valid = false;
                            break;
                        }
                        if (slot === null) {
                            count++;
                        } else if (slot !== entry) {
                            valid = false;
                            break;
                        }
                    }
                    if (valid) {
                        completed = count;
                        total = entries.length;
                        stage = "launcher-data";
                    }
                }
            }
            if (stage === null) {
                var panels = launcher.mPanels;
                var timers = launcher.mPreloadTimers;
                if (panels && timers && timers.preload !== null && timers.preload !== undefined) {
                    var names = [panels.MY_GAMES_PANEL, panels.PROFILE_PANEL, panels.SIMCITYWORLD_MENU];
                    var panelCount = 0;
                    for (var p = 0; p < names.length; p++) {
                        if (names[p] && names[p].controller) {
                            panelCount++;
                        }
                    }
                    if (panelCount < 3) {
                        completed = panelCount;
                        total = 3;
                        stage = "launcher-panels";
                    }
                }
            }
            var out = {
                preloadDone: preloadDone,
                preloadFinished: preloadFinished,
                completed: completed,
                total: total
            };
            if (stage !== null) {
                out.stage = stage;
            }
            return out;
        };

        /** @summary Read network state strictly from observed game fields, never inferred from sockets.
         * @return Object or null when neither `gNetworkStateManager` nor `gUpdater` is present.
         */
        var readNetworkState = function () {
            var net = game.gNetworkStateManager || null;
            var upd = game.gUpdater || null;
            if (!net && !upd) {
                return null;
            }
            var connected = null;
            if (net && typeof net.IsConnected === "function") {
                try {
                    connected = !!net.IsConnected();
                } catch (_e) {
                    connected = null;
                }
            }
            return {
                networkOnline: net && typeof net.mIsNetworkOnline === "boolean" ? net.mIsNetworkOnline : null,
                serverOnline: net && typeof net.mIsServerOnline === "boolean" ? net.mIsServerOnline : null,
                connected: connected,
                hasInternetConnection: upd && typeof upd.mHasInternetConnection === "boolean" ? upd.mHasInternetConnection : null,
                servicesOnline: upd && typeof upd.mNetworkServicesOnline === "boolean" ? upd.mNetworkServicesOnline : null
            };
        };

        /** @summary Read current readiness and authoritative loaded-city identities independently. */
        var observe = function () {
            if (game.gUpdater && typeof client.RequestUpdaterData === "function") {
                return {
                    phase: "updater",
                    offlineMode: offlineMode(),
                    nativeMode: null,
                    updaterState: game.gUpdater.mCurrentState,
                    nativeUpdaterState: client.RequestUpdaterData(252943297),
                    blocked: !!(
                        game.gUpdater.mBlockPlay ||
                        game.gUpdater.mBlockUpdate ||
                        game.gUpdater.mBetaBlocked ||
                        game.gUpdater.mWaitForConfiguration
                    ),
                    network: readNetworkState()
                };
            }
            if (game.gCurtainUIHandler && game.gCurtainUIHandler.mMoviePlaying === true) {
                return {
                    phase: "intro",
                    loadingFinalized: false,
                    introPlaying: true,
                    offlineMode: offlineMode(),
                    nativeMode: null,
                    network: readNetworkState()
                };
            }
            var finalized = data("isLoadingFinalized");
            if (!finalized) {
                var preloaded = !!(game.cLauncher3D && game.cLauncher3D.mPreloadDone === true);
                var loadingScreenVisible = !!(game.gLoadingScreenUIHandler && game.gLoadingScreenUIHandler.mRunning === true);
                var rawBoxId = tryData("activeBoxId");
                var activeBoxId = rawBoxId !== null && rawBoxId !== undefined ? String(rawBoxId) : null;
                var phase;
                if (game.cLauncher3D && !preloaded) {
                    phase = "frontend_loading";
                } else if (loadingScreenVisible) {
                    phase = "loading";
                } else if (preloaded) {
                    phase = "main_menu";
                } else {
                    phase = "frontend_loading";
                }
                return {
                    phase: phase,
                    loadingFinalized: false,
                    offlineMode: offlineMode(),
                    nativeMode: preloaded ? nativeMode() : null,
                    loadingScreenVisible: loadingScreenVisible,
                    activeBoxId: activeBoxId,
                    launcherPreload: readLauncherPreload(),
                    network: readNetworkState()
                };
            }
            var cityId = String(data("activeBoxId"));
            return {
                phase: cityId !== "0" ? "city" : "main_menu",
                loadingFinalized: !!finalized,
                offlineMode: offlineMode(),
                nativeMode: nativeMode(),
                cityId: cityId,
                cityUid: String(data("ActiveCityUID")),
                regionId: String(data("RegionID")),
                network: readNetworkState()
            };
        };

        /** @summary Require an active finalized city simulation context. */
        var requireActiveCity = function () {
            var world = observe();
            if (world.phase !== "city" || !world.loadingFinalized) {
                throw new Error("City simulation is not active and finalized (phase=" + String(world.phase) + ").");
            }
            return world;
        };

        /** @summary Revalidate the main menu and both current mode observations before loading. */
        var requireSinglePlayerMenu = function () {
            var state = observe();
            if (state.phase !== "main_menu" || state.nativeMode !== "singlePlayer" || state.offlineMode !== true) {
                throw new Error("The native state and UI must agree on a SinglePlayer main menu.");
            }
        };

        /** @summary Read native region details, naming the mod-declared-region boundary when absent.
         *
         * The game resolves `GetRegionDetails` through its own session catalog. A region that a mod
         * declares exists only in Simoder's region engine, so the game has no record for it and the
         * query returns no result. Report that boundary instead of the generic "no result" text.
         */
        var regionDetails = function (regionId) {
            try {
                return data("GetRegionDetails/" + regionId);
            } catch (error) {
                throw new Error(
                    "The region is not in the game's native region catalog (GetRegionDetails/" +
                        regionId +
                        " returned no result). A mod-declared region is registered in Simoder's " +
                        "region engine but not in the game's session catalog, so the game cannot " +
                        "load or address it. Configure the automation Sandbox with a game-created " +
                        "Sandbox region."
                );
            }
        };

        /** @summary Validate a user-supplied region or city name as safe ASCII for native query paths. */
        var safeGameName = function (raw) {
            if (typeof raw !== "string") {
                throw new Error("Region and city names must be 1..=64 safe ASCII characters.");
            }
            var trimmed = raw.replace(/^\s+|\s+$/g, "");
            if (trimmed.length < 1 || trimmed.length > 64 ||
                !/^[A-Za-z0-9 _.-]{1,64}$/.test(trimmed) ||
                !/[A-Za-z0-9]/.test(trimmed)) {
                throw new Error("Region and city names must be 1..=64 safe ASCII characters.");
            }
            return trimmed;
        };

        /** @summary Validate the configured region, claimed box and UID against native region data. */
        var verifySandboxCity = function (target) {
            var regionId = id(target.regionId);
            var cityId = id(target.cityId);
            var cityUid = id(target.cityUid);
            var region = regionDetails(regionId);
            if (String(region.id) !== regionId ||
                (region.sandbox !== true && region.sandbox !== "true") ||
                Object.prototype.toString.call(region.boxes) !== "[object Array]") {
                throw new Error("The configured Sandbox region is missing or inconsistent.");
            }
            var selected = region.boxes.filter(function (candidate) {
                return candidate && String(candidate.id) === cityId;
            });
            if (selected.length !== 1 || String(selected[0].uid) !== cityUid ||
                (selected[0].isClaimed !== true && selected[0].isClaimed !== "true")) {
                throw new Error("The configured claimed Sandbox city no longer matches the game.");
            }
            return { regionId: regionId, cityId: cityId, cityUid: cityUid };
        };

        /** @summary Describe a city identity for scope-error diagnostics. */
        var describeCity = function (regionId, cityId, cityUid) {
            return "regionId=" + String(regionId) + ", cityId=" + String(cityId) + ", cityUid=" + String(cityUid);
        };

        /** @summary Confirm the active simulated city is the locally configured SinglePlayer Sandbox. */
        var requireActiveSandbox = function (target) {
            var world = requireActiveCity();
            if (world.nativeMode !== "singlePlayer" || (world.offlineMode !== true && world.offlineMode !== null) ||
                world.regionId !== id(target.regionId) || world.cityId !== id(target.cityId) ||
                world.cityUid !== id(target.cityUid)) {
                throw new Error(
                    "The active SinglePlayer city is outside the configured Sandbox (active " +
                        describeCity(world.regionId, world.cityId, world.cityUid) + "; configured " +
                        describeCity(id(target.regionId), id(target.cityId), id(target.cityUid)) +
                        "). A sandboxClass-only automation scope admits any claimed Sandbox city; " +
                        "explicit regionId/cityId/cityUid identifiers narrow it to one exact city."
                );
            }
        };

        /** @summary Confirm the active city is the exact city the host admitted under consent.
         *
         * A consent-allowed out-of-scope load is outside the configured Sandbox, so `save-city`
         * and the exit operations cannot use `requireActiveSandbox`/`verifySandboxCity` for it.
         * The host supplies `consentedTarget` only after its consent store matched the active
         * `(region, cityUid)` to the admitted load; a city the host never admitted has no such
         * field and keeps the configured-Sandbox rejection.
         */
        var requireConsentedTarget = function (target) {
            var world = requireActiveCity();
            if (world.nativeMode !== "singlePlayer" || (world.offlineMode !== true && world.offlineMode !== null) ||
                world.regionId !== id(target.regionId) || world.cityId !== id(target.cityId) ||
                world.cityUid !== id(target.cityUid)) {
                throw new Error(
                    "The active SinglePlayer city is outside the consented Sandbox target (active " +
                        describeCity(world.regionId, world.cityId, world.cityUid) + "; consented " +
                        describeCity(id(target.regionId), id(target.cityId), id(target.cityUid)) + ")."
                );
            }
            return { regionId: id(target.regionId), cityId: id(target.cityId), cityUid: id(target.cityUid) };
        };

        /** @summary Resolve the finalized active city's identity for a sandbox-class operation.
         *
         * A sandbox-class scope names no fixed city, so the host marks those packets with
         * `sandboxClass: true`. The active identity is then validated through the same
         * `requireActiveSandbox`/`verifySandboxCity` checks as a configured target, which require a
         * claimed SinglePlayer Sandbox city.
         */
        var classTarget = function () {
            var world = requireActiveCity();
            return { regionId: world.regionId, cityId: world.cityId, cityUid: world.cityUid };
        };

        /** @summary Resolve the engine's box-only load command against the complete playing catalog. */
        var verifyUniqueLoadTarget = function (regionId, cityId, cityUid) {
            var catalog = data("PlayingRegions").regions;
            if (Object.prototype.toString.call(catalog) !== "[object Array]") {
                throw new Error("The game did not return a complete region catalog.");
            }
            var matches = 0;
            for (var r = 0; r < catalog.length; r++) {
                var region = catalog[r];
                if (!region || Object.prototype.toString.call(region.boxes) !== "[object Array]") {
                    throw new Error("The game did not return a complete city catalog.");
                }
                for (var b = 0; b < region.boxes.length; b++) {
                    var box = region.boxes[b];
                    if (!box || box.id === null || box.id === undefined) {
                        throw new Error("The game returned a city without an identity.");
                    }
                    if (String(box.id) === cityId) {
                        if (String(region.id) !== regionId || String(box.uid) !== cityUid) {
                            throw new Error("The load command's city ID also names another city.");
                        }
                        matches++;
                    }
                }
            }
            if (matches !== 1) {
                throw new Error("The load command's city ID is absent or ambiguous.");
            }
        };

        /** @summary Enumerate canonical `slot,stamp` unit keys inside `units`. */
        var listUnitRefs = function () {
            var rawUnits = data("units");
            if (!rawUnits || typeof rawUnits !== "object" || Object.prototype.toString.call(rawUnits) === "[object Array]") {
                throw new Error("Unit listing is not a keyed object.");
            }
            var unitKeys = Object.keys(rawUnits);
            /** @summary Retail includes the invalid native reference as a null sentinel, not a world unit. */
            if (Object.prototype.hasOwnProperty.call(rawUnits, "-1,4294967295") && rawUnits["-1,4294967295"] === null) {
                unitKeys = unitKeys.filter(function (value) { return value !== "-1,4294967295"; });
            }
            var refs = unitKeys.filter(function (value) {
                if (!/^(0|[1-9][0-9]{0,9}),(0|[1-9][0-9]{0,9})$/.test(value)) {
                    return false;
                }
                var pair = value.split(",");
                return Number(pair[0]) <= 2147483647 && Number(pair[1]) <= 4294967295;
            });
            if (refs.length !== unitKeys.length) throw new Error("Unit listing contains unrecognized keys; snapshot is incomplete.");
            if (refs.length > 100000) throw new Error("Unit listing exceeds the 100000 reference limit.");
            refs.sort();
            return refs;
        };

        /** @summary Resolve category tools from `uiToolCategory/<inst>/184264845` (retail `kPropToolCategoryToolList`). */
        var readCategoryTools = function (catInst) {
            var rawList = tryData("uiToolCategory/" + String(catInst) + "/184264845");
            if (!rawList || Object.prototype.toString.call(rawList) !== "[object Array]") {
                return [];
            }
            var items = [];
            for (var i = 0; i < rawList.length && items.length < 64; i++) {
                var tid = keyInstance(rawList[i]);
                if (!tid) {
                    continue;
                }
                var info = tryData("tools/" + String(tid) + "/toolInfo");
                items.push({
                    toolId: tid,
                    key: keyString(rawList[i]),
                    info: info
                });
            }
            return items;
        };

        var KNOWN_CATEGORY_MAP = {
            roads: 1577763374,
            zones: 831766718,
            water: 2654748154,
            sewage: 3441286197,
            garbage: 2092055118,
            police: 291106007,
            education: 2510935805,
            health: 3677180323,
            tourism: 2308696688,
            trading: 3339761385
        };

        var result;
        switch (packet.op) {
        case "enter-menu":
            var updater = observe();
            if (updater.phase === "main_menu") {
                result = { queued: false, alreadyInMenu: true };
                break;
            }
            if (updater.phase !== "updater" || updater.updaterState !== 2 || updater.blocked) {
                throw new Error("The current updater cannot enter the main menu.");
            }
            // Retail EAWebKit updater command used for Play once the updater becomes ready.
            dispatched = true;
            client.RequestUpdaterData(2052759671);
            result = { queued: true };
            break;

        case "ui-action":
            // Generic request transport: the host sends an opaque action id and Base owns every
            // semantic and game mutation. The router only invokes the Base page hook and reports
            // the observed state; it never interprets or performs intro-skip behavior itself.
            if (typeof packet.action !== "string" || packet.action.length === 0) {
                throw new Error("ui-action requires a non-empty action identifier.");
            }
            var baseUiAction = window.__simoderBaseUiAction;
            if (typeof baseUiAction !== "function") {
                throw new Error("Simoder-Base UI action handler is not available.");
            }
            dispatched = true;
            var applied = baseUiAction(packet.action, packet.enabled !== false) === true;
            result = {
                applied: applied,
                action: packet.action,
                introPlaying: !!(game.gCurtainUIHandler && game.gCurtainUIHandler.mMoviePlaying === true)
            };
            break;

        case "load-city":
            requireSinglePlayerMenu();
            var target = verifySandboxCity(packet.target);
            if (typeof client.PostGameCommand !== "function") {
                throw new Error("The game's load command binding is not ready.");
            }
            verifyUniqueLoadTarget(target.regionId, target.cityId, target.cityUid);
            requireSinglePlayerMenu();
            dispatched = true;
            // Mirror the UI Play flow (`cMyGamesController.PlayClaimedBox`): enter the native LOADING
            // scene first, wait the UI's `kLoadPause` (500 ms), then post `loadGame`. That transition
            // is what starts the game's load camera fly-in and restores the save's UI state; a bare
            // `loadGame` command (the previous path) skips it and leaves the far default camera.
            var launcher = window.simcity && window.simcity.cLauncher3D;
            var scruiReady = window.scrui &&
                typeof window.scrui.PostGameCommand === "function" &&
                typeof window.scrui.BuildCommand === "function";
            var loadingScene = false;
            if (launcher && scruiReady) {
                try {
                    if (typeof launcher.ShowLoadingScreen === "function") {
                        launcher.ShowLoadingScreen();
                        loadingScene = true;
                    } else if (typeof launcher.GotoSceneState === "function" &&
                        launcher.mSceneStates && launcher.mSceneStates.LOADING) {
                        launcher.GotoSceneState(launcher.mSceneStates.LOADING);
                        loadingScene = true;
                    }
                } catch (_e) {
                    loadingScene = false;
                }
            }
            if (loadingScene) {
                setTimeout(function () {
                    window.scrui.PostGameCommand(window.scrui.BuildCommand(["loadGame", target.cityId]));
                }, 500);
            } else {
                client.PostGameCommand("loadGame/" + target.cityId);
            }
            target.queued = true;
            result = target;
            break;

        case "save-city":
        case "save-before-exit":
            var saving;
            if (packet.consentedTarget) {
                saving = requireConsentedTarget(packet.consentedTarget);
            } else {
                var saveTarget = packet.sandboxClass === true ? classTarget() : packet.target;
                requireActiveSandbox(saveTarget);
                saving = verifySandboxCity(saveTarget);
                requireActiveSandbox(saving);
            }
            dispatched = true;
            // Both retail save-and-quit paths set the native save-and-exit flag.
            if (data(packet.op === "save-before-exit" ? "SaveLocalGame/true" : "SaveLocalGame").result !== true) {
                throw new Error("The game did not confirm the requested save.");
            }
            saving.saved = true;
            result = saving;
            break;

        case "return-to-menu":
        case "close-game":
            if (packet.consentedTarget) {
                requireConsentedTarget(packet.consentedTarget);
            } else {
                var exitTarget = packet.sandboxClass === true ? classTarget() : packet.target;
                requireActiveSandbox(exitTarget);
                if (packet.sandboxClass === true) {
                    // A class scope authorizes only Sandbox cities, so confirm the active city is one.
                    verifySandboxCity(exitTarget);
                }
            }
            var ui = game.gGlobalUIHandler;
            var exitMethod = packet.op === "close-game" ? "QuitApp" : "QuitToMainMenu";
            if (!ui || typeof ui[exitMethod] !== "function") {
                throw new Error("The requested exit is unavailable from this game view.");
            }
            dispatched = true;
            ui[exitMethod]();
            result = { queued: true };
            break;

        case "select-tool":
            var selectTarget = packet.sandboxClass === true ? classTarget() : packet.target;
            requireActiveSandbox(selectTarget);
            var toolTarget = verifySandboxCity(selectTarget);
            var chosenTool = packet.deselect ? null : id(packet.toolId);
            if (packet.roadDrawType !== null &&
                (chosenTool === null || [0, 1, 2, 3, 4].indexOf(packet.roadDrawType) < 0)) {
                throw new Error("Invalid road draw mode.");
            }
            if (chosenTool !== null) {
                var toolInfo = data("tools/" + chosenTool + "/toolInfo");
                if (toolInfo.shouldDisplay !== true || toolInfo.isLocked !== false) {
                    throw new Error("The requested tool is not an available unlocked palette tool.");
                }
                if (packet.roadDrawType !== null && toolInfo.isRoadTool !== true) {
                    throw new Error("Road draw mode requires a road tool.");
                }
            }
            if (typeof client.PostGameCommand !== "function") {
                throw new Error("The game's tool command binding is not ready.");
            }
            requireActiveSandbox(toolTarget);
            dispatched = true;
            client.PostGameCommand(chosenTool === null ? "deselecttool" : "selectTool/" + chosenTool);
            if (packet.roadDrawType !== null) {
                requireActiveSandbox(toolTarget);
                client.PostGameCommand("RoadDrawType/" + packet.roadDrawType);
            }
            var observedTool = tryData("selectedTool/toolID");
            result = {
                queued: true,
                requestedToolId: chosenTool === null ? null : Number(chosenTool),
                selectedToolId: observedTool,
                requestedRoadDrawType: packet.roadDrawType,
                selectionConfirmed: chosenTool !== null && String(observedTool) === chosenTool ? true : null
            };
            break;

        case "move-camera":
            var moveTarget = packet.sandboxClass === true ? classTarget() : packet.target;
            requireActiveSandbox(moveTarget);
            var cameraTarget = verifySandboxCity(moveTarget);
            var position = [packet.x, packet.y, packet.z];
            var rotation = packet.rotate;
            if (position.some(function (value) { return typeof value !== "number" || !isFinite(value); }) ||
                (rotation !== null && (typeof rotation !== "number" || !isFinite(rotation)))) {
                throw new Error("The camera target is not a finite numeric pose.");
            }
            if (typeof client.PostGameCommand !== "function") {
                throw new Error("The game's camera command binding is not ready.");
            }
            var cameraCommand = ["camera", "immediate", true, "move", position.join(", ")];
            if (rotation !== null) {
                cameraCommand.push("rotate", rotation);
            }
            requireActiveSandbox(cameraTarget);
            dispatched = true;
            client.PostGameCommand(cameraCommand.join("/"));
            cameraTarget.queued = true;
            cameraTarget.camera = tryData("camera");
            result = cameraTarget;
            break;

        case "world-units":
        case "world-unit":
            var world = requireActiveCity();
            if (world.regionId !== id(packet.regionId) || world.cityId !== id(packet.cityId)) {
                throw new Error("The requested Sandbox city is not the finalized active city.");
            }
            var region = regionDetails(id(packet.regionId));
            if (region.sandbox !== true && region.sandbox !== "true") {
                throw new Error("World inspection requires Sandbox.");
            }
            if (packet.op === "world-unit") {
                var reference = packet.argument;
                if (!/^(0|[1-9][0-9]{0,9}),(0|[1-9][0-9]{0,9})$/.test(reference)) {
                    throw new Error("Use an exact slot,stamp unit reference.");
                }
                var referenceParts = reference.split(",");
                if (Number(referenceParts[0]) > 2147483647 || Number(referenceParts[1]) > 4294967295) {
                    throw new Error("Unit reference exceeds its native bounds.");
                }
                result = {
                    unitRef: reference,
                    nativeUnitRef: data("units/" + reference + "/unitRef"),
                    position: data("units/" + reference + "/position"),
                    unitName: data("units/" + reference + "/unitName"),
                    propKey: data("units/" + reference + "/propKey")
                };
            } else {
                var page = packet.argument.split(",");
                if (
                    page.length !== 2 ||
                    !/^(0|[1-9][0-9]{0,5})$/.test(page[0]) ||
                    !/^[1-9][0-9]?$/.test(page[1]) ||
                    Number(page[1]) > 64
                ) {
                    throw new Error("Use a bounded unit page: offset 0..999999, limit 1..64.");
                }
                var references = listUnitRefs();
                result = {
                    regionId: world.regionId,
                    cityId: world.cityId,
                    cityUid: world.cityUid,
                    total: references.length,
                    offset: Number(page[0]),
                    unitRefs: references.slice(Number(page[0]), Number(page[0]) + Number(page[1]))
                };
            }
            break;

        case "zone-lots":
            var zoneCity = requireActiveCity();
            /** @summary Report a zoning tool's lot count, or null when the tool is not observable. */
            var zoneLots = function (toolName) {
                var observed = tryData("tools/" + String(fnv1Lower(toolName)) + "/toolZoneLots");
                return observed === undefined ? null : observed;
            };
            result = {
                regionId: zoneCity.regionId,
                cityId: zoneCity.cityId,
                cityUid: zoneCity.cityUid,
                residential: zoneLots("LotZoneResidential"),
                commercial: zoneLots("LotZoneCommercial"),
                industrial: zoneLots("LotZoneIndustrial")
            };
            break;

        case "unit-snapshot":
            var snapshotCity = requireActiveCity();
            var snapshotRefs = listUnitRefs();
            result = {
                regionId: snapshotCity.regionId,
                cityId: snapshotCity.cityId,
                cityUid: snapshotCity.cityUid,
                total: snapshotRefs.length,
                unitRefs: snapshotRefs
            };
            break;

        case "observe":
            result = observe();
            break;

        case "region-templates":
            result = data("RegionTemplates");
            break;

        case "regions":
            result = data("PlayingRegions");
            break;

        case "region-details":
            result = regionDetails(id(packet.regionId));
            break;

        case "create-sandbox-region":
            requireSinglePlayerMenu();
            var templateId = id(packet.templateId);
            var regionName = safeGameName(packet.regionName);
            var templatesReply = data("RegionTemplates");
            var templates = templatesReply && templatesReply.regionTemplates;
            var templateActive = false;
            if (templates && typeof templates === "object") {
                if (Object.prototype.toString.call(templates) === "[object Array]") {
                    for (var t = 0; t < templates.length; t++) {
                        var tEntry = templates[t];
                        if (tEntry && String(tEntry.key) === templateId && tEntry.status === "ACTIVE") {
                            templateActive = true;
                            break;
                        }
                    }
                } else {
                    for (var tKey in templates) {
                        if (Object.prototype.hasOwnProperty.call(templates, tKey)) {
                            var tMapEntry = templates[tKey];
                            if (tMapEntry && String(tMapEntry.key) === templateId && tMapEntry.status === "ACTIVE") {
                                templateActive = true;
                                break;
                            }
                        }
                    }
                }
            }
            if (!templateActive) {
                throw new Error("The requested region template is not active.");
            }
            dispatched = true;
            var created = data("CreateRegion/" + regionName + "/" + templateId + "/true");
            if (!created || !created.id) {
                throw new Error("The native region result lacks an identity; do not retry creation implicitly.");
            }
            var createdId = id(created.id);
            var createdDetails = data("GetRegionDetails/" + createdId);
            if (!createdDetails || (createdDetails.sandbox !== true && createdDetails.sandbox !== "true")) {
                throw new Error("The created region did not confirm Sandbox; inspect its identity before retrying.");
            }
            result = {
                regionId: createdId,
                regionName: regionName,
                templateId: templateId,
                sandbox: true,
                details: createdDetails
            };
            break;

        case "claim-city":
            requireSinglePlayerMenu();
            var claimRegionId = id(packet.regionId);
            var claimCityId = id(packet.cityId);
            var claimCityName = safeGameName(packet.cityName);
            var claimRegion = regionDetails(claimRegionId);
            if (String(claimRegion.id) !== claimRegionId ||
                (claimRegion.sandbox !== true && claimRegion.sandbox !== "true") ||
                Object.prototype.toString.call(claimRegion.boxes) !== "[object Array]") {
                throw new Error("Claiming a city requires an existing Sandbox region.");
            }
            var claimMatches = [];
            for (var cb = 0; cb < claimRegion.boxes.length; cb++) {
                var candidateBox = claimRegion.boxes[cb];
                if (candidateBox && String(candidateBox.id) === claimCityId) {
                    claimMatches.push(candidateBox);
                }
            }
            if (claimMatches.length !== 1) {
                throw new Error("The requested city box was not uniquely identified in the region.");
            }
            var claimBox = claimMatches[0];
            if (claimBox.isClaimed === true || claimBox.isClaimed === "true") {
                throw new Error("The city is already claimed.");
            }
            dispatched = true;
            data("CreateBox/" + claimRegionId + "/" + claimCityId + "/" + claimCityName);
            var afterRegion = regionDetails(claimRegionId);
            var afterBox = null;
            if (afterRegion && Object.prototype.toString.call(afterRegion.boxes) === "[object Array]") {
                for (var ab = 0; ab < afterRegion.boxes.length; ab++) {
                    var afterCandidate = afterRegion.boxes[ab];
                    if (afterCandidate && String(afterCandidate.id) === claimCityId) {
                        afterBox = afterCandidate;
                        break;
                    }
                }
            }
            if (!afterBox || (afterBox.isClaimed !== true && afterBox.isClaimed !== "true")) {
                throw new Error("Native claim did not confirm ownership; do not retry implicitly.");
            }
            result = {
                regionId: claimRegionId,
                cityId: claimCityId,
                cityUid: afterBox.uid !== undefined && afterBox.uid !== null ? String(afterBox.uid) : null,
                cityName: claimCityName,
                claimed: true,
                box: afterBox
            };
            break;

        case "get-build-tools":
            requireActiveCity();
            var catFilter = packet.category ? String(packet.category).toLowerCase() : "all";
            var paletteCats = tryData("sortedToolPaletteCategories/161790467") || [];
            var categoriesOut = [];
            var toolsOut = {};
            var collectCat = function (label, catKeyOrInst) {
                var inst = keyInstance(catKeyOrInst);
                if (!inst) {
                    return;
                }
                var subGroup = tryData("properties/" + keyString(catKeyOrInst) + "/203785649");
                var directTools = readCategoryTools(inst);
                var subCategories = [];
                if (subGroup !== null && subGroup !== undefined) {
                    var subList = tryData("sortedToolPaletteCategories/" + String(subGroup)) || [];
                    for (var j = 0; j < subList.length && j < 32; j++) {
                        var subInst = keyInstance(subList[j]);
                        if (subInst) {
                            var subTools = readCategoryTools(subInst);
                            subCategories.push({ subCategoryId: subInst, tools: subTools });
                            if (!toolsOut[label]) {
                                toolsOut[label] = [];
                            }
                            for (var k = 0; k < subTools.length; k++) {
                                toolsOut[label].push(subTools[k]);
                            }
                        }
                    }
                }
                if (directTools.length > 0) {
                    if (!toolsOut[label]) {
                        toolsOut[label] = [];
                    }
                    for (var m = 0; m < directTools.length; m++) {
                        toolsOut[label].push(directTools[m]);
                    }
                }
                categoriesOut.push({
                    label: label,
                    categoryId: inst,
                    directToolCount: directTools.length,
                    subCategoryCount: subCategories.length
                });
            };

            if (catFilter !== "all" && KNOWN_CATEGORY_MAP[catFilter]) {
                collectCat(catFilter, KNOWN_CATEGORY_MAP[catFilter]);
            } else {
                for (var c = 0; c < paletteCats.length && c < 32; c++) {
                    var cid = keyInstance(paletteCats[c]);
                    var label = "category_" + String(cid);
                    for (var kn in KNOWN_CATEGORY_MAP) {
                        if (
                            Object.prototype.hasOwnProperty.call(KNOWN_CATEGORY_MAP, kn) &&
                            KNOWN_CATEGORY_MAP[kn] === cid
                        ) {
                            label = kn;
                            break;
                        }
                    }
                    if (catFilter === "all" || catFilter === label || catFilter === "buildings") {
                        collectCat(label, paletteCats[c]);
                    }
                }
                if (categoriesOut.length === 0) {
                    collectCat("roads", 1577763374);
                    collectCat("zones", 831766718);
                }
            }

            result = {
                selectedToolId: tryData("selectedTool/toolID"),
                knownCategories: KNOWN_CATEGORY_MAP,
                knownZoneTools: {
                    residential: fnv1Lower("LotZoneResidential"),
                    commercial: fnv1Lower("LotZoneCommercial"),
                    industrial: fnv1Lower("LotZoneIndustrial")
                },
                bulldozerToolId: 2536567712,
                roadDrawTypes: { curvy: 0, straight: 1, grid: 2, arc: 3, circle: 4 },
                categories: categoriesOut,
                toolsByCategory: toolsOut
            };
            break;

        case "bridge-telemetry":
            var bridgeHost = window.__simoderUiHost;
            var capture = bridgeHost && bridgeHost.bridgeCapture;
            if (!capture || capture.version !== 1 || !capture.counts || !capture.records || !capture.hooks) {
                throw new Error("The active Base UI does not provide bridge telemetry version 1.");
            }
            var filter = packet.channel === null || packet.channel === undefined ? null : String(packet.channel);
            if (filter !== null && !Object.prototype.hasOwnProperty.call(capture.counts, filter)) {
                throw new Error("Unknown bridge telemetry channel.");
            }
            var telemetryRecords = [];
            for (var ti = 0; ti < capture.records.length; ti++) {
                var entry = capture.records[ti];
                if (!filter || entry.channel === filter) telemetryRecords.push(entry);
            }
            var totalObserved = 0, totalRetained = 0, totalDropped = 0, channelNames = [];
            for (var channelName in capture.counts) {
                if (Object.prototype.hasOwnProperty.call(capture.counts, channelName)) {
                    channelNames.push(channelName);
                    totalObserved += capture.counts[channelName].observed;
                    totalRetained += capture.counts[channelName].retained;
                    totalDropped += capture.counts[channelName].dropped;
                }
            }
            var clock = capture.clock || {};
            var now = Date.now();
            var currentFresh = typeof clock.clockObservedAt === "number" && now >= clock.clockObservedAt && now - clock.clockObservedAt <= 5000;
            var speedFresh = typeof clock.speedObservedAt === "number" && now >= clock.speedObservedAt && now - clock.speedObservedAt <= 5000;
            var advancing = null;
            if (currentFresh && typeof clock.previousClockSeconds === "number" && typeof clock.previousClockObservedAt === "number" &&
                now >= clock.previousClockObservedAt && now - clock.previousClockObservedAt <= 5000) {
                if (clock.gameClockSeconds !== clock.previousClockSeconds) advancing = true;
                else if (clock.clockObservedAt - clock.previousClockObservedAt >= 3000) advancing = false;
            }
            var paused = speedFresh ? clock.paused : null;
            if (paused === true && advancing === true) paused = null;
            result = {
                schemaVersion: 1,
                scope: "eawebkit-javascript-wrappers",
                channelFilter: filter,
                hooks: capture.hooks,
                channels: channelNames,
                captureQuality: { reported: totalObserved, observed: totalObserved, retained: totalRetained, dropped: totalDropped,
                    incompleteRequests: capture.pendingQueries, channels: capture.counts },
                bridgeTime: { gameClockSeconds: currentFresh ? clock.gameClockSeconds : null,
                    gameClockSource: currentFresh ? "ui_bridge.periodTimes/0" : null, advancing: advancing, paused: paused,
                    clockObservedAt: clock.clockObservedAt || null, speedObservedAt: clock.speedObservedAt || null },
                records: telemetryRecords,
                limitations: ["Only calls through successfully wrapped JavaScript bindings are observed.", "A returned call may contain an application-level error; records do not include arguments or response payloads."]
            };
            break;

        case "eval-ui-bridge":
            var method = String(packet.method || "");
            var verb = String(packet.verb || "");
            if (method !== "RequestGameData") {
                throw new Error("The automation bridge accepts read-only queries.");
            }
            if (["LatestBox", "RegionID", "ActiveCityUID", "activeBoxId", "isLoadingFinalized", "camera"].indexOf(verb) < 0) {
                throw new Error("Unrecognized game-data query. Use a named Simoder operation.");
            }
            if (verb === "camera") { requireActiveCity(); }
            result = { method: method, verb: verb, response: data(verb) };
            break;

        case "inspect-ui-tree":
            // Bounded DOM traversal. The scrui gUIManager control walk called native getters for
            // every control and blocked the game thread past its eval window, so the response never
            // left the process. document traversal stays
            // bounded and exposes the same tree as the UI Inspector's `get_dom_tree`.
            if (!window.document || typeof window.document.querySelector !== "function") {
                throw new Error("DOM querySelector is unavailable.");
            }
            var itRoot = window.document.querySelector("body");
            if (!itRoot) {
                throw new Error("document.body is unavailable.");
            }
            var itMaxDepth = Math.max(1, Math.min(8, Number(packet.maxDepth !== undefined ? packet.maxDepth : 3)));
            var itMaxNodes = Math.max(1, Math.min(300, Number(packet.maxNodes !== undefined ? packet.maxNodes : 120)));
            var itVisibleOnly = packet.visibleOnly !== false;
            var itVisited = 0;
            var itTruncated = false;
            var itWalk = function (node, depth) {
                if (!node || node.nodeType !== 1) { return null; }
                if (itVisited >= itMaxNodes) { itTruncated = true; return null; }
                var itRect = typeof node.getBoundingClientRect === "function" ? node.getBoundingClientRect() : null;
                var itVisible = itRect ? (itRect.width > 0 && itRect.height > 0) : true;
                if (itVisibleOnly && !itVisible) { return null; }
                itVisited += 1;
                var itText = String(node.textContent || "").replace(/\s+/g, " ").replace(/^\s+|\s+$/g, "").slice(0, 120);
                var itEntry = {
                    tag: String(node.tagName || "").toLowerCase(),
                    id: String(node.id || ""),
                    className: typeof node.className === "string" ? node.className : "",
                    visible: itVisible,
                    text: itText,
                    rect: itRect ? {
                        left: Math.round(itRect.left),
                        top: Math.round(itRect.top),
                        width: Math.round(itRect.width),
                        height: Math.round(itRect.height)
                    } : null,
                    childCount: node.children ? node.children.length : 0,
                    children: []
                };
                if (depth < itMaxDepth && node.children) {
                    for (var iti = 0; iti < node.children.length && itVisited < itMaxNodes; iti++) {
                        var itChild = itWalk(node.children[iti], depth + 1);
                        if (itChild) { itEntry.children.push(itChild); }
                    }
                }
                return itEntry;
            };
            var itTree = itWalk(itRoot, 0);
            result = {
                viewport: {
                    width: window.innerWidth || 0,
                    height: window.innerHeight || 0
                },
                rootSelector: "body",
                nodeCount: itVisited,
                truncated: itTruncated,
                tree: itTree
            };
            break;

        case "query-ui-dom":
            var sel = String(packet.selector || "");
            if (!sel.length || sel.length > 256) {
                throw new Error("selector must be 1..256 characters.");
            }
            if (!window.document || typeof window.document.querySelectorAll !== "function") {
                throw new Error("DOM querySelectorAll is unavailable.");
            }
            var matched = window.document.querySelectorAll(sel);
            var domLimit = Math.max(1, Math.min(100, Number(packet.limit !== undefined ? packet.limit : 32)));
            var wantStyle = packet.includeComputedStyle !== false;
            var domOut = [];
            for (var di = 0; di < matched.length && domOut.length < domLimit; di++) {
                var el = matched[di];
                var r = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : null;
                var cs = (wantStyle && typeof window.getComputedStyle === "function") ? window.getComputedStyle(el, null) : null;
                var attrs = {};
                if (el.getAttribute) {
                    var attrNames = ["data-simoder-slot", "data-simoder-view", "data-simoder-patch", "data-simoder-owner", "data-simoder-gen"];
                    for (var ai = 0; ai < attrNames.length; ai++) {
                        var av = el.getAttribute(attrNames[ai]);
                        if (av !== null && av !== undefined && av !== "") {
                            attrs[attrNames[ai]] = String(av);
                        }
                    }
                }
                domOut.push({
                    tag: el.tagName ? String(el.tagName) : "",
                    id: el.id ? String(el.id) : "",
                    className: el.className ? String(el.className) : "",
                    text: el.textContent ? String(el.textContent).replace(/\s+/g, " ").replace(/^\s+|\s+$/g, "").slice(0, 120) : "",
                    simoderAttrs: attrs,
                    rect: r ? {
                        left: Math.round(r.left),
                        top: Math.round(r.top),
                        width: Math.round(r.width),
                        height: Math.round(r.height),
                        right: Math.round(r.right),
                        bottom: Math.round(r.bottom)
                    } : null,
                    parent: el.parentNode ? {
                        tag: el.parentNode.tagName ? String(el.parentNode.tagName) : "",
                        id: el.parentNode.id ? String(el.parentNode.id) : "",
                        className: el.parentNode.className ? String(el.parentNode.className) : ""
                    } : null,
                    computedStyle: cs ? {
                        display: String(cs.display || ""),
                        position: String(cs.position || ""),
                        visibility: String(cs.visibility || ""),
                        opacity: String(cs.opacity || ""),
                        zIndex: String(cs.zIndex || ""),
                        left: String(cs.left || ""),
                        top: String(cs.top || ""),
                        width: String(cs.width || ""),
                        height: String(cs.height || ""),
                        overflow: String(cs.overflow || ""),
                        color: String(cs.color || ""),
                        fontSize: String(cs.fontSize || ""),
                        fontFamily: String(cs.fontFamily || ""),
                        fontWeight: String(cs.fontWeight || ""),
                        backgroundColor: String(cs.backgroundColor || ""),
                        backgroundImage: String(cs.backgroundImage || "").slice(0, 160),
                        border: String(cs.border || ""),
                        borderRadius: String(cs.borderRadius || "")
                    } : null
                });
            }
            result = {
                viewport: {
                    width: window.innerWidth || 0,
                    height: window.innerHeight || 0
                },
                selector: sel,
                matchedCount: matched.length,
                elements: domOut
            };
            break;

        case "simoder-ui-state":
            var docRef = window.document;
            var uiHost = window.__simoderUiHost || null;
            var styleEl = docRef && docRef.getElementById ? docRef.getElementById("simoder-ui-styles") : null;
            var slotEls = (docRef && docRef.querySelectorAll) ? docRef.querySelectorAll("[data-simoder-slot]") : [];
            var patchEls = (docRef && docRef.querySelectorAll) ? docRef.querySelectorAll("[data-simoder-patch]") : [];
            var slotList = [];
            for (var sli = 0; sli < slotEls.length; sli++) {
                var se = slotEls[sli];
                var sr = typeof se.getBoundingClientRect === "function" ? se.getBoundingClientRect() : null;
                var scs = typeof window.getComputedStyle === "function" ? window.getComputedStyle(se, null) : null;
                slotList.push({
                    id: se.id ? String(se.id) : "",
                    slot: se.getAttribute ? String(se.getAttribute("data-simoder-slot") || "") : "",
                    view: se.getAttribute ? String(se.getAttribute("data-simoder-view") || "") : "",
                    parentTag: se.parentNode && se.parentNode.tagName ? String(se.parentNode.tagName) : "",
                    parentId: se.parentNode && se.parentNode.id ? String(se.parentNode.id) : "",
                    display: scs ? String(scs.display || "") : "",
                    visibility: scs ? String(scs.visibility || "") : "",
                    opacity: scs ? String(scs.opacity || "") : "",
                    rect: sr ? { left: Math.round(sr.left), top: Math.round(sr.top), width: Math.round(sr.width), height: Math.round(sr.height) } : null,
                    childCount: se.childNodes ? se.childNodes.length : 0
                });
            }
            var patchList = [];
            for (var pli = 0; pli < patchEls.length; pli++) {
                var pe = patchEls[pli];
                var pr = typeof pe.getBoundingClientRect === "function" ? pe.getBoundingClientRect() : null;
                patchList.push({
                    id: pe.id ? String(pe.id) : "",
                    patchId: pe.getAttribute ? String(pe.getAttribute("data-simoder-patch") || "") : "",
                    ownerModId: pe.getAttribute ? String(pe.getAttribute("data-simoder-owner") || "") : "",
                    ownerGeneration: pe.getAttribute ? String(pe.getAttribute("data-simoder-gen") || "") : "",
                    rect: pr ? { left: Math.round(pr.left), top: Math.round(pr.top), width: Math.round(pr.width), height: Math.round(pr.height) } : null,
                    text: pe.textContent ? String(pe.textContent).replace(/\s+/g, " ").replace(/^\s+|\s+$/g, "").slice(0, 120) : ""
                });
            }
            result = {
                viewport: {
                    width: window.innerWidth || 0,
                    height: window.innerHeight || 0
                },
                observation: observe(),
                uiHost: uiHost ? {
                    revision: uiHost.revision,
                    reloadGen: uiHost.reloadGen,
                    lastPhase: uiHost.lastPhase,
                    queuedEvents: uiHost.events ? uiHost.events.length : 0,
                    consoleLogHooked: !!uiHost.consoleLogHooked,
                    clientBridgeHooked: !!uiHost.clientBridgeHooked,
                    activeRegionContext: uiHost.activeRegionContext || null
                } : null,
                stylesInjected: !!styleEl,
                styleLength: styleEl && styleEl.textContent ? styleEl.textContent.length : 0,
                slots: slotList,
                patches: patchList
            };
            break;

        default:
            throw new Error("Unsupported native session operation.");
        }

        return JSON.stringify({ ok: true, operation: packet.op, result: result });
    } catch (error) {
        return JSON.stringify({
            ok: false,
            dispatched: dispatched,
            error: String(error && error.message ? error.message : error)
        });
    }
})
