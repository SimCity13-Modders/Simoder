//! Compile TypeScript outside the game UI thread.

#[cfg(not(test))]
use std::os::windows::io::OwnedHandle;
use std::path::Path;
#[cfg(test)]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(test)]
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use simoder_scripting::config::MAX_SCRIPT_SOURCE_BYTES;

const BUILD_TIMEOUT: Duration = Duration::from_secs(30);
#[cfg(test)]
const MAX_ACTIVE_BUILDS: usize = 2;
#[cfg(test)]
static ACTIVE_BUILDS: AtomicUsize = AtomicUsize::new(0);

/// Hold the result of a bounded compiler worker until it can be published.
pub(crate) struct TypeScriptBuild {
    result: Receiver<Result<simoder_typescript::CompiledTypeScript, String>>,
    deadline: Instant,
    #[cfg(not(test))]
    _job: Option<OwnedHandle>,
}

impl TypeScriptBuild {
    /// Start compiling a manifest-validated source entry on a worker thread.
    #[cfg(test)]
    pub(crate) fn start(root: &Path, entry: &str) -> Result<Self, String> {
        ACTIVE_BUILDS
            .try_update(Ordering::AcqRel, Ordering::Acquire, |count| {
                (count < MAX_ACTIVE_BUILDS).then_some(count + 1)
            })
            .map_err(|_| "TypeScript compiler is busy".to_string())?;
        let root = root.to_path_buf();
        let entry = entry.to_owned();
        let (sender, result) = mpsc::channel();
        if let Err(error) = std::thread::Builder::new()
            .name("simoder-typescript".into())
            .spawn(move || {
                struct ActiveBuild;
                impl Drop for ActiveBuild {
                    fn drop(&mut self) {
                        ACTIVE_BUILDS.fetch_sub(1, Ordering::AcqRel);
                    }
                }
                let _guard = ActiveBuild;
                let compiled = simoder_typescript::compile_cached(&root, &entry)
                    .map_err(|error| format!("TypeScript compilation failed: {error:#}"));
                let _ = sender.send(compiled);
            })
        {
            ACTIVE_BUILDS.fetch_sub(1, Ordering::AcqRel);
            return Err(format!("could not start TypeScript compiler: {error}"));
        }
        Ok(Self {
            result,
            deadline: Instant::now() + BUILD_TIMEOUT,
        })
    }

    /// Start a memory-limited compiler process using the loaded proxy DLL.
    #[cfg(not(test))]
    pub(crate) fn start(root: &Path, entry: &str) -> Result<Self, String> {
        let (result, job) = crate::typescript_worker::start(root, entry)?;
        Ok(Self {
            result,
            deadline: Instant::now() + BUILD_TIMEOUT,
            _job: job,
        })
    }

    /// Return an emitted bundle or a diagnostic once the worker finishes.
    pub(crate) fn poll(
        &mut self,
    ) -> Result<Option<simoder_typescript::CompiledTypeScript>, String> {
        match self.result.try_recv() {
            Ok(Ok(bundle))
                if !bundle.javascript.is_empty()
                    && bundle.javascript.len() <= MAX_SCRIPT_SOURCE_BYTES =>
            {
                Ok(Some(bundle))
            }
            Ok(Ok(_)) => Err("TypeScript output exceeded its size limit or was empty".into()),
            Ok(Err(error)) => Err(error),
            Err(TryRecvError::Disconnected) => Err("TypeScript compiler worker failed".into()),
            Err(TryRecvError::Empty) if Instant::now() >= self.deadline => {
                Err("TypeScript compilation timed out".into())
            }
            Err(TryRecvError::Empty) => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use simoder_scripting::{FaultPolicy, PropHostAccess, ScriptLimits, ScriptScheduler};

    /// Exercise the configured compiler and stage the bundle in the live-choice VM.
    #[test]
    fn compiles_typescript_and_tsx_into_quickjs_candidates() {
        let package = tempfile::tempdir().unwrap();
        let root = package.path().join("mods").join("test");
        let scripts = root.join("scripts");
        std::fs::create_dir_all(&scripts).unwrap();
        let base_ui = package.path().join("mods").join("simoder.base").join("ui");
        std::fs::create_dir_all(&base_ui).unwrap();
        std::fs::write(
            base_ui.join("jsx-runtime.js"),
            "export function jsx(type, props) { return {type, props}; } export const jsxs = jsx;",
        )
        .unwrap();
        std::fs::write(
            scripts.join("value.ts"),
            "export const message: string = 'compiled';",
        )
        .unwrap();
        let scheduler = ScriptScheduler::new(FaultPolicy::Regular);
        for extension in ["ts", "tsx"] {
            let entry = format!("scripts/entry.{extension}");
            let source = if extension == "tsx" {
                r#"
import { message } from "./value";
export function onEnable(): void { const node = <panel/>; if (node.type !== "panel") throw Error("bad JSX"); simoder.log(message); }
"#
            } else {
                r#"
import { message } from "./value";
export function onEnable(): void { simoder.log(message); }
"#
            };
            std::fs::write(root.join(&entry), source).unwrap();
            let manifest = format!(
                r#"
schemaVersion = 2
format = "simoder.authoring"
[metadata]
id = "test.typescript"
name = "TypeScript candidate"
version = "1.0.0"
author = "Test"
[scripts]
language = "typescript"
entry = "{entry}"
budgetMs = 20
"#
            );
            std::fs::write(root.join("mod.toml"), &manifest).unwrap();
            let package_definition = simoder_mods::load_mod_definition(&root).unwrap();
            let script = package_definition.scripts().unwrap();
            assert_eq!(script.language, "typescript");
            let mut build = TypeScriptBuild::start(&root, &script.entry).unwrap();
            let source = loop {
                if let Some(bundle) = build.poll().unwrap() {
                    break bundle.javascript;
                }
                std::thread::sleep(Duration::from_millis(10));
            };
            let definition = crate::base_hot_reload::javascript_definition(
                "test.typescript",
                "scripts/__compiled.js".into(),
                source,
                Vec::new(),
                ScriptLimits {
                    budget_ms: 20,
                    ..ScriptLimits::default()
                },
            );
            let staged = scheduler
                .stage_script(&definition, PropHostAccess::Detached)
                .unwrap();
            let live = scheduler.commit_staged(&staged).unwrap();
            assert_eq!(live.startup_logs, ["compiled"]);
        }

        let live = scheduler
            .status_snapshot("test.typescript")
            .unwrap()
            .identity;
        std::fs::write(scripts.join("side-effect.ts"), "simoder.log('loaded');").unwrap();
        let bundle = simoder_typescript::compile(&root, "scripts/side-effect.ts").unwrap();
        let definition = crate::base_hot_reload::javascript_definition(
            "test.side-effect",
            "scripts/__compiled.js".into(),
            bundle.javascript,
            Vec::new(),
            ScriptLimits {
                budget_ms: 20,
                ..ScriptLimits::default()
            },
        );
        let staged = scheduler
            .stage_script(&definition, PropHostAccess::Detached)
            .unwrap();
        assert_eq!(
            scheduler.commit_staged(&staged).unwrap().startup_logs,
            ["loaded"]
        );
        std::fs::write(scripts.join("value.ts"), "export const message: string = ;").unwrap();
        let mut build = TypeScriptBuild::start(&root, "scripts/entry.tsx").unwrap();
        let error = loop {
            match build.poll() {
                Err(error) => break error,
                Ok(None) => std::thread::sleep(Duration::from_millis(10)),
                Ok(Some(_)) => panic!("a failed compile must not return a bundle"),
            }
        };
        assert!(error.contains("TypeScript compilation failed"), "{error}");
        assert_eq!(
            scheduler
                .status_snapshot("test.typescript")
                .unwrap()
                .identity,
            live
        );
    }
}
