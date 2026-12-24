//! Versioned host↔Simoder-Base service contract (audit BND-10).
//!
//! Simoder reads a small private surface from `Simoder-Base`'s `__simoder_base_exports.services`
//! table. The names and methods are a versioned contract, not an incidental implementation
//! detail: this module is the single source of truth for the required entries, validated once at
//! startup so a renamed Base service or method fails with a precise diagnostic instead of a
//! later runtime error. The contract is documented in `docs/architecture/base-host.md` and
//! `docs/architecture/decisions/0012-host-built-mod-api-surface.md`.

/// Version of the host↔Simoder-Base service contract described by [`BASE_SERVICE_CONTRACT`].
///
/// Bump this whenever a required service, method or signature changes. The version is reported in
/// validation errors and documented in `docs/architecture/base-host.md`.
pub const BASE_SERVICE_CONTRACT_VERSION: u32 = 1;

/// Required `__simoder_base_exports.services` entries and their callable methods.
///
/// Each entry is `(service_name, required_methods)`. Services are private to the host↔Base bridge
/// and are not mod-facing APIs; changes to this table require the matching documentation update.
pub const BASE_SERVICE_CONTRACT: &[(&str, &[&str])] = &[
    (
        "ui-manager",
        &["forMod", "beginReload", "revokeMod", "stageReloadPatches"],
    ),
    ("window-manager", &["forMod", "beginReload", "revokeMod"]),
    (
        "mod-interfaces",
        &["forMod", "get", "beginReload", "revokeMod"],
    ),
    ("dev-tools", &["forMod", "beginReload", "revokeMod"]),
    ("i18n", &["forMod"]),
    (
        "keybind-dispatcher",
        &["register", "dispatch", "beginReload", "revokeMod"],
    ),
    (
        "mods-ui",
        &[
            "tick",
            "refresh",
            "requestConsent",
            "consentStatus",
            "revokeConsents",
        ],
    ),
];

/// Validate the loaded `Simoder-Base` exports against [`BASE_SERVICE_CONTRACT`].
///
/// Returns a clear error naming the contract version and every missing service or non-function
/// method, so a stale or partial Base package fails closed at host startup instead of surfacing
/// an "unavailable" error on the first user action.
pub(crate) fn validate_base_service_contract(lua: &mlua::Lua) -> Result<(), String> {
    let exports: mlua::Table = lua
        .globals()
        .get("__simoder_base_exports")
        .map_err(|error| {
            format!(
                "host-Base service contract v{BASE_SERVICE_CONTRACT_VERSION} violation: Simoder-Base exports missing: {error}"
            )
        })?;
    let services: mlua::Table = exports.get("services").map_err(|error| {
        format!(
            "host-Base service contract v{BASE_SERVICE_CONTRACT_VERSION} violation: Simoder-Base exports.services missing: {error}"
        )
    })?;
    let mut violations = Vec::new();
    for (service_name, methods) in BASE_SERVICE_CONTRACT {
        let Ok(service) = services.get::<mlua::Table>(*service_name) else {
            violations.push(format!("missing service '{service_name}'"));
            continue;
        };
        for method in *methods {
            let is_function = service
                .get::<mlua::Value>(*method)
                .is_ok_and(|value| matches!(value, mlua::Value::Function(_)));
            if !is_function {
                violations.push(format!("missing method '{service_name}.{method}'"));
            }
        }
    }
    if violations.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "host-Base service contract v{BASE_SERVICE_CONTRACT_VERSION} violation: {}",
            violations.join(", ")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lua_with_exports(script: &str) -> mlua::Lua {
        let lua = mlua::Lua::new();
        lua.load(script).exec().unwrap();
        lua
    }

    #[test]
    fn contract_lists_unique_services_and_methods() {
        const _: () = assert!(BASE_SERVICE_CONTRACT_VERSION >= 1);
        for (service, methods) in BASE_SERVICE_CONTRACT {
            assert!(!service.is_empty());
            assert!(!methods.is_empty());
            let mut sorted = methods.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), methods.len(), "duplicate method in {service}");
        }
    }

    #[test]
    fn missing_service_names_contract_version_and_service() {
        let lua = lua_with_exports("__simoder_base_exports = { services = {} }");
        let error = validate_base_service_contract(&lua).unwrap_err();
        assert!(error.contains("contract v1"), "{error}");
        assert!(error.contains("missing service 'mods-ui'"), "{error}");
        assert!(
            error.contains("missing service 'mod-interfaces'"),
            "{error}"
        );
    }

    #[test]
    fn non_function_method_is_reported_precisely() {
        let lua = lua_with_exports(
            r#"
            local services = {}
            for _, name in ipairs({ "ui-manager", "window-manager", "mod-interfaces", "dev-tools", "i18n", "keybind-dispatcher", "mods-ui" }) do
                services[name] = setmetatable({}, { __index = function() return function() end end })
            end
            services["keybind-dispatcher"].dispatch = "not-a-function"
            __simoder_base_exports = { services = services }
        "#,
        );
        let error = validate_base_service_contract(&lua).unwrap_err();
        assert!(
            error.contains("missing method 'keybind-dispatcher.dispatch'"),
            "{error}"
        );
        assert!(!error.contains("mods-ui"), "{error}");
    }

    #[test]
    fn complete_contract_passes() {
        let lua = lua_with_exports(
            r#"
            local services = {}
            for _, name in ipairs({ "ui-manager", "window-manager", "mod-interfaces", "dev-tools", "i18n", "keybind-dispatcher", "mods-ui" }) do
                services[name] = setmetatable({}, { __index = function() return function() end end })
            end
            __simoder_base_exports = { services = services }
        "#,
        );
        assert!(validate_base_service_contract(&lua).is_ok());
    }
}
