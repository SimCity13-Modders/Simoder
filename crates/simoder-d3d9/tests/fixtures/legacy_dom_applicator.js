(function(packetText) {
  "use strict";
  var __modules = {
  "./anchors/control-target": function(exports, module, require) {
"use strict";
/**
 * Tier-2 anchor resolution (`control:<id>`, `selector:<css>`, `patch:<id>`) and
 * reversible `modify_props` mutations on existing game controls.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.resolvePatchTarget = resolvePatchTarget;
exports.applyModifyProps = applyModifyProps;
var scrui_adapter_1 = require("../scrui-adapter");
function resolvePatchTarget(doc, targetSpec) {
    if (!targetSpec || typeof targetSpec !== "string") {
        return { element: null, control: null };
    }
    if (targetSpec.indexOf("control:") === 0) {
        var rawId = Number(targetSpec.slice(8));
        var mgr = (0, scrui_adapter_1.getUiManager)();
        if (!isNaN(rawId) && mgr && typeof mgr.FindControlByID === "function") {
            var ctrl = mgr.FindControlByID(rawId);
            if (ctrl && ctrl.mRootElement) {
                return { element: ctrl.mRootElement, control: ctrl };
            }
        }
        return { element: null, control: null };
    }
    if (targetSpec.indexOf("selector:") === 0 && doc.querySelector) {
        var sel = targetSpec.slice(9);
        try {
            var found = doc.querySelector(sel);
            return { element: found, control: found ? found.mControl || null : null };
        }
        catch (_e) {
            return { element: null, control: null };
        }
    }
    if (doc.querySelector) {
        var clean = targetSpec.replace(/[^A-Za-z0-9_.-]/g, "");
        var el = doc.querySelector("[data-simoder-target='" + clean + "']");
        return { element: el, control: null };
    }
    return { element: null, control: null };
}
function applyModifyProps(target, node) {
    var el = target.element;
    if (!el || !node) {
        return;
    }
    if (typeof node.visible === "boolean" && el.style) {
        el.style.display = node.visible ? "" : "none";
    }
    if (typeof node.disabled === "boolean") {
        el.disabled = node.disabled;
    }
    if (typeof node.label === "string" && el.textContent !== undefined) {
        el.textContent = node.label;
    }
    else if (typeof node.text === "string" && el.textContent !== undefined) {
        el.textContent = node.text;
    }
    if (typeof node.className === "string" && node.className.length > 0) {
        var safe = node.className.replace(/[^A-Za-z0-9 _-]/g, "").slice(0, 256);
        if (safe && String(el.className || "").indexOf(safe) === -1) {
            el.className = (el.className ? el.className + " " : "") + safe;
        }
    }
}
  },
  "./anchors/escape-menu": function(exports, module, require) {
"use strict";
/**
 * In-game Escape/Options menu anchoring (`ingame.options`) cloning the native Settings button.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.removeVanillaEscButton = removeVanillaEscButton;
exports.findInGameEscapeMenu = findInGameEscapeMenu;
exports.mountVanillaEscButton = mountVanillaEscButton;
var scrui_adapter_1 = require("../scrui-adapter");
var vanilla_clone_1 = require("./vanilla-clone");
function removeVanillaEscButton(doc) {
    var existing = doc.getElementById("simoder-esc-vanilla-mods");
    if (existing && existing.parentNode) {
        existing.parentNode.removeChild(existing);
    }
}
function hasPanelStyle(ctrl) {
    if (!ctrl) {
        return false;
    }
    var cls = ctrl.mRootElement && ctrl.mRootElement.className ? String(ctrl.mRootElement.className) : "";
    if (cls.indexOf("Panel_flatFill_Bottom") !== -1) {
        return true;
    }
    if (ctrl.mStyleList && ctrl.mStyleList.length) {
        for (var si = 0; si < ctrl.mStyleList.length; si += 1) {
            if (ctrl.mStyleList[si] && String(ctrl.mStyleList[si]).indexOf("Panel_flatFill_Bottom") !== -1) {
                return true;
            }
        }
    }
    return false;
}
function findInGameEscapeMenu() {
    var sim = window.simcity;
    if (!sim) {
        return null;
    }
    var mgr = (0, scrui_adapter_1.getUiManager)();
    if (!mgr || typeof mgr.FindControlByID !== "function") {
        return null;
    }
    var menuCtrl = mgr.FindControlByID(sim.kWinIDMainMenu || 185362957);
    if (!(0, vanilla_clone_1.isCtrlVisible)(menuCtrl) || !menuCtrl.mRootElement) {
        return null;
    }
    if (typeof sim.IsOptionMenuVisible === "function" && !sim.IsOptionMenuVisible()) {
        return null;
    }
    var panelCtrl = null;
    var mc = menuCtrl.mChildren || [];
    for (var i = 0; i < mc.length; i += 1) {
        if ((0, vanilla_clone_1.isCtrlVisible)(mc[i]) &&
            mc[i].mRootElement &&
            hasPanelStyle(mc[i]) &&
            typeof mc[i].mWidth === "number" &&
            typeof mc[i].mHeight === "number" &&
            mc[i].mWidth >= 200 &&
            mc[i].mWidth <= 800 &&
            mc[i].mHeight >= 120) {
            panelCtrl = mc[i];
            break;
        }
    }
    if (!panelCtrl) {
        return null;
    }
    var buttons = [];
    var collectButtons = function (ctrl) {
        if (!ctrl || !(0, vanilla_clone_1.isCtrlVisible)(ctrl)) {
            return;
        }
        if (ctrl.mRootElement && !(0, vanilla_clone_1.isSimoderNode)(ctrl.mRootElement)) {
            var cls = ctrl.mRootElement.className ? String(ctrl.mRootElement.className) : "";
            if (cls.indexOf("cButton") !== -1 &&
                typeof ctrl.mWidth === "number" &&
                typeof ctrl.mHeight === "number" &&
                ctrl.mWidth >= 120 &&
                ctrl.mHeight >= 20 &&
                ctrl.mHeight <= 64) {
                buttons.push({ ctrl: ctrl, pos: (0, vanilla_clone_1.getCtrlLocalPos)(ctrl) });
            }
        }
        if (ctrl.mChildren && ctrl.mChildren.length) {
            for (var ci = 0; ci < ctrl.mChildren.length; ci += 1) {
                collectButtons(ctrl.mChildren[ci]);
            }
        }
    };
    collectButtons(panelCtrl);
    if (!buttons.length) {
        return null;
    }
    var settingsCtrl = mgr.FindControlByID(212665064);
    if (!settingsCtrl || !(0, vanilla_clone_1.isCtrlVisible)(settingsCtrl) || !settingsCtrl.mRootElement || !(0, vanilla_clone_1.containsCtrl)(panelCtrl, settingsCtrl)) {
        var topmost = buttons[0];
        for (var i = 1; i < buttons.length; i += 1) {
            if (buttons[i].pos[1] < topmost.pos[1]) {
                topmost = buttons[i];
            }
        }
        settingsCtrl = topmost.ctrl;
    }
    var topGroupCtrl = settingsCtrl.mParentControl || panelCtrl;
    var settingsPos = (0, vanilla_clone_1.getCtrlLocalPos)(settingsCtrl);
    var nextBelowY = null;
    for (var i = 0; i < buttons.length; i += 1) {
        if (buttons[i].ctrl === settingsCtrl) {
            continue;
        }
        if (topGroupCtrl !== panelCtrl && !(0, vanilla_clone_1.containsCtrl)(topGroupCtrl, buttons[i].ctrl)) {
            continue;
        }
        if (Math.abs(buttons[i].pos[0] - settingsPos[0]) <= 8 && buttons[i].pos[1] > settingsPos[1] + 4) {
            if (nextBelowY === null || buttons[i].pos[1] < nextBelowY) {
                nextBelowY = buttons[i].pos[1];
            }
        }
    }
    var pitch = Math.round(settingsCtrl.mHeight + 6);
    if (nextBelowY !== null) {
        var diff = Math.round(nextBelowY - settingsPos[1]);
        if (diff >= 28 && diff <= 64) {
            pitch = diff;
        }
    }
    return {
        panelCtrl: panelCtrl,
        topGroupCtrl: topGroupCtrl,
        templateBtn: settingsCtrl,
        pitch: pitch,
        width: settingsCtrl.mWidth,
        height: settingsCtrl.mHeight,
    };
}
function mountVanillaEscButton(doc, container, esc) {
    if (!container || !esc || !esc.panelCtrl || !esc.panelCtrl.mRootElement || !esc.templateBtn || !esc.templateBtn.mRootElement || !container.querySelector) {
        removeVanillaEscButton(doc);
        if (container && container.style) {
            container.style.display = "none";
        }
        return false;
    }
    var btn = container.querySelector(".simoder-btn");
    if (!btn) {
        removeVanillaEscButton(doc);
        container.style.display = "none";
        return false;
    }
    var setCtrlTop = function (ctrl, targetTop) {
        if (!ctrl) {
            return;
        }
        var curTop = Number(ctrl.mTop || 0);
        if (Math.abs(curTop - targetTop) <= 0.5) {
            return;
        }
        if (typeof ctrl.SetPosition === "function") {
            ctrl.SetPosition(ctrl.mLeft, targetTop, ctrl.mWidth, ctrl.mHeight);
        }
        else if (typeof ctrl.SetTop === "function") {
            ctrl.SetTop(targetTop);
        }
    };
    if (typeof esc.templateBtn.__simoderOrigTop !== "number") {
        esc.templateBtn.__simoderOrigTop = Number(esc.templateBtn.mTop || 0);
    }
    var settingsOrigTop = esc.templateBtn.__simoderOrigTop;
    var mountHostCtrl = esc.panelCtrl;
    var cloneLeft = Math.round(Number(esc.templateBtn.mLeft || 0) * 10) / 10;
    var cloneTop = Math.round((settingsOrigTop + esc.pitch) * 10) / 10;
    if (esc.topGroupCtrl && esc.topGroupCtrl !== esc.panelCtrl && esc.topGroupCtrl.mRootElement) {
        mountHostCtrl = esc.topGroupCtrl;
        if (typeof esc.topGroupCtrl.__simoderOrigTop !== "number") {
            esc.topGroupCtrl.__simoderOrigTop = Number(esc.topGroupCtrl.mTop || 0);
        }
        if (typeof esc.topGroupCtrl.__simoderOrigHeight !== "number") {
            esc.topGroupCtrl.__simoderOrigHeight = Number(esc.topGroupCtrl.mHeight || 0);
        }
        var topGroupOrigTop = esc.topGroupCtrl.__simoderOrigTop;
        var topGroupOrigHeight = esc.topGroupCtrl.__simoderOrigHeight;
        var gKids = esc.topGroupCtrl.mChildren || [];
        for (var gi = 0; gi < gKids.length; gi += 1) {
            var gCh = gKids[gi];
            if (!gCh || gCh === esc.templateBtn || (gCh.mRootElement && (0, vanilla_clone_1.isSimoderNode)(gCh.mRootElement))) {
                continue;
            }
            if (typeof gCh.__simoderOrigTop !== "number") {
                gCh.__simoderOrigTop = Number(gCh.mTop || 0);
            }
            var gOrigTop = gCh.__simoderOrigTop;
            if (gOrigTop > settingsOrigTop + 1) {
                setCtrlTop(gCh, gOrigTop + esc.pitch);
            }
        }
        var targetTopGroupHeight = Math.round(topGroupOrigHeight + esc.pitch);
        if (typeof esc.topGroupCtrl.SetHeight === "function" &&
            typeof esc.topGroupCtrl.mHeight === "number" &&
            Math.abs(esc.topGroupCtrl.mHeight - targetTopGroupHeight) > 1) {
            esc.topGroupCtrl.SetHeight(targetTopGroupHeight);
        }
        var thresholdY = topGroupOrigTop + topGroupOrigHeight - 4;
        var pKids = esc.panelCtrl.mChildren || [];
        var maxPanelBottom = topGroupOrigTop + targetTopGroupHeight;
        for (var pi = 0; pi < pKids.length; pi += 1) {
            var pCh = pKids[pi];
            if (!pCh || pCh === esc.topGroupCtrl || (pCh.mRootElement && (0, vanilla_clone_1.isSimoderNode)(pCh.mRootElement))) {
                continue;
            }
            if (typeof pCh.__simoderOrigTop !== "number") {
                pCh.__simoderOrigTop = Number(pCh.mTop || 0);
            }
            var pOrigTop = pCh.__simoderOrigTop;
            var pTargetTop = pOrigTop >= thresholdY ? pOrigTop + esc.pitch : pOrigTop;
            if (pOrigTop >= thresholdY) {
                setCtrlTop(pCh, pTargetTop);
            }
            if (pCh.mIsVisible !== false && typeof pCh.mHeight === "number") {
                var pBottom = pTargetTop + pCh.mHeight;
                if (pBottom > maxPanelBottom) {
                    maxPanelBottom = pBottom;
                }
            }
        }
        var targetPanelHeight = Math.round(maxPanelBottom);
        if (typeof esc.panelCtrl.SetHeight === "function" &&
            typeof esc.panelCtrl.mHeight === "number" &&
            Math.abs(esc.panelCtrl.mHeight - targetPanelHeight) > 1) {
            esc.panelCtrl.SetHeight(targetPanelHeight);
        }
    }
    var lblInfo = (0, vanilla_clone_1.extractTriggerLabelAndBadge)(btn, "Mods");
    var labelText = lblInfo.label;
    var badgeText = lblInfo.badge;
    var parentEl = mountHostCtrl.mRootElement;
    var clone = doc.getElementById("simoder-esc-vanilla-mods");
    if (!clone ||
        clone.parentNode !== parentEl ||
        clone.getAttribute("data-simoder-vanilla-label") !== labelText ||
        clone.getAttribute("data-simoder-vanilla-badge") !== badgeText) {
        removeVanillaEscButton(doc);
        clone = esc.templateBtn.mRootElement.cloneNode(true);
        (0, vanilla_clone_1.populateVanillaCloneContent)(doc, clone, labelText, badgeText);
        clone.id = "simoder-esc-vanilla-mods";
        clone.setAttribute("data-simoder-slot", "esc.vanilla.clone");
        clone.setAttribute("data-simoder-vanilla-label", labelText);
        clone.setAttribute("data-simoder-vanilla-badge", badgeText);
        parentEl.appendChild(clone);
    }
    if (clone.style) {
        var tplStyle = (esc.templateBtn.mRootElement && esc.templateBtn.mRootElement.style) || {};
        clone.__simoderBaseZIndex = "10";
        clone.style.position = "absolute";
        clone.style.left = cloneLeft + "px";
        clone.style.top = cloneTop + "px";
        clone.style.right = "auto";
        clone.style.bottom = "auto";
        clone.style.width = Math.round(esc.width) + "px";
        clone.style.height = Math.round(esc.height) + "px";
        clone.style.cursor = tplStyle.cursor || "";
        clone.style.pointerEvents = "auto";
        clone.style.visibility = "visible";
        clone.style.opacity = "1";
        if (!(clone.__simoderCurScale > 1.002)) {
            clone.style.zIndex = "10";
        }
        if (!clone.style.display || clone.style.display === "none") {
            clone.style.display = "inline";
        }
    }
    (0, vanilla_clone_1.bindVanillaButtonClone)(clone, esc.templateBtn, btn, true);
    container.style.display = "none";
    return true;
}
  },
  "./anchors/launcher": function(exports, module, require) {
"use strict";
/**
 * Anchors the `launcher.menu` slot beside the native "View Updates" footer link
 * without overlapping the green progress bar.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.positionLauncherSlot = positionLauncherSlot;
var vanilla_clone_1 = require("./vanilla-clone");
function positionLauncherSlot(doc, container) {
    if (!doc.getElementsByTagName || !container.style) {
        return;
    }
    container.style.display = "block";
    var viewH = window.innerHeight || (doc.documentElement && doc.documentElement.clientHeight) || 720;
    var viewW = window.innerWidth || (doc.documentElement && doc.documentElement.clientWidth) || 1280;
    var tags = ["a", "button", "div", "span"];
    var bestRect = null;
    var bestEl = null;
    for (var t = 0; t < tags.length; t += 1) {
        var els = doc.getElementsByTagName(tags[t]);
        for (var i = 0; i < els.length; i += 1) {
            var el = els[i];
            if ((0, vanilla_clone_1.isSimoderNode)(el) || typeof el.getBoundingClientRect !== "function") {
                continue;
            }
            var rect = el.getBoundingClientRect();
            if (!rect || rect.width < 40 || rect.width > 260 || rect.height < 10 || rect.height > 44) {
                continue;
            }
            if (rect.top < viewH * 0.84 || rect.left < viewW * 0.14 || rect.right > viewW * 0.55) {
                continue;
            }
            var txt = el.textContent ? String(el.textContent).replace(/^\s+|\s+$/g, "") : "";
            if (txt.length === 0 || txt.length > 48 || txt.indexOf("2013") !== -1) {
                continue;
            }
            var lower = txt.toLowerCase();
            if (lower.indexOf("update") !== -1 || lower.indexOf("aktualiz") !== -1 || el.tagName === "A") {
                bestRect = rect;
                bestEl = el;
                break;
            }
            if (!bestRect || rect.top > bestRect.top) {
                bestRect = rect;
                bestEl = el;
            }
        }
        if (bestEl && bestEl.tagName === "A") {
            break;
        }
    }
    if (bestRect) {
        var targetLeft = Math.round(bestRect.right + 18);
        var maxRight = Math.round(viewW - 265);
        if (targetLeft > maxRight) {
            targetLeft = maxRight;
        }
        if (targetLeft < 180) {
            targetLeft = 180;
        }
        var itemHeight = container.firstElementChild ? container.firstElementChild.offsetHeight : 22;
        var targetTop = itemHeight > bestRect.height
            ? Math.max(0, Math.round(bestRect.top - itemHeight - 48))
            : Math.round(bestRect.top + (bestRect.height - itemHeight) / 2);
        var hostParent = bestEl ? (bestEl.offsetParent || bestEl.parentNode) : null;
        if (hostParent && hostParent !== doc.body && hostParent !== doc.documentElement && typeof hostParent.getBoundingClientRect === "function") {
            if (container.parentNode !== hostParent) {
                hostParent.appendChild(container);
            }
            var pRect = hostParent.getBoundingClientRect();
            container.style.position = "absolute";
            container.style.zIndex = "5";
            container.style.left = Math.round(targetLeft - pRect.left) + "px";
            container.style.right = "auto";
            container.style.top = Math.round(targetTop - pRect.top) + "px";
            container.style.bottom = "auto";
        }
        else {
            container.style.position = "fixed";
            container.style.zIndex = "10";
            container.style.left = targetLeft + "px";
            container.style.right = "auto";
            container.style.top = targetTop + "px";
            container.style.bottom = "auto";
        }
    }
}
  },
  "./anchors/main-menu-hub": function(exports, module, require) {
"use strict";
/**
 * Main Menu Hub column anchoring (`MODS` below `PLAY`) and 60fps `scrui.cAnimation`
 * synchronization so injected buttons slide out smoothly with the native mode panel.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.removeVanillaHubButton = removeVanillaHubButton;
exports.findMainMenuHubColumn = findMainMenuHubColumn;
exports.installHubAnimationHook = installHubAnimationHook;
exports.mountVanillaHubButton = mountVanillaHubButton;
exports.positionMainMenuSlot = positionMainMenuSlot;
var scrui_adapter_1 = require("../scrui-adapter");
var vanilla_clone_1 = require("./vanilla-clone");
var HUB_ANIMATION_IDS = [241354926, 244749562, 253643031, 267879713, 267897006];
function removeVanillaHubButton(doc) {
    var existing = doc.getElementById("simoder-hub-vanilla-mods");
    if (existing && existing.parentNode) {
        existing.parentNode.removeChild(existing);
    }
}
function readPlayTypography(ctrl) {
    if (!ctrl || !ctrl.mRootElement || typeof window.getComputedStyle !== "function") {
        return null;
    }
    var textEl = ctrl.mTextElement || null;
    if (!textEl && ctrl.mRootElement.getElementsByTagName) {
        var kids = ctrl.mRootElement.getElementsByTagName("*");
        for (var ki = 0; ki < kids.length; ki += 1) {
            if (kids[ki] && kids[ki].textContent && String(kids[ki].textContent).replace(/^\s+|\s+$/g, "").length > 0) {
                textEl = kids[ki];
                break;
            }
        }
    }
    if (!textEl) {
        textEl = ctrl.mRootElement;
    }
    try {
        var cs = window.getComputedStyle(textEl, null);
        if (!cs) {
            return null;
        }
        return {
            fontFamily: cs.fontFamily || "",
            fontSize: cs.fontSize || "",
            fontWeight: cs.fontWeight || "",
            color: cs.color || "",
        };
    }
    catch (_e) {
        return null;
    }
}
function findMainMenuHubColumn(doc) {
    var viewH = window.innerHeight || (doc.documentElement && doc.documentElement.clientHeight) || 720;
    var viewW = window.innerWidth || (doc.documentElement && doc.documentElement.clientWidth) || 1280;
    var mgr = (0, scrui_adapter_1.getUiManager)();
    if (mgr && typeof mgr.FindControlByID === "function") {
        var playCtrl_1 = mgr.FindControlByID(237051648);
        if (playCtrl_1 &&
            (0, vanilla_clone_1.isCtrlVisible)(playCtrl_1) &&
            playCtrl_1.mRootElement &&
            typeof playCtrl_1.mWidth === "number" &&
            typeof playCtrl_1.mHeight === "number" &&
            playCtrl_1.mWidth >= 100 &&
            playCtrl_1.mHeight >= 20 &&
            typeof playCtrl_1.mRootElement.getBoundingClientRect === "function") {
            var playRect = playCtrl_1.mRootElement.getBoundingClientRect();
            if (playRect &&
                playRect.width >= 100 &&
                playRect.height >= 20 &&
                playRect.left >= 0 &&
                playRect.top >= 0 &&
                playRect.right <= viewW &&
                playRect.bottom <= viewH) {
                var playPos_1 = (0, vanilla_clone_1.getCtrlLocalPos)(playCtrl_1);
                var resumeCtrl_1 = mgr.FindControlByID(237051575);
                var resumePos = null;
                var localPitch = Math.round(playCtrl_1.mHeight + 8);
                if (resumeCtrl_1 && (0, vanilla_clone_1.isCtrlVisible)(resumeCtrl_1) && resumeCtrl_1.mRootElement && typeof resumeCtrl_1.mHeight === "number") {
                    resumePos = (0, vanilla_clone_1.getCtrlLocalPos)(resumeCtrl_1);
                    if (playPos_1[1] > resumePos[1]) {
                        localPitch = Math.max(24, Math.min(140, Math.round(playPos_1[1] - resumePos[1])));
                    }
                }
                var hubCtrl = mgr.FindControlByID(241896001);
                var walkRoot = hubCtrl || playCtrl_1.mParentControl;
                var panels_1 = [];
                var playCenterX_1 = playPos_1[0] + playCtrl_1.mWidth * 0.5;
                var seenCtrls_1 = [];
                var alreadySeen_1 = function (c) {
                    for (var si = 0; si < seenCtrls_1.length; si += 1) {
                        if (seenCtrls_1[si] === c) {
                            return true;
                        }
                    }
                    return false;
                };
                var collectPanels_1 = function (ctrl) {
                    if (!ctrl || !(0, vanilla_clone_1.isCtrlVisible)(ctrl) || alreadySeen_1(ctrl)) {
                        return;
                    }
                    seenCtrls_1.push(ctrl);
                    if (ctrl === playCtrl_1 || ctrl === resumeCtrl_1 || (0, vanilla_clone_1.containsCtrl)(playCtrl_1, ctrl) || (resumeCtrl_1 && (0, vanilla_clone_1.containsCtrl)(resumeCtrl_1, ctrl))) {
                        return;
                    }
                    if (ctrl.mRootElement && typeof ctrl.mWidth === "number" && typeof ctrl.mHeight === "number" && ctrl.mWidth > 0 && ctrl.mHeight > 0) {
                        var cPos = (0, vanilla_clone_1.getCtrlLocalPos)(ctrl);
                        var ctrlCenterX = cPos[0] + ctrl.mWidth * 0.5;
                        if (Math.abs(ctrlCenterX - playCenterX_1) <= 40 &&
                            ctrl.mWidth >= playCtrl_1.mWidth * 0.75 &&
                            ctrl.mWidth <= playCtrl_1.mWidth + 140 &&
                            cPos[1] <= playPos_1[1] + 20 &&
                            cPos[1] + ctrl.mHeight >= playPos_1[1] + playCtrl_1.mHeight - 20 &&
                            ctrl.mHeight >= playCtrl_1.mHeight * 1.4 &&
                            ctrl.mHeight <= playCtrl_1.mHeight * 6) {
                            panels_1.push(ctrl);
                        }
                    }
                    if (ctrl.mChildren && ctrl.mChildren.length) {
                        for (var ci = 0; ci < ctrl.mChildren.length; ci += 1) {
                            collectPanels_1(ctrl.mChildren[ci]);
                        }
                    }
                };
                collectPanels_1(walkRoot);
                if (playCtrl_1.mParentControl && playCtrl_1.mParentControl !== walkRoot) {
                    collectPanels_1(playCtrl_1.mParentControl);
                }
                return {
                    rect: playRect,
                    playPos: playPos_1,
                    resumePos: resumePos,
                    localPitch: localPitch,
                    typography: readPlayTypography(playCtrl_1),
                    playCtrl: playCtrl_1,
                    resumeCtrl: resumeCtrl_1,
                    panels: panels_1,
                    viewW: viewW,
                    viewH: viewH,
                };
            }
        }
    }
    if (!doc.getElementsByTagName) {
        return null;
    }
    var all = doc.getElementsByTagName("*");
    var bestRect = null;
    for (var i = 0; i < all.length; i += 1) {
        var el = all[i];
        if ((0, vanilla_clone_1.isSimoderNode)(el) || typeof el.getBoundingClientRect !== "function") {
            continue;
        }
        var bg = el.style && el.style.backgroundImage ? String(el.style.backgroundImage) : "";
        if (!bg && typeof window.getComputedStyle === "function") {
            try {
                bg = String(window.getComputedStyle(el, null).backgroundImage || "");
            }
            catch (_e) { }
        }
        var src = el.src ? String(el.src) : "";
        if (bg.indexOf("Button_HUB_Main") === -1 && src.indexOf("Button_HUB_Main") === -1) {
            continue;
        }
        var rect = el.getBoundingClientRect();
        if (!rect || rect.width < 140 || rect.height < 20 || rect.top < 0 || rect.bottom > viewH - 20 || rect.left > viewW * 0.5) {
            continue;
        }
        if (!bestRect || rect.bottom > bestRect.bottom) {
            bestRect = rect;
        }
    }
    return bestRect
        ? {
            rect: bestRect,
            playPos: null,
            resumePos: null,
            localPitch: Math.round(bestRect.height + 8),
            typography: null,
            playCtrl: null,
            resumeCtrl: null,
            panels: [],
            viewW: viewW,
            viewH: viewH,
        }
        : null;
}
function getActiveHubAnimation() {
    var sim = window.simcity;
    if (sim && sim.gHubUIHandler && typeof sim.gHubUIHandler.GetAnimation === "function") {
        try {
            return sim.gHubUIHandler.GetAnimation();
        }
        catch (_e) { }
    }
    return null;
}
function patchHubPanelKeyframes(hub) {
    var driven = {};
    if (!hub.panels || !hub.panels.length || !hub.playCtrl) {
        return driven;
    }
    var sim = window.simcity;
    var mgr = (0, scrui_adapter_1.getUiManager)();
    var isHubPanel = function (ctrl) {
        for (var i = 0; i < hub.panels.length; i += 1) {
            if (hub.panels[i] === ctrl) {
                return true;
            }
        }
        return false;
    };
    for (var ai = 0; ai < HUB_ANIMATION_IDS.length; ai += 1) {
        var animId = HUB_ANIMATION_IDS[ai];
        var anim = null;
        try {
            if (sim && sim.gHubUIHandler && typeof sim.gHubUIHandler.FindAnimationByID === "function") {
                anim = sim.gHubUIHandler.FindAnimationByID(animId);
            }
            else if (mgr && typeof mgr.FindAnimationByID === "function") {
                anim = mgr.FindAnimationByID(animId);
            }
        }
        catch (_e) { }
        if (!anim || !anim.mControlTimelines) {
            continue;
        }
        for (var ti = 0; ti < anim.mControlTimelines.length; ti += 1) {
            var tl = anim.mControlTimelines[ti];
            if (!tl || !tl.mPropertyTimelines) {
                continue;
            }
            for (var pi = 0; pi < tl.mPropertyTimelines.length; pi += 1) {
                var pt = tl.mPropertyTimelines[pi];
                if (!pt || !pt.mKeyFrames || !pt.mKeyFrames.length) {
                    continue;
                }
                var targetCtrl = tl.mAnimatedControl;
                if (typeof pt.IsExposedProperty === "function" && pt.IsExposedProperty() && typeof pt.GetExposedProperty === "function") {
                    try {
                        var exp = pt.GetExposedProperty();
                        if (exp && exp.mControl) {
                            targetCtrl = exp.mControl;
                        }
                    }
                    catch (_e) { }
                }
                if (!targetCtrl || !isHubPanel(targetCtrl)) {
                    continue;
                }
                var propName = pt.mPropertyData && pt.mPropertyData.mName ? String(pt.mPropertyData.mName).toLowerCase() : "";
                if (pt.mPropertyID !== "height" && propName.indexOf("height") === -1) {
                    continue;
                }
                if (typeof targetCtrl.mControlID === "number") {
                    driven[targetCtrl.mControlID] = true;
                }
                for (var ki = 0; ki < pt.mKeyFrames.length; ki += 1) {
                    var kf = pt.mKeyFrames[ki];
                    if (!kf || typeof kf.mValue !== "number") {
                        continue;
                    }
                    if (typeof kf.__simoderOrigHeight !== "number") {
                        kf.__simoderOrigHeight = kf.mValue;
                    }
                    if (kf.__simoderOrigHeight >= hub.playCtrl.mHeight * 1.4) {
                        kf.mValue = kf.__simoderOrigHeight + hub.localPitch;
                    }
                }
            }
        }
    }
    return driven;
}
function expandHubPanels(hub, animProg, isPlaying, drivenPanels) {
    if (!hub.panels || !hub.panels.length || !hub.playCtrl || !hub.playPos) {
        return;
    }
    var origPlayTop = hub.playCtrl.mTop;
    var origPlayHeight = hub.playCtrl.mHeight;
    var origResumeTop = hub.resumeCtrl ? hub.resumeCtrl.mTop : null;
    var origResumeHeight = hub.resumeCtrl ? hub.resumeCtrl.mHeight : null;
    var pitchScaled = isPlaying ? Math.round(hub.localPitch * animProg) : hub.localPitch;
    var modsBottomY = hub.playPos[1] + pitchScaled + hub.playCtrl.mHeight;
    var containsPanel = function (candidate) {
        for (var j = 0; j < hub.panels.length; j += 1) {
            if (hub.panels[j] === candidate) {
                return true;
            }
        }
        return false;
    };
    for (var pi = 0; pi < hub.panels.length; pi += 1) {
        var pCtrl = hub.panels[pi];
        if (!pCtrl || typeof pCtrl.SetHeight !== "function" || typeof pCtrl.mHeight !== "number") {
            continue;
        }
        if (isPlaying && typeof pCtrl.mControlID === "number" && drivenPanels[pCtrl.mControlID]) {
            continue;
        }
        var vPin = pCtrl.mVerticalPinType;
        if (pCtrl.mParentControl && containsPanel(pCtrl.mParentControl) && (vPin === 2 || vPin === 4 || vPin === 5)) {
            continue;
        }
        var targetHeight = void 0;
        if (pCtrl.mControlID === 241896001) {
            targetHeight = Math.round(hub.playCtrl.mTop + pitchScaled + hub.playCtrl.mHeight);
        }
        else {
            var pPos = (0, vanilla_clone_1.getCtrlLocalPos)(pCtrl);
            targetHeight = Math.round(modsBottomY - pPos[1] - 7);
        }
        if (targetHeight > 0 && Math.abs(pCtrl.mHeight - targetHeight) > 1) {
            pCtrl.SetHeight(targetHeight);
        }
    }
    if (typeof hub.playCtrl.SetPosition === "function" &&
        typeof origPlayTop === "number" &&
        typeof origPlayHeight === "number" &&
        (hub.playCtrl.mTop !== origPlayTop || hub.playCtrl.mHeight !== origPlayHeight)) {
        hub.playCtrl.SetPosition(hub.playCtrl.mLeft, origPlayTop, hub.playCtrl.mWidth, origPlayHeight);
    }
    if (hub.resumeCtrl &&
        typeof hub.resumeCtrl.SetPosition === "function" &&
        typeof origResumeTop === "number" &&
        typeof origResumeHeight === "number" &&
        (hub.resumeCtrl.mTop !== origResumeTop || hub.resumeCtrl.mHeight !== origResumeHeight)) {
        hub.resumeCtrl.SetPosition(hub.resumeCtrl.mLeft, origResumeTop, hub.resumeCtrl.mWidth, origResumeHeight);
    }
}
function syncCloneToHubFrame(doc, clone, hub) {
    if (!clone || !clone.style || !hub.playCtrl || !hub.playCtrl.mRootElement) {
        return;
    }
    var playEl = hub.playCtrl.mRootElement;
    var playStyle = playEl.style || {};
    var playTop = parseFloat(playStyle.top);
    if (isNaN(playTop)) {
        playTop = Number(hub.playCtrl.mTop || 0);
    }
    var hubAnim = getActiveHubAnimation();
    var isPlaying = !!(hubAnim && typeof hubAnim.IsPlaying === "function" && hubAnim.IsPlaying());
    var animProg = 1;
    if (isPlaying) {
        var dur = typeof hubAnim.GetDurationMS === "function" ? Number(hubAnim.GetDurationMS() || 0) : 0;
        animProg = dur > 0 ? Math.max(0, Math.min(1, Number(hubAnim.mCurrentTimeMS || 0) / dur)) : 1;
    }
    var drivenPanels = patchHubPanelKeyframes(hub);
    expandHubPanels(hub, animProg, isPlaying, drivenPanels);
    var pitchNow = hub.localPitch;
    if (isPlaying) {
        if (hub.resumeCtrl && (0, vanilla_clone_1.isCtrlVisible)(hub.resumeCtrl) && playTop > Number(hub.resumeCtrl.mTop || 0) + 2) {
            pitchNow = Math.min(hub.localPitch, Math.max(0, playTop - Number(hub.resumeCtrl.mTop || 0)));
        }
        else {
            pitchNow = Math.round(hub.localPitch * animProg);
        }
    }
    var cloneTop = Math.round(playTop + pitchNow);
    var playOpacity = typeof hub.playCtrl.mOpacity === "number" ? hub.playCtrl.mOpacity : parseFloat(playStyle.opacity);
    if (isNaN(playOpacity)) {
        playOpacity = 1;
    }
    var finalOpacity = Math.max(0, Math.min(1, playOpacity));
    if (isPlaying) {
        var reveal = Math.max(0, Math.min(1, (animProg - 0.15) / 0.65));
        finalOpacity = finalOpacity * reveal;
    }
    clone.style.position = "absolute";
    clone.style.left = playStyle.left || Math.round(hub.playCtrl.mLeft || 0) + "px";
    clone.style.top = cloneTop + "px";
    clone.style.right = "auto";
    clone.style.bottom = "auto";
    clone.style.width = playStyle.width || Math.round(hub.playCtrl.mWidth || 0) + "px";
    clone.style.height = playStyle.height || Math.round(hub.playCtrl.mHeight || 0) + "px";
    clone.style.cursor = playStyle.cursor || "";
    clone.style.pointerEvents = finalOpacity >= 0.85 ? "auto" : "none";
    clone.style.visibility = finalOpacity <= 0.02 || !(0, vanilla_clone_1.isCtrlVisible)(hub.playCtrl) ? "hidden" : "visible";
    clone.style.opacity = String(Math.round(finalOpacity * 100) / 100);
    if (!clone.style.display || clone.style.display === "none") {
        clone.style.display = "inline";
    }
}
function installHubAnimationHook(host, doc) {
    var scrui = window.scrui;
    if (!scrui || !scrui.cAnimation || !scrui.cAnimation.prototype) {
        return;
    }
    var proto = scrui.cAnimation.prototype;
    if (proto.__simoderHubAnimWrapped) {
        return;
    }
    proto.__simoderHubAnimWrapped = true;
    var wrapMethod = function (name) {
        var orig = proto[name];
        if (typeof orig !== "function") {
            return;
        }
        proto[name] = function () {
            var res = orig.apply(this, arguments);
            if (!host.__simoderInAnimSync && host.lastPhase === "main.menu") {
                host.__simoderInAnimSync = true;
                try {
                    var clone = doc.getElementById("simoder-hub-vanilla-mods");
                    if (clone) {
                        var hub = findMainMenuHubColumn(doc);
                        if (hub && hub.playCtrl) {
                            syncCloneToHubFrame(doc, clone, hub);
                        }
                    }
                }
                catch (_e) {
                }
                finally {
                    host.__simoderInAnimSync = false;
                }
            }
            return res;
        };
    };
    wrapMethod("Update");
    wrapMethod("JumpToTime");
}
function mountVanillaHubButton(host, doc, container, hub) {
    if (!container || !hub || !hub.playCtrl || !hub.playCtrl.mRootElement || !hub.playCtrl.mRootElement.parentNode || !container.querySelector) {
        return false;
    }
    var btn = container.querySelector(".simoder-btn");
    if (!btn) {
        return false;
    }
    installHubAnimationHook(host, doc);
    var lblInfo = (0, vanilla_clone_1.extractTriggerLabelAndBadge)(btn, "MODS");
    var labelText = lblInfo.label;
    var badgeText = lblInfo.badge;
    var parentEl = hub.playCtrl.mRootElement.parentNode;
    var clone = doc.getElementById("simoder-hub-vanilla-mods");
    if (!clone ||
        clone.parentNode !== parentEl ||
        clone.getAttribute("data-simoder-vanilla-label") !== labelText ||
        clone.getAttribute("data-simoder-vanilla-badge") !== badgeText) {
        removeVanillaHubButton(doc);
        clone = hub.playCtrl.mRootElement.cloneNode(true);
        (0, vanilla_clone_1.populateVanillaCloneContent)(doc, clone, labelText, badgeText);
        clone.id = "simoder-hub-vanilla-mods";
        clone.setAttribute("data-simoder-slot", "hub.vanilla.clone");
        clone.setAttribute("data-simoder-vanilla-label", labelText);
        clone.setAttribute("data-simoder-vanilla-badge", badgeText);
        parentEl.appendChild(clone);
    }
    syncCloneToHubFrame(doc, clone, hub);
    (0, vanilla_clone_1.bindVanillaButtonClone)(clone, hub.playCtrl, btn, true);
    container.style.display = "none";
    return true;
}
function positionMainMenuSlot(host, doc, container) {
    installHubAnimationHook(host, doc);
    var hub = findMainMenuHubColumn(doc);
    if (!hub) {
        container.style.display = "none";
        removeVanillaHubButton(doc);
        return;
    }
    if (mountVanillaHubButton(host, doc, container, hub)) {
        return;
    }
    var step = Math.round(hub.rect.height + 8);
    container.style.display = "block";
    container.style.left = Math.round(hub.rect.left) + "px";
    container.style.right = "auto";
    container.style.top = Math.round(hub.rect.top + step) + "px";
    container.style.bottom = "auto";
    container.style.width = Math.round(hub.rect.width) + "px";
    container.style.height = Math.round(hub.rect.height) + "px";
    if (hub.typography && container.querySelector) {
        var hubBtn = container.querySelector(".simoder-btn");
        if (hubBtn && hubBtn.style) {
            if (hub.typography.fontSize) {
                hubBtn.style.fontSize = hub.typography.fontSize;
            }
            if (hub.typography.fontFamily) {
                hubBtn.style.fontFamily = hub.typography.fontFamily;
            }
            if (hub.typography.fontWeight) {
                hubBtn.style.fontWeight = hub.typography.fontWeight;
            }
            if (hub.typography.color) {
                hubBtn.style.color = hub.typography.color;
            }
        }
    }
}
  },
  "./anchors/native-anchor": function(exports, module, require) {
"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.positionAfterText = positionAfterText;
/** @summary Place an instance after a measured localized label within its panel. */
function positionAfterText(panelWidth, panelHeight, left, top, textWidth, textHeight, itemWidth, itemHeight, gap) {
    var x = left + textWidth + gap;
    var y = top + (textHeight - itemHeight) / 2;
    if (x + itemWidth > panelWidth) {
        x = left;
        var below = top + textHeight + gap;
        y = below + itemHeight <= panelHeight ? below : Math.max(0, top - itemHeight - gap);
    }
    return { x: Math.round(x), y: Math.round(y) };
}
  },
  "./anchors/region-view": function(exports, module, require) {
"use strict";
/**
 * Region view (`MY_GAMES_PANEL`) preview & region-tile anchoring for `region.actions`.
 * Keeps `region.actions` hidden when no region preview/grid is active.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.findActiveRegionPreview = findActiveRegionPreview;
exports.clearRegionTileButtons = clearRegionTileButtons;
exports.syncRegionTileButtons = syncRegionTileButtons;
exports.positionRegionSlot = positionRegionSlot;
var scrui_adapter_1 = require("../scrui-adapter");
function resolveMyGamesTab(myGames, propName, tabKey) {
    if (!myGames) {
        return null;
    }
    if (myGames[propName]) {
        return myGames[propName];
    }
    if (typeof myGames.GetTab === "function") {
        try {
            var t = myGames.GetTab(tabKey);
            if (t) {
                return t;
            }
        }
        catch (_e) { }
    }
    if (myGames.mTabs && myGames.mTabs[tabKey]) {
        return myGames.mTabs[tabKey];
    }
    return null;
}
function findActiveRegionPreview(doc) {
    var sim = window.simcity;
    if (!sim) {
        return null;
    }
    var viewH = window.innerHeight || (doc.documentElement && doc.documentElement.clientHeight) || 720;
    var viewW = window.innerWidth || (doc.documentElement && doc.documentElement.clientWidth) || 1280;
    var myGames = sim.gMyGamesUIHandler ||
        (sim.cLauncher3D && sim.cLauncher3D.mPanels && sim.cLauncher3D.mPanels.MY_GAMES_PANEL && sim.cLauncher3D.mPanels.MY_GAMES_PANEL.uiHandler);
    if (!myGames) {
        return null;
    }
    var mgr = (0, scrui_adapter_1.getUiManager)();
    var tabs = [
        resolveMyGamesTab(myGames, "mContinueTab", "CONTINUE_TAB"),
        resolveMyGamesTab(myGames, "mCreateTab", "CREATE_TAB"),
    ];
    for (var i = 0; i < tabs.length; i += 1) {
        var tab = tabs[i];
        if (!tab || !tab.mOverviewMap || !tab.mOverviewMap.mRegionData) {
            continue;
        }
        var mapCtrl = tab.mOverviewMap;
        var reg = mapCtrl.mRegionData;
        if (!reg.id) {
            continue;
        }
        if (i === 0 && mgr && typeof mgr.FindControlByID === "function") {
            var mapWin = mgr.FindControlByID(237389748);
            if (mapWin && typeof mapWin.GetAbsoluteVisibility === "function" && !mapWin.GetAbsoluteVisibility()) {
                continue;
            }
        }
        var rootEl = mapCtrl.mRootElement ||
            (mapCtrl.mRootLayout && mapCtrl.mRootLayout.mRootElement) ||
            (mapCtrl.mParentControl && mapCtrl.mParentControl.mRootElement);
        if (!rootEl && i === 0 && mgr && typeof mgr.FindControlByID === "function") {
            var regMapCtrl = mgr.FindControlByID(237586561);
            rootEl = regMapCtrl ? regMapCtrl.mRootElement : null;
        }
        if (!rootEl || typeof rootEl.getBoundingClientRect !== "function") {
            continue;
        }
        var rect = rootEl.getBoundingClientRect();
        if (!rect || rect.width < 180 || rect.height < 120 || rect.right > viewW + 4 || rect.bottom > viewH + 4 || rect.left < 0 || rect.top < 0) {
            continue;
        }
        return {
            rect: rect,
            regionId: String(reg.id),
            regionName: String(reg.name || ""),
            sandbox: !!(reg.sandbox === true || reg.sandbox === "true"),
            viewW: viewW,
            viewH: viewH,
        };
    }
    return null;
}
function clearRegionTileButtons(doc) {
    if (!doc.querySelectorAll) {
        return;
    }
    var stale = doc.querySelectorAll("[data-simoder-slot='region.tile.btn']");
    for (var i = 0; i < stale.length; i += 1) {
        if (stale[i].parentNode) {
            stale[i].parentNode.removeChild(stale[i]);
        }
    }
}
function syncRegionTileButtons(host, doc, container) {
    var sim = window.simcity;
    if (!sim || !container || !container.querySelector) {
        clearRegionTileButtons(doc);
        return;
    }
    var mgr = (0, scrui_adapter_1.getUiManager)();
    var gridWin = mgr && typeof mgr.FindControlByID === "function" ? mgr.FindControlByID(237389708) : null;
    var gridVisible = gridWin && (typeof gridWin.GetAbsoluteVisibility === "function" ? !!gridWin.GetAbsoluteVisibility() : gridWin.mIsVisible === true);
    var myGames = sim.gMyGamesUIHandler ||
        (sim.cLauncher3D && sim.cLauncher3D.mPanels && sim.cLauncher3D.mPanels.MY_GAMES_PANEL && sim.cLauncher3D.mPanels.MY_GAMES_PANEL.uiHandler);
    var contTab = resolveMyGamesTab(myGames, "mContinueTab", "CONTINUE_TAB");
    var cacheRegs = sim.cLauncher3D && sim.cLauncher3D.mDataCache && sim.cLauncher3D.mDataCache.mUserRegions && sim.cLauncher3D.mDataCache.mUserRegions.regions
        ? sim.cLauncher3D.mDataCache.mUserRegions.regions
        : null;
    if (!gridVisible || !contTab || !contTab.mRegionList || !cacheRegs || !cacheRegs.length) {
        clearRegionTileButtons(doc);
        return;
    }
    var triggerBtn = container.querySelector(".simoder-btn");
    var wrapper = container.querySelector("[data-simoder-patch]");
    var patchId = wrapper ? wrapper.getAttribute("data-simoder-patch") || "simoder.base.mods-trigger-region" : "simoder.base.mods-trigger-region";
    var labelText = (triggerBtn && triggerBtn.textContent ? String(triggerBtn.textContent).replace(/^\s+|\s+$/g, "") : "") || "Mods";
    var mountedIds = {};
    for (var idx = 0; idx < cacheRegs.length && idx < contTab.mRegionList.length; idx += 1) {
        var tile = contTab.mRegionList[idx];
        var reg = cacheRegs[idx];
        if (!tile || !reg || !reg.id || typeof tile.FindControlByID !== "function") {
            continue;
        }
        var imgCtrl = tile.FindControlByID(236791249);
        var hostEl = imgCtrl && imgCtrl.mRootElement ? imgCtrl.mRootElement : tile.mRootElement;
        if (!hostEl) {
            continue;
        }
        var btnId = "simoder-region-tile-btn-" + String(reg.id);
        mountedIds[btnId] = true;
        var tileBtn = doc.getElementById(btnId);
        if (!tileBtn || tileBtn.parentNode !== hostEl) {
            if (tileBtn && tileBtn.parentNode) {
                tileBtn.parentNode.removeChild(tileBtn);
            }
            tileBtn = doc.createElement("button");
            tileBtn.type = "button";
            tileBtn.id = btnId;
            tileBtn.className = "simoder-region-tile-btn";
            tileBtn.setAttribute("data-simoder-slot", "region.tile.btn");
            hostEl.appendChild(tileBtn);
        }
        if (tileBtn.textContent !== labelText) {
            tileBtn.textContent = labelText;
        }
        var ctxPayload = JSON.stringify({
            regionId: String(reg.id),
            regionName: String(reg.name || ""),
            sandbox: !!(reg.sandbox === true || reg.sandbox === "true"),
        });
        tileBtn.onclick = (function (payload, pId) {
            return function (e) {
                if (e && e.stopPropagation) {
                    e.stopPropagation();
                }
                if (e) {
                    e.cancelBubble = true;
                }
                host.events.push({
                    patchId: pId,
                    action: "open_region_mods",
                    targetId: "mods_region_trigger_btn",
                    value: payload,
                });
            };
        })(ctxPayload, patchId);
    }
    if (doc.querySelectorAll) {
        var allTileBtns = doc.querySelectorAll("[data-simoder-slot='region.tile.btn']");
        for (var idx = 0; idx < allTileBtns.length; idx += 1) {
            var el = allTileBtns[idx];
            if (!mountedIds[el.id] && el.parentNode) {
                el.parentNode.removeChild(el);
            }
        }
    }
}
function positionRegionSlot(host, doc, container) {
    syncRegionTileButtons(host, doc, container);
    var preview = findActiveRegionPreview(doc);
    if (!preview) {
        container.style.display = "none";
        host.activeRegionContext = null;
        return;
    }
    host.activeRegionContext = {
        regionId: preview.regionId,
        regionName: preview.regionName,
        sandbox: preview.sandbox,
    };
    container.style.display = "block";
    container.style.left = Math.round(preview.rect.right - 138) + "px";
    container.style.top = Math.round(preview.rect.bottom - 38) + "px";
    container.style.right = "auto";
    container.style.bottom = "auto";
}
  },
  "./anchors/vanilla-clone": function(exports, module, require) {
"use strict";
/**
 * Shared ES5 helpers for cloning and binding native `scrui` buttons in-place
 * without storing game assets or styles in source.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.isSimoderNode = isSimoderNode;
exports.isCtrlVisible = isCtrlVisible;
exports.containsCtrl = containsCtrl;
exports.getCtrlLocalPos = getCtrlLocalPos;
exports.extractTriggerLabelAndBadge = extractTriggerLabelAndBadge;
exports.populateVanillaCloneContent = populateVanillaCloneContent;
exports.resolveHoverGrowSpec = resolveHoverGrowSpec;
exports.animateCloneScale = animateCloneScale;
exports.bindVanillaButtonClone = bindVanillaButtonClone;
var scrui_adapter_1 = require("../scrui-adapter");
function isSimoderNode(el) {
    var cur = el;
    while (cur && cur.getAttribute) {
        if (cur.getAttribute("data-simoder-slot") || (cur.id && cur.id.indexOf("simoder-") === 0)) {
            return true;
        }
        cur = cur.parentNode;
    }
    return false;
}
function isCtrlVisible(ctrl) {
    if (!ctrl) {
        return false;
    }
    if (typeof ctrl.GetAbsoluteVisibility === "function") {
        return !!ctrl.GetAbsoluteVisibility();
    }
    return ctrl.mIsVisible !== false;
}
function containsCtrl(root, target) {
    if (!root || !target) {
        return false;
    }
    if (typeof root.ContainsControl === "function") {
        return !!root.ContainsControl(target);
    }
    var cur = target;
    while (cur) {
        if (cur === root) {
            return true;
        }
        cur = cur.mParentControl;
    }
    return false;
}
function getCtrlLocalPos(ctrl) {
    if (!ctrl) {
        return [0, 0];
    }
    if (typeof ctrl.GetAbsolutePosition === "function") {
        try {
            var p = ctrl.GetAbsolutePosition();
            if (p && p.length >= 2 && isFinite(p[0]) && isFinite(p[1])) {
                return [p[0], p[1]];
            }
        }
        catch (_e) { }
    }
    return [Number(ctrl.mLeft || 0), Number(ctrl.mTop || 0)];
}
function extractTriggerLabelAndBadge(btn, defaultLabel) {
    if (btn && typeof btn.__simoderTriggerLabel === "string") {
        var directLabel = String(btn.__simoderTriggerLabel).replace(/^\s+|\s+$/g, "") || defaultLabel;
        var directBadge = typeof btn.__simoderTriggerBadge === "string" ? String(btn.__simoderTriggerBadge) : "";
        return { label: directLabel, badge: directBadge };
    }
    var labelText = "";
    var badgeText = "";
    for (var ci = 0; ci < btn.childNodes.length; ci += 1) {
        var ch = btn.childNodes[ci];
        if (ch.nodeType === 1 && ch.className && String(ch.className).indexOf("simoder-badge") !== -1) {
            badgeText = ch.textContent ? String(ch.textContent) : "";
        }
        else if (ch.textContent) {
            labelText += String(ch.textContent);
        }
    }
    labelText = labelText.replace(/^\s+|\s+$/g, "") || defaultLabel;
    return { label: labelText, badge: badgeText };
}
function populateVanillaCloneContent(doc, clone, labelText, badgeText) {
    var stripIds = function (node) {
        if (!node || node.nodeType !== 1) {
            return;
        }
        if (node.removeAttribute) {
            node.removeAttribute("id");
        }
        for (var k = 0; k < node.childNodes.length; k += 1) {
            stripIds(node.childNodes[k]);
        }
    };
    stripIds(clone);
    var replacedLabel = false;
    var replaceText = function (node) {
        if (!node) {
            return;
        }
        if (node.nodeType === 3) {
            var trimmed = String(node.nodeValue || "").replace(/^\s+|\s+$/g, "");
            if (trimmed.length > 0) {
                node.nodeValue = replacedLabel ? "" : labelText;
                replacedLabel = true;
            }
            return;
        }
        for (var k = 0; k < node.childNodes.length; k += 1) {
            replaceText(node.childNodes[k]);
        }
    };
    replaceText(clone);
    if (badgeText) {
        var badgeEl = doc.createElement("span");
        badgeEl.className = "simoder-badge";
        badgeEl.textContent = badgeText;
        if (badgeEl.style) {
            badgeEl.style.position = "absolute";
            badgeEl.style.top = "2px";
            badgeEl.style.right = "12px";
            badgeEl.style.zIndex = "5";
        }
        clone.appendChild(badgeEl);
    }
}
function clampNum(v, lo, hi) {
    return v < lo ? lo : v > hi ? hi : v;
}
function extractGrowFromAnimations(anims, templateCtrl) {
    if (!Array.isArray(anims)) {
        return null;
    }
    for (var i = 0; i < anims.length; i += 1) {
        var anim = anims[i];
        if (!anim || !Array.isArray(anim.mControlTimelines)) {
            continue;
        }
        var tt = anim.mTriggerType;
        if (tt !== 3 && tt !== 16 && !(typeof tt === "number" && tt >= 1024)) {
            continue;
        }
        for (var ti = 0; ti < anim.mControlTimelines.length; ti += 1) {
            var tl = anim.mControlTimelines[ti];
            if (!tl || !Array.isArray(tl.mPropertyTimelines)) {
                continue;
            }
            for (var pi = 0; pi < tl.mPropertyTimelines.length; pi += 1) {
                var pt = tl.mPropertyTimelines[pi];
                if (!pt || !Array.isArray(pt.mKeyFrames) || pt.mKeyFrames.length < 2) {
                    continue;
                }
                var targetCtrl = tl.mAnimatedControl;
                if (typeof pt.IsExposedProperty === "function" && pt.IsExposedProperty() && typeof pt.GetExposedProperty === "function") {
                    try {
                        var exp = pt.GetExposedProperty();
                        if (exp && exp.mControl) {
                            targetCtrl = exp.mControl;
                        }
                    }
                    catch (_e) { }
                }
                if (templateCtrl && targetCtrl && targetCtrl !== templateCtrl) {
                    continue;
                }
                var propId = String(pt.mPropertyID || "");
                var propName = pt.mPropertyData && pt.mPropertyData.mName ? String(pt.mPropertyData.mName) : "";
                var firstVal = Number(pt.mKeyFrames[0].mValue);
                var lastVal = Number(pt.mKeyFrames[pt.mKeyFrames.length - 1].mValue);
                var rawDur = typeof anim.GetDurationMS === "function" ? Number(anim.GetDurationMS() || 110) : 110;
                var durationMs = clampNum(isNaN(rawDur) ? 110 : rawDur, 60, 260);
                if ((propId === "controlScale" || propName === "Scale") && lastVal > 1.005 && lastVal <= 1.2) {
                    return { hoverScale: lastVal, downScale: 0.99, durationMs: durationMs };
                }
                if ((propId === "controlWidth" || propName === "Width") && firstVal > 0 && lastVal > firstVal) {
                    var ratio = clampNum(lastVal / firstVal, 1.01, 1.15);
                    return { hoverScale: ratio, downScale: 0.99, durationMs: durationMs };
                }
            }
        }
    }
    return null;
}
function resolveHoverGrowSpec(templateCtrl) {
    var fallback = { hoverScale: 1.04, downScale: 0.99, durationMs: 110 };
    if (!templateCtrl) {
        return fallback;
    }
    var direct = extractGrowFromAnimations(templateCtrl.mTriggeredAnimations, templateCtrl);
    if (direct) {
        return direct;
    }
    if (typeof templateCtrl.GetParentLayout === "function") {
        try {
            var layout = templateCtrl.GetParentLayout();
            if (layout) {
                var fromLayout = extractGrowFromAnimations(layout.mTriggeredAnimations, templateCtrl) ||
                    extractGrowFromAnimations(layout.mAnimations, templateCtrl);
                if (fromLayout) {
                    return fromLayout;
                }
            }
        }
        catch (_e) { }
    }
    return fallback;
}
function applyCloneScale(el, s) {
    if (!el || !el.style) {
        return;
    }
    var tf = Math.abs(s - 1) < 0.002 ? "" : "scale(" + s.toFixed(3) + ")";
    el.style.webkitTransform = tf;
    el.style.WebkitTransform = tf;
    el.style.transform = tf;
    el.style.zIndex = s > 1.002 ? "5" : (el.__simoderBaseZIndex || "auto");
    el.__simoderCurScale = s;
}
function animateCloneScale(clone, targetScale, durationMs) {
    if (!clone) {
        return;
    }
    if (clone.__simoderScaleTimer && typeof clearInterval === "function") {
        clearInterval(clone.__simoderScaleTimer);
        clone.__simoderScaleTimer = null;
    }
    var startScale = typeof clone.__simoderCurScale === "number" ? clone.__simoderCurScale : 1;
    if (Math.abs(targetScale - startScale) < 0.001 || typeof setInterval !== "function" || durationMs <= 16) {
        applyCloneScale(clone, targetScale);
        return;
    }
    var startTime = Date.now();
    clone.__simoderScaleTimer = setInterval(function () {
        if (!clone.parentNode) {
            if (clone.__simoderScaleTimer && typeof clearInterval === "function") {
                clearInterval(clone.__simoderScaleTimer);
                clone.__simoderScaleTimer = null;
            }
            return;
        }
        var elapsed = Date.now() - startTime;
        var t = Math.min(1, Math.max(0, elapsed / durationMs));
        var eased = 1 - (1 - t) * (1 - t);
        var cur = startScale + (targetScale - startScale) * eased;
        applyCloneScale(clone, cur);
        if (t >= 1 && clone.__simoderScaleTimer && typeof clearInterval === "function") {
            clearInterval(clone.__simoderScaleTimer);
            clone.__simoderScaleTimer = null;
        }
    }, 16);
}
function bindVanillaButtonClone(clone, templateCtrl, triggerBtn, enableHoverGrow) {
    var dType = templateCtrl.mDrawableType;
    var styles = templateCtrl.mStyleList;
    var stateClasses = ["cButtonNormal", "cButtonRollover", "cButtonDown", "cButtonDisabled"];
    var grow = enableHoverGrow === true ? resolveHoverGrowSpec(templateCtrl) : null;
    if (clone && clone.style) {
        clone.style.outline = "none";
    }
    var applyState = function (stateIndex) {
        var stCls = stateClasses[stateIndex] || "cButtonNormal";
        if (dType !== 1 && clone.className) {
            var clsStr = String(clone.className).replace(/\bcButton(Normal|Rollover|Down|Disabled)\b/g, stCls);
            if (clsStr.indexOf(stCls) === -1) {
                clsStr += " " + stCls;
            }
            clone.className = clsStr;
        }
        if (!styles || styles.length <= stateIndex || !styles[stateIndex]) {
            return;
        }
        var st = String(styles[stateIndex]);
        if (dType === 1) {
            clone.className = st;
            return;
        }
        var updatedImg = false;
        for (var k = 0; k < clone.childNodes.length; k += 1) {
            var chNode = clone.childNodes[k];
            if (!chNode || chNode.nodeType !== 1) {
                continue;
            }
            if (chNode.tagName === "IMG") {
                chNode.src = st;
                updatedImg = true;
            }
            else if (dType === 2 && chNode.className) {
                var cls = String(chNode.className);
                if (cls.indexOf("pin") === 0) {
                    var spaceIdx = cls.indexOf(" ");
                    chNode.className = (spaceIdx !== -1 ? cls.slice(0, spaceIdx) : cls) + " " + st;
                }
            }
        }
        if (!updatedImg && clone.getElementsByTagName && /\.(png|jpg|jpeg|dds)$/i.test(st)) {
            var imgs = clone.getElementsByTagName("img");
            if (imgs && imgs.length > 0) {
                imgs[0].src = st;
            }
        }
    };
    applyState(clone.__simoderDown ? 2 : (clone.__simoderHover ? 1 : 0));
    clone.onmouseover = function () {
        if (!clone.__simoderHover) {
            clone.__simoderHover = true;
            (0, scrui_adapter_1.playSoundById)(templateCtrl.mAudioMouseOnID);
        }
        applyState(clone.__simoderDown ? 2 : 1);
        if (grow) {
            animateCloneScale(clone, clone.__simoderDown ? grow.downScale : grow.hoverScale, grow.durationMs);
        }
    };
    clone.onmouseout = function (e) {
        var rel = e ? (e.relatedTarget || e.toElement) : null;
        if (rel && clone.contains && (rel === clone || clone.contains(rel))) {
            return;
        }
        clone.__simoderHover = false;
        clone.__simoderDown = false;
        applyState(0);
        if (grow) {
            animateCloneScale(clone, 1, grow.durationMs);
        }
    };
    clone.onmousedown = function () {
        clone.__simoderDown = true;
        (0, scrui_adapter_1.playSoundById)(templateCtrl.mAudioMouseDownID);
        applyState(2);
        if (grow) {
            animateCloneScale(clone, grow.downScale, 60);
        }
    };
    clone.onmouseup = function () {
        clone.__simoderDown = false;
        applyState(clone.__simoderHover ? 1 : 0);
        if (grow) {
            animateCloneScale(clone, clone.__simoderHover ? grow.hoverScale : 1, 80);
        }
    };
    clone.onclick = function () {
        if (triggerBtn && typeof triggerBtn.__simoderActivate === "function") {
            triggerBtn.__simoderActivate();
        }
        else if (triggerBtn && typeof triggerBtn.onclick === "function") {
            triggerBtn.onclick();
        }
        if (clone && typeof clone.blur === "function") {
            try {
                clone.blur();
            }
            catch (_e) { }
        }
    };
}
  },
  "./bridge-telemetry": function(exports, module, require) {
"use strict";
/**
 * Captures EAWebKit console logs, window errors, and late-bound `window.Client`,
 * `window.scrui`, and `window.simcity` telemetry/bridge calls.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.pushConsoleLog = pushConsoleLog;
exports.installTelemetryHooks = installTelemetryHooks;
function formatArgs(args) {
    var out = [];
    for (var i = 0; i < args.length; i += 1) {
        var v = args[i];
        if (typeof v === "string") {
            out.push(v);
        }
        else {
            try {
                out.push(JSON.stringify(v));
            }
            catch (_e) {
                out.push(String(v));
            }
        }
    }
    return out.join(" ");
}
function tryWrap(obj, name, makeFn) {
    if (!obj || typeof obj[name] !== "function") {
        return false;
    }
    if (obj[name].__simoderWrapped === true) {
        return true;
    }
    var orig = obj[name];
    var wrapped = makeFn(orig);
    wrapped.__simoderWrapped = true;
    try {
        obj[name] = wrapped;
    }
    catch (_e) { }
    return !!(obj[name] && obj[name].__simoderWrapped === true);
}
function pushConsoleLog(host, level, source, message) {
    host.consoleLogs = host.consoleLogs || [];
    if (host.consoleLogs.length >= 64) {
        return;
    }
    var text = String(message === undefined || message === null ? "" : message);
    if (text.length > 512) {
        text = text.substring(0, 512) + "...";
    }
    host.consoleLogs.push({ level: String(level || "info"), source: String(source), message: text });
}
function installTelemetryHooks(host) {
    var w = window;
    if (w.console) {
        var levels = ["log", "info", "warn", "error", "debug"];
        var _loop_1 = function (i) {
            var method = levels[i];
            var mapped = method === "log" ? "info" : method;
            tryWrap(w.console, method, function (orig) { return function () {
                try {
                    pushConsoleLog(host, mapped, "EAWebKit::Console", formatArgs(arguments));
                }
                catch (_e) { }
                return orig.apply(this, arguments);
            }; });
        };
        for (var i = 0; i < levels.length; i += 1) {
            _loop_1(i);
        }
    }
    if (!host.errorLogHooked) {
        host.errorLogHooked = true;
        var prev_1 = w.onerror;
        w.onerror = function (msg, url, line) {
            try {
                pushConsoleLog(host, "error", "EAWebKit::Console", String(msg || "Script error") + (url ? " (" + url + ":" + (line || 0) + ")" : ""));
            }
            catch (_e) { }
            if (typeof prev_1 === "function") {
                return prev_1.apply(this, arguments);
            }
            return false;
        };
    }
    if (w.Client) {
        tryWrap(w.Client, "PostGameCommand", function (orig) { return function () {
            if (!host.simoderProbing) {
                try {
                    pushConsoleLog(host, "debug", "EAWebKit::ClientBridge", "PostGameCommand(" + formatArgs(arguments) + ")");
                }
                catch (_e) { }
            }
            return orig.apply(this, arguments);
        }; });
        tryWrap(w.Client, "SendGameAction", function (orig) { return function () {
            try {
                pushConsoleLog(host, "debug", "EAWebKit::ClientBridge", "SendGameAction(" + formatArgs(arguments) + ")");
            }
            catch (_e) { }
            return orig.apply(this, arguments);
        }; });
        tryWrap(w.Client, "RequestGameData", function (orig) { return function (q) {
            if (!host.simoderProbing && typeof q === "string" && q !== "periodTimes/0" && q !== "gamespeed") {
                try {
                    pushConsoleLog(host, "trace", "EAWebKit::ClientBridge", "RequestGameData(" + formatArgs(arguments) + ")");
                }
                catch (_e) { }
            }
            return orig.apply(this, arguments);
        }; });
    }
    if (w.scrui) {
        tryWrap(w.scrui, "gClient_PostGameCommand", function (orig) { return function () {
            if (!host.simoderProbing) {
                try {
                    pushConsoleLog(host, "debug", "EAWebKit::ClientBridge", "PostGameCommand(" + formatArgs(arguments) + ")");
                }
                catch (_e) { }
            }
            return orig.apply(this, arguments);
        }; });
        if (w.scrui.cUIManager) {
            tryWrap(w.scrui.cUIManager, "ReceiveGameEventFromClient", function (orig) { return function () {
                try {
                    pushConsoleLog(host, "debug", "EAWebKit::GameEvent", "ReceiveGameEventFromClient(" + formatArgs(arguments) + ")");
                }
                catch (_e) { }
                return orig.apply(this, arguments);
            }; });
        }
    }
    if (w.simcity) {
        tryWrap(w.simcity, "AddTelemetry", function (orig) { return function () {
            try {
                pushConsoleLog(host, "debug", "EAWebKit::Telemetry", "AddTelemetry(" + formatArgs(arguments) + ")");
            }
            catch (_e) { }
            return orig.apply(this, arguments);
        }; });
    }
}
  },
  "./index": function(exports, module, require) {
"use strict";
/// <reference path="./css.d.ts" />
/**
 * Modular strict-ES5 entry point for the EAWebKit DOM patch applicator.
 */
var __importDefault = (this && this.__importDefault) || function (mod) {
    return (mod && mod.__esModule) ? mod : { "default": mod };
};
Object.defineProperty(exports, "__esModule", { value: true });
exports.default = applyPatch;
var styles_css_1 = __importDefault(require("./styles.css"));
var bridge_telemetry_1 = require("./bridge-telemetry");
var phase_observer_1 = require("./phase-observer");
var scrui_adapter_1 = require("./scrui-adapter");
var control_target_1 = require("./anchors/control-target");
var launcher_1 = require("./anchors/launcher");
var native_anchor_1 = require("./anchors/native-anchor");
var native_tab_sizing_1 = require("./reconciler/native-tab-sizing");
var main_menu_hub_1 = require("./anchors/main-menu-hub");
var region_view_1 = require("./anchors/region-view");
var escape_menu_1 = require("./anchors/escape-menu");
var widgets_1 = require("./reconciler/widgets");
function ensureStyles(doc) {
    var existing = doc.getElementById("simoder-ui-styles");
    if (existing) {
        if (existing.textContent !== styles_css_1.default) {
            existing.textContent = styles_css_1.default;
        }
        return;
    }
    var style = doc.createElement("style");
    style.id = "simoder-ui-styles";
    style.textContent = styles_css_1.default;
    (doc.head || doc.body).appendChild(style);
}
function ensureGameStylesFallback(doc, gameCss) {
    if (!gameCss) {
        return false;
    }
    var existing = doc.getElementById("simoder-game-css-fallback");
    if (existing) {
        if (existing.textContent !== gameCss) {
            existing.textContent = gameCss;
            return true;
        }
        return false;
    }
    var style = doc.createElement("style");
    style.id = "simoder-game-css-fallback";
    style.textContent = gameCss;
    (doc.head || doc.body).appendChild(style);
    return true;
}
function hasNativeGameStyles(doc) {
    if (typeof window !== "undefined" && window.__simoderMockPhase === "app.window") {
        return true;
    }
    if (doc.getElementById("simoder-game-css-fallback")) {
        return true;
    }
    var sheets = doc.styleSheets;
    if (sheets && sheets.length) {
        for (var i = 0; i < sheets.length; i += 1) {
            try {
                var rules = sheets[i].cssRules || sheets[i].rules;
                if (!rules) {
                    continue;
                }
                for (var j = 0; j < Math.min(rules.length, 16); j += 1) {
                    var sel = rules[j] && rules[j].selectorText;
                    if (sel === ".windowStyles" || sel === ".Panel_Background") {
                        return true;
                    }
                }
            }
            catch (_e) { }
        }
    }
    return false;
}
function pushEvent(host, patchId, action, targetId, value) {
    if (!action || host.events.length >= 64) {
        return;
    }
    host.events.push({
        patchId: String(patchId),
        action: String(action),
        targetId: targetId ? String(targetId) : null,
        value: value !== undefined && value !== null ? String(value) : null,
    });
    if (typeof window !== "undefined" && typeof window.__simoderNotifyEvent === "function") {
        window.__simoderNotifyEvent();
    }
}
function applySkipIntroIfRequested(host, packet) {
    var w = window;
    var sim = w.simcity || null;
    if (packet.skipIntro !== true || !sim) {
        return;
    }
    if (sim.cLauncher3D) {
        sim.cLauncher3D.mSkipIntroMovie = true;
    }
    if (sim.gSessionManager && typeof sim.gSessionManager.SetSkipMovie === "function") {
        sim.gSessionManager.SetSkipMovie(true);
    }
    if (!host.skipIntroPatched && sim.cCurtainUIHandler && sim.cCurtainUIHandler.prototype) {
        host.skipIntroPatched = true;
        var curtainProto = sim.cCurtainUIHandler.prototype;
        curtainProto.Show = function () {
            if (sim.cLauncher3D) {
                sim.cLauncher3D.mSkipIntroMovie = true;
            }
            if (sim.gSessionManager && typeof sim.gSessionManager.SetSkipMovie === "function") {
                sim.gSessionManager.SetSkipMovie(true);
            }
            if (typeof this.OnIntroMovieStop === "function") {
                this.OnIntroMovieStop();
            }
        };
        curtainProto.PlayIntroMovie = function () {
            this.mMoviePlaying = false;
            if (typeof this.DestroyListeners === "function") {
                this.DestroyListeners();
            }
            if (typeof this.OnIntroMovieStop === "function") {
                this.OnIntroMovieStop();
            }
        };
    }
    if (sim.gCurtainUIHandler && sim.gCurtainUIHandler.mMoviePlaying && typeof sim.gCurtainUIHandler.StopIntroMovie === "function") {
        sim.gCurtainUIHandler.StopIntroMovie();
    }
}
function slotClassFor(viewName, slotName) {
    if (slotName === "window.root") {
        return "simoder-app-window-slot";
    }
    if (slotName === "modal.overlay") {
        return "simoder-modal-slot";
    }
    if (slotName === "region.actions") {
        return "simoder-slot-region";
    }
    if (slotName === "hud.top") {
        return "simoder-slot-hud-top";
    }
    if (slotName === "hud.dock") {
        return "simoder-slot-hud-dock";
    }
    if (slotName === "hud.windows") {
        return "simoder-slot-hud-windows";
    }
    if (viewName === "launcher.menu") {
        return "simoder-slot-launcher";
    }
    if (viewName === "main.menu") {
        return "simoder-slot-hub";
    }
    return "simoder-slot-ingame";
}
function positionSlotContainer(host, doc, container, viewName, slotName) {
    if (!container || !container.style) {
        return;
    }
    if (slotName === "region.actions") {
        (0, region_view_1.positionRegionSlot)(host, doc, container);
        return;
    }
    if (slotName !== "menu.actions") {
        return;
    }
    if (viewName === "launcher.menu") {
        var anchored = false;
        var manager = (0, scrui_adapter_1.getUiManager)();
        for (var i = 0; i < container.children.length; i += 1) {
            var wrapper = container.children[i];
            var spec = wrapper.__nativeAnchor;
            var target = spec && manager && manager.FindControlByID(spec.target);
            var panel = target && target.mParentControl && target.mParentControl.mRootElement;
            var text = target && target.mTextElement;
            if (!panel || !text || !text.getBoundingClientRect || !panel.getBoundingClientRect) {
                continue;
            }
            if (container.parentNode !== panel) {
                panel.appendChild(container);
            }
            var bounds = panel.getBoundingClientRect();
            var label = text.getBoundingClientRect();
            var textWidth = typeof target.GetTextWidth === "function" ? target.GetTextWidth() : label.width;
            var itemWidth = wrapper.offsetWidth;
            var itemHeight = wrapper.offsetHeight;
            var pos = (0, native_anchor_1.positionAfterText)(bounds.width, bounds.height, label.left - bounds.left, label.top - bounds.top, textWidth, label.height, itemWidth, itemHeight, spec.gap);
            container.style.position = "absolute";
            container.style.left = pos.x + "px";
            container.style.top = pos.y + "px";
            container.style.bottom = "auto";
            container.style.right = "auto";
            container.style.zIndex = "5";
            anchored = true;
            break;
        }
        if (!anchored) {
            (0, launcher_1.positionLauncherSlot)(doc, container);
        }
        // @summary Keep the game's hit-test coordinates aligned with the slot.
        for (var i = 0; i < container.children.length; i += 1) {
            var wrapper = container.children[i];
            var control = wrapper.__nativeControl;
            var root = control && control.mParentControl && control.mParentControl.mRootElement;
            if (root && root.getBoundingClientRect && wrapper.getBoundingClientRect) {
                container.style.pointerEvents = "none";
                var a = wrapper.getBoundingClientRect();
                var b = root.getBoundingClientRect();
                control.SetPosition(Math.round(a.left - b.left), Math.round(a.top - b.top), control.mWidth, control.mHeight);
            }
        }
    }
    else if (viewName === "main.menu") {
        (0, main_menu_hub_1.positionMainMenuSlot)(host, doc, container);
    }
    else if (viewName === "ingame.options") {
        var esc = (0, escape_menu_1.findInGameEscapeMenu)();
        if (!esc) {
            container.style.display = "none";
            (0, escape_menu_1.removeVanillaEscButton)(doc);
            return;
        }
        (0, escape_menu_1.mountVanillaEscButton)(doc, container, esc);
    }
}
/** @summary Synchronize native modal control hit testing with its current DOM position. */
function syncNativeModalControls(host) {
    var controls = host.nativeLayoutControls || [];
    for (var i = 0; i < controls.length; i += 1) {
        var control = controls[i];
        var wrap = control && control.__simoderModalWrapper;
        var parent_1 = control && control.mParentControl && control.mParentControl.mRootElement;
        if (!wrap || !wrap.parentNode || !parent_1 || !wrap.getBoundingClientRect || !parent_1.getBoundingClientRect) {
            continue;
        }
        var b = parent_1.getBoundingClientRect();
        if (control.__simoderTabLabel && wrap.parentNode && wrap.parentNode.__simoderTabsSizedWidth !== wrap.parentNode.clientWidth) {
            var row = wrap.parentNode;
            var canvas = wrap.ownerDocument.createElement("canvas");
            var context = canvas.getContext && canvas.getContext("2d");
            if (context && window.getComputedStyle && row.clientWidth > 0) {
                var available = row.clientWidth;
                var sizes = [];
                var minimums = [];
                for (var j = 0; j < row.children.length; j += 1) {
                    var item = row.children[j];
                    var tab = item.__nativeControl;
                    var textControl = tab && tab.__simoderTabText;
                    var label = textControl && textControl.mTextElement;
                    if (!tab || !label) {
                        continue;
                    }
                    var style = window.getComputedStyle(label, null);
                    context.font = [style.fontStyle || "normal", style.fontWeight || "normal", style.fontSize || "12px", style.fontFamily || "sans-serif"].join(" ");
                    var measuredText = style.textTransform === "uppercase" ? tab.__simoderTabLabel.toUpperCase()
                        : style.textTransform === "lowercase" ? tab.__simoderTabLabel.toLowerCase() : tab.__simoderTabLabel;
                    var measuredWidth = context.measureText(measuredText).width;
                    var minimum = (0, native_tab_sizing_1.nativeTabMinWidth)(measuredWidth, available);
                    minimums.push(minimum);
                    sizes.push({ item: item, tab: tab, text: textControl, width: measuredWidth, minimum: minimum });
                }
                var widths = (0, native_tab_sizing_1.nativeTabWidths)(minimums, available);
                for (var j = 0; j < sizes.length; j += 1) {
                    var entry = sizes[j];
                    entry.item.style.width = widths[j] + "px";
                    entry.item.style.minWidth = entry.minimum + "px";
                    if (typeof entry.text.SetTextOverflowEllipsis === "function") {
                        entry.text.SetTextOverflowEllipsis(entry.width + 20 > available);
                    }
                    if (entry.width + 20 > available) {
                        entry.tab.mRootElement.setAttribute("title", entry.tab.__simoderTabLabel);
                    }
                    else {
                        entry.tab.mRootElement.removeAttribute("title");
                    }
                }
                row.__simoderTabsSizedWidth = available;
            }
        }
        // @summary Measure after the row has been sized so the first tab uses its final width immediately.
        var a = wrap.getBoundingClientRect();
        control.SetPosition(Math.round(a.left - b.left), Math.round(a.top - b.top), control.__simoderFillWidth ? Math.round(a.width) : control.mWidth, control.__simoderFillHeight ? Math.round(a.height) : control.mHeight);
        control.mRootElement.style.left = "0px";
        control.mRootElement.style.top = "0px";
    }
}
function ensureSlotContainer(host, doc, viewName, slotName) {
    var slotDomId = "simoder-slot-" + viewName.replace(/[^a-zA-Z0-9_-]/g, "_") + "-" + slotName.replace(/[^a-zA-Z0-9_-]/g, "_");
    var existing = doc.getElementById(slotDomId);
    if (existing) {
        positionSlotContainer(host, doc, existing, viewName, slotName);
        return existing;
    }
    var container = doc.createElement("div");
    container.id = slotDomId;
    container.setAttribute("data-simoder-slot", slotName);
    container.setAttribute("data-simoder-view", viewName);
    container.className = slotClassFor(viewName, slotName);
    if (slotName === "modal.overlay") {
        (0, scrui_adapter_1.attachModalSentinel)(container);
        var stopModalMouseProp = function (e) {
            if (e && e.stopPropagation) {
                e.stopPropagation();
            }
            if (e) {
                e.cancelBubble = true;
            }
        };
        container.onmousedown = stopModalMouseProp;
        container.onmouseup = stopModalMouseProp;
        container.onmousemove = stopModalMouseProp;
        container.oncontextmenu = stopModalMouseProp;
        container.onmousewheel = stopModalMouseProp;
        container.onclick = function (e) {
            var tgt = e ? (e.target || e.srcElement) : null;
            if (tgt === container && host.activeModalClose) {
                pushEvent(host, host.activeModalClose.patchId, host.activeModalClose.action, "modal_backdrop_close", null);
            }
        };
    }
    doc.body.appendChild(container);
    positionSlotContainer(host, doc, container, viewName, slotName);
    return container;
}
function fitModalScrollPanels(host, doc) {
    if (!doc.querySelectorAll) {
        return;
    }
    var bodies = doc.querySelectorAll(".simoder-modal-body");
    for (var bi = 0; bi < bodies.length; bi += 1) {
        var bodyEl = bodies[bi];
        if (!bodyEl || typeof bodyEl.getBoundingClientRect !== "function" || !bodyEl.querySelectorAll) {
            continue;
        }
        var bodyRect = bodyEl.getBoundingClientRect();
        if (!bodyRect || bodyRect.height <= 0) {
            continue;
        }
        var scrolls = bodyEl.querySelectorAll(".simoder-panel-scroll");
        for (var si = 0; si < scrolls.length; si += 1) {
            var scrollEl = scrolls[si];
            if (!scrollEl || typeof scrollEl.getBoundingClientRect !== "function") {
                continue;
            }
            var sr = scrollEl.getBoundingClientRect();
            if (!sr || sr.width <= 0) {
                continue;
            }
            var avail = Math.floor(bodyRect.bottom - sr.top - 12);
            if (avail < 80) {
                avail = 80;
            }
            scrollEl.style.maxHeight = avail + "px";
        }
    }
    host.lastModalFitH = window.innerHeight || 0;
}
function applyPatch(rawPacket) {
    try {
        var packet = JSON.parse(rawPacket);
        if (!window || !window.document) {
            return JSON.stringify({ ok: false, error: "DOM document unavailable" });
        }
        var doc = window.document;
        var w = window;
        if (!w.__simoderUiHost) {
            w.__simoderUiHost = {
                revision: -1,
                reloadGen: -1,
                lastPhase: "",
                events: [],
                consoleLogs: [],
                activeModalClose: null,
                activeRegionContext: null,
                escBound: false,
                simoderProbing: false,
            };
        }
        var host_1 = w.__simoderUiHost;
        host_1.consoleLogs = host_1.consoleLogs || [];
        (0, bridge_telemetry_1.installTelemetryHooks)(host_1);
        (0, scrui_adapter_1.installCameraInputGuard)();
        var obs = (0, phase_observer_1.observeCurrentViews)(host_1);
        if (packet.op === "observe") {
            syncNativeModalControls(host_1);
            return JSON.stringify({
                ok: true,
                observation: obs,
                events: [],
                consoleLogs: [],
                activeRegionId: (host_1.activeRegionContext && host_1.activeRegionContext.regionId) ? String(host_1.activeRegionContext.regionId) : null,
                needsGameCss: !hasNativeGameStyles(doc),
            });
        }
        if (!doc.body) {
            return JSON.stringify({ ok: false, error: "document.body unavailable" });
        }
        var gameLayoutsChanged = false;
        if (packet.gameLayouts && typeof packet.gameLayouts === "object") {
            var layoutFingerprint = JSON.stringify(packet.gameLayouts);
            gameLayoutsChanged = host_1.gameLayoutFingerprint !== layoutFingerprint;
            host_1.gameLayoutFingerprint = layoutFingerprint;
            host_1.gameLayouts = packet.gameLayouts;
            var scruiMgr = w.scrui && w.scrui.gUIManager;
            if (scruiMgr && scruiMgr.mCachedLayouts) {
                var lKeys = Object.keys(packet.gameLayouts);
                for (var li = 0; li < lKeys.length; li += 1) {
                    var lk = lKeys[li];
                    if (packet.gameLayouts[lk]) {
                        scruiMgr.mCachedLayouts[lk] = packet.gameLayouts[lk];
                    }
                }
            }
        }
        var gameCssChanged = false;
        if (typeof packet.gameCss === "string" && packet.gameCss.length > 0) {
            gameCssChanged = ensureGameStylesFallback(doc, packet.gameCss);
        }
        applySkipIntroIfRequested(host_1, packet);
        if (!host_1.escBound && doc.addEventListener) {
            host_1.escBound = true;
            doc.addEventListener("keydown", function (e) {
                if (host_1.keybindCaptureActive) {
                    return;
                }
                var code = e ? (e.keyCode || e.which) : 0;
                if (code === 27 && host_1.activeModalClose) {
                    pushEvent(host_1, host_1.activeModalClose.patchId, host_1.activeModalClose.action, "modal_escape_close", null);
                }
            }, false);
        }
        var patches = packet.patches || [];
        var active = [];
        for (var i = 0; i < patches.length; i += 1) {
            if (patches[i].view === obs.phase || patches[i].view === "*" || obs.activeViews.indexOf(patches[i].view) !== -1) {
                active.push(patches[i]);
            }
        }
        var reqReloadGen = typeof packet.reloadGen === "number" ? packet.reloadGen : 0;
        var needsReconcile = gameCssChanged || gameLayoutsChanged || host_1.revision !== packet.revision || host_1.lastPhase !== obs.phase || host_1.reloadGen !== reqReloadGen;
        if (!needsReconcile && active.length > 0 && !doc.getElementById("simoder-patch-" + active[0].patchId)) {
            needsReconcile = true;
        }
        if (obs.phase !== "main.menu") {
            (0, main_menu_hub_1.removeVanillaHubButton)(doc);
            (0, region_view_1.clearRegionTileButtons)(doc);
            host_1.activeRegionContext = null;
        }
        if (obs.phase !== "ingame.options") {
            (0, escape_menu_1.removeVanillaEscButton)(doc);
        }
        if (needsReconcile) {
            ensureStyles(doc);
            var focusRestore = null;
            var activeEl = doc.activeElement;
            if (activeEl && activeEl.tagName === "INPUT" && (!activeEl.type || String(activeEl.type).toLowerCase() === "text")) {
                var curTarget = activeEl;
                while (curTarget && curTarget.getAttribute && !curTarget.getAttribute("data-simoder-target")) {
                    curTarget = curTarget.parentNode;
                }
                if (curTarget && curTarget.getAttribute && curTarget.getAttribute("data-simoder-target")) {
                    focusRestore = {
                        target: String(curTarget.getAttribute("data-simoder-target")),
                        value: String(activeEl.value),
                        start: activeEl.selectionStart || 0,
                        end: activeEl.selectionEnd || 0,
                    };
                }
            }
            // @summary Save the native input focus before scrui destruction blurs it.
            if (host_1.nativeLayoutControls) {
                for (var i = 0; i < host_1.nativeLayoutControls.length; i += 1) {
                    var control = host_1.nativeLayoutControls[i];
                    if (control && typeof control.DestroyControl === "function") {
                        control.DestroyControl();
                    }
                }
                host_1.nativeLayoutControls = [];
            }
            host_1.activeModalClose = null;
            var oldSlots = doc.querySelectorAll ? doc.querySelectorAll("[data-simoder-slot]") : [];
            for (var i = 0; i < oldSlots.length; i += 1) {
                if (oldSlots[i].parentNode) {
                    oldSlots[i].parentNode.removeChild(oldSlots[i]);
                }
            }
            var uiMgr = (0, scrui_adapter_1.getUiManager)();
            if (uiMgr && uiMgr.mControlUnderMouse && uiMgr.mControlUnderMouse.__simoderModalSentinel && typeof uiMgr.SetControlUnderMouse === "function") {
                uiMgr.SetControlUnderMouse(null);
            }
            for (var i = 0; i < active.length; i += 1) {
                var p = active[i];
                if (p.op === "modify_props") {
                    (0, control_target_1.applyModifyProps)((0, control_target_1.resolvePatchTarget)(doc, p.target), p.node);
                    continue;
                }
                if (p.slot === "modal.overlay" && p.node && p.node.action) {
                    host_1.activeModalClose = { patchId: p.patchId, action: p.node.action };
                }
                var slotName = p.slot || "menu.actions";
                var container = ensureSlotContainer(host_1, doc, obs.phase, slotName);
                var wrapper = (0, widgets_1.renderDeclarativeNode)(host_1, doc, p.patchId, p.node);
                wrapper.id = "simoder-patch-" + p.patchId;
                wrapper.setAttribute("data-simoder-patch", p.patchId);
                if (p.op === "prepend" && container.firstChild) {
                    container.insertBefore(wrapper, container.firstChild);
                }
                else if (p.op === "insert_before" && p.target && container.querySelector) {
                    var beforeRef = container.querySelector("[data-simoder-target='" + String(p.target) + "']");
                    if (beforeRef && beforeRef.parentNode === container) {
                        container.insertBefore(wrapper, beforeRef);
                    }
                    else {
                        container.appendChild(wrapper);
                    }
                }
                else if (p.op === "insert_after" && p.target && container.querySelector) {
                    var afterRef = container.querySelector("[data-simoder-target='" + String(p.target) + "']");
                    if (afterRef && afterRef.parentNode === container) {
                        container.insertBefore(wrapper, afterRef.nextSibling);
                    }
                    else {
                        container.appendChild(wrapper);
                    }
                }
                else {
                    container.appendChild(wrapper);
                }
                positionSlotContainer(host_1, doc, container, obs.phase, slotName);
            }
            fitModalScrollPanels(host_1, doc);
            host_1.revision = packet.revision;
            host_1.reloadGen = reqReloadGen;
            host_1.lastPhase = obs.phase;
            if (focusRestore && doc.querySelector) {
                var restoredWrap = doc.querySelector("[data-simoder-target='" + focusRestore.target.replace(/'/g, "") + "']");
                var restoredInp = restoredWrap && restoredWrap.querySelector ? restoredWrap.querySelector("input") : null;
                if (restoredInp && typeof restoredInp.focus === "function") {
                    try {
                        if (restoredInp.value !== focusRestore.value) {
                            restoredInp.value = focusRestore.value;
                        }
                        restoredInp.focus();
                        if (typeof restoredInp.setSelectionRange === "function") {
                            var valLen = restoredInp.value ? restoredInp.value.length : 0;
                            restoredInp.setSelectionRange(Math.min(focusRestore.start, valLen), Math.min(focusRestore.end, valLen));
                        }
                    }
                    catch (_e) { }
                }
            }
        }
        else {
            var safePhase = obs.phase.replace(/[^a-zA-Z0-9_-]/g, "_");
            var actionsSlot = doc.getElementById("simoder-slot-" + safePhase + "-menu_actions");
            if (actionsSlot) {
                positionSlotContainer(host_1, doc, actionsSlot, obs.phase, "menu.actions");
            }
            var regionSlot = doc.getElementById("simoder-slot-" + safePhase + "-region_actions");
            if (regionSlot) {
                positionSlotContainer(host_1, doc, regionSlot, obs.phase, "region.actions");
            }
            if (host_1.activeModalClose && (window.innerHeight || 0) !== host_1.lastModalFitH) {
                fitModalScrollPanels(host_1, doc);
            }
        }
        syncNativeModalControls(host_1);
        return JSON.stringify({
            ok: true,
            observation: obs,
            events: host_1.events.splice(0, host_1.events.length),
            consoleLogs: host_1.consoleLogs.splice(0, host_1.consoleLogs.length),
            activeRegionId: (host_1.activeRegionContext && host_1.activeRegionContext.regionId) ? String(host_1.activeRegionContext.regionId) : null,
            needsGameCss: !hasNativeGameStyles(doc),
        });
    }
    catch (err) {
        return JSON.stringify({ ok: false, error: String((err && err.message) || err) });
    }
}
  },
  "./native-templates": function(exports, module, require) {
"use strict";
/**
 * Dynamic runtime discovery of native `scrui` button (`close`, `minimize`, `pill`)
 * and `Palette_tab` 8-state control templates from live EAWebKit / `gUIManager` memory.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.resolveNativeButtonTemplate = resolveNativeButtonTemplate;
exports.resolveNativeTabTemplate = resolveNativeTabTemplate;
function validSoundId(raw) {
    if (typeof raw === "number" && raw !== 0 && !isNaN(raw)) {
        return raw;
    }
    if (typeof raw === "string" && raw.length > 0 && raw !== "0") {
        return raw;
    }
    return null;
}
function nonEmptyString(raw) {
    if (typeof raw === "string" && raw.length > 0) {
        return raw;
    }
    return null;
}
function getUiManager() {
    var w = window;
    return w.gUIManager || (w.scrui && w.scrui.gUIManager) || null;
}
function forEachControl(mgr, visitor) {
    if (!mgr) {
        return;
    }
    var queue = [];
    var rootWin = typeof mgr.GetRootWindow === "function" ? mgr.GetRootWindow() : (mgr.mRootWindow || mgr.mRootControl || null);
    if (rootWin) {
        queue.push(rootWin);
    }
    if (Array.isArray(mgr.mRootWindows)) {
        for (var i = 0; i < mgr.mRootWindows.length; i += 1) {
            if (mgr.mRootWindows[i]) {
                queue.push(mgr.mRootWindows[i]);
            }
        }
    }
    var visited = 0;
    while (queue.length > 0 && visited < 768) {
        var cur = queue.shift();
        if (!cur || typeof cur !== "object") {
            continue;
        }
        visited += 1;
        if (visitor(cur) === true) {
            return;
        }
        var children = cur.mChildren;
        if (Array.isArray(children)) {
            for (var k = 0; k < children.length; k += 1) {
                if (children[k]) {
                    queue.push(children[k]);
                }
            }
        }
    }
}
function scoreButtonRef(ref, variant) {
    if (!ref) {
        return 0;
    }
    var lower = ref.toLowerCase();
    if (variant === "minimize") {
        if (lower.indexOf("minimize") !== -1 || lower.indexOf("min_window") !== -1) {
            return 2;
        }
        if (lower.indexOf("button_min") !== -1 || lower.indexOf("/min") !== -1) {
            return 1;
        }
        return 0;
    }
    if (variant === "pill") {
        if (lower.indexOf("button_standard_medium") !== -1 || lower.indexOf("button_standard_long") !== -1) {
            return 3;
        }
        if (lower.indexOf("button_standard_short") !== -1 || lower.indexOf("button_hub_main") !== -1) {
            return 2;
        }
        return 0;
    }
    if (lower.indexOf("close_window") !== -1 || lower.indexOf("close-window") !== -1) {
        return 2;
    }
    if (lower.indexOf("button_close") !== -1 || lower.indexOf("/close") !== -1) {
        return 1;
    }
    return 0;
}
function deriveStateUri(normalUri, stateSuffix) {
    if (normalUri.indexOf("_Normal.") !== -1) {
        return normalUri.replace("_Normal.", "_" + stateSuffix + ".");
    }
    if (normalUri.indexOf("_normal.") !== -1) {
        return normalUri.replace("_normal.", "_" + stateSuffix.toLowerCase() + ".");
    }
    return normalUri;
}
function measureButtonDimension(ctrl, variant, imgEl) {
    if (variant === "pill") {
        if (ctrl && typeof ctrl.mWidth === "number" && typeof ctrl.mHeight === "number" && ctrl.mWidth >= 48 && ctrl.mHeight >= 20) {
            return { width: Math.round(ctrl.mWidth), height: Math.round(ctrl.mHeight) };
        }
        return { width: 110, height: 28 };
    }
    var rootEl = ctrl && ctrl.mRootElement ? ctrl.mRootElement : null;
    if (rootEl && typeof rootEl.getBoundingClientRect === "function") {
        var r = rootEl.getBoundingClientRect();
        if (r && r.width >= 12 && r.width <= 48 && r.height >= 12 && r.height <= 48) {
            return { width: Math.round(r.width), height: Math.round(r.height) };
        }
    }
    var checkImg = imgEl || (ctrl && ctrl.mImageElement ? ctrl.mImageElement : null);
    if (checkImg) {
        var nw = checkImg.naturalWidth || checkImg.width || 0;
        var nh = checkImg.naturalHeight || checkImg.height || 0;
        if (nw >= 12 && nw <= 48 && nh >= 12 && nh <= 48) {
            return { width: Math.round(nw), height: Math.round(nh) };
        }
    }
    if (ctrl && typeof ctrl.mWidth === "number" && typeof ctrl.mHeight === "number" && ctrl.mWidth >= 12 && ctrl.mWidth <= 48 && ctrl.mHeight >= 12 && ctrl.mHeight <= 48) {
        return { width: Math.round(ctrl.mWidth), height: Math.round(ctrl.mHeight) };
    }
    return { width: 22, height: 22 };
}
function isImageStyleUri(raw) {
    if (!raw) {
        return false;
    }
    return raw.indexOf("/") !== -1 || /\.(png|jpg|jpeg|dds)$/i.test(raw);
}
function buildButtonTemplateFromControl(ctrl, variant, fallbackSrc, fallbackImgCls, fallbackImgEl) {
    var styleList = ctrl && Array.isArray(ctrl.mStyleList) ? ctrl.mStyleList : null;
    var s0 = nonEmptyString(styleList && styleList[0]) || nonEmptyString(fallbackSrc);
    if (!s0 || (variant === "pill" && !isImageStyleUri(s0))) {
        return null;
    }
    var hoverSuffix = variant === "pill" ? "Highlighted" : "Highlight";
    var s1 = nonEmptyString(styleList && styleList[1]) || deriveStateUri(s0, hoverSuffix);
    var s2 = nonEmptyString(styleList && styleList[2]) || deriveStateUri(s0, "Selected");
    var s3 = nonEmptyString(styleList && styleList[3]) || deriveStateUri(s0, "Disabled");
    var imgCls = "windowImage";
    if (ctrl && ctrl.mImageElement && typeof ctrl.mImageElement.className === "string" && ctrl.mImageElement.className) {
        imgCls = String(ctrl.mImageElement.className).replace(/^\s+|\s+$/g, "") || "windowImage";
    }
    else if (fallbackImgCls) {
        imgCls = String(fallbackImgCls).replace(/^\s+|\s+$/g, "") || "windowImage";
    }
    var dims = measureButtonDimension(ctrl, variant, fallbackImgEl);
    return {
        states: [s0, s1, s2, s3],
        wrapperClassName: "cButton cButtonNormal",
        imageClassName: imgCls,
        width: dims.width,
        height: dims.height,
        audioOn: ctrl ? validSoundId(ctrl.mAudioMouseOnID) : null,
        audioOff: ctrl ? validSoundId(ctrl.mAudioMouseOffID) : null,
        audioDown: ctrl ? validSoundId(ctrl.mAudioMouseDownID) : null,
        audioUp: ctrl ? validSoundId(ctrl.mAudioMouseUpID) : null,
    };
}
/**
 * Dynamically discover a native button descriptor (`"close"`, `"minimize"`, or `"pill"`)
 * from live `gUIManager` controls or DOM elements in memory, caching per `(variant, phase, reloadGen)`.
 */
function resolveNativeButtonTemplate(host, doc, variant) {
    var curGen = host && typeof host.reloadGen === "number" ? host.reloadGen : 0;
    var curPhase = host && typeof host.lastPhase === "string" ? host.lastPhase : "";
    var cacheKey = variant + ":" + curPhase;
    if (host &&
        host.nativeButtonTemplates &&
        host.nativeButtonTemplatesGen === curGen &&
        Object.prototype.hasOwnProperty.call(host.nativeButtonTemplates, cacheKey)) {
        return host.nativeButtonTemplates[cacheKey];
    }
    var cacheResult = function (built) {
        if (host) {
            if (host.nativeButtonTemplatesGen !== curGen || !host.nativeButtonTemplates) {
                host.nativeButtonTemplates = {};
                host.nativeButtonTemplatesGen = curGen;
            }
            host.nativeButtonTemplates[cacheKey] = built;
        }
        return built;
    };
    var mgr = getUiManager();
    var bestCtrl = null;
    var bestScore = 0;
    if (mgr && typeof mgr.FindControlByID === "function") {
        var probeIds = variant === "minimize"
            ? [245250678]
            : variant === "pill"
                ? [240329402, 212665064, 239986074, 237051648]
                : [245250668, 242932892];
        for (var pi = 0; pi < probeIds.length; pi += 1) {
            var probed = mgr.FindControlByID(probeIds[pi]);
            if (probed) {
                var built = buildButtonTemplateFromControl(probed, variant, null, null, null);
                if (built) {
                    return cacheResult(built);
                }
            }
        }
    }
    if (mgr) {
        forEachControl(mgr, function (ctrl) {
            var styles = ctrl && Array.isArray(ctrl.mStyleList) ? ctrl.mStyleList : null;
            if (!styles || styles.length === 0) {
                return false;
            }
            var score = scoreButtonRef(nonEmptyString(styles[0]), variant);
            if (score <= 0) {
                return false;
            }
            var rootEl = ctrl.mRootElement;
            if (rootEl && typeof rootEl.getBoundingClientRect === "function") {
                var r = rootEl.getBoundingClientRect();
                if (variant === "pill") {
                    if (r && r.width >= 60 && r.height >= 20 && r.height <= 48) {
                        score += 2;
                    }
                }
                else if (r && r.width >= 12 && r.width <= 48 && r.height >= 12 && r.height <= 48) {
                    score += 2;
                }
            }
            if (score > bestScore) {
                bestScore = score;
                bestCtrl = ctrl;
                if (score >= 4 && nonEmptyString(styles[1])) {
                    return true;
                }
            }
            return false;
        });
    }
    if (bestCtrl) {
        var built = buildButtonTemplateFromControl(bestCtrl, variant, null, null, null);
        if (built) {
            return cacheResult(built);
        }
    }
    if (doc && doc.querySelectorAll) {
        var scrui = window.scrui;
        var imgs = doc.querySelectorAll("img.windowImage, img");
        for (var i = 0; i < imgs.length; i += 1) {
            var img = imgs[i];
            var attrSrc = img && typeof img.getAttribute === "function" ? img.getAttribute("src") : null;
            var rawSrc = nonEmptyString(attrSrc) || nonEmptyString(img && img.src);
            if (scoreButtonRef(rawSrc, variant) <= 0) {
                continue;
            }
            var parentEl = img.parentNode;
            var ctrl = parentEl
                ? (parentEl.mControl || (scrui && typeof scrui.GetControlFromElement === "function" ? scrui.GetControlFromElement(parentEl) : null))
                : null;
            var built = buildButtonTemplateFromControl(ctrl, variant, rawSrc, img.className, img);
            if (built) {
                return cacheResult(built);
            }
        }
    }
    return cacheResult(null);
}
/**
 * Dynamically discover the native 8-state `Palette_tab` radio-button template
 * (`Button_Standard_Short_*`) from live `gUIManager` controls.
 */
function resolveNativeTabTemplate(host, _doc) {
    var curGen = host && typeof host.reloadGen === "number" ? host.reloadGen : 0;
    var curPhase = host && typeof host.lastPhase === "string" ? host.lastPhase : "";
    var cacheKey = "tab:" + curPhase;
    if (host &&
        host.nativeTabTemplates &&
        host.nativeTabTemplatesGen === curGen &&
        Object.prototype.hasOwnProperty.call(host.nativeTabTemplates, cacheKey)) {
        return host.nativeTabTemplates[cacheKey];
    }
    var cacheTab = function (tpl) {
        if (host) {
            if (host.nativeTabTemplatesGen !== curGen || !host.nativeTabTemplates) {
                host.nativeTabTemplates = {};
                host.nativeTabTemplatesGen = curGen;
            }
            host.nativeTabTemplates[cacheKey] = tpl;
        }
        return tpl;
    };
    var mgr = getUiManager();
    var tabCtrl = null;
    if (mgr && typeof mgr.FindControlByID === "function") {
        tabCtrl = mgr.FindControlByID(204051110);
    }
    if (!tabCtrl && mgr) {
        forEachControl(mgr, function (ctrl) {
            var styles = ctrl && Array.isArray(ctrl.mStyleList) ? ctrl.mStyleList : null;
            var s0 = nonEmptyString(styles && styles[0]);
            if (s0 && s0.toLowerCase().indexOf("button_standard_short") !== -1) {
                tabCtrl = ctrl;
                return true;
            }
            return false;
        });
    }
    var styles = tabCtrl && Array.isArray(tabCtrl.mStyleList) ? tabCtrl.mStyleList : null;
    var s0 = nonEmptyString(styles && styles[0]);
    if (!s0 || !isImageStyleUri(s0)) {
        return cacheTab(null);
    }
    var s1 = nonEmptyString(styles && styles[1]) || deriveStateUri(s0, "Highlighted");
    var s2 = nonEmptyString(styles && styles[2]) || s0;
    var s3 = nonEmptyString(styles && styles[3]) || deriveStateUri(s0, "Disabled");
    var s4 = nonEmptyString(styles && styles[4]) || deriveStateUri(s0, "Selected");
    var s5 = nonEmptyString(styles && styles[5]) || deriveStateUri(s0, "SelectedHigh");
    var s6 = nonEmptyString(styles && styles[6]) || s4;
    var s7 = nonEmptyString(styles && styles[7]) || s3;
    return cacheTab({
        states: [s0, s1, s2, s3, s4, s5, s6, s7],
        audioOn: tabCtrl ? validSoundId(tabCtrl.mAudioMouseOnID) : null,
        audioOff: tabCtrl ? validSoundId(tabCtrl.mAudioMouseOffID) : null,
        audioDown: tabCtrl ? validSoundId(tabCtrl.mAudioMouseDownID) : null,
        audioUp: tabCtrl ? validSoundId(tabCtrl.mAudioMouseUpID) : null,
    });
}
  },
  "./phase-observer": function(exports, module, require) {
"use strict";
/**
 * Observes active SimCity EAWebKit phase, visible view identifiers, and game locale (`mLocaleCode`).
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.observeCurrentViews = observeCurrentViews;
var scrui_adapter_1 = require("./scrui-adapter");
var vanilla_clone_1 = require("./anchors/vanilla-clone");
function detectPhase(host) {
    var w = window;
    if (typeof w.__simoderMockPhase === "string" && w.__simoderMockPhase.length > 0) {
        return w.__simoderMockPhase;
    }
    var sim = w.simcity || null;
    var client = w.Client || null;
    var mgr = (0, scrui_adapter_1.getUiManager)();
    if (sim && sim.gUpdater && client && typeof client.RequestUpdaterData === "function") {
        return "launcher.menu";
    }
    if (sim && sim.gCurtainUIHandler && sim.gCurtainUIHandler.mMoviePlaying === true) {
        return "intro";
    }
    if (client && typeof client.RequestGameData === "function") {
        host.simoderProbing = true;
        try {
            var fin = client.RequestGameData("isLoadingFinalized");
            if (typeof fin === "string") {
                fin = JSON.parse(fin);
            }
            if (fin && fin.json !== undefined) {
                fin = fin.json;
            }
            if (fin === true) {
                var boxId = client.RequestGameData("activeBoxId");
                if (typeof boxId === "string") {
                    boxId = JSON.parse(boxId);
                }
                if (boxId && boxId.json !== undefined) {
                    boxId = boxId.json;
                }
                if (boxId !== undefined && boxId !== null && String(boxId) !== "0") {
                    if (typeof (sim === null || sim === void 0 ? void 0 : sim.IsOptionMenuVisible) === "function") {
                        return sim.IsOptionMenuVisible() ? "ingame.options" : "ingame.hud";
                    }
                    if (mgr && typeof mgr.FindControlByID === "function") {
                        var escBtn = mgr.FindControlByID(212665064);
                        if (escBtn) {
                            return (0, vanilla_clone_1.isCtrlVisible)(escBtn) ? "ingame.options" : "ingame.hud";
                        }
                    }
                    return "ingame.options";
                }
                return "main.menu";
            }
        }
        catch (_err) {
            /* ignore transient query error before preload finishes */
        }
        finally {
            host.simoderProbing = false;
        }
    }
    if (sim && sim.cLauncher3D) {
        return sim.cLauncher3D.mPreloadDone === true ? "main.menu" : "loading";
    }
    return "cold";
}
function observeCurrentViews(host) {
    var mgr = (0, scrui_adapter_1.getUiManager)();
    var locale = "en-us";
    if (mgr && mgr.mLocaleManager && typeof mgr.mLocaleManager.mLocaleCode === "string" && mgr.mLocaleManager.mLocaleCode.length > 0) {
        locale = String(mgr.mLocaleManager.mLocaleCode);
    }
    var phase = detectPhase(host);
    var activeViews = [];
    if (phase === "launcher.menu" || phase === "main.menu") {
        activeViews.push(phase);
    }
    else if (phase === "ingame.options") {
        activeViews.push("ingame.hud");
        activeViews.push("ingame.options");
    }
    else if (phase === "ingame.hud") {
        activeViews.push("ingame.hud");
    }
    return { phase: phase, activeViews: activeViews, locale: locale };
}
  },
  "./reconciler/drawable": function(exports, module, require) {
"use strict";
/**
 * Unified 4- and 8-state SimCity drawable controller (`css`, `nine_slice`, `image`)
 * matching `7D14BE70.js` (`cControlBase` / `cButton`) and OpenSCP `makeStateful`.
 * Strict ES5 runtime compatibility (no WeakMap/Set/Array.from).
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.NINE_SLICE_PINS = void 0;
exports.attachGameDrawable = attachGameDrawable;
var vanilla_clone_1 = require("../anchors/vanilla-clone");
var scrui_adapter_1 = require("../scrui-adapter");
exports.NINE_SLICE_PINS = [
    "pinTopLeft",
    "pinTop",
    "pinTopRight",
    "pinRight",
    "pinBottomRight",
    "pinBottom",
    "pinBottomLeft",
    "pinLeft",
    "pinCenter",
];
function clampStateIndex(stateIdx, len, selected) {
    if (len <= 0) {
        return 0;
    }
    var target = stateIdx;
    if (selected) {
        if (stateIdx === 1) {
            target = 5;
        }
        else if (stateIdx === 2) {
            target = 6;
        }
        else if (stateIdx === 3) {
            target = 7;
        }
        else {
            target = 4;
        }
    }
    if (target >= len) {
        target = selected && len > 4 ? 4 : Math.min(stateIdx, len - 1);
    }
    return Math.max(0, Math.min(target, len - 1));
}
function splitTokens(raw) {
    var out = [];
    var parts = String(raw || "").split(/\s+/);
    for (var i = 0; i < parts.length; i += 1) {
        if (parts[i]) {
            out.push(parts[i]);
        }
    }
    return out;
}
function collectDistinctTokens(states) {
    var seen = {};
    var out = [];
    for (var i = 0; i < states.length; i += 1) {
        var toks = splitTokens(states[i]);
        for (var j = 0; j < toks.length; j += 1) {
            if (!seen[toks[j]]) {
                seen[toks[j]] = true;
                out.push(toks[j]);
            }
        }
    }
    return out;
}
function resolveDrawableImageUrl(raw) {
    if (!raw || raw.toLowerCase() === "none") {
        return "";
    }
    if (raw.indexOf("data:") === 0 || raw.indexOf("/game/asset/") === 0) {
        return raw;
    }
    if (typeof window !== "undefined" && window.__simoderMockPhase === "app.window") {
        var clean = raw.replace(/^(\.\.\/)+/, "").replace(/^\/+/, "");
        return "/game/asset/" + clean;
    }
    return raw;
}
function cButtonStateClass(idx, selected) {
    if (selected) {
        if (idx === 3) {
            return "cButtonSelectedDisabled";
        }
        if (idx === 2) {
            return "cButtonSelectedDown";
        }
        if (idx === 1) {
            return "cButtonSelectedRollover";
        }
        return "cButtonSelectedNormal";
    }
    if (idx === 3) {
        return "cButtonDisabled";
    }
    if (idx === 2) {
        return "cButtonDown";
    }
    if (idx === 1) {
        return "cButtonRollover";
    }
    return "cButtonNormal";
}
function applyCssClasses(el, distinct, activeStr, stateIdx, selected) {
    var tokens = splitTokens(el.className || "");
    var kept = [];
    var removeMap = {};
    for (var i = 0; i < distinct.length; i += 1) {
        removeMap[distinct[i]] = true;
    }
    var cbtnStates = [
        "cButtonNormal", "cButtonRollover", "cButtonDown", "cButtonDisabled",
        "cButtonSelectedNormal", "cButtonSelectedRollover", "cButtonSelectedDown", "cButtonSelectedDisabled",
    ];
    var hasCButton = false;
    for (var i = 0; i < tokens.length; i += 1) {
        var t = tokens[i];
        if (t === "cButton") {
            hasCButton = true;
        }
        var isCBtnState = false;
        for (var k = 0; k < cbtnStates.length; k += 1) {
            if (t === cbtnStates[k]) {
                isCBtnState = true;
                break;
            }
        }
        if (!removeMap[t] && !isCBtnState) {
            kept.push(t);
        }
    }
    if (hasCButton) {
        kept.push(cButtonStateClass(stateIdx, selected));
    }
    var nextTokens = splitTokens(activeStr);
    for (var i = 0; i < nextTokens.length; i += 1) {
        kept.push(nextTokens[i]);
    }
    el.className = kept.join(" ");
}
function ensureNineSliceChildren(doc, el, stateClass) {
    if (el.style && (!el.style.position || el.style.position === "static")) {
        el.style.position = "relative";
    }
    var existing = [];
    if (el.childNodes) {
        for (var i = 0; i < el.childNodes.length; i += 1) {
            var ch = el.childNodes[i];
            if (ch && ch.getAttribute && ch.getAttribute("data-simoder-nineslice") === "1") {
                existing.push(ch);
            }
        }
    }
    if (existing.length === 9) {
        for (var i = 0; i < 9; i += 1) {
            existing[i].className = exports.NINE_SLICE_PINS[i] + (stateClass ? " " + stateClass : "");
        }
        return;
    }
    var firstNonSlice = el.firstChild || null;
    for (var i = 0; i < exports.NINE_SLICE_PINS.length; i += 1) {
        var piece = doc.createElement("div");
        piece.className = exports.NINE_SLICE_PINS[i] + (stateClass ? " " + stateClass : "");
        if (piece.setAttribute) {
            piece.setAttribute("data-simoder-nineslice", "1");
        }
        if (piece.style) {
            piece.style.position = "absolute";
            piece.style.pointerEvents = "none";
        }
        if (firstNonSlice) {
            el.insertBefore(piece, firstNonSlice);
        }
        else {
            el.appendChild(piece);
        }
    }
}
/**
 * Attach a 4- or 8-state SimCity drawable (`css`, `nine_slice`, `image`) with optional
 * interactive hover/down/click/audio handling onto `el`.
 */
function attachGameDrawable(doc, el, spec) {
    var states = spec.states || [];
    var selected = spec.selected === true;
    var isDisabled = spec.disabled === true;
    var distinctCss = spec.kind === "css" ? collectDistinctTokens(states) : [];
    if (el.style) {
        el.style.outline = "none";
        el.style.cursor = "";
    }
    var paintState = function (rawIdx) {
        var effectiveIdx = isDisabled ? 3 : rawIdx;
        var idx = clampStateIndex(effectiveIdx, states.length, selected);
        var val = states[idx] || states[0] || "";
        if (spec.kind === "css") {
            applyCssClasses(el, distinctCss, val, effectiveIdx, selected);
        }
        else if (spec.kind === "nine_slice") {
            ensureNineSliceChildren(doc, el, val);
        }
        else if (spec.kind === "image") {
            var url = resolveDrawableImageUrl(val);
            if (el.style) {
                el.style.backgroundImage = url ? "url('" + url + "')" : "none";
                el.style.backgroundSize = "100% 100%";
                el.style.backgroundRepeat = "no-repeat";
            }
        }
        if (spec.hoverScale && spec.hoverScale !== 1 && !isDisabled) {
            if (effectiveIdx === 1) {
                (0, vanilla_clone_1.animateCloneScale)(el, spec.hoverScale, 110);
            }
            else if (effectiveIdx === 2) {
                (0, vanilla_clone_1.animateCloneScale)(el, 0.985, 60);
            }
            else if (effectiveIdx === 0) {
                (0, vanilla_clone_1.animateCloneScale)(el, 1, 110);
            }
        }
    };
    var playAudio = function (kind) {
        if (spec.audio) {
            var id = kind === "on"
                ? spec.audio.on
                : (kind === "off" ? spec.audio.off : (kind === "down" ? spec.audio.down : spec.audio.up));
            if ((0, scrui_adapter_1.playSoundById)(id || null)) {
                return;
            }
        }
        if (spec.host) {
            (0, scrui_adapter_1.playNativeSound)(spec.host, kind === "down" ? "down" : "hover");
        }
    };
    paintState(isDisabled ? 3 : 0);
    var interactive = typeof spec.onActivate === "function" || states.length > 1;
    if (!interactive) {
        return el;
    }
    el.onmouseover = function () {
        if (isDisabled || el.__simoderHover) {
            return;
        }
        el.__simoderHover = true;
        playAudio("on");
        paintState(1);
    };
    el.onmouseout = function (e) {
        var rel = e ? (e.relatedTarget || e.toElement) : null;
        if (rel && el.contains && (rel === el || el.contains(rel))) {
            return;
        }
        el.__simoderHover = false;
        el.__simoderDown = false;
        if (!isDisabled) {
            playAudio("off");
            paintState(0);
        }
    };
    el.onmousedown = function () {
        if (isDisabled) {
            return;
        }
        el.__simoderDown = true;
        playAudio("down");
        paintState(2);
    };
    el.onmouseup = function () {
        if (isDisabled) {
            return;
        }
        el.__simoderDown = false;
        playAudio("up");
        paintState(el.__simoderHover ? 1 : 0);
    };
    if (typeof spec.onActivate === "function") {
        var activate_1 = spec.onActivate;
        el.onclick = function () {
            if (isDisabled) {
                return;
            }
            activate_1();
            if (typeof el.blur === "function") {
                try {
                    el.blur();
                }
                catch (_e) { }
            }
        };
    }
    return el;
}
  },
  "./reconciler/icon-button": function(exports, module, require) {
"use strict";
/**
 * Reusable round/square `IconButton` & `CloseButton` renderer backed by `cva` variants,
 * live `scrui` 4-state templates (`close` / `minimize`), and native UI audio events.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.iconButtonVariants = exports.ICON_REGISTRY = void 0;
exports.attachNativeButtonBehavior = attachNativeButtonBehavior;
exports.createNativeIconButton = createNativeIconButton;
exports.createNativeCloseButton = createNativeCloseButton;
var cva_1 = require("../utils/cva");
var scrui_adapter_1 = require("../scrui-adapter");
exports.ICON_REGISTRY = {
    close: { glyph: "\u00D7", label: "Close" },
    minimize: { glyph: "\u2212", label: "Minimize" },
    play: { glyph: "\u25B6", label: "Play" },
    settings: { glyph: "\u2699", label: "Settings" },
    refresh: { glyph: "\u21BB", label: "Refresh" },
    check: { glyph: "\u2713", label: "Confirm" },
    warning: { glyph: "\u26A0", label: "Warning" },
    plus: { glyph: "+", label: "Add" },
    "chevron-left": { glyph: "\u2039", label: "Previous" },
    "chevron-right": { glyph: "\u203A", label: "Next" },
};
exports.iconButtonVariants = (0, cva_1.cva)("simoder-icon-btn", {
    variants: {
        shape: {
            round: "simoder-icon-btn-round",
            square: "simoder-icon-btn-square",
        },
        size: {
            sm: "simoder-icon-btn-sm",
            md: "simoder-icon-btn-md",
            lg: "simoder-icon-btn-lg",
        },
        placement: {
            "top-right": "simoder-close-btn",
            inline: "simoder-close-btn simoder-close-btn-inline",
        },
    },
    defaultVariants: {
        shape: "round",
        size: "md",
        placement: "inline",
    },
});
/**
 * Attach shared 4-state (`Normal`, `Rollover`, `Down`, `Disabled`) mouse, keyboard,
 * and `scrui` audio behavior to any interactive button element.
 */
function attachNativeButtonBehavior(root, opts) {
    var isDisabled = opts.disabled === true;
    if (root && root.style) {
        root.style.outline = "none";
    }
    var setState = function (idx) {
        var stCls = idx === 3
            ? "cButtonDisabled"
            : (idx === 2 ? "cButtonDown" : (idx === 1 ? "cButtonRollover" : "cButtonNormal"));
        var nextCls = String(root.className || "").replace(/\bcButton(Normal|Rollover|Down|Disabled)\b/g, stCls);
        if (nextCls.indexOf(stCls) === -1) {
            nextCls += " " + stCls;
        }
        root.className = nextCls;
        if (opts.onStateChange) {
            opts.onStateChange(idx);
        }
    };
    var playSound = function (kind) {
        if (opts.audio) {
            var direct = kind === "on"
                ? opts.audio.on
                : (kind === "off" ? opts.audio.off : (kind === "down" ? opts.audio.down : opts.audio.up));
            if ((0, scrui_adapter_1.playSoundById)(direct || null)) {
                return;
            }
        }
        if (kind === "on") {
            (0, scrui_adapter_1.playNativeSound)(opts.host, "hover");
        }
        else if (kind === "down") {
            (0, scrui_adapter_1.playNativeSound)(opts.host, "down");
        }
    };
    if (isDisabled) {
        setState(3);
        return root;
    }
    root.onmouseover = function () {
        if (!root.__simoderHover) {
            root.__simoderHover = true;
            playSound("on");
        }
        setState(root.__simoderDown ? 2 : 1);
    };
    root.onmouseout = function (e) {
        var rel = e ? (e.relatedTarget || e.toElement) : null;
        if (rel && root.contains && (rel === root || root.contains(rel))) {
            return;
        }
        if (root.__simoderHover) {
            root.__simoderHover = false;
            root.__simoderDown = false;
            playSound("off");
            setState(0);
        }
    };
    root.onmousedown = function (e) {
        if (e && typeof e.button === "number" && e.button !== 0) {
            return;
        }
        root.__simoderDown = true;
        root.__simoderPlayedDown = true;
        playSound("down");
        setState(2);
    };
    root.onmouseup = function () {
        if (root.__simoderDown) {
            root.__simoderDown = false;
            playSound("up");
            setState(root.__simoderHover ? 1 : 0);
        }
    };
    root.onclick = function () {
        if (!root.__simoderPlayedDown) {
            playSound("down");
        }
        root.__simoderPlayedDown = false;
        opts.onActivate();
        if (typeof root.blur === "function") {
            try {
                root.blur();
            }
            catch (_e) { }
        }
    };
    root.onkeydown = function (e) {
        var code = e ? (e.keyCode || e.which) : 0;
        if (code === 13 || code === 32) {
            if (e && e.preventDefault) {
                e.preventDefault();
            }
            playSound("down");
            opts.onActivate();
        }
    };
    return root;
}
/**
 * Construct a reusable round/square icon button backed by `cva` variants,
 * live `scrui` 4-state templates (`close` / `minimize`), or custom icons/glyphs.
 */
function createNativeIconButton(host, doc, options) {
    var rawCls = options.className ? String(options.className) : "";
    var variant = options.variant || "custom";
    var shape = options.shape
        || (rawCls.indexOf("simoder-icon-btn-square") !== -1 ? "square" : "round");
    var size = options.size
        || (rawCls.indexOf("simoder-icon-btn-sm") !== -1 ? "sm" : (rawCls.indexOf("simoder-icon-btn-lg") !== -1 ? "lg" : "md"));
    var placement = options.placement
        || (options.inline || rawCls.indexOf("simoder-close-btn-inline") !== -1 ? "inline" : "top-right");
    var useNativeTpl = (variant === "close" || variant === "minimize") && (!options.icon || options.icon === variant);
    var tpl = useNativeTpl ? (0, scrui_adapter_1.resolveNativeButtonTemplate)(host, doc, variant) : null;
    var isDisabled = options.disabled === true;
    var root = doc.createElement("div");
    var baseCls = tpl ? tpl.wrapperClassName : "cButton cButtonNormal";
    root.className = (0, exports.iconButtonVariants)({
        shape: shape,
        size: size,
        placement: placement,
        className: [
            baseCls,
            !tpl ? "simoder-close-btn-fallback" : "",
            isDisabled ? "simoder-close-btn-disabled" : "",
            rawCls,
        ].join(" "),
    });
    var iconKey = options.icon || (variant === "minimize" ? "minimize" : (variant === "close" ? "close" : ""));
    var regEntry = iconKey && exports.ICON_REGISTRY[iconKey] ? exports.ICON_REGISTRY[iconKey] : null;
    var ariaLabel = options.tooltip || (regEntry ? regEntry.label : (iconKey || "Button"));
    if (root.setAttribute) {
        root.setAttribute("role", "button");
        root.setAttribute("tabindex", isDisabled ? "-1" : "0");
        root.setAttribute("aria-label", String(ariaLabel));
        if (options.tooltip) {
            root.setAttribute("title", String(options.tooltip));
        }
    }
    var sizePx = size === "sm" ? 18 : (size === "lg" ? 28 : 22);
    if (root.style) {
        root.style.width = (tpl ? tpl.width : sizePx) + "px";
        root.style.height = (tpl ? tpl.height : sizePx) + "px";
        if (shape === "round") {
            root.style.borderRadius = "9999px";
        }
        else {
            root.style.borderRadius = "4px";
        }
    }
    var imgEl = null;
    if (tpl) {
        imgEl = doc.createElement("img");
        imgEl.className = tpl.imageClassName;
        imgEl.src = isDisabled ? tpl.states[3] : tpl.states[0];
        if (imgEl.setAttribute) {
            imgEl.setAttribute("alt", "");
            imgEl.setAttribute("draggable", "false");
        }
        if (imgEl.style) {
            imgEl.style.display = "block";
            imgEl.style.position = "absolute";
            imgEl.style.top = "0";
            imgEl.style.left = "0";
            imgEl.style.width = "100%";
            imgEl.style.height = "100%";
            imgEl.style.pointerEvents = "none";
        }
        root.appendChild(imgEl);
    }
    else if (options.icon && (options.icon.indexOf("/") !== -1 || options.icon.indexOf("data:") === 0)) {
        imgEl = doc.createElement("img");
        imgEl.className = "simoder-icon-btn-img";
        imgEl.src = options.icon;
        if (imgEl.setAttribute) {
            imgEl.setAttribute("alt", "");
            imgEl.setAttribute("draggable", "false");
        }
        root.appendChild(imgEl);
    }
    else {
        var glyph = doc.createElement("span");
        glyph.className = "simoder-close-btn-glyph simoder-icon-btn-glyph";
        glyph.textContent = regEntry ? regEntry.glyph : (options.icon || "\u00D7");
        root.appendChild(glyph);
    }
    return attachNativeButtonBehavior(root, {
        host: host,
        disabled: isDisabled,
        onActivate: options.onActivate,
        audio: tpl ? { on: tpl.audioOn, off: tpl.audioOff, down: tpl.audioDown, up: tpl.audioUp } : null,
        onStateChange: function (idx) {
            if (imgEl && tpl && tpl.states[idx]) {
                imgEl.src = tpl.states[idx];
            }
        },
    });
}
/**
 * Construct a reusable native-styled close button backed by live in-memory `scrui`
 * 4-state images (`Normal`, `Highlight`, `Selected`, `Disabled`) and UI audio events.
 */
function createNativeCloseButton(host, doc, options) {
    return createNativeIconButton(host, doc, {
        variant: "close",
        shape: "round",
        placement: options.inline ? "inline" : "top-right",
        inline: options.inline,
        disabled: options.disabled,
        tooltip: options.tooltip,
        className: options.className,
        onActivate: options.onActivate,
    });
}
  },
  "./reconciler/native-tab-sizing": function(exports, module, require) {
"use strict";
Object.defineProperty(exports, "__esModule", { value: true });
exports.nativeTabMinWidth = nativeTabMinWidth;
exports.nativeTabWidths = nativeTabWidths;
/** @summary Calculate the minimum native tab width from its game-font text and available row width. */
function nativeTabMinWidth(textWidth, availableWidth) {
    return Math.min(Math.ceil(Math.max(0, textWidth) + 20), Math.max(0, availableWidth));
}
/** @summary Distribute remaining row space after accounting for each localized label. */
function nativeTabWidths(minimums, availableWidth) {
    var total = 0;
    for (var i = 0; i < minimums.length; i += 1) {
        total += minimums[i];
    }
    var extra = minimums.length ? Math.max(0, Math.floor((availableWidth - total - minimums.length) / minimums.length)) : 0;
    return minimums.map(function (width) { return width + extra; });
}
  },
  "./reconciler/scrui-forms": function(exports, module, require) {
"use strict";
/**
 * Native SimCity form controls (`SettingsDropdown.js` `cDropDown`, `SettingsSlider.js`,
 * `SettingsCheckbox.js`, `ProgressBar_horizontal.js`, and `cTextInput`) instantiated
 * directly via `window.scrui.cControlBase.Deserialize`.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderNativeDropdownNode = renderNativeDropdownNode;
exports.renderNativeSliderNode = renderNativeSliderNode;
exports.renderNativeCheckboxNode = renderNativeCheckboxNode;
exports.renderNativeProgressNode = renderNativeProgressNode;
var cva_1 = require("../utils/cva");
function stripLocaleStringsDeep(node) {
    if (!node || typeof node !== "object") {
        return;
    }
    delete node.localeString;
    delete node.tooltipLocaleString;
    delete node.placeholderLocaleString;
    var kids = node.children || [];
    for (var i = 0; i < kids.length; i += 1) {
        stripLocaleStringsDeep(kids[i]);
    }
}
function zeroControlIdsDeep(node, keepIds) {
    if (!node || typeof node !== "object") {
        return;
    }
    if (typeof node.controlID === "number" && !keepIds[node.controlID]) {
        node.controlID = 0;
    }
    var kids = node.children || [];
    for (var i = 0; i < kids.length; i += 1) {
        zeroControlIdsDeep(kids[i], keepIds);
    }
}
function getScruiRoot(host) {
    var scrui = typeof window !== "undefined" ? window.scrui : null;
    var mgr = scrui && scrui.gUIManager;
    var parent = mgr && typeof mgr.GetRootWindow === "function" ? mgr.GetRootWindow() : null;
    if (!scrui || !parent || !scrui.cControlBase || typeof scrui.cControlBase.Deserialize !== "function") {
        return null;
    }
    if (host && host.gameLayouts && mgr.mCachedLayouts) {
        var keys = Object.keys(host.gameLayouts);
        for (var i = 0; i < keys.length; i += 1) {
            var k = keys[i];
            if (host.gameLayouts[k] && !mgr.mCachedLayouts[k]) {
                mgr.mCachedLayouts[k] = host.gameLayouts[k];
            }
        }
    }
    return { scrui: scrui, parent: parent };
}
function registerTrackedControl(host, doc, control, w, h, className, sourceRef) {
    host.nativeLayoutControls = host.nativeLayoutControls || [];
    host.nativeLayoutControls.push(control);
    var wrap = doc.createElement("div");
    wrap.className = (0, cva_1.cx)("simoder-native-control", className);
    if (wrap.style) {
        wrap.style.position = "relative";
        wrap.style.display = "block";
        wrap.style.width = Math.round(w) + "px";
        wrap.style.height = Math.round(h) + "px";
        wrap.style.pointerEvents = "none";
    }
    if (control.mRootElement) {
        if (sourceRef && control.mRootElement.setAttribute) {
            control.mRootElement.setAttribute("data-simoder-source", sourceRef);
        }
        if (control.mRootElement.style) {
            control.mRootElement.style.pointerEvents = "auto";
            control.mRootElement.style.left = "0px";
            control.mRootElement.style.top = "0px";
        }
    }
    wrap.appendChild(control.mRootElement);
    wrap.__nativeControl = control;
    control.__simoderModalWrapper = wrap;
    return wrap;
}
function renderUnavailable(doc, label, ref) {
    var diag = doc.createElement("div");
    diag.className = "simoder-text-muted Body_10_LT_Vmid_Grey";
    diag.textContent = label + " unavailable (" + (ref || "missing source") + ")";
    return diag;
}
/** Render SimCity's `Layouts/GlobalUI/SettingsDropdown.js` (`scrui.cDropDown`, control `241695798`). */
function renderNativeDropdownNode(host, doc, patchId, node, pushEvent) {
    var sourceRef = String(node.source || "Layouts/GlobalUI/SettingsDropdown.js");
    var rawTree = host && host.gameLayouts ? host.gameLayouts[sourceRef] : null;
    var rt = getScruiRoot(host);
    var opts = Array.isArray(node.options) ? node.options : [];
    if (rt && rawTree) {
        var clone = JSON.parse(JSON.stringify(rawTree));
        stripLocaleStringsDeep(clone);
        var hasLabel = typeof node.label === "string" && node.label.length > 0;
        var ddSource = clone;
        if (!hasLabel && clone.type !== "cDropDown") {
            var findHolder_1 = function (n) {
                if (!n || typeof n !== "object") {
                    return null;
                }
                if (n.controlID === 241696283) {
                    return n;
                }
                var ch = n.children || [];
                for (var i = 0; i < ch.length; i += 1) {
                    var f = findHolder_1(ch[i]);
                    if (f) {
                        return f;
                    }
                }
                return null;
            };
            var holder = findHolder_1(clone);
            if (holder && Array.isArray(holder.children)) {
                var boxW = typeof node.width === "number" && node.width > 80 ? node.width : 195;
                holder.left = 0;
                holder.top = 0;
                holder.horizontalPinType = 0;
                holder.width = boxW;
                holder.height = 28;
                var kept = [];
                for (var ci = 0; ci < holder.children.length; ci += 1) {
                    var ch = holder.children[ci];
                    if (!ch || ch.controlID === 241695679) {
                        continue;
                    }
                    if (ch.controlID === 241695798 || ch.type === "cDropDown") {
                        ch.left = 0;
                        ch.top = 1;
                        ch.width = boxW;
                        ch.horizontalPinType = 2;
                        if (Array.isArray(ch.children) && ch.children[0]) {
                            ch.children[0].width = Math.max(40, boxW - 28);
                            ch.children[0].horizontalPinType = 2;
                        }
                    }
                    else if (ch.instanceID === 6) {
                        ch.left = Math.max(20, boxW - 26);
                        ch.top = 6;
                        ch.horizontalPinType = 1;
                    }
                    kept.push(ch);
                }
                holder.children = kept;
                ddSource = holder;
            }
        }
        zeroControlIdsDeep(ddSource, { 241695679: true, 241695798: true, 246636721: true });
        ddSource.left = 0;
        ddSource.top = 0;
        if (hasLabel) {
            ddSource.horizontalPinType = 0;
            ddSource.width = Math.max(typeof node.width === "number" ? node.width : 480, 440);
        }
        var control = rt.scrui.cControlBase.Deserialize(ddSource, rt.parent);
        if (control && control.mRootElement) {
            var ddCtrl_1 = control.mType === "cDropDown" || typeof control.SetItemData === "function"
                ? control
                : (typeof control.FindControlByID === "function" ? control.FindControlByID(241695798) : null);
            var lblCtrl = hasLabel && typeof control.FindControlByID === "function"
                ? control.FindControlByID(241695679)
                : null;
            if (lblCtrl && typeof lblCtrl.SetText === "function") {
                if (typeof lblCtrl.SetPosition === "function") {
                    lblCtrl.SetPosition(-106, 7, 210, 28);
                }
                if (typeof lblCtrl.SetTextWrap === "function") {
                    lblCtrl.SetTextWrap(false);
                }
                lblCtrl.SetText(String(node.label));
            }
            var totalW = ddSource.width || (hasLabel ? 480 : 195);
            var totalH = ddSource.height || (hasLabel ? 38 : 28);
            control.SetPosition(0, 0, totalW, totalH);
            if (ddCtrl_1 && typeof ddCtrl_1.SetItemData === "function") {
                var itemLabels = [];
                var selIdx = 0;
                var curVal = node.value !== undefined && node.value !== null ? String(node.value) : "";
                for (var i = 0; i < opts.length; i += 1) {
                    itemLabels.push(String(opts[i].label || opts[i].value || ""));
                    if (String(opts[i].value) === curVal) {
                        selIdx = i;
                    }
                }
                ddCtrl_1.SetItemData(itemLabels);
                if (typeof ddCtrl_1.SetEnabled === "function") {
                    ddCtrl_1.SetEnabled(node.disabled !== true);
                }
                if (itemLabels.length > 0 && typeof ddCtrl_1.SetSelectedIndex === "function") {
                    ddCtrl_1.SetSelectedIndex(selIdx);
                }
                var choiceText = typeof ddCtrl_1.FindControlByID === "function" ? ddCtrl_1.FindControlByID(246636721) : null;
                if (choiceText && typeof choiceText.SetText === "function" && itemLabels[selIdx] !== undefined) {
                    choiceText.SetText(itemLabels[selIdx]);
                }
                var suppressInit_1 = false;
                var origSetSel_1 = ddCtrl_1.SetSelectedIndex;
                ddCtrl_1.SetSelectedIndex = function (idx) {
                    origSetSel_1.call(ddCtrl_1, idx);
                    if (!suppressInit_1 && opts[idx]) {
                        pushEvent(host, patchId, node.action || "change", node.id, String(opts[idx].value));
                    }
                };
                suppressInit_1 = true;
                if (itemLabels.length > 0) {
                    ddCtrl_1.SetSelectedIndex(selIdx);
                }
                suppressInit_1 = false;
                ddCtrl_1.mRootElement.style.pointerEvents = "auto";
                ddCtrl_1.mRootElement.style.cursor = "pointer";
                ddCtrl_1.mRootElement.onclick = function (ev) {
                    if (ev && ev.stopPropagation) {
                        ev.stopPropagation();
                    }
                    if (node.disabled === true) {
                        return;
                    }
                    if (typeof ddCtrl_1.Private_OnClick === "function") {
                        ddCtrl_1.Private_OnClick();
                    }
                };
            }
            var wrap = registerTrackedControl(host, doc, control, totalW, totalH, node.className, sourceRef);
            if (!hasLabel && wrap.style) {
                wrap.style.display = "inline-block";
                wrap.style.verticalAlign = "middle";
            }
            return wrap;
        }
    }
    return renderUnavailable(doc, "Dropdown", sourceRef);
}
/** Render SimCity's `Layouts/GlobalUI/SettingsSlider.js` (`242839779` bar + `242839808` knob). */
function renderNativeSliderNode(host, doc, patchId, node, pushEvent) {
    var sourceRef = String(node.source || "Layouts/GlobalUI/SettingsSlider.js");
    var rawTree = host && host.gameLayouts ? host.gameLayouts[sourceRef] : null;
    var rt = getScruiRoot(host);
    var sMin = typeof node.min === "number" ? node.min : 0;
    var sMax = typeof node.max === "number" && node.max > sMin ? node.max : sMin + 100;
    var sStep = typeof node.step === "number" && node.step > 0 ? node.step : 1;
    var curVal = Number(node.value !== undefined && node.value !== null ? node.value : sMin);
    if (isNaN(curVal)) {
        curVal = sMin;
    }
    curVal = Math.max(sMin, Math.min(sMax, curVal));
    if (rt && rawTree) {
        var clone = JSON.parse(JSON.stringify(rawTree));
        stripLocaleStringsDeep(clone);
        zeroControlIdsDeep(clone, { 241695679: true, 242839779: true, 242839808: true });
        clone.left = 0;
        clone.top = 0;
        var totalW = typeof node.width === "number" && node.width > 240 ? node.width : 460;
        var totalH = 40;
        clone.width = totalW;
        clone.height = totalH;
        var control = rt.scrui.cControlBase.Deserialize(clone, rt.parent);
        if (control && control.mRootElement) {
            control.SetPosition(0, 0, totalW, totalH);
            var lblCtrl_1 = typeof control.FindControlByID === "function" ? control.FindControlByID(241695679) : null;
            var barCtrl_1 = typeof control.FindControlByID === "function" ? control.FindControlByID(242839779) : null;
            var knobCtrl_1 = typeof control.FindControlByID === "function" ? control.FindControlByID(242839808) : null;
            var formatLabel_1 = function (v) {
                return (node.label ? String(node.label) + ": " : "") + String(v);
            };
            if (lblCtrl_1 && typeof lblCtrl_1.SetText === "function") {
                lblCtrl_1.SetPosition(-130, 8, 220, 26);
                lblCtrl_1.SetText(formatLabel_1(curVal));
            }
            var barLeft_1 = 110;
            var barWidth_1 = Math.max(120, totalW - 260);
            if (barCtrl_1 && typeof barCtrl_1.SetPosition === "function") {
                barCtrl_1.SetPosition(barLeft_1, 13, barWidth_1, 11);
            }
            var syncKnob_1 = function (v) {
                if (!knobCtrl_1 || typeof knobCtrl_1.SetPosition !== "function") {
                    return;
                }
                var ratio = (v - sMin) / (sMax - sMin);
                var knobX = Math.round(barLeft_1 + ratio * (barWidth_1 - 27));
                knobCtrl_1.SetPosition(knobX, 5, 27, 27);
            };
            syncKnob_1(curVal);
            if (node.disabled !== true && barCtrl_1 && barCtrl_1.mRootElement && knobCtrl_1 && knobCtrl_1.mRootElement) {
                var pickValueAtClientX_1 = function (clientX, commit) {
                    var rect = barCtrl_1.mRootElement.getBoundingClientRect();
                    if (!rect || rect.width <= 0) {
                        return;
                    }
                    var ratio = Math.max(0, Math.min(1, (clientX - rect.left) / rect.width));
                    var raw = sMin + ratio * (sMax - sMin);
                    var stepped = Math.max(sMin, Math.min(sMax, Math.round((raw - sMin) / sStep) * sStep + sMin));
                    curVal = stepped;
                    syncKnob_1(stepped);
                    if (lblCtrl_1 && typeof lblCtrl_1.SetText === "function") {
                        lblCtrl_1.SetText(formatLabel_1(stepped));
                    }
                    if (commit) {
                        pushEvent(host, patchId, node.action || "change", node.id, String(stepped));
                    }
                };
                barCtrl_1.mRootElement.style.pointerEvents = "auto";
                barCtrl_1.mRootElement.style.cursor = "pointer";
                knobCtrl_1.mRootElement.style.pointerEvents = "auto";
                knobCtrl_1.mRootElement.style.cursor = "pointer";
                var startDrag = function (ev) {
                    if (ev && ev.preventDefault) {
                        ev.preventDefault();
                    }
                    if (ev && ev.stopPropagation) {
                        ev.stopPropagation();
                    }
                    pickValueAtClientX_1(ev.clientX, false);
                    var onMove = function (me) {
                        pickValueAtClientX_1(me.clientX, false);
                    };
                    var onUp = function (ue) {
                        doc.removeEventListener("mousemove", onMove, true);
                        doc.removeEventListener("mouseup", onUp, true);
                        pickValueAtClientX_1(ue.clientX, true);
                    };
                    doc.addEventListener("mousemove", onMove, true);
                    doc.addEventListener("mouseup", onUp, true);
                };
                barCtrl_1.mRootElement.onmousedown = startDrag;
                knobCtrl_1.mRootElement.onmousedown = startDrag;
            }
            return registerTrackedControl(host, doc, control, totalW, totalH, node.className, sourceRef);
        }
    }
    return renderUnavailable(doc, "Slider", sourceRef);
}
/** Render SimCity's `Layouts/GlobalUI/SettingsCheckbox.js` (`242995460` 8-state checkbox). */
function renderNativeCheckboxNode(host, doc, patchId, node, pushEvent) {
    var sourceRef = String(node.source || "Layouts/GlobalUI/SettingsCheckbox.js");
    var rawTree = host && host.gameLayouts ? host.gameLayouts[sourceRef] : null;
    var rt = getScruiRoot(host);
    var isChecked = node.checked === true;
    if (rt && rawTree) {
        var clone = JSON.parse(JSON.stringify(rawTree));
        stripLocaleStringsDeep(clone);
        zeroControlIdsDeep(clone, { 241695679: true, 242995460: true });
        clone.left = 0;
        clone.top = 0;
        var totalW = typeof node.width === "number" && node.width > 120 ? node.width : 360;
        var totalH = 38;
        clone.width = totalW;
        clone.height = totalH;
        var control = rt.scrui.cControlBase.Deserialize(clone, rt.parent);
        if (control && control.mRootElement) {
            control.SetPosition(0, 0, totalW, totalH);
            var lblCtrl = typeof control.FindControlByID === "function" ? control.FindControlByID(241695679) : null;
            var cbCtrl_1 = typeof control.FindControlByID === "function" ? control.FindControlByID(242995460) : control;
            if (lblCtrl && typeof lblCtrl.SetText === "function") {
                lblCtrl.SetPosition(-110, 10, Math.max(120, totalW - 60), 26);
                lblCtrl.SetText(String(node.label || ""));
            }
            if (cbCtrl_1) {
                if (cbCtrl_1 !== control && typeof cbCtrl_1.SetPosition === "function") {
                    cbCtrl_1.SetPosition(totalW - 155, 7, 25, 25);
                }
                if (typeof cbCtrl_1.SetEnabled === "function") {
                    cbCtrl_1.SetEnabled(node.disabled !== true);
                }
                if (typeof cbCtrl_1.SetSelected === "function") {
                    cbCtrl_1.SetSelected(isChecked);
                }
                if (cbCtrl_1.mRootElement) {
                    cbCtrl_1.mRootElement.style.pointerEvents = "auto";
                    cbCtrl_1.mRootElement.style.cursor = node.disabled === true ? "default" : "pointer";
                    cbCtrl_1.mRootElement.onclick = function (ev) {
                        if (ev && ev.stopPropagation) {
                            ev.stopPropagation();
                        }
                        if (node.disabled === true) {
                            return;
                        }
                        var next = !isChecked;
                        if (typeof cbCtrl_1.SetSelected === "function") {
                            cbCtrl_1.SetSelected(next);
                        }
                        pushEvent(host, patchId, node.action || "change", node.id, String(next));
                    };
                }
            }
            return registerTrackedControl(host, doc, control, totalW, totalH, node.className, sourceRef);
        }
    }
    return renderUnavailable(doc, "Checkbox", sourceRef);
}
/** Render SimCity's `Layouts/Region/ProgressBar_horizontal.js` (`242323479` moving fill bar). */
function renderNativeProgressNode(host, doc, node) {
    var sourceRef = String(node.source || "Layouts/Region/ProgressBar_horizontal.js");
    var rawTree = host && host.gameLayouts ? host.gameLayouts[sourceRef] : null;
    var rt = getScruiRoot(host);
    var pMin = typeof node.min === "number" ? node.min : 0;
    var pMax = typeof node.max === "number" && node.max > pMin ? node.max : pMin + 100;
    var pCur = Number(node.value !== undefined && node.value !== null ? node.value : pMin);
    if (isNaN(pCur)) {
        pCur = pMin;
    }
    var ratio = Math.max(0, Math.min(1, (pCur - pMin) / (pMax - pMin)));
    var pct = Math.round(ratio * 100);
    var outer = doc.createElement("div");
    outer.className = (0, cva_1.cx)("simoder-field", node.className);
    if (node.label) {
        var lbl = doc.createElement("div");
        lbl.className = "simoder-field-label achievementModuleTitle";
        lbl.textContent = String(node.label) + " (" + pct + "%)";
        outer.appendChild(lbl);
    }
    if (rt && rawTree) {
        var clone = JSON.parse(JSON.stringify(rawTree));
        stripLocaleStringsDeep(clone);
        zeroControlIdsDeep(clone, { 242323479: true });
        clone.left = 0;
        clone.top = 0;
        var barW = typeof node.width === "number" && node.width > 60 ? node.width : 260;
        var barH = 20;
        clone.width = barW;
        clone.height = barH;
        var control = rt.scrui.cControlBase.Deserialize(clone, rt.parent);
        if (control && control.mRootElement) {
            control.SetPosition(0, 0, barW, barH);
            if (control.mChildren && control.mChildren[0] && typeof control.mChildren[0].SetPosition === "function") {
                control.mChildren[0].SetPosition(0, 0, barW, 15);
            }
            var fillCtrl = typeof control.FindControlByID === "function" ? control.FindControlByID(242323479) : null;
            if (fillCtrl && typeof fillCtrl.SetPosition === "function") {
                fillCtrl.SetPosition(0, 0, Math.max(0, Math.round(barW * ratio)), 15);
            }
            outer.appendChild(registerTrackedControl(host, doc, control, barW, barH, undefined, sourceRef));
            return outer;
        }
    }
    outer.appendChild(renderUnavailable(doc, "ProgressBar", sourceRef));
    return outer;
}
  },
  "./reconciler/scrui-layout": function(exports, module, require) {
"use strict";
/**
 * SimCity `.layout` (`UiNodeKind::GameLayout`) & native `window.scrui.cControlBase.Deserialize`
 * renderer (with structural QuickJS test mount when `window.scrui` is absent in unit tests).
 * Strict ES5 compatible.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.PIN_PROPORTIONAL = exports.PIN_FILL = exports.PIN_CENTER = exports.PIN_STRETCH = exports.PIN_RIGHT = exports.PIN_LEFT = void 0;
exports.initOffsets = initOffsets;
exports.designPass = designPass;
exports.updatePosition = updatePosition;
exports.renderGameLayoutNode = renderGameLayoutNode;
var drawable_1 = require("./drawable");
var cva_1 = require("../utils/cva");
exports.PIN_LEFT = 0;
exports.PIN_RIGHT = 1;
exports.PIN_STRETCH = 2;
exports.PIN_CENTER = 3;
exports.PIN_FILL = 4;
exports.PIN_PROPORTIONAL = 5;
var HOVER_LAYERS = { ring: true, ring2: true, highlight: true };
var SELECT_LAYERS = {
    "ring on": true,
    "frame on": true,
    "toggle button2": true,
    "icon on (white)": true,
};
var ALERT_LAYERS = {
    tab: true,
    "tool unlocked": true,
    "critical red frame": true,
    "caution alert triggered": true,
    Need: true,
    Opportunity: true,
    "Category Icon Critical": true,
    "Category Icon Alert": true,
    "Category Icon Caution": true,
    spec: true,
};
function initOffsets(node, parentWidth, parentHeight) {
    var l = typeof node.left === "number" ? node.left : 0;
    var t = typeof node.top === "number" ? node.top : 0;
    var r = l + (typeof node.width === "number" ? node.width : 0);
    var b = t + (typeof node.height === "number" ? node.height : 0);
    var hp = typeof node.horizontalPinType === "number" ? node.horizontalPinType : exports.PIN_LEFT;
    var vp = typeof node.verticalPinType === "number" ? node.verticalPinType : exports.PIN_LEFT;
    var off = { lo: 0, ro: 0, to: 0, bo: 0 };
    if (hp === exports.PIN_RIGHT || hp === exports.PIN_STRETCH) {
        off.lo = l;
        off.ro = r - parentWidth;
    }
    else if (hp === exports.PIN_CENTER) {
        off.lo = l - parentWidth / 2;
        off.ro = r - parentWidth / 2;
    }
    else if (hp === exports.PIN_PROPORTIONAL) {
        off.lo = l - (node.leftProportionalRatio || 0) * parentWidth;
        off.ro = r - (node.rightProportionalRatio || 0) * parentWidth;
    }
    if (vp === exports.PIN_RIGHT || vp === exports.PIN_STRETCH) {
        off.to = t;
        off.bo = b - parentHeight;
    }
    else if (vp === exports.PIN_CENTER) {
        off.to = t - parentHeight / 2;
        off.bo = b - parentHeight / 2;
    }
    else if (vp === exports.PIN_PROPORTIONAL) {
        off.to = t - (node.topProportionalRatio || 0) * parentHeight;
        off.bo = b - (node.bottomProportionalRatio || 0) * parentHeight;
    }
    node.__scruiOff = off;
}
function designPass(root, stageW, stageH) {
    var walk = function (node, pw, ph) {
        initOffsets(node, pw, ph);
        var kids = node.children || [];
        var nw = typeof node.width === "number" ? node.width : 0;
        var nh = typeof node.height === "number" ? node.height : 0;
        for (var i = 0; i < kids.length; i += 1) {
            walk(kids[i], nw, nh);
        }
    };
    walk(root, stageW, stageH);
}
function updatePosition(node, parentWidth, parentHeight) {
    var off = node.__scruiOff || { lo: 0, ro: 0, to: 0, bo: 0 };
    var l = typeof node.left === "number" ? node.left : 0;
    var t = typeof node.top === "number" ? node.top : 0;
    var x = l;
    var y = t;
    var w = typeof node.width === "number" ? node.width : 0;
    var h = typeof node.height === "number" ? node.height : 0;
    var hp = typeof node.horizontalPinType === "number" ? node.horizontalPinType : exports.PIN_LEFT;
    var vp = typeof node.verticalPinType === "number" ? node.verticalPinType : exports.PIN_LEFT;
    if (hp === exports.PIN_STRETCH) {
        w = Math.max(parentWidth - off.lo + off.ro, 0);
    }
    else if (hp === exports.PIN_RIGHT) {
        x = parentWidth - w + off.ro;
    }
    else if (hp === exports.PIN_CENTER) {
        x = parentWidth / 2 + off.lo;
        w = Math.max(parentWidth / 2 + off.ro - x, 0);
    }
    else if (hp === exports.PIN_FILL) {
        x = 0;
        w = parentWidth;
    }
    else if (hp === exports.PIN_PROPORTIONAL) {
        x = (node.leftProportionalRatio || 0) * parentWidth + off.lo;
        w = Math.max(off.ro + (node.rightProportionalRatio || 0) * parentWidth - x, 0);
    }
    if (vp === exports.PIN_STRETCH) {
        h = Math.max(parentHeight - off.to + off.bo, 0);
    }
    else if (vp === exports.PIN_RIGHT) {
        y = parentHeight - h + off.bo;
    }
    else if (vp === exports.PIN_CENTER) {
        y = parentHeight / 2 + off.to;
        h = Math.max(parentHeight / 2 + off.bo - y, 0);
    }
    else if (vp === exports.PIN_FILL) {
        y = 0;
        h = parentHeight;
    }
    else if (vp === exports.PIN_PROPORTIONAL) {
        y = (node.topProportionalRatio || 0) * parentHeight + off.to;
        h = Math.max(off.bo + (node.bottomProportionalRatio || 0) * parentHeight - y, 0);
    }
    return { x: x, y: y, w: w, h: h };
}
function isHiddenStateLayer(comment, isSelected) {
    if (!comment) {
        return false;
    }
    if (SELECT_LAYERS[comment] && isSelected) {
        return false;
    }
    return !!(HOVER_LAYERS[comment] || SELECT_LAYERS[comment] || ALERT_LAYERS[comment]);
}
function stripLocaleRefsDeep(node) {
    if (!node || typeof node !== "object") {
        return;
    }
    delete node.localeString;
    delete node.tooltipLocaleString;
    delete node.placeholderLocaleString;
    var kids = node.children || [];
    for (var i = 0; i < kids.length; i += 1) {
        stripLocaleRefsDeep(kids[i]);
    }
}
function upgradeWideStandardButtonSprites(source, targetWidth) {
    if (targetWidth < 165 || !source || !source.drawable || source.drawable.type !== 2 || !Array.isArray(source.drawable.images)) {
        return;
    }
    for (var i = 0; i < source.drawable.images.length; i += 1) {
        var img = source.drawable.images[i];
        if (typeof img === "string" && img.indexOf("Button_Standard_Medium_") !== -1) {
            source.drawable.images[i] = img.replace("Button_Standard_Medium_", "Button_Standard_Long_");
        }
    }
}
function measureTextWidthPx(doc, text) {
    if (!text) {
        return 0;
    }
    try {
        var canvas = doc.createElement("canvas");
        var ctx2d = canvas && canvas.getContext && canvas.getContext("2d");
        if (ctx2d) {
            ctx2d.font = "bold 12px EAAGSimCityStdBk, Arial, Helvetica, sans-serif";
            return Math.ceil(ctx2d.measureText(text).width);
        }
    }
    catch (_e) { }
    return Math.ceil(text.length * 7.5);
}
function applyDrawableSpec(doc, el, dr, selected, disabled, host, onActivate) {
    if (!dr || typeof dr !== "object") {
        if (onActivate) {
            el.onclick = onActivate;
        }
        return;
    }
    if (dr.type === 1) {
        var st = dr.nineSliceStyles || dr.styles || [];
        if (st.length > 0) {
            (0, drawable_1.attachGameDrawable)(doc, el, { kind: "nine_slice", states: st, selected: selected, disabled: disabled, host: host, onActivate: onActivate });
            return;
        }
    }
    else if (dr.type === 2 && dr.images && dr.images.length > 0) {
        (0, drawable_1.attachGameDrawable)(doc, el, { kind: "image", states: dr.images, selected: selected, disabled: disabled, host: host, onActivate: onActivate });
        return;
    }
    else if (dr.type === 5 && dr.cssStyles && dr.cssStyles.length > 0) {
        (0, drawable_1.attachGameDrawable)(doc, el, { kind: "css", states: dr.cssStyles, selected: selected, disabled: disabled, host: host, onActivate: onActivate });
        return;
    }
    if (onActivate) {
        el.onclick = onActivate;
    }
}
function placeScruiNode(host, doc, patchId, outerNode, layoutRef, node, parentEl, rect, pushEvent, rootActivate, parentSelected) {
    var isSel = node && (node.isSelected === true || parentSelected === true);
    if (!node || node.visibility === false || isHiddenStateLayer(node.comment || "", isSel)) {
        return null;
    }
    var el = doc.createElement("div");
    el.className = "simoder-scrui-el";
    if (el.style) {
        el.style.position = "absolute";
        el.style.left = rect.x.toFixed(2) + "px";
        el.style.top = rect.y.toFixed(2) + "px";
        el.style.width = rect.w.toFixed(2) + "px";
        el.style.height = rect.h.toFixed(2) + "px";
        if (node.desiredOpacity !== undefined && node.desiredOpacity !== null) {
            el.style.opacity = String(node.desiredOpacity);
        }
        if (node.overflowType === 1) {
            el.style.overflow = "hidden";
        }
        else if (node.overflowType === 4) {
            el.style.overflow = "auto";
        }
        if (node.rootElement && node.rootElement.backgroundColor) {
            el.style.backgroundColor = String(node.rootElement.backgroundColor);
        }
    }
    if (node.instanceID !== undefined && el.setAttribute) {
        el.setAttribute("data-scrui-iid", String(node.instanceID));
    }
    var isButton = node.type === "cButton" || (node.buttonType !== undefined && node.buttonType !== null);
    var isDisabled = node.enabled === false;
    var onActivate = rootActivate
        ? rootActivate
        : (isButton && !isDisabled
            ? function () {
                var targetId = String(node.controlID || node.instanceID || outerNode.id || "scrui_btn");
                var payload = node.comment ? String(node.comment) : layoutRef;
                pushEvent(host, patchId, outerNode.action || "layout_click", targetId, payload);
            }
            : undefined);
    if (el.style) {
        if (onActivate && !isDisabled) {
            el.style.pointerEvents = "auto";
            el.style.cursor = "pointer";
        }
        else if (node.ignoreMouse === true) {
            el.style.pointerEvents = "none";
        }
    }
    applyDrawableSpec(doc, el, node.drawable, node.isSelected === true, isDisabled, host, onActivate);
    if (typeof node.text === "string" && node.text.length > 0) {
        var txtEl = doc.createElement("div");
        var ts = node.textStyle ? String(node.textStyle) : "";
        txtEl.className = "simoder-scrui-text" + (ts ? " " + ts : "");
        txtEl.textContent = node.text;
        if (txtEl.style) {
            txtEl.style.pointerEvents = "none";
            txtEl.style.whiteSpace = node.textWrap ? "normal" : "nowrap";
            txtEl.style.textAlign = (outerNode.nativeTreeFolder || outerNode.nativeTreeItem) ? "left" : "center";
            if (node.textColor) {
                txtEl.style.color = String(node.textColor);
            }
        }
        el.appendChild(txtEl);
    }
    parentEl.appendChild(el);
    var kids = node.children || [];
    for (var i = 0; i < kids.length; i += 1) {
        var child = kids[i];
        var childRect = updatePosition(child, rect.w, rect.h);
        placeScruiNode(host, doc, patchId, outerNode, layoutRef, child, el, childRect, pushEvent, undefined, isSel);
    }
    return el;
}
/**
 * Render a declarative SimCity `.layout` (`UiNodeKind::GameLayout`) inside `outerNode`
 * using `window.scrui.cControlBase.Deserialize`.
 */
function renderGameLayoutNode(host, doc, patchId, outerNode, pushEvent) {
    var layoutRef = String((outerNode && outerNode.value) || "");
    var rawTree = outerNode.__nativeRawTree || (host && host.gameLayouts ? host.gameLayouts[layoutRef] : null);
    if (outerNode.tone === "native" && rawTree) {
        var scrui = typeof window !== "undefined" ? window.scrui : null;
        var mgr = scrui && scrui.gUIManager;
        var anchorTarget = outerNode.anchor && mgr && mgr.FindControlByID && mgr.FindControlByID(outerNode.anchor.target);
        var parent_1 = (anchorTarget && anchorTarget.mParentControl) || (mgr && mgr.GetRootWindow && mgr.GetRootWindow());
        if (parent_1 && scrui.cControlBase && typeof scrui.cControlBase.Deserialize === "function") {
            var source = JSON.parse(JSON.stringify(rawTree));
            stripLocaleRefsDeep(source);
            source.controlID = 0;
            var isTreeRow = outerNode.nativeTreeFolder === true || outerNode.nativeTreeItem === true;
            if (isTreeRow && Array.isArray(source.children)) {
                var keptKids = [];
                for (var ci = 0; ci < source.children.length; ci += 1) {
                    var ch = source.children[ci];
                    if (!ch) {
                        continue;
                    }
                    if (ch.type === "cButton" || ch.desiredOpacity === 0) {
                        continue;
                    }
                    keptKids.push(ch);
                }
                source.children = keptKids;
            }
            if (outerNode.nativeTab || isTreeRow) {
                source.buttonType = 1;
            }
            var fullLabel = String(outerNode.label || "") + (outerNode.badge ? " (" + outerNode.badge + ")" : "");
            var srcW = source.width || 120;
            var srcH = source.height || 28;
            var rowH = isTreeRow && outerNode.height > 0 ? outerNode.height : srcH;
            var targetWidth = outerNode.width > 0 ? outerNode.width : srcW;
            if (!outerNode.nativeTab && !isTreeRow && !outerNode.nativeDecor && !outerNode.nativeInput && outerNode.width === undefined && fullLabel) {
                var estW = measureTextWidthPx(doc, fullLabel.toUpperCase()) + 32;
                if (estW > targetWidth) {
                    targetWidth = estW;
                }
            }
            if (!outerNode.nativeTab && !isTreeRow) {
                upgradeWideStandardButtonSprites(source, targetWidth);
            }
            var control_1 = scrui.cControlBase.Deserialize(source, parent_1);
            if (control_1 && control_1.mRootElement) {
                if (control_1.mRootElement.setAttribute && layoutRef) {
                    control_1.mRootElement.setAttribute("data-simoder-source", layoutRef);
                }
                if (outerNode.className && typeof control_1.GetClassName === "function") {
                    var instanceClasses_1 = String(outerNode.className).replace(/[^A-Za-z0-9 _-]/g, "").slice(0, 256);
                    var nativeClassName_1 = control_1.GetClassName;
                    control_1.GetClassName = function () { return (0, cva_1.cx)(nativeClassName_1.apply(this, arguments), instanceClasses_1); };
                    control_1.mRootElement.className = control_1.GetClassName();
                }
                control_1.SetPosition(0, 0, srcW, rowH);
                var scale = !isTreeRow && outerNode.height > 0 && srcH > 0 ? outerNode.height / srcH : 1;
                if (scale !== 1 && typeof control_1.SetScale === "function") {
                    control_1.mRootElement.style.webkitTransformOrigin = "0 0";
                    control_1.SetScale(scale);
                }
                var textControls = [];
                var kids = control_1.mChildren || [];
                for (var i = 0; i < kids.length; i += 1) {
                    if (kids[i] && typeof kids[i].SetText === "function") {
                        textControls.push(kids[i]);
                    }
                }
                var treeLeftPad = (outerNode.nativeTreeFolder || outerNode.hasExpander) ? 24 : 11;
                if (textControls.length === 0 && fullLabel.length > 0 && typeof scrui.cText === "function" && !outerNode.nativeDecor && !outerNode.nativeInput) {
                    var leftPad = isTreeRow ? treeLeftPad : 8;
                    var createdTxt = new scrui.cText(0, leftPad, Math.max(0, Math.round((rowH - 16) / 2)), Math.max(40, srcW - leftPad - 8), 16, control_1);
                    if (typeof createdTxt.SetIgnoreMouse === "function") {
                        createdTxt.SetIgnoreMouse(true);
                    }
                    if (typeof createdTxt.SetTextWrap === "function") {
                        createdTxt.SetTextWrap(false);
                    }
                    if (typeof createdTxt.SetTextOverflowEllipsis === "function") {
                        createdTxt.SetTextOverflowEllipsis(true);
                    }
                    if (typeof createdTxt.SetTextStyle === "function") {
                        createdTxt.SetTextStyle(outerNode.nativeTreeFolder ? "Header_12_Left_Upper" : (isTreeRow ? "Body_Bold_14_Left" : "Head_12_Cr_Vmid_UC"));
                    }
                    textControls.push(createdTxt);
                }
                var text_1 = textControls[0];
                if (text_1 && typeof text_1.SetText === "function") {
                    for (var i = 0; i < textControls.length; i += 1) {
                        textControls[i].SetText(fullLabel);
                        if (outerNode.nativeTab && textControls.length === 2 && typeof textControls[i].SetVisibility === "function") {
                            textControls[i].SetVisibility(outerNode.selected ? i === 0 : i === 1);
                        }
                    }
                    if (isTreeRow) {
                        for (var i = 0; i < textControls.length; i += 1) {
                            var tc = textControls[i];
                            if (typeof tc.SetIgnoreMouse === "function") {
                                tc.SetIgnoreMouse(true);
                            }
                            if (typeof tc.SetTextWrap === "function") {
                                tc.SetTextWrap(false);
                            }
                            if (typeof tc.SetTextOverflowEllipsis === "function") {
                                tc.SetTextOverflowEllipsis(true);
                            }
                            if (typeof tc.SetTextStyle === "function") {
                                tc.SetTextStyle(outerNode.nativeTreeFolder ? "Header_12_Left_Upper" : "Body_Bold_14_Left");
                            }
                            if (typeof tc.SetTextColor === "function") {
                                tc.SetTextColor(outerNode.selected ? "rgb(255, 255, 255)" : (outerNode.nativeTreeFolder ? "rgb(38, 94, 148)" : "rgb(45, 72, 98)"));
                            }
                            if (typeof tc.SetPosition === "function") {
                                tc.SetPosition(treeLeftPad, Math.max(0, Math.round((rowH - 16) / 2)), Math.max(40, srcW - treeLeftPad - 8), 16);
                            }
                            if (typeof tc.SetPinning === "function" && scrui.cControlBase) {
                                tc.SetPinning(scrui.cControlBase.kPinStretch || 2, scrui.cControlBase.kPinLeft || 0);
                            }
                            if (tc.mTextElement && tc.mTextElement.style) {
                                tc.mTextElement.style.textAlign = "left";
                                tc.mTextElement.style.lineHeight = "16px";
                                tc.mTextElement.style.whiteSpace = "nowrap";
                                tc.mTextElement.style.overflow = "hidden";
                                tc.mTextElement.style.textOverflow = "ellipsis";
                            }
                        }
                    }
                    if (!outerNode.nativeTab && !isTreeRow && !outerNode.nativeDecor && !outerNode.nativeInput && outerNode.width === undefined && fullLabel && text_1.mTextElement && window.getComputedStyle) {
                        var canvas = doc.createElement("canvas");
                        var ctx2d = canvas.getContext && canvas.getContext("2d");
                        if (ctx2d) {
                            var cs = window.getComputedStyle(text_1.mTextElement, null);
                            ctx2d.font = [cs.fontStyle || "normal", cs.fontWeight || "normal", cs.fontSize || "12px", cs.fontFamily || "EAAGSimCityStdBk, sans-serif"].join(" ");
                            var measuredText = cs.textTransform === "uppercase" ? fullLabel.toUpperCase()
                                : cs.textTransform === "lowercase" ? fullLabel.toLowerCase() : fullLabel;
                            var measuredW = Math.ceil(ctx2d.measureText(measuredText).width);
                            if (measuredW + 28 > targetWidth) {
                                targetWidth = measuredW + 28;
                            }
                        }
                    }
                    if (!outerNode.nativeTab && !isTreeRow && !outerNode.nativeDecor && !outerNode.nativeInput) {
                        control_1.SetPosition(0, 0, targetWidth, srcH);
                        for (var i = 0; i < textControls.length; i += 1) {
                            var tc = textControls[i];
                            if (typeof tc.SetPinning === "function" && scrui.cControlBase) {
                                tc.SetPinning(scrui.cControlBase.kPinLeft || 0, tc.mVerticalPinType || 0);
                            }
                            if (typeof tc.SetPosition === "function") {
                                tc.SetPosition(6, typeof tc.mTop === "number" ? tc.mTop : Math.max(2, Math.round((srcH - 18) / 2)), Math.max(20, targetWidth - 12), tc.mHeight || 18);
                            }
                            if (tc.mTextElement && tc.mTextElement.style) {
                                tc.mTextElement.style.textAlign = "center";
                                tc.mTextElement.style.width = "100%";
                            }
                        }
                    }
                    if (scale < 1 && text_1.mTextElement && typeof text_1.SetScale === "function" && window.getComputedStyle) {
                        var fontSize = parseFloat(window.getComputedStyle(text_1.mTextElement, null).fontSize || "0");
                        if (fontSize > 0 && fontSize * scale < 10) {
                            text_1.SetScale(10 / (fontSize * scale));
                        }
                    }
                }
                if (typeof control_1.SetEnabled === "function") {
                    control_1.SetEnabled(!outerNode.disabled);
                }
                if ((outerNode.nativeTab || isTreeRow) && typeof control_1.SetSelected === "function") {
                    control_1.SetSelected(outerNode.selected === true);
                }
                if (outerNode.tooltip && typeof control_1.SetTooltipText === "function") {
                    control_1.SetTooltipText(String(outerNode.tooltip));
                }
                var activate = function () {
                    if (outerNode.disabled) {
                        return;
                    }
                    if (outerNode.copyText && typeof window.__simoderCopyText === "function") {
                        window.__simoderCopyText(String(outerNode.copyText));
                    }
                    pushEvent(host, patchId, outerNode.action || "layout_click", outerNode.id, null);
                };
                if (outerNode.anchor || outerNode.nativeTab) {
                    control_1.RegisterEventCallback(scrui.kMsgTypeButtonClicked, activate);
                }
                host.nativeLayoutControls = host.nativeLayoutControls || [];
                host.nativeLayoutControls.push(control_1);
                var isActionButton = !outerNode.nativeTab && !isTreeRow && !outerNode.nativeDecor && !outerNode.nativeInput;
                var nativeWrap = doc.createElement("div");
                if (isActionButton) {
                    nativeWrap.className = "simoder-btn";
                    nativeWrap.__simoderTriggerLabel = String(outerNode.label || "");
                    nativeWrap.__simoderTriggerBadge = String(outerNode.badge || "");
                    nativeWrap.__simoderActivate = activate;
                }
                nativeWrap.style.position = "relative";
                nativeWrap.style.width = isTreeRow ? "100%" : (targetWidth * scale) + "px";
                nativeWrap.style.height = (isTreeRow && outerNode.height > 0 ? outerNode.height : (srcH * scale)) + "px";
                nativeWrap.style.pointerEvents = "none";
                if (outerNode.anchor) {
                    nativeWrap.style.margin = "0";
                }
                nativeWrap.__nativeControl = control_1;
                nativeWrap.__nativeSetText = function (value) {
                    if (text_1 && typeof text_1.SetText === "function") {
                        text_1.SetText(value);
                    }
                };
                nativeWrap.__nativeAnchor = outerNode.anchor;
                if (!outerNode.anchor) {
                    nativeWrap.style.display = isTreeRow ? "block" : "inline-block";
                    if (isTreeRow) {
                        control_1.__simoderFillWidth = true;
                        control_1.__simoderFillHeight = true;
                    }
                    control_1.mRootElement.style.pointerEvents = "auto";
                    if (outerNode.nativeDecor) {
                        nativeWrap.style.display = "block";
                        nativeWrap.style.width = "100%";
                        control_1.mRootElement.style.pointerEvents = "none";
                        control_1.__simoderFillWidth = true;
                    }
                    else if (!outerNode.nativeInput) {
                        var trigger_1 = outerNode.nativeTab && typeof control_1.Private_OnClick === "function"
                            ? function () { if (!outerNode.disabled) {
                                control_1.Private_OnClick();
                            } }
                            : activate;
                        control_1.mRootElement.onclick = trigger_1;
                        control_1.mRootElement.setAttribute("role", outerNode.nativeTab ? "tab" : "button");
                        control_1.mRootElement.setAttribute("tabindex", outerNode.disabled ? "-1" : "0");
                        control_1.mRootElement.setAttribute("aria-disabled", outerNode.disabled ? "true" : "false");
                        control_1.mRootElement.onkeydown = function (event) {
                            if (event && (event.keyCode === 13 || event.keyCode === 32)) {
                                if (event.preventDefault) {
                                    event.preventDefault();
                                }
                                trigger_1();
                            }
                        };
                        if (outerNode.nativeTab || isTreeRow) {
                            control_1.mRootElement.onmouseover = function (event) {
                                var from = event && event.relatedTarget;
                                if ((!from || !control_1.mRootElement.contains(from)) && typeof control_1.Private_OnGainFocus === "function") {
                                    control_1.Private_OnGainFocus(null);
                                }
                            };
                            control_1.mRootElement.onmouseout = function (event) {
                                var to = event && event.relatedTarget;
                                if ((!to || !control_1.mRootElement.contains(to)) && typeof control_1.Private_OnLoseFocus === "function") {
                                    control_1.Private_OnLoseFocus(null);
                                }
                            };
                        }
                        if (outerNode.nativeTab) {
                            control_1.mRootElement.setAttribute("aria-selected", outerNode.selected ? "true" : "false");
                            nativeWrap.style.width = (100 / outerNode.tabCount) + "%";
                            control_1.__simoderTabCount = outerNode.tabCount;
                            control_1.__simoderFillWidth = true;
                            control_1.__simoderTabText = outerNode.selected && textControls.length === 2 ? textControls[0] : (textControls[1] || textControls[0]);
                            control_1.__simoderTabLabel = fullLabel;
                        }
                    }
                    else {
                        nativeWrap.style.display = "block";
                        nativeWrap.style.width = "100%";
                        control_1.__simoderFillWidth = true;
                    }
                    if (control_1.mImageElement && control_1.mImageElement.style) {
                        control_1.mImageElement.style.left = "0px";
                        control_1.mImageElement.style.top = "0px";
                    }
                    nativeWrap.appendChild(control_1.mRootElement);
                    control_1.__simoderModalWrapper = nativeWrap;
                }
                return nativeWrap;
            }
        }
    }
    // Structural mount for headless QuickJS unit tests (when `window.scrui.cControlBase` is absent)
    var hasScruiDeserialize = typeof window !== "undefined"
        && window.scrui
        && window.scrui.cControlBase
        && typeof window.scrui.cControlBase.Deserialize === "function";
    if (outerNode.tone === "native" && rawTree && typeof rawTree === "object" && !hasScruiDeserialize) {
        var source = JSON.parse(JSON.stringify(rawTree));
        var baseH = typeof source.height === "number" && source.height > 0 ? source.height : 28;
        if (outerNode.nativeInput) {
            var wrapIn = doc.createElement("div");
            wrapIn.className = (0, cva_1.cx)("simoder-native-input-wrap", outerNode.className);
            var inp = doc.createElement("input");
            inp.type = "text";
            inp.className = (0, cva_1.cx)("simoder-native-input", source.textStyle, source.textInputStyle) || "simoder-native-input";
            wrapIn.appendChild(inp);
            wrapIn.__nativeControl = { mTextElement: inp, SetMaxLength: function () { } };
            return wrapIn;
        }
        var isActionButton = !outerNode.nativeTab && !outerNode.nativeTreeFolder && !outerNode.nativeTreeItem && !outerNode.nativeDecor;
        var fullLabel = String(outerNode.label || "") + (outerNode.badge ? " (" + outerNode.badge + ")" : "");
        var nativeWrap = doc.createElement("div");
        nativeWrap.className = (0, cva_1.cx)("simoder-native-control", isActionButton ? "simoder-btn" : undefined, outerNode.className);
        var activate = function () {
            if (outerNode.disabled) {
                return;
            }
            pushEvent(host, patchId, outerNode.action || "layout_click", outerNode.id, null);
        };
        if (isActionButton || outerNode.nativeTab) {
            nativeWrap.__simoderTriggerLabel = String(outerNode.label || "");
            nativeWrap.__simoderTriggerBadge = String(outerNode.badge || "");
            nativeWrap.__simoderActivate = activate;
            nativeWrap.onclick = activate;
        }
        var baseW = typeof source.width === "number" && source.width > 0 ? source.width : 120;
        designPass(source, baseW, baseH);
        if (fullLabel && (!source.children || source.children.length === 0)) {
            source.text = fullLabel;
        }
        placeScruiNode(host, doc, patchId, outerNode, layoutRef, source, nativeWrap, { x: 0, y: 0, w: baseW, h: baseH }, pushEvent, activate);
        return nativeWrap;
    }
    if (outerNode.tone === "native") {
        var unavailable = doc.createElement("div");
        var isActionButton = !outerNode.nativeTab && !outerNode.nativeTreeFolder && !outerNode.nativeTreeItem && !outerNode.nativeDecor && !outerNode.nativeInput;
        if (isActionButton || outerNode.nativeTab) {
            unavailable.className = isActionButton ? "simoder-btn" : "simoder-native-tab";
            var activateFallback = function () {
                if (outerNode.disabled) {
                    return;
                }
                pushEvent(host, patchId, outerNode.action || "layout_click", outerNode.id, null);
            };
            unavailable.__simoderTriggerLabel = String(outerNode.label || "");
            unavailable.__simoderTriggerBadge = String(outerNode.badge || "");
            unavailable.__simoderActivate = activateFallback;
            if (!hasScruiDeserialize) {
                unavailable.onclick = activateFallback;
            }
        }
        unavailable.textContent = outerNode.label && !hasScruiDeserialize
            ? String(outerNode.label)
            : "Native game control unavailable";
        return unavailable;
    }
    var wrap = doc.createElement("div");
    wrap.className = "simoder-game-layout";
    var stageW = typeof (outerNode === null || outerNode === void 0 ? void 0 : outerNode.width) === "number" && outerNode.width > 0
        ? outerNode.width
        : (rawTree && typeof rawTree.width === "number" && rawTree.width > 0 ? rawTree.width : 320);
    var stageH = typeof (outerNode === null || outerNode === void 0 ? void 0 : outerNode.height) === "number" && outerNode.height > 0
        ? outerNode.height
        : (rawTree && typeof rawTree.height === "number" && rawTree.height > 0 ? rawTree.height : 120);
    if (wrap.style) {
        wrap.style.position = "relative";
        wrap.style.overflow = "hidden";
        wrap.style.width = stageW + "px";
        wrap.style.height = stageH + "px";
    }
    if (!rawTree || typeof rawTree !== "object") {
        var diag = doc.createElement("div");
        diag.className = "simoder-text-muted Body_10_LT_Vmid_Grey";
        diag.textContent = "Layout unavailable: " + (layoutRef || "(empty)");
        wrap.appendChild(diag);
        return wrap;
    }
    var scruiAny = typeof window !== "undefined" ? window.scrui : null;
    if (scruiAny && scruiAny.gUIManager && scruiAny.cControlBase && typeof scruiAny.cControlBase.Deserialize === "function") {
        var parentWin = scruiAny.gUIManager.GetRootWindow && scruiAny.gUIManager.GetRootWindow();
        if (parentWin) {
            var clone = JSON.parse(JSON.stringify(rawTree));
            stripLocaleRefsDeep(clone);
            clone.controlID = 0;
            clone.left = 0;
            clone.top = 0;
            var ctrl = scruiAny.cControlBase.Deserialize(clone, parentWin);
            if (ctrl && ctrl.mRootElement) {
                ctrl.SetPosition(0, 0, stageW, stageH);
                host.nativeLayoutControls = host.nativeLayoutControls || [];
                host.nativeLayoutControls.push(ctrl);
                wrap.appendChild(ctrl.mRootElement);
                ctrl.__simoderModalWrapper = wrap;
                return wrap;
            }
        }
    }
    var tree = JSON.parse(JSON.stringify(rawTree));
    var designW = typeof tree.width === "number" && tree.width > 0 ? tree.width : stageW;
    var designH = typeof tree.height === "number" && tree.height > 0 ? tree.height : stageH;
    designPass(tree, designW, designH);
    placeScruiNode(host, doc, patchId, outerNode, layoutRef, tree, wrap, { x: 0, y: 0, w: stageW, h: stageH }, pushEvent);
    return wrap;
}
  },
  "./reconciler/scrui-tree": function(exports, module, require) {
"use strict";
/**
 * Native SimCity collapsible folder headers (`0x99664CD5#240602255` `FE_Accordion_*` + `icn_arrow_expand.png`)
 * and selectable tree/drawer items (`0x21B0EFBC#246360711` `Tab_Btm_*_Rounded`)
 * instantiated via `window.scrui.cControlBase.Deserialize`.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderTreeFolderNode = renderTreeFolderNode;
exports.renderTreeItemNode = renderTreeItemNode;
var cva_1 = require("../utils/cva");
var scrui_layout_1 = require("./scrui-layout");
/** Render a collapsible folder row + nested child container for `NavigationDrawer` and trees. */
function renderTreeFolderNode(host, doc, patchId, node, renderChild, pushEvent) {
    var expanded = node.checked !== false;
    var depth = typeof node.min === "number" && node.min > 0 ? node.min : 0;
    var indentPx = Math.min(depth * 10, 70);
    var sourceRef = String(node.source || "0x99664CD5#240602255");
    var wrap = doc.createElement("div");
    wrap.className = (0, cva_1.cx)("simoder-tree-folder", node.className);
    if (wrap.style) {
        wrap.style.marginLeft = indentPx + "px";
    }
    var rowWrap = doc.createElement("div");
    rowWrap.className = "simoder-tree-folder-header";
    if (rowWrap.style) {
        rowWrap.style.position = "relative";
        rowWrap.style.height = "26px";
        rowWrap.style.marginBottom = "3px";
    }
    var headerBtn = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
        value: sourceRef,
        tone: "native",
        nativeTreeFolder: true,
        selected: false,
        id: node.id,
        label: node.label || node.text || "",
        badge: node.badge,
        height: 26,
        action: node.action || "tree_toggle",
    }, pushEvent);
    rowWrap.appendChild(headerBtn);
    var arrow = doc.createElement("img");
    arrow.src = "Graphics/Icons/MiscellaneousIcons/icn_arrow_expand.png";
    arrow.className = "simoder-tree-arrow";
    if (arrow.style) {
        arrow.style.position = "absolute";
        arrow.style.left = "6px";
        arrow.style.top = "7px";
        arrow.style.width = "12px";
        arrow.style.height = "12px";
        arrow.style.opacity = "0.78";
        arrow.style.pointerEvents = "none";
        var rot = expanded ? "rotate(90deg)" : "rotate(0deg)";
        arrow.style.webkitTransform = rot;
        arrow.style.transform = rot;
    }
    rowWrap.appendChild(arrow);
    wrap.appendChild(rowWrap);
    if (expanded && Array.isArray(node.children) && node.children.length > 0) {
        var kidsWrap = doc.createElement("div");
        kidsWrap.className = "simoder-tree-children";
        for (var i = 0; i < node.children.length; i += 1) {
            kidsWrap.appendChild(renderChild(node.children[i]));
        }
        wrap.appendChild(kidsWrap);
    }
    return wrap;
}
/** Render a selectable `0x21B0EFBC#246360711` leaf/component row with optional subpage toggle. */
function renderTreeItemNode(host, doc, patchId, node, renderChild, pushEvent) {
    var active = node.checked === true;
    var depth = typeof node.min === "number" && node.min > 0 ? node.min : 0;
    var indentPx = Math.min(depth * 10, 80);
    var hasSubItems = Array.isArray(node.children) && node.children.length > 0;
    var subExpanded = node.minimizable !== false;
    var sourceRef = String(node.source || "0x21B0EFBC#246360711");
    var wrap = doc.createElement("div");
    wrap.className = (0, cva_1.cx)("simoder-tree-item-wrap", active ? "simoder-tree-item-active" : undefined, node.className);
    if (wrap.style) {
        wrap.style.marginLeft = indentPx + "px";
        wrap.style.marginBottom = "2px";
    }
    var row = doc.createElement("div");
    row.className = "simoder-tree-item-row";
    if (row.style) {
        row.style.position = "relative";
        row.style.height = "26px";
    }
    var itemBtn = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
        value: sourceRef,
        tone: "native",
        nativeTreeItem: true,
        hasExpander: hasSubItems,
        selected: active,
        disabled: node.disabled === true,
        id: node.id,
        label: node.label || node.text || "",
        badge: node.badge,
        tooltip: node.tooltip || node.label,
        height: 26,
        action: node.action || "nav_select",
    }, pushEvent);
    row.appendChild(itemBtn);
    if (hasSubItems) {
        var expBtn = doc.createElement("div");
        expBtn.className = "simoder-tree-sub-toggle";
        expBtn.setAttribute("role", "button");
        expBtn.setAttribute("title", subExpanded ? "Collapse examples" : "Expand examples");
        if (expBtn.style) {
            expBtn.style.position = "absolute";
            expBtn.style.left = "3px";
            expBtn.style.top = "3px";
            expBtn.style.width = "20px";
            expBtn.style.height = "20px";
            expBtn.style.cursor = "pointer";
            expBtn.style.zIndex = "5";
        }
        var arrow = doc.createElement("img");
        arrow.src = "Graphics/Icons/MiscellaneousIcons/icn_arrow_expand.png";
        if (arrow.style) {
            arrow.style.width = "11px";
            arrow.style.height = "11px";
            arrow.style.margin = "4px";
            arrow.style.opacity = active ? "1" : "0.75";
            arrow.style.pointerEvents = "none";
            var rot = subExpanded ? "rotate(90deg)" : "rotate(0deg)";
            arrow.style.webkitTransform = rot;
            arrow.style.transform = rot;
        }
        expBtn.appendChild(arrow);
        expBtn.onclick = function (ev) {
            if (ev && ev.stopPropagation) {
                ev.stopPropagation();
            }
            pushEvent(host, patchId, node.placeholder || "tree_toggle_sub", node.id, String(!subExpanded));
        };
        row.appendChild(expBtn);
    }
    wrap.appendChild(row);
    if (hasSubItems && subExpanded) {
        var kidsWrap = doc.createElement("div");
        kidsWrap.className = "simoder-tree-sub-children";
        for (var i = 0; i < node.children.length; i += 1) {
            kidsWrap.appendChild(renderChild(node.children[i]));
        }
        wrap.appendChild(kidsWrap);
    }
    return wrap;
}
  },
  "./reconciler/split-stage": function(exports, module, require) {
"use strict";
/**
 * EAWebKit-2011-safe `SplitView` (NavigationDrawer + Workspace) and `PreviewStage`
 * backed by SimCity `Panel_Background_AllRounded` and `Panel_Recessed_Background` surfaces.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderSplitViewNode = renderSplitViewNode;
exports.renderPreviewStageNode = renderPreviewStageNode;
function renderSplitViewNode(doc, node, renderChild) {
    var collapsed = node && node.checked === true;
    var drawerW = typeof (node === null || node === void 0 ? void 0 : node.width) === "number" && node.width > 140 ? node.width : 280;
    var root = doc.createElement("div");
    root.className = "simoder-split-view Panel_Background" + (collapsed ? " simoder-split-collapsed" : "");
    if (root.style) {
        root.style.width = "100%";
        root.style.height = "100%";
    }
    var drawerWrap = doc.createElement("div");
    drawerWrap.className = "simoder-split-drawer-wrap Panel_Recessed_Background";
    if (drawerWrap.style) {
        drawerWrap.style.width = drawerW + "px";
        drawerWrap.style.display = collapsed ? "none" : "block";
    }
    var contentWrap = doc.createElement("div");
    contentWrap.className = "simoder-split-content-wrap Panel_Background";
    if (contentWrap.style) {
        contentWrap.style.left = (collapsed ? 0 : drawerW) + "px";
    }
    var children = (node && node.children) || [];
    if (children[0]) {
        drawerWrap.appendChild(renderChild(children[0]));
    }
    if (children[1]) {
        contentWrap.appendChild(renderChild(children[1]));
    }
    for (var i = 2; i < children.length; i += 1) {
        contentWrap.appendChild(renderChild(children[i]));
    }
    root.appendChild(drawerWrap);
    root.appendChild(contentWrap);
    return root;
}
function renderPreviewStageNode(doc, node, renderChild) {
    var tone = node && typeof node.tone === "string" ? node.tone : "light";
    var stageCls = tone === "dark"
        ? "simoder-preview-stage Panel_Recessed_Background simoder-preview-stage-dark"
        : (tone === "contrast" || tone === "grid"
            ? "simoder-preview-stage Panel_Recessed_Background simoder-preview-stage-contrast"
            : "simoder-preview-stage BuildingRollover_Background_White");
    var hostEl = doc.createElement("div");
    hostEl.className = stageCls;
    var children = (node && node.children) || [];
    var inner = doc.createElement("div");
    inner.className = "simoder-stage-canvas";
    if (inner.style) {
        inner.style.position = "relative";
        inner.style.fontFamily = "EAAGSimCityStdBk, Arial, Helvetica, sans-serif";
    }
    for (var i = 0; i < children.length; i += 1) {
        inner.appendChild(renderChild(children[i]));
    }
    hostEl.appendChild(inner);
    return hostEl;
}
  },
  "./reconciler/tabs": function(exports, module, require) {
"use strict";
/**
 * Native SimCity `Tabs` renderer (`PaletteTab` `0xBA64B338#204051110` + `PaletteTabStrip`
 * `0xE99FFF56#5` and `HorizontalTab` `0x14AB4FC4#242222015`) backed strictly by `.layout` / `window.scrui`.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderNativeTabsNode = renderNativeTabsNode;
var scrui_layout_1 = require("./scrui-layout");
function findInstance(tree, id) {
    if (!tree || typeof tree !== "object") {
        return null;
    }
    if (String(tree.instanceID) === id) {
        return tree;
    }
    var nested = tree.children || [];
    for (var i = 0; i < nested.length; i += 1) {
        var found = findInstance(nested[i], id);
        if (found) {
            return found;
        }
    }
    return null;
}
function renderNativeTabsNode(host, doc, patchId, node, renderChild, pushEvent) {
    var el = doc.createElement("div");
    el.className = "simoder-tabs";
    var tabBar = doc.createElement("div");
    tabBar.className = "simoder-tab-bar";
    tabBar.setAttribute("role", "tablist");
    var tabItems = tabBar;
    var tabBody = doc.createElement("div");
    tabBody.className = "simoder-tab-body";
    var children = (node && node.children) || [];
    var tabs = [];
    var background = null;
    for (var i = 0; i < children.length; i += 1) {
        if (children[i] && children[i].kind === "game_layout" && children[i].id === "__simoder_tab_background") {
            background = children[i];
        }
        else {
            tabs.push(children[i]);
        }
    }
    var tabSource = (node && node.source) || "0xBA64B338#204051110";
    if (background && host && host.gameLayouts && host.gameLayouts[background.value]) {
        var original = findInstance(host.gameLayouts[background.value], String(background.label));
        if (original) {
            var decor = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, { value: background.value, tone: "native", nativeDecor: true, __nativeRawTree: original }, pushEvent);
            tabBar.style.position = "relative";
            decor.style.position = "absolute";
            decor.style.left = "0";
            decor.style.top = "0";
            decor.style.height = "100%";
            decor.style.pointerEvents = "none";
            decor.style.overflow = "hidden";
            decor.style.borderRadius = "14px";
            decor.style.webkitBorderRadius = "14px";
            decor.style.opacity = "0.35";
            var backgroundControl = decor.__nativeControl;
            if (backgroundControl) {
                backgroundControl.__simoderFillHeight = true;
                backgroundControl.mRootElement.style.webkitBorderRadius = "14px";
                backgroundControl.mRootElement.style.overflow = "hidden";
            }
            tabBar.appendChild(decor);
            tabBar.style.padding = "3px 0";
            tabItems = doc.createElement("div");
            tabItems.style.position = "relative";
            tabItems.style.margin = "0 6px";
            tabBar.appendChild(tabItems);
        }
    }
    var activeId = (node && node.value) || (tabs[0] && tabs[0].id) || "";
    var activeTab = tabs[0] || null;
    for (var i = 0; i < tabs.length; i += 1) {
        if (tabs[i] && tabs[i].id === activeId) {
            activeTab = tabs[i];
        }
    }
    for (var i = 0; i < tabs.length; i += 1) {
        var tn = tabs[i];
        if (!tn) {
            continue;
        }
        var isActive = tn === activeTab;
        var nativeTab = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
            value: tabSource,
            tone: "native",
            nativeTab: true,
            tabCount: tabs.length,
            selected: isActive,
            id: tn.id,
            label: tn.label || tn.id || ("Tab " + (i + 1)),
            badge: tn.badge,
            action: (node && node.action) || tn.action || "switch_tab",
        }, function (eventHost, eventPatch, eventAction, targetId) {
            pushEvent(eventHost, eventPatch, eventAction, targetId, targetId);
        });
        tabItems.appendChild(nativeTab);
    }
    el.appendChild(tabBar);
    if (activeTab && activeTab.children) {
        for (var i = 0; i < activeTab.children.length; i += 1) {
            tabBody.appendChild(renderChild(activeTab.children[i]));
        }
    }
    el.appendChild(tabBody);
    return el;
}
  },
  "./reconciler/widgets": function(exports, module, require) {
"use strict";
/**
 * Declarative widget DOM renderer for `Simoder-Base` (strict ES5 compatible, no raw HTML,
 * zero custom imitations — every control delegates to genuine SimCity `.layout` / `scrui`).
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.renderDeclarativeNode = renderDeclarativeNode;
var scrui_adapter_1 = require("../scrui-adapter");
var drawable_1 = require("./drawable");
var scrui_forms_1 = require("./scrui-forms");
var scrui_layout_1 = require("./scrui-layout");
var scrui_tree_1 = require("./scrui-tree");
var split_stage_1 = require("./split-stage");
var tabs_1 = require("./tabs");
var DEFAULT_STANDARD_BUTTON = "0x17A4BA99#241725112";
var DEFAULT_CONFIRM_BUTTON = "0x0BDF6A39#250014816";
var DEFAULT_DANGER_BUTTON = "0x0BDF6A39#250014817";
var DEFAULT_TEXT_INPUT = "0x3C432A3C#226152775";
function pushEvent(host, patchId, action, targetId, value) {
    if (!action || (host.events && host.events.length >= 64)) {
        return;
    }
    host.events.push({
        patchId: String(patchId),
        action: String(action || "click"),
        targetId: targetId ? String(targetId) : null,
        value: value === undefined || value === null ? null : String(value),
    });
    if (typeof window !== "undefined" && typeof window.__simoderNotifyEvent === "function") {
        window.__simoderNotifyEvent();
    }
}
function appendSafeClassName(el, rawClassName) {
    if (!el || typeof rawClassName !== "string" || !rawClassName) {
        return;
    }
    var safe = rawClassName.replace(/[^A-Za-z0-9 _-]/g, "").slice(0, 256).replace(/^\s+|\s+$/g, "");
    if (safe) {
        el.className = (el.className ? el.className + " " : "") + safe;
    }
}
function toCssProperty(prop) {
    return String(prop || "").replace(/([A-Z])/g, function (_m, ch) {
        return "-" + ch.toLowerCase();
    });
}
function applySafeStyle(el, rawStyle) {
    if (!el || !el.style || !rawStyle || typeof rawStyle !== "object") {
        return;
    }
    var keys = Object.keys(rawStyle);
    for (var i = 0; i < keys.length && i < 32; i += 1) {
        var key = keys[i];
        if (!/^[A-Za-z][A-Za-z0-9-]{0,63}$/.test(key)) {
            continue;
        }
        var val = rawStyle[key];
        if (val === undefined || val === null) {
            continue;
        }
        var str = typeof val === "number" ? String(val) + "px" : String(val);
        if (!str || str.length > 128 || /[;{}<>]/.test(str) || /url\(|expression\(|javascript:|@import/i.test(str)) {
            continue;
        }
        var cssProp = toCssProperty(key);
        if (typeof el.style.setProperty === "function") {
            el.style.setProperty(cssProp, str, "");
        }
        else {
            el.style[key] = str;
        }
    }
}
function isIconButtonNode(kind, node) {
    if (kind === "icon_button") {
        return true;
    }
    if (kind !== "button" || !node) {
        return false;
    }
    if (node.tone === "icon" || node.tone === "icon-inline" || node.tone === "minimize" || node.tone === "minimize-inline") {
        return true;
    }
    if (node.icon && !node.label) {
        return true;
    }
    return false;
}
function resolveButtonSource(node) {
    if (node && typeof node.source === "string" && node.source.length > 0) {
        return node.source;
    }
    if (node && typeof node.value === "string" && node.value.length > 0) {
        return node.value;
    }
    var tone = node && typeof node.tone === "string" ? node.tone : "";
    if (tone === "danger") {
        return DEFAULT_DANGER_BUTTON;
    }
    if (tone === "primary" || tone === "confirm") {
        return DEFAULT_CONFIRM_BUTTON;
    }
    return DEFAULT_STANDARD_BUTTON;
}
function renderDeclarativeNode(host, doc, patchId, node) {
    var kind = (node && node.kind) || "panel";
    var el;
    var childHost = null;
    var footerHost = null;
    var skipDefaultChildren = false;
    if (kind === "panel" && node && node.tone === "tree_folder") {
        skipDefaultChildren = true;
        el = (0, scrui_tree_1.renderTreeFolderNode)(host, doc, patchId, node, function (childNode) {
            return renderDeclarativeNode(host, doc, patchId, childNode);
        }, pushEvent);
    }
    else if (kind === "panel" && node && node.tone === "tree_item") {
        skipDefaultChildren = true;
        el = (0, scrui_tree_1.renderTreeItemNode)(host, doc, patchId, node, function (childNode) {
            return renderDeclarativeNode(host, doc, patchId, childNode);
        }, pushEvent);
    }
    else if (isIconButtonNode(kind, node)) {
        var tone = String(node.tone || "");
        var inferredVariant = node.variant ||
            (tone.indexOf("minimize") === 0 || node.icon === "minimize"
                ? "minimize"
                : tone.indexOf("close") === 0 || node.icon === "close"
                    ? "close"
                    : "custom");
        var inferredPlacement = node.placement ||
            (tone === "icon" || tone === "minimize" || tone === "close" ? "top-right" : undefined);
        el = (0, scrui_adapter_1.createNativeIconButton)(host, doc, {
            variant: inferredVariant,
            icon: node.icon || null,
            shape: node.shape,
            size: node.size,
            placement: inferredPlacement,
            disabled: node.disabled === true,
            tooltip: node.tooltip || null,
            className: node.className || null,
            onActivate: function () {
                pushEvent(host, patchId, node.action || "click", node.id || "icon_btn", null);
            },
        });
    }
    else if (kind === "button" && (node.tone === "close" || node.tone === "close-inline")) {
        el = (0, scrui_adapter_1.createNativeCloseButton)(host, doc, {
            inline: node.tone === "close-inline",
            disabled: node.disabled === true,
            tooltip: node.tooltip || null,
            className: node.className || null,
            onActivate: function () {
                pushEvent(host, patchId, node.action || "close", node.id || "close_btn", null);
            },
        });
    }
    else if (kind === "button" || kind === "toolbar_button") {
        el = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
            value: resolveButtonSource(node),
            tone: "native",
            id: node.id,
            label: node.label,
            badge: node.badge,
            action: node.action || "click",
            tooltip: node.tooltip,
            disabled: node.disabled === true,
            width: node.width,
            height: node.height,
            anchor: node.anchor,
            copyText: node.text,
            className: node.className,
        }, pushEvent);
    }
    else if (kind === "toggle" || kind === "checkbox") {
        el = (0, scrui_forms_1.renderNativeCheckboxNode)(host, doc, patchId, node, pushEvent);
    }
    else if (kind === "select") {
        el = (0, scrui_forms_1.renderNativeDropdownNode)(host, doc, patchId, node, pushEvent);
    }
    else if (kind === "slider") {
        el = (0, scrui_forms_1.renderNativeSliderNode)(host, doc, patchId, node, pushEvent);
    }
    else if (kind === "progress") {
        el = (0, scrui_forms_1.renderNativeProgressNode)(host, doc, node);
    }
    else if (kind === "input") {
        el = doc.createElement("div");
        el.className = "simoder-field";
        if (node.label) {
            var lbl = doc.createElement("div");
            lbl.className = "simoder-field-label achievementModuleTitle";
            lbl.textContent = node.label;
            el.appendChild(lbl);
        }
        var inputSource = node.source || DEFAULT_TEXT_INPUT;
        var nativeInput = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
            value: inputSource,
            tone: "native",
            nativeInput: true,
            disabled: node.disabled,
            id: node.id,
            width: node.width,
            height: node.height,
        }, pushEvent);
        var nativeControl = nativeInput && nativeInput.__nativeControl;
        var inp_1 = (nativeControl && nativeControl.mTextElement) || null;
        if (inp_1) {
            if (typeof nativeControl.SetMaxLength === "function") {
                nativeControl.SetMaxLength(1024);
            }
            inp_1.disabled = node.disabled === true;
            inp_1.value = node.value || "";
            if (node.placeholder) {
                inp_1.placeholder = node.placeholder;
            }
            var inputTimer_1 = null;
            inp_1.oninput = function () {
                if (typeof setTimeout !== "function") {
                    return;
                }
                if (inputTimer_1 && typeof clearTimeout === "function") {
                    clearTimeout(inputTimer_1);
                }
                inputTimer_1 = setTimeout(function () {
                    pushEvent(host, patchId, node.action || "change", node.id, inp_1.value);
                }, 120);
            };
            var nativeChange_1 = inp_1.onchange;
            inp_1.onchange = function (event) {
                if (nativeChange_1) {
                    nativeChange_1.call(inp_1, event);
                }
                if (inputTimer_1 && typeof clearTimeout === "function") {
                    clearTimeout(inputTimer_1);
                    inputTimer_1 = null;
                }
                pushEvent(host, patchId, node.action || "change", node.id, inp_1.value);
            };
        }
        el.appendChild(nativeInput);
    }
    else if (kind === "split_view") {
        skipDefaultChildren = true;
        el = (0, split_stage_1.renderSplitViewNode)(doc, node, function (childNode) {
            return renderDeclarativeNode(host, doc, patchId, childNode);
        });
    }
    else if (kind === "preview_stage") {
        skipDefaultChildren = true;
        el = (0, split_stage_1.renderPreviewStageNode)(doc, node, function (childNode) {
            return renderDeclarativeNode(host, doc, patchId, childNode);
        });
    }
    else if (kind === "game_layout") {
        el = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
            value: node.value,
            tone: node.tone,
            id: node.id,
            label: node.label,
            badge: node.badge,
            action: node.action,
            tooltip: node.tooltip,
            disabled: node.disabled === true,
            width: node.width,
            height: node.height,
            anchor: node.anchor,
            copyText: node.text,
            className: node.className,
        }, pushEvent);
    }
    else if (kind === "notification_indicator") {
        if (node.source) {
            el = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
                value: node.source,
                tone: "native",
                nativeDecor: true,
                id: node.id,
                label: node.label || node.text || node.badge,
                width: node.width,
                height: node.height,
            }, pushEvent);
        }
        else {
            el = doc.createElement("span");
            el.className = "simoder-notification-indicator simoder-badge";
            if (node.label || node.text || node.badge) {
                el.textContent = String(node.label || node.text || node.badge);
            }
        }
    }
    else if (kind === "tabs") {
        skipDefaultChildren = true;
        el = (0, tabs_1.renderNativeTabsNode)(host, doc, patchId, node, function (childNode) {
            return renderDeclarativeNode(host, doc, patchId, childNode);
        }, pushEvent);
    }
    else if (kind === "keybind") {
        var displayChord_1 = (node.value && String(node.value).length > 0) ? String(node.value) : (node.placeholder || "Unbound");
        var beginCapture_1;
        var btnSource = node.source || DEFAULT_STANDARD_BUTTON;
        var btn_1 = (0, scrui_layout_1.renderGameLayoutNode)(host, doc, patchId, {
            value: btnSource,
            tone: "native",
            label: displayChord_1,
            disabled: node.disabled,
            id: node.id,
            width: node.width,
            height: node.height,
        }, function () {
            beginCapture_1();
        });
        var setChordText_1 = function (value) {
            if (btn_1 && btn_1.__nativeSetText) {
                btn_1.__nativeSetText(value);
            }
        };
        var keyTokenFromEvent_1 = function (e) {
            var c = e ? (e.keyCode || e.which) : 0;
            if (c >= 65 && c <= 90) {
                return String.fromCharCode(c);
            }
            if (c >= 48 && c <= 57) {
                return String.fromCharCode(c);
            }
            if (c >= 112 && c <= 123) {
                return "F" + String(c - 111);
            }
            var map = {
                32: "Space", 13: "Enter", 9: "Tab", 27: "Esc", 8: "Backspace",
                46: "Delete", 45: "Insert", 36: "Home", 35: "End", 33: "PageUp",
                34: "PageDown", 38: "Up", 40: "Down", 37: "Left", 39: "Right",
                192: "Backquote", 189: "Minus", 187: "Equal", 219: "BracketLeft",
                221: "BracketRight", 186: "Semicolon", 222: "Quote", 188: "Comma",
                190: "Period", 191: "Slash", 220: "Backslash",
            };
            return map[c] || null;
        };
        beginCapture_1 = function () {
            if (node.disabled || host.keybindCaptureActive) {
                return;
            }
            host.keybindCaptureActive = true;
            setChordText_1("Press key...");
            var onKey = function (e) {
                var c = e ? (e.keyCode || e.which) : 0;
                if (c === 16 || c === 17 || c === 18 || c === 91 || c === 92) {
                    if (e && e.preventDefault) {
                        e.preventDefault();
                    }
                    if (e && e.stopPropagation) {
                        e.stopPropagation();
                    }
                    return;
                }
                if (e && e.preventDefault) {
                    e.preventDefault();
                }
                if (e && e.stopPropagation) {
                    e.stopPropagation();
                }
                if (e && e.stopImmediatePropagation) {
                    e.stopImmediatePropagation();
                }
                doc.removeEventListener("keydown", onKey, true);
                host.keybindCaptureActive = false;
                if (c === 27) {
                    setChordText_1(displayChord_1);
                    return;
                }
                if (c === 8 && !e.ctrlKey && !e.altKey && !e.shiftKey) {
                    setChordText_1(node.placeholder || "Unbound");
                    pushEvent(host, patchId, node.action || "rebind_key", node.id, "");
                    return;
                }
                var tok = keyTokenFromEvent_1(e);
                if (!tok) {
                    setChordText_1(displayChord_1);
                    return;
                }
                var parts = [];
                if (e.ctrlKey) {
                    parts.push("Ctrl");
                }
                if (e.altKey) {
                    parts.push("Alt");
                }
                if (e.shiftKey) {
                    parts.push("Shift");
                }
                parts.push(tok);
                var chord = parts.join("+");
                setChordText_1(chord);
                pushEvent(host, patchId, node.action || "rebind_key", node.id, chord);
            };
            doc.addEventListener("keydown", onKey, true);
        };
        el = btn_1;
    }
    else if (kind === "divider") {
        el = doc.createElement("div");
        el.className = "simoder-divider HUD_Palette_Divider";
    }
    else if (kind === "badge") {
        el = doc.createElement("span");
        el.className = "simoder-badge" + (node.tone === "primary" ? " simoder-badge-ok" : (node.tone === "muted" ? " simoder-badge-muted" : ""));
        el.textContent = node.label || node.text || "";
    }
    else if (kind === "text") {
        var isSelectable = node.selectable === true || node.tone === "code";
        el = doc.createElement("div");
        el.className = (node.tone === "muted" ? "simoder-text-muted Body_10_LT_Vmid_Grey"
            : node.tone === "title" ? "simoder-text-title achievementModuleTitle"
                : node.tone === "danger" ? "simoder-text simoder-text-danger"
                    : node.tone === "code" ? "simoder-text simoder-text-code Panel_Recessed_Background"
                        : "simoder-text textPalettePanelinfoTextDark") + (isSelectable ? " simoder-text-selectable" : "");
        el.textContent = node.text || node.label || "";
    }
    else if (kind === "modal" || kind === "window") {
        el = doc.createElement("div");
        var isWindow = kind === "window";
        el.className = (isWindow ? "simoder-window" : "simoder-modal") + " Panel_Background_AllRounded";
        if (!isWindow && el.style) {
            var vw = window.innerWidth || (doc.documentElement && doc.documentElement.clientWidth) || 1280;
            var vh = window.innerHeight || (doc.documentElement && doc.documentElement.clientHeight) || 720;
            if (vw > 0) {
                var modalW = Math.min(620, Math.max(300, vw - 48));
                el.style.width = modalW + "px";
                el.style.left = Math.round((vw - modalW) / 2) + "px";
                el.style.marginLeft = "0";
            }
            if (vh > 0) {
                var modalH = Math.min(520, Math.max(320, vh - 52));
                el.style.height = modalH + "px";
                el.style.top = Math.round((vh - modalH) / 2) + "px";
                el.style.bottom = "auto";
            }
        }
        var hdrBar = doc.createElement("div");
        hdrBar.className = (isWindow ? "simoder-window-header" : "simoder-modal-header") + " Panel_Header";
        var showClose = isWindow ? (node.closable !== false && !!node.action) : !!node.action;
        if (showClose) {
            var closeEl = (0, scrui_adapter_1.createNativeCloseButton)(host, doc, {
                inline: false,
                disabled: false,
                tooltip: node.tooltip || null,
                onActivate: function () {
                    pushEvent(host, patchId, node.action, "modal_header_close", null);
                },
            });
            if (closeEl.setAttribute) {
                closeEl.setAttribute("data-simoder-target", "modal_header_close");
            }
            hdrBar.appendChild(closeEl);
        }
        var titleSpan = doc.createElement("span");
        var isTitleSelectable = node.selectable === true;
        titleSpan.className = "simoder-modal-title textRegionHeader" + (isTitleSelectable ? " simoder-modal-title-selectable" : "");
        titleSpan.textContent = node.label || "";
        hdrBar.appendChild(titleSpan);
        el.appendChild(hdrBar);
        childHost = doc.createElement("div");
        childHost.className = (isWindow ? "simoder-window-body" : "simoder-modal-body") + " Panel_Background";
        el.appendChild(childHost);
        if (node.minimizable === true) {
            var targetBody_1 = childHost;
            var minEl = (0, scrui_adapter_1.createNativeIconButton)(host, doc, {
                variant: "minimize",
                placement: "top-right",
                className: "simoder-minimize-btn",
                tooltip: "Minimize",
                onActivate: function () {
                    if (targetBody_1 && targetBody_1.style) {
                        var isHidden = targetBody_1.style.display === "none";
                        targetBody_1.style.display = isHidden ? "block" : "none";
                    }
                    pushEvent(host, patchId, "window_minimize", node.id || "window", null);
                },
            });
            hdrBar.appendChild(minEl);
        }
        if (isWindow && el.style) {
            var curX_1 = typeof node.defaultX === "number" ? node.defaultX : 120;
            var curY_1 = typeof node.defaultY === "number" ? node.defaultY : 90;
            el.style.left = curX_1 + "px";
            el.style.top = curY_1 + "px";
            if (typeof node.width === "number" && node.width > 120) {
                el.style.width = node.width + "px";
            }
            if (typeof node.height === "number" && node.height > 80 && childHost.style) {
                childHost.style.maxHeight = Math.max(60, node.height - 40) + "px";
            }
            hdrBar.onmousedown = function (e) {
                var tgt = e ? (e.target || e.srcElement) : null;
                if (tgt && tgt.className && String(tgt.className).indexOf("simoder-close-btn") !== -1) {
                    return;
                }
                if (e && e.preventDefault) {
                    e.preventDefault();
                }
                var startX = e ? e.clientX : 0;
                var startY = e ? e.clientY : 0;
                var origX = curX_1;
                var origY = curY_1;
                var onMove = function (me) {
                    curX_1 = Math.max(0, origX + ((me ? me.clientX : 0) - startX));
                    curY_1 = Math.max(0, origY + ((me ? me.clientY : 0) - startY));
                    el.style.left = curX_1 + "px";
                    el.style.top = curY_1 + "px";
                };
                var onUp = function () {
                    doc.removeEventListener("mousemove", onMove, true);
                    doc.removeEventListener("mouseup", onUp, true);
                };
                doc.addEventListener("mousemove", onMove, true);
                doc.addEventListener("mouseup", onUp, true);
            };
        }
        var mKids = node.children || [];
        var hasFooter = false;
        for (var i = 0; i < mKids.length; i += 1) {
            if (mKids[i] && mKids[i].kind === "row" && mKids[i].tone === "footer") {
                hasFooter = true;
                break;
            }
        }
        if (hasFooter) {
            footerHost = doc.createElement("div");
            footerHost.className = "simoder-modal-footer Panel_Footer";
            el.appendChild(footerHost);
        }
        else if (!isWindow) {
            childHost.className += " simoder-modal-body-nofooter";
        }
    }
    else if (kind === "hud_dock") {
        el = doc.createElement("div");
        el.className = "simoder-hud-dock Palette_tab";
    }
    else if (kind === "icon") {
        var iconSpan = doc.createElement("span");
        iconSpan.className = "simoder-icon";
        if (node.icon && String(node.icon).indexOf("javascript:") === -1) {
            var icImg = doc.createElement("img");
            icImg.src = String(node.icon);
            var iw = typeof node.width === "number" && node.width > 0 ? node.width : 20;
            var ih = typeof node.height === "number" && node.height > 0 ? node.height : 20;
            icImg.style.width = iw + "px";
            icImg.style.height = ih + "px";
            icImg.style.verticalAlign = "middle";
            iconSpan.appendChild(icImg);
        }
        if (node.tooltip && iconSpan.setAttribute) {
            iconSpan.setAttribute("title", String(node.tooltip));
        }
        el = iconSpan;
    }
    else if (kind === "row") {
        el = doc.createElement("div");
        if (node.tone === "window-controls") {
            el.className = "simoder-window-controls";
        }
        else if (node.tone === "pagination-dots") {
            el.className = "simoder-pagination-dots";
            var dOpts = node.options || [];
            var activeDotVal = node.value !== undefined && node.value !== null ? String(node.value) : "0";
            var _loop_1 = function (di) {
                var dVal = String(dOpts[di].value !== undefined ? dOpts[di].value : di);
                var dLbl = String(dOpts[di].label || ("Slide " + (di + 1)));
                var dBtn = doc.createElement("button");
                dBtn.type = "button";
                dBtn.className = "simoder-dot-btn" + (dVal === activeDotVal ? " simoder-dot-btn-active" : "");
                dBtn.setAttribute("aria-label", dLbl);
                dBtn.setAttribute("title", dLbl);
                (function (capturedVal) {
                    dBtn.onclick = function () {
                        pushEvent(host, patchId, node.action || "select_slide", node.id || "pagination", capturedVal);
                    };
                })(dVal);
                el.appendChild(dBtn);
            };
            for (var di = 0; di < dOpts.length; di += 1) {
                _loop_1(di);
            }
        }
        else {
            el.className = "simoder-row";
        }
    }
    else {
        el = doc.createElement("div");
        if (node.tone === "scroll") {
            el.className = "simoder-panel-scroll Panel_Recessed_Background";
        }
        else {
            el.className = "simoder-panel"
                + (node.tone === "danger" ? " simoder-panel-danger Rollover_Recessed" : " BuildingRollover_Background_White");
        }
        if (node.drawable && node.drawable.states && node.drawable.states.length > 0) {
            (0, drawable_1.attachGameDrawable)(doc, el, {
                kind: node.drawable.kind,
                states: node.drawable.states,
                borderWidth: node.drawable.borderWidth,
                host: host,
            });
        }
        if (node.action && (node.tone === "closable" || node.closable === true)) {
            el.className += " simoder-has-close-btn";
            var panelClose = (0, scrui_adapter_1.createNativeCloseButton)(host, doc, {
                inline: false,
                disabled: false,
                tooltip: node.tooltip || null,
                onActivate: function () {
                    pushEvent(host, patchId, node.action, node.id || "panel_close", null);
                },
            });
            el.appendChild(panelClose);
        }
        if (node.label) {
            var pTitle = doc.createElement("div");
            pTitle.className = "simoder-text-title achievementModuleTitle" + (node.selectable === true ? " simoder-text-selectable" : "");
            pTitle.textContent = node.label;
            el.appendChild(pTitle);
        }
        if (node.text) {
            var pBody = doc.createElement("div");
            pBody.className = "simoder-text textPalettePanelinfoTextDark" + (node.selectable === true ? " simoder-text-selectable" : "");
            pBody.textContent = node.text;
            el.appendChild(pBody);
        }
    }
    if (node && node.id && el.setAttribute) {
        el.setAttribute("data-simoder-target", String(node.id));
    }
    if (node && node.className) {
        appendSafeClassName(el, node.className);
    }
    if (node && node.visible === false && el.style) {
        el.style.display = "none";
    }
    if (node && node.style) {
        applySafeStyle(el, node.style);
    }
    var kids = (!skipDefaultChildren && node && node.children) || [];
    for (var i = 0; i < kids.length; i += 1) {
        var kNode = kids[i];
        if ((kind === "modal" || kind === "window") && kNode && kNode.kind === "row" && kNode.tone === "footer" && footerHost) {
            footerHost.appendChild(renderDeclarativeNode(host, doc, patchId, kNode));
        }
        else {
            (childHost || el).appendChild(renderDeclarativeNode(host, doc, patchId, kNode));
        }
    }
    return el;
}
  },
  "./scrui-adapter": function(exports, module, require) {
"use strict";
/**
 * Clean-room runtime adapter for SimCity's `scrui` UI manager.
 * Extracts audio IDs, button styles, and control templates dynamically from
 * live `EAWebKit` / `gUIManager` memory without storing game assets, styles, or code in source.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.createNativeCloseButton = exports.createNativeIconButton = exports.attachNativeButtonBehavior = exports.iconButtonVariants = exports.ICON_REGISTRY = exports.resolveNativeTabTemplate = exports.resolveNativeButtonTemplate = void 0;
exports.getUiManager = getUiManager;
exports.forEachControl = forEachControl;
exports.extractNativeAudioIds = extractNativeAudioIds;
exports.playSoundById = playSoundById;
exports.playNativeSound = playNativeSound;
exports.installCameraInputGuard = installCameraInputGuard;
exports.resolveNativeCloseTemplate = resolveNativeCloseTemplate;
exports.attachModalSentinel = attachModalSentinel;
var native_templates_1 = require("./native-templates");
Object.defineProperty(exports, "resolveNativeButtonTemplate", { enumerable: true, get: function () { return native_templates_1.resolveNativeButtonTemplate; } });
Object.defineProperty(exports, "resolveNativeTabTemplate", { enumerable: true, get: function () { return native_templates_1.resolveNativeTabTemplate; } });
function validSoundId(raw) {
    if (typeof raw === "number" && raw !== 0 && !isNaN(raw)) {
        return raw;
    }
    if (typeof raw === "string" && raw.length > 0 && raw !== "0") {
        return raw;
    }
    return null;
}
function nonEmptyString(raw) {
    if (typeof raw === "string" && raw.length > 0) {
        return raw;
    }
    return null;
}
function getUiManager() {
    var w = window;
    return w.gUIManager || (w.scrui && w.scrui.gUIManager) || null;
}
/**
 * Walk live `scrui` controls in memory (including hidden dialog/window controls)
 * bounded to prevent unbounded traversal on cyclic mocks.
 */
function forEachControl(mgr, visitor) {
    if (!mgr) {
        return;
    }
    var queue = [];
    var rootWin = typeof mgr.GetRootWindow === "function" ? mgr.GetRootWindow() : (mgr.mRootWindow || mgr.mRootControl || null);
    if (rootWin) {
        queue.push(rootWin);
    }
    if (Array.isArray(mgr.mRootWindows)) {
        for (var i = 0; i < mgr.mRootWindows.length; i += 1) {
            if (mgr.mRootWindows[i]) {
                queue.push(mgr.mRootWindows[i]);
            }
        }
    }
    var visited = 0;
    while (queue.length > 0 && visited < 768) {
        var cur = queue.shift();
        if (!cur || typeof cur !== "object") {
            continue;
        }
        visited += 1;
        if (visitor(cur) === true) {
            return;
        }
        var children = cur.mChildren;
        if (Array.isArray(children)) {
            for (var k = 0; k < children.length; k += 1) {
                if (children[k]) {
                    queue.push(children[k]);
                }
            }
        }
    }
}
function extractNativeAudioIds(host) {
    if (host.nativeAudioIds && host.nativeAudioIds.hover && host.nativeAudioIds.down) {
        return host.nativeAudioIds;
    }
    var ids = {
        hover: (host.nativeAudioIds && host.nativeAudioIds.hover) || null,
        down: (host.nativeAudioIds && host.nativeAudioIds.down) || null,
    };
    var mgr = getUiManager();
    if (mgr && typeof mgr.FindControlByID === "function") {
        var probe = mgr.FindControlByID(212665064) || mgr.FindControlByID(237051648);
        if (probe) {
            ids.hover = ids.hover || validSoundId(probe.mAudioMouseOnID);
            ids.down = ids.down || validSoundId(probe.mAudioMouseDownID);
        }
    }
    if ((!ids.hover || !ids.down) && mgr) {
        forEachControl(mgr, function (ctrl) {
            var onId = validSoundId(ctrl.mAudioMouseOnID);
            var downId = validSoundId(ctrl.mAudioMouseDownID);
            if (onId && !ids.hover) {
                ids.hover = onId;
            }
            if (downId && !ids.down) {
                ids.down = downId;
            }
            return !!(ids.hover && ids.down);
        });
    }
    if (!ids.hover || !ids.down) {
        var doc = window.document;
        var scrui = window.scrui;
        if (doc && doc.querySelectorAll) {
            var btns = doc.querySelectorAll(".cButton");
            for (var i = 0; i < btns.length; i += 1) {
                var el = btns[i];
                var ctrl = el.mControl || (scrui && typeof scrui.GetControlFromElement === "function" ? scrui.GetControlFromElement(el) : null);
                if (ctrl) {
                    var onId = validSoundId(ctrl.mAudioMouseOnID);
                    var downId = validSoundId(ctrl.mAudioMouseDownID);
                    if (onId && !ids.hover) {
                        ids.hover = onId;
                    }
                    if (downId && !ids.down) {
                        ids.down = downId;
                    }
                    if (ids.hover && ids.down) {
                        break;
                    }
                }
            }
        }
    }
    if (ids.hover || ids.down) {
        host.nativeAudioIds = ids;
    }
    return ids;
}
function playSoundById(soundId) {
    if (!soundId) {
        return false;
    }
    var scrui = window.scrui;
    if (!scrui || typeof scrui.Play2DSound !== "function") {
        return false;
    }
    try {
        scrui.Play2DSound(soundId);
        return true;
    }
    catch (_e) {
        return false;
    }
}
function playNativeSound(host, kind) {
    var ids = extractNativeAudioIds(host);
    var soundId = kind === "down" ? ids.down : ids.hover;
    playSoundById(soundId);
}
function installCameraInputGuard() {
    var scrui = window.scrui;
    if (!scrui || !scrui.cUIManager || !scrui.cUIManager.prototype) {
        return;
    }
    var proto = scrui.cUIManager.prototype;
    if (proto.__simoderCameraGuardInstalled) {
        return;
    }
    proto.__simoderCameraGuardInstalled = true;
    var isSimoderBlockingVisible = function () {
        var doc = window.document;
        if (!doc || !doc.querySelectorAll) {
            return false;
        }
        var modals = doc.querySelectorAll(".simoder-modal-slot");
        for (var i = 0; i < modals.length; i += 1) {
            var el = modals[i];
            if (el && el.style && el.style.display !== "none") {
                return true;
            }
        }
        return false;
    };
    var origIsMouseInUI = proto.IsMouseInUI;
    if (typeof origIsMouseInUI === "function") {
        proto.IsMouseInUI = function () {
            if (isSimoderBlockingVisible()) {
                return true;
            }
            return origIsMouseInUI.apply(this, arguments);
        };
    }
    var origIsPointInUI = proto.IsPointInUI;
    if (typeof origIsPointInUI === "function") {
        proto.IsPointInUI = function (x, y) {
            if (isSimoderBlockingVisible()) {
                return true;
            }
            var doc = window.document;
            if (doc && typeof doc.elementFromPoint === "function") {
                var hit = doc.elementFromPoint(x, y);
                var cur = hit;
                while (cur && cur.getAttribute) {
                    var cls = cur.className || "";
                    if (cls.indexOf("simoder-window") !== -1 || cls.indexOf("simoder-hud-dock") !== -1) {
                        return true;
                    }
                    cur = cur.parentNode;
                }
            }
            return origIsPointInUI.apply(this, arguments);
        };
    }
}
/**
 * Convenience wrapper for resolving the native close-button template.
 */
function resolveNativeCloseTemplate(host, doc) {
    return (0, native_templates_1.resolveNativeButtonTemplate)(host, doc, "close");
}
function attachModalSentinel(container) {
    var mgr = getUiManager();
    container.mControl = {
        __simoderModalSentinel: true,
        mSelectable: true,
        mPrivate_IsDestroyed: false,
        ConvertAbsoluteToLocalSpace: function (x, y) {
            return [x, y];
        },
        Private_OnMouseDown: function () {
            if (mgr) {
                mgr.mAllowDefaultMouseBehavior = true;
            }
        },
        Private_OnMouseUp: function () {
            if (mgr) {
                mgr.mAllowDefaultMouseBehavior = true;
            }
        },
        Private_OnMouseMove: function () {
            if (mgr) {
                mgr.mAllowDefaultMouseBehavior = true;
            }
        },
        Private_OnGainFocus: function () { },
        Private_OnLoseFocus: function () { },
    };
}
var icon_button_1 = require("./reconciler/icon-button");
Object.defineProperty(exports, "ICON_REGISTRY", { enumerable: true, get: function () { return icon_button_1.ICON_REGISTRY; } });
Object.defineProperty(exports, "iconButtonVariants", { enumerable: true, get: function () { return icon_button_1.iconButtonVariants; } });
Object.defineProperty(exports, "attachNativeButtonBehavior", { enumerable: true, get: function () { return icon_button_1.attachNativeButtonBehavior; } });
Object.defineProperty(exports, "createNativeIconButton", { enumerable: true, get: function () { return icon_button_1.createNativeIconButton; } });
Object.defineProperty(exports, "createNativeCloseButton", { enumerable: true, get: function () { return icon_button_1.createNativeCloseButton; } });
  },
  "./utils/cva": function(exports, module, require) {
"use strict";
/**
 * Lightweight, zero-dependency, ES5-compatible `cx`, `cva`, and `animationVariants`
 * utilities for declarative class composition in `Simoder-Base`.
 */
Object.defineProperty(exports, "__esModule", { value: true });
exports.animationVariants = void 0;
exports.cx = cx;
exports.cva = cva;
function appendClass(out, value) {
    if (!value) {
        return;
    }
    if (typeof value === "string" || typeof value === "number") {
        var s = String(value).replace(/^\s+|\s+$/g, "");
        if (s) {
            out.push(s);
        }
        return;
    }
    if (Object.prototype.toString.call(value) === "[object Array]") {
        var arr = value;
        for (var i = 0; i < arr.length; i += 1) {
            appendClass(out, arr[i]);
        }
        return;
    }
    if (typeof value === "object") {
        var obj = value;
        for (var key in obj) {
            if (Object.prototype.hasOwnProperty.call(obj, key) && obj[key]) {
                out.push(key);
            }
        }
    }
}
/**
 * Join class names conditionally (ES5-compatible `clsx` equivalent).
 */
function cx() {
    var _inputs = [];
    for (var _i = 0; _i < arguments.length; _i++) {
        _inputs[_i] = arguments[_i];
    }
    var out = [];
    for (var i = 0; i < arguments.length; i += 1) {
        appendClass(out, arguments[i]);
    }
    return out.join(" ");
}
/**
 * Create a variant-driven class builder (ES5-compatible `cva` equivalent).
 */
function cva(base, config) {
    var variants = (config && config.variants) || {};
    var defaults = (config && config.defaultVariants) || {};
    return function (props) {
        var classes = [base];
        var p = props || {};
        for (var key in variants) {
            if (!Object.prototype.hasOwnProperty.call(variants, key)) {
                continue;
            }
            var variantMap = variants[key];
            var selected = p[key] !== undefined && p[key] !== null
                ? p[key]
                : defaults[key];
            if (selected !== undefined && selected !== null && Object.prototype.hasOwnProperty.call(variantMap, String(selected))) {
                classes.push(variantMap[String(selected)]);
            }
        }
        if (p.className) {
            classes.push(p.className);
        }
        return cx.apply(null, classes);
    };
}
exports.animationVariants = cva("", {
    variants: {
        animate: {
            none: "",
            fade: "simoder-anim-fade",
            "slide-up": "simoder-anim-slide-up",
            "slide-down": "simoder-anim-slide-down",
            scale: "simoder-anim-scale",
        },
    },
    defaultVariants: { animate: "none" },
});
  },
  "./styles.css": function(exports, module) { module.exports = { __esModule: true, default: "/* Clean-room Simoder layout & slot geometry primitives (visuals come exclusively from SimCity CSS & scrui) */ [data-simoder-slot],[data-simoder-slot] *,[data-simoder-slot] *:focus,[data-simoder-slot] *:active,.simoder-modal-slot,.simoder-modal-slot *,.simoder-modal-slot *:focus,.simoder-modal-slot *:active,.simoder-region-tile-btn,.simoder-region-tile-btn:focus,.simoder-region-tile-btn:active,.simoder-close-btn,.simoder-close-btn:focus,.simoder-icon-btn,.simoder-icon-btn:focus{outline:none !important;outline-width:0 !important;-webkit-tap-highlight-color:rgba(0,0,0,0);} .simoder-slot-launcher{position:fixed;left:305px;bottom:8px;z-index:10;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;} .simoder-slot-launcher>*{pointer-events:auto;display:inline-block;margin:0 4px;} .simoder-slot-hub{position:fixed;left:44px;bottom:84px;z-index:99980;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;display:none;} .simoder-slot-region{position:fixed;z-index:99982;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;display:none;} .simoder-region-tile-btn{position:absolute;right:6px;bottom:6px;z-index:25;padding:3px 9px;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;font-size:11px;font-weight:bold;text-transform:uppercase;letter-spacing:0.3px;border:1px solid #95a0ac;cursor:inherit;outline:none;} .simoder-slot-ingame{position:fixed;z-index:99980;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;display:none;} .simoder-slot-hud-top{position:fixed;top:10px;left:50%;margin-left:-240px;width:480px;z-index:15000;pointer-events:none;text-align:center;} .simoder-slot-hud-top>*{pointer-events:auto;display:inline-block;margin:0 4px;} .simoder-slot-hud-dock{position:fixed;left:16px;top:120px;z-index:15000;pointer-events:auto;} .simoder-slot-hud-windows{position:fixed;left:0;top:0;width:0;height:0;z-index:18000;pointer-events:none;} .simoder-modal-slot{position:fixed;top:0;left:0;right:0;bottom:0;z-index:99990;background:rgba(18,22,26,0.68);font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;overflow:hidden;} .simoder-modal{position:fixed;top:28px;left:50%;width:620px;margin-left:-310px;overflow:hidden;box-sizing:border-box;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;} .simoder-window{position:fixed;min-width:260px;min-height:140px;overflow:hidden;box-sizing:border-box;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;pointer-events:auto;} .simoder-window-header{position:relative;height:32px;line-height:32px;padding:0 58px 0 12px;cursor:default;-webkit-user-select:none;user-select:none;} .simoder-window-body{padding:10px 12px;overflow-y:auto;box-sizing:border-box;} .simoder-modal-header{position:relative;height:40px;line-height:40px;padding:0 44px;box-sizing:border-box;} .simoder-modal-title{display:block;overflow:hidden;white-space:nowrap;text-overflow:ellipsis;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-modal-title-selectable{-webkit-user-select:text;user-select:text;cursor:text;} .simoder-close-btn,.simoder-icon-btn{position:absolute;top:8px;right:8px;left:auto;bottom:auto;width:22px;height:22px;margin:0;padding:0;display:block;z-index:10;cursor:inherit;pointer-events:auto;outline:none;-webkit-user-select:none;box-sizing:border-box;} .simoder-modal-header>.simoder-close-btn{top:9px;right:10px;} .simoder-modal-header>.simoder-minimize-btn{top:9px;right:36px;} .simoder-window-header>.simoder-close-btn{top:5px;right:6px;} .simoder-window-header>.simoder-minimize-btn{top:5px;right:32px;} .simoder-close-btn-inline{position:relative;top:auto;right:auto;display:inline-block;vertical-align:middle;} .simoder-close-btn-disabled{opacity:0.6;} .simoder-icon-btn-round{-webkit-border-radius:9999px;border-radius:9999px;} .simoder-icon-btn-square{-webkit-border-radius:4px;border-radius:4px;} .simoder-icon-btn-sm{width:18px;height:18px;line-height:16px;font-size:12px;} .simoder-icon-btn-md{width:22px;height:22px;line-height:20px;font-size:15px;} .simoder-icon-btn-lg{width:28px;height:28px;line-height:26px;font-size:18px;} .simoder-icon-btn-img{display:block;width:100%;height:100%;pointer-events:none;} .simoder-window-controls{position:absolute;top:5px;right:6px;display:inline-block;vertical-align:middle;white-space:nowrap;} .simoder-window-controls>.simoder-icon-btn{position:relative;top:auto;right:auto;display:inline-block;vertical-align:middle;margin-left:4px;} .simoder-window-controls-inline{position:relative;top:auto;right:auto;} .simoder-has-close-btn{position:relative;padding-right:34px;} .simoder-close-btn-fallback{line-height:20px;text-align:center;font-size:15px;font-weight:bold;color:#265e94;border:1px solid #95a0ac;background:#eef2f6;box-sizing:border-box;} .simoder-close-btn-glyph,.simoder-icon-btn-glyph{display:block;line-height:inherit;text-align:center;pointer-events:none;} .simoder-modal-body{position:absolute;top:40px;left:0;right:0;bottom:46px;padding:10px 14px;overflow-y:auto;box-sizing:border-box;} .simoder-modal-body-nofooter{bottom:0;} .simoder-modal-footer{position:absolute;left:0;right:0;bottom:0;height:46px;padding:9px 14px;text-align:right;box-sizing:border-box;} .simoder-modal-footer .simoder-row{margin:0;} .simoder-modal-footer .simoder-row>*{margin-right:0;margin-left:8px;} .simoder-panel{position:static;padding:8px 10px;margin:6px 0;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-panel-scroll{max-height:260px;overflow-y:auto;padding:6px;margin:6px 0 0 0;box-sizing:border-box;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-panel-scroll>.simoder-panel:first-child{margin-top:0;} .simoder-panel-scroll>.simoder-panel:last-child{margin-bottom:0;} .simoder-panel-danger{border-left:4px solid #c93d32;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-row{margin:5px 0;} .simoder-row>*{display:inline-block;vertical-align:middle;margin-right:8px;} .simoder-row>.simoder-close-btn{display:block;margin-right:0;} .simoder-row>.simoder-close-btn-inline{display:inline-block;margin-right:6px;} .simoder-badge{position:relative;z-index:2;background:#d94235;color:#ffffff;-webkit-border-radius:9px;border-radius:9px;padding:1px 6px;margin-left:6px;font-size:10px;font-weight:bold;vertical-align:middle;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-notification-indicator{position:absolute;top:-4px;right:-4px;min-width:8px;height:8px;padding:0 3px;line-height:8px;margin-left:0;pointer-events:none;} .simoder-badge-ok{background:#2d9620;} .simoder-badge-muted{background:#667788;} .simoder-text{margin-bottom:4px;text-align:left;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-text-muted{margin-bottom:4px;word-break:break-word;text-align:left;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-text-title{margin-bottom:4px;text-align:left;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-text-danger{color:#b91c1c;font-weight:bold;-webkit-user-select:none;user-select:none;cursor:default;} .simoder-text-code{font-family:\"Lucida Typewriter Std\",Consolas,monospace;font-size:12px;line-height:17px;white-space:pre-wrap;word-break:break-word;padding:8px 10px;-webkit-user-select:text;user-select:text;cursor:text;} .simoder-text-selectable{-webkit-user-select:text;user-select:text;cursor:text;} .simoder-divider{width:100%;height:2px;margin:6px 0;} .simoder-field{margin:6px 0;} .simoder-field-label{margin-bottom:3px;text-align:left;} .simoder-native-input{width:100%;height:100%;margin:0;padding:0 8px;border:0;outline:none;box-sizing:border-box;-webkit-user-select:text !important;user-select:text !important;pointer-events:auto !important;} .simoder-tab-bar{margin-bottom:8px;} .simoder-mods-tabs .simoder-tab-bar{padding:3px 0;} .simoder-pagination-dots{text-align:center;margin:6px 0;} .simoder-dot-btn{display:inline-block;width:10px;height:10px;padding:0;margin:0 4px;border:1px solid #8a96a3;-webkit-border-radius:9999px;border-radius:9999px;background:#d0d7de;cursor:inherit;outline:none;} .simoder-dot-btn-active{width:12px;height:12px;background:#20a4ea;border-color:#0d80c4;} .simoder-hud-dock{padding:6px;} .simoder-app-window-slot{position:relative;width:100%;height:100%;font-family:EAAGSimCityStdBk,Arial,Helvetica,sans-serif;overflow:hidden;box-sizing:border-box;} .simoder-split-view{position:relative;width:100%;height:100%;min-height:420px;box-sizing:border-box;overflow:hidden;} .simoder-split-drawer-wrap{position:absolute;top:0;left:0;bottom:0;width:304px;overflow-x:hidden;overflow-y:auto;padding:8px;box-sizing:border-box;} .simoder-split-content-wrap{position:absolute;top:0;right:0;bottom:0;left:304px;overflow-y:auto;padding:10px 14px;box-sizing:border-box;} .simoder-nav-drawer{padding:6px;margin:0;} .simoder-split-content{padding:6px;margin:0;} .simoder-tree-folder{margin:2px 0;} .simoder-tree-children,.simoder-tree-sub-children{margin-top:1px;} .simoder-preview-stage{position:relative;padding:18px;margin:8px 0;min-height:130px;box-sizing:border-box;} .simoder-preview-stage-dark{background:#182028;color:#e8eef4;} .simoder-preview-stage-contrast{background:#cfd8e3;color:#1f2b37;} .simoder-game-layout{position:relative;overflow:hidden;box-sizing:border-box;margin:4px 0;} .simoder-scrui-el{position:absolute;box-sizing:border-box;} .simoder-scrui-text{position:relative;width:100%;height:100%;overflow:hidden;} .pinTopLeft,.pinTop,.pinTopRight,.pinRight,.pinBottomRight,.pinBottom,.pinBottomLeft,.pinLeft,.pinCenter{position:absolute;pointer-events:none;} @-webkit-keyframes simoderFadeIn{from{opacity:0;}to{opacity:1;}} @-webkit-keyframes simoderSlideUp{from{opacity:0;-webkit-transform:translateY(8px);}to{opacity:1;-webkit-transform:translateY(0);}} @-webkit-keyframes simoderSlideDown{from{opacity:0;-webkit-transform:translateY(-8px);}to{opacity:1;-webkit-transform:translateY(0);}} @-webkit-keyframes simoderScaleIn{from{opacity:0;-webkit-transform:scale(0.94);}to{opacity:1;-webkit-transform:scale(1);}} .simoder-anim-fade{-webkit-animation:simoderFadeIn 180ms ease-out;} .simoder-anim-slide-up{-webkit-animation:simoderSlideUp 220ms ease-out;} .simoder-anim-slide-down{-webkit-animation:simoderSlideDown 220ms ease-out;} .simoder-anim-scale{-webkit-animation:simoderScaleIn 180ms ease-out;} .block{display:block;}.inline-block{display:inline-block;}.hidden{display:none;} .text-left{text-align:left;}.text-center{text-align:center;}.text-right{text-align:right;} .font-bold{font-weight:bold;}.font-normal{font-weight:normal;}.uppercase{text-transform:uppercase;} .text-xs{font-size:11px;}.text-sm{font-size:12px;}.text-base{font-size:14px;} .truncate{overflow:hidden;white-space:nowrap;text-overflow:ellipsis;} .w-full{width:100%;box-sizing:border-box;}.w-half{width:50%;box-sizing:border-box;} .rounded-none{-webkit-border-radius:0;border-radius:0;}.rounded-sm{-webkit-border-radius:2px;border-radius:2px;}.rounded-md{-webkit-border-radius:4px;border-radius:4px;}.rounded-full{-webkit-border-radius:999px;border-radius:999px;} .opacity-50{opacity:0.5;}.opacity-75{opacity:0.75;}.opacity-100{opacity:1;} .p-0{padding:0;}.p-1{padding:4px;}.p-2{padding:8px;}.p-3{padding:12px;}.p-4{padding:16px;} .px-0{padding-left:0;padding-right:0;}.px-1{padding-left:4px;padding-right:4px;}.px-2{padding-left:8px;padding-right:8px;}.px-3{padding-left:12px;padding-right:12px;}.px-4{padding-left:16px;padding-right:16px;} .py-0{padding-top:0;padding-bottom:0;}.py-1{padding-top:4px;padding-bottom:4px;}.py-2{padding-top:8px;padding-bottom:8px;}.py-3{padding-top:12px;padding-bottom:12px;}.py-4{padding-top:16px;padding-bottom:16px;} .m-0{margin:0;}.m-1{margin:4px;}.m-2{margin:8px;}.m-3{margin:12px;}.m-4{margin:16px;} .mt-0{margin-top:0;}.mt-1{margin-top:4px;}.mt-2{margin-top:8px;}.mt-3{margin-top:12px;}.mt-4{margin-top:16px;} .mb-0{margin-bottom:0;}.mb-1{margin-bottom:4px;}.mb-2{margin-bottom:8px;}.mb-3{margin-bottom:12px;}.mb-4{margin-bottom:16px;} .ml-0{margin-left:0;}.ml-1{margin-left:4px;}.ml-2{margin-left:8px;}.ml-3{margin-left:12px;}.ml-4{margin-left:16px;} .mr-0{margin-right:0;}.mr-1{margin-right:4px;}.mr-2{margin-right:8px;}.mr-3{margin-right:12px;}.mr-4{margin-right:16px;} .gap-1>*{margin-right:4px;}.gap-2>*{margin-right:8px;}.gap-3>*{margin-right:12px;}.gap-4>*{margin-right:16px;}" }; }
  };
  var __cache = {};
  function __normalize(baseId, request) {
    if (request.indexOf(".") !== 0) return request;
    var baseParts = baseId.split("/").slice(0, -1);
    var reqParts = request.split("/");
    for (var i = 0; i < reqParts.length; i += 1) {
      var part = reqParts[i];
      if (!part || part === ".") continue;
      if (part === "..") baseParts.pop();
      else baseParts.push(part);
    }
    return "./" + baseParts.slice(1).join("/");
  }
  function __require(fromId, request) {
    var id = __normalize(fromId, request).replace(/\.(ts|tsx|js)$/, "");
    if (__cache[id]) return __cache[id].exports;
    var factory = __modules[id];
    if (!factory) throw new Error("Cannot find bundled module: " + id);
    var mod = { exports: {} };
    __cache[id] = mod;
    factory(mod.exports, mod, function(req) { return __require(id, req); });
    return mod.exports;
  }
  var __entry = __require("./__root__", "./index");
  return __entry.default(packetText);
})
