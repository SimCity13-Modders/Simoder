//! Run the compiler in a bounded child using this same proxy DLL.

use std::io::{Read, Write};
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
#[cfg(not(test))]
use std::sync::OnceLock;
use std::sync::mpsc::{self, Receiver};

use crate::win32_cstr::to_wide_null;
use serde::{Deserialize, Serialize};
use windows_sys::Win32::Foundation::{
    HANDLE, HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
};
use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ, FILE_SHARE_WRITE,
    OPEN_EXISTING,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOB_OBJECT_LIMIT_PROCESS_MEMORY, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows_sys::Win32::System::Pipes::CreatePipe;
use windows_sys::Win32::System::SystemInformation::GetSystemDirectoryW;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_SUSPENDED, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, INFINITE, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES,
    STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

const MAX_REQUEST: u64 = 64 * 1024;
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;
const WORKER_MEMORY_LIMIT: usize = 768 * 1024 * 1024;

type CompileResult = Result<simoder_typescript::CompiledTypeScript, String>;
type CompileReceiver = Receiver<CompileResult>;
type WorkerStart = Result<(CompileReceiver, Option<OwnedHandle>), String>;
type WorkerStartWithJob = Result<(CompileReceiver, OwnedHandle), String>;

#[derive(Serialize, Deserialize)]
struct Request {
    root: PathBuf,
    entry: String,
    cache_key: [u8; 32],
}

#[cfg(not(test))]
static CACHE_KEY: OnceLock<Result<[u8; 32], String>> = OnceLock::new();

/// Execute a compiler request received through inherited standard handles.
/// _window: Unused rundll32 callback window.
/// _instance: Unused DLL instance.
/// _command: Unused command line; the request is received through stdin.
/// _show: Unused display mode.
#[unsafe(no_mangle)]
pub extern "system" fn SimoderTypeScriptCompilerW(
    _window: isize,
    _instance: isize,
    _command: *const u16,
    _show: i32,
) {
    let response = std::panic::catch_unwind(|| -> CompileResult {
        let mut bytes = Vec::new();
        std::io::stdin()
            .take(MAX_REQUEST + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_REQUEST {
            return Err("compiler request exceeds limit".into());
        }
        let request: Request = serde_json::from_slice(&bytes).map_err(|e| e.to_string())?;
        simoder_typescript::compile_cached_with_key(
            &request.root,
            &request.entry,
            &request.cache_key,
        )
        .map_err(|e| format!("{e:#}"))
    })
    .unwrap_or_else(|_| Err("TypeScript compiler panicked".into()));
    if let Ok(bytes) = serde_json::to_vec(&response)
        && bytes.len() as u64 <= MAX_RESPONSE
    {
        let mut output = std::io::stdout().lock();
        if output.write_all(&bytes).is_ok() {
            let _ = output.flush();
        }
    }
}

/// Return a cached bundle directly or spawn the exact loaded DLL in an isolated, memory-limited worker.
#[cfg(not(test))]
pub(crate) fn start(root: &Path, entry: &str) -> WorkerStart {
    let dll =
        crate::win32_loader::proxy_module_path().ok_or("cannot locate the loaded proxy DLL")?;
    let cache_key = CACHE_KEY
        .get_or_init(|| load_cache_key(&dll))
        .as_ref()
        .map_err(|error| format!("cannot initialize TypeScript cache: {error}"))?;
    start_cached_or_with_dll(root, entry, &dll, cache_key)
}

fn start_cached_or_with_dll(
    root: &Path,
    entry: &str,
    dll: &Path,
    cache_key: &[u8; 32],
) -> WorkerStart {
    if let Some(cached) = simoder_typescript::read_cached_with_key(root, entry, cache_key)
        .map_err(|error| format!("TypeScript compilation failed: {error:#}"))?
    {
        let (sender, receiver) = mpsc::channel();
        let _ = sender.send(Ok(cached));
        return Ok((receiver, None));
    }
    let (receiver, job) = start_with_dll(root, entry, dll, cache_key)?;
    Ok((receiver, Some(job)))
}

fn start_with_dll(
    root: &Path,
    entry: &str,
    dll: &Path,
    cache_key: &[u8; 32],
) -> WorkerStartWithJob {
    let request = serde_json::to_vec(&Request {
        root: root.to_path_buf(),
        entry: entry.to_owned(),
        cache_key: *cache_key,
    })
    .map_err(|e| e.to_string())?;
    if request.len() as u64 > MAX_REQUEST {
        return Err("TypeScript compiler request exceeds limit".into());
    }
    let system = system_directory()?;
    let executable = system.join("rundll32.exe");
    let (child_input, parent_input) = pipe()?;
    let (parent_output, child_output) = pipe()?;
    let child_error = null_output()?;
    // SAFETY: Both handles are live pipe endpoints owned by this function.
    unsafe {
        if SetHandleInformation(
            parent_input.as_raw_handle() as HANDLE,
            HANDLE_FLAG_INHERIT,
            0,
        ) == 0
            || SetHandleInformation(
                parent_output.as_raw_handle() as HANDLE,
                HANDLE_FLAG_INHERIT,
                0,
            ) == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
    }
    let job = create_job()?;
    let inherited = [
        child_input.as_raw_handle() as HANDLE,
        child_output.as_raw_handle() as HANDLE,
        child_error.as_raw_handle() as HANDLE,
    ];
    let attributes = Attributes::new(&inherited)?;
    let mut startup = STARTUPINFOEXW::default();
    startup.StartupInfo.cb = std::mem::size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup.StartupInfo.hStdInput = inherited[0];
    startup.StartupInfo.hStdOutput = inherited[1];
    startup.StartupInfo.hStdError = inherited[2];
    startup.lpAttributeList = attributes.list;
    let mut process = PROCESS_INFORMATION::default();
    let application = to_wide_null(executable.as_os_str())?;
    let mut command_line = std::ffi::OsString::from("\"");
    command_line.push(&executable);
    command_line.push("\" \"");
    command_line.push(dll);
    command_line.push("\",SimoderTypeScriptCompilerW");
    let mut command = to_wide_null(&command_line)?;
    let working = to_wide_null(system.as_os_str())?;
    // SAFETY: All pointers refer to live, initialized buffers and the inherited-handle allowlist.
    let created = unsafe {
        CreateProcessW(
            application.as_ptr(),
            command.as_mut_ptr(),
            null(),
            null(),
            1,
            CREATE_SUSPENDED | CREATE_NO_WINDOW | EXTENDED_STARTUPINFO_PRESENT,
            null(),
            working.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    };
    drop(attributes);
    if created == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: CreateProcessW returned two new owned handles on success.
    let child_process = unsafe { OwnedHandle::from_raw_handle(process.hProcess as _) };
    // SAFETY: The second handle also belongs to this process after CreateProcessW succeeds.
    let child_thread = unsafe { OwnedHandle::from_raw_handle(process.hThread as _) };
    // SAFETY: The child is suspended; the job and process handles are valid.
    if unsafe {
        AssignProcessToJobObject(
            job.as_raw_handle() as HANDLE,
            child_process.as_raw_handle() as HANDLE,
        )
    } == 0
    {
        let error = std::io::Error::last_os_error().to_string();
        // SAFETY: The valid child handle still refers to the suspended process we created.
        unsafe {
            TerminateProcess(child_process.as_raw_handle() as HANDLE, 1);
        }
        return Err(format!("cannot isolate TypeScript compiler: {error}"));
    }
    // SAFETY: This is the initial suspended thread of the assigned child process.
    if unsafe { ResumeThread(child_thread.as_raw_handle() as HANDLE) } == u32::MAX {
        return Err(format!(
            "cannot start TypeScript compiler: {}",
            std::io::Error::last_os_error()
        ));
    }
    drop(child_thread);
    drop(child_input);
    drop(child_output);
    drop(child_error);
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("simoder-typescript-io".into())
        .spawn(move || {
            let result = exchange(parent_input, parent_output, child_process, &request);
            let _ = sender.send(result);
        })
        .map_err(|error| error.to_string())?;
    Ok((receiver, job))
}

/// Read or create the cache key in the loader-owned data directory, outside the mods tree.
fn load_cache_key(dll: &Path) -> Result<[u8; 32], String> {
    let game_root = dll
        .parent()
        .and_then(Path::parent)
        .ok_or("invalid proxy DLL location")?;
    let data_root = game_root.join("simoder");
    let metadata = simoder_formats::reject_reparse_or_symlink(&data_root)
        .map_err(|error| error.to_string())?;
    if !metadata.is_dir() {
        return Err("Simoder data directory must not be a reparse point".into());
    }
    let path = data_root.join("typescript-cache.key");
    let read = || -> Result<[u8; 32], String> {
        let metadata =
            simoder_formats::reject_reparse_or_symlink(&path).map_err(|error| error.to_string())?;
        if !metadata.is_file() || metadata.len() != 32 {
            return Err("invalid TypeScript cache key file".into());
        }
        let mut bytes = [0; 32];
        std::fs::File::open(&path)
            .and_then(|mut file| file.read_exact(&mut bytes))
            .map_err(|error| error.to_string())?;
        Ok(bytes)
    };
    if path.exists() {
        return read();
    }
    let key = simoder_typescript::new_cache_key().map_err(|error| error.to_string())?;
    // The shared durable create-if-absent owner keeps concurrent first runs on one key: the
    // winner publishes atomically, every loser re-reads the winner's bytes.
    if simoder_formats::write_atomic_noclobber(&path, &key).map_err(|error| error.to_string())? {
        Ok(key)
    } else {
        read()
    }
}

fn exchange(
    input: OwnedHandle,
    output: OwnedHandle,
    process: OwnedHandle,
    request: &[u8],
) -> CompileResult {
    let mut input = std::fs::File::from(input);
    input.write_all(request).map_err(|e| e.to_string())?;
    drop(input);
    let mut bytes = Vec::new();
    std::fs::File::from(output)
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_RESPONSE {
        return Err("compiler response exceeds limit".into());
    }
    // SAFETY: The process handle is owned for the duration of this wait.
    unsafe {
        WaitForSingleObject(process.as_raw_handle() as HANDLE, INFINITE);
    }
    let mut exit_code = 0;
    // SAFETY: The process handle and output pointer are valid.
    if unsafe { GetExitCodeProcess(process.as_raw_handle() as HANDLE, &mut exit_code) } == 0
        || exit_code != 0
    {
        return Err(format!("TypeScript worker exited with code {exit_code}"));
    }
    let response: CompileResult = serde_json::from_slice(&bytes)
        .map_err(|e| format!("invalid TypeScript worker response: {e}"))?;
    response.map_err(|error| format!("TypeScript compilation failed: {error}"))
}

fn system_directory() -> Result<PathBuf, String> {
    let mut buffer = vec![0u16; 32768];
    // SAFETY: The buffer is writable and its size is supplied correctly.
    let length = unsafe { GetSystemDirectoryW(buffer.as_mut_ptr(), buffer.len() as u32) } as usize;
    if length == 0 || length >= buffer.len() {
        return Err("cannot locate Windows system directory".into());
    }
    Ok(PathBuf::from(std::ffi::OsString::from_wide(
        &buffer[..length],
    )))
}

fn pipe() -> Result<(OwnedHandle, OwnedHandle), String> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let (mut read, mut write) = (null_mut(), null_mut());
    // SAFETY: All output pointers and the inheritable security attributes are valid.
    if unsafe { CreatePipe(&mut read, &mut write, &attributes, 0) } == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: CreatePipe returned distinct owned handles.
    Ok(unsafe {
        (
            OwnedHandle::from_raw_handle(read as _),
            OwnedHandle::from_raw_handle(write as _),
        )
    })
}

fn null_output() -> Result<OwnedHandle, String> {
    let attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: null_mut(),
        bInheritHandle: 1,
    };
    let name = to_wide_null("NUL")?;
    // SAFETY: NUL and the security attributes are valid for this call.
    let raw = unsafe {
        CreateFileW(
            name.as_ptr(),
            FILE_GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            &attributes,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL,
            null_mut(),
        )
    };
    if raw == INVALID_HANDLE_VALUE {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: CreateFileW returned a new owned handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(raw as _) })
}

fn create_job() -> Result<OwnedHandle, String> {
    // SAFETY: Null attributes and name create a private job.
    let raw = unsafe { CreateJobObjectW(null(), null()) };
    if raw.is_null() {
        return Err(std::io::Error::last_os_error().to_string());
    }
    // SAFETY: The returned handle is newly owned.
    let job = unsafe { OwnedHandle::from_raw_handle(raw as _) };
    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags =
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_PROCESS_MEMORY;
    limits.ProcessMemoryLimit = WORKER_MEMORY_LIMIT;
    // SAFETY: `limits` matches the requested job information class and size.
    if unsafe {
        SetInformationJobObject(
            raw,
            JobObjectExtendedLimitInformation,
            &limits as *const _ as _,
            std::mem::size_of_val(&limits) as u32,
        )
    } == 0
    {
        return Err(std::io::Error::last_os_error().to_string());
    }
    Ok(job)
}

struct Attributes {
    _storage: Vec<usize>,
    list: *mut core::ffi::c_void,
}

impl Attributes {
    fn new(handles: &[HANDLE]) -> Result<Self, String> {
        let mut size = 0usize;
        // SAFETY: A null first call obtains the required allocation size.
        unsafe {
            InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        }
        if size == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let mut storage = vec![0usize; size.div_ceil(std::mem::size_of::<usize>())];
        let list = storage.as_mut_ptr() as *mut core::ffi::c_void;
        // SAFETY: Storage is pointer-aligned and at least the size requested by Windows.
        if unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) } == 0 {
            return Err(std::io::Error::last_os_error().to_string());
        }
        let attributes = Self {
            _storage: storage,
            list,
        };
        // SAFETY: Handles remain valid through CreateProcessW and the list is initialized.
        if unsafe {
            UpdateProcThreadAttribute(
                list,
                0,
                PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
                handles.as_ptr() as _,
                std::mem::size_of_val(handles),
                null_mut(),
                null(),
            )
        } == 0
        {
            return Err(std::io::Error::last_os_error().to_string());
        }
        Ok(attributes)
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: The list was initialized in `new` and its backing storage remains alive.
        unsafe {
            DeleteProcThreadAttributeList(self.list);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the actual DLL worker with redirected handles and a job object.
    #[test]
    #[ignore = "requires SIMODER_TYPESCRIPT_TEST_DLL pointing to a freshly built proxy DLL"]
    fn runs_installed_dll_worker() {
        let source_dll =
            PathBuf::from(std::env::var_os("SIMODER_TYPESCRIPT_TEST_DLL").expect("DLL path"));
        let temporary = tempfile::tempdir().unwrap();
        let dll_dir = temporary.path().join("DLL, zażółć");
        std::fs::create_dir(&dll_dir).unwrap();
        std::fs::create_dir(temporary.path().join("simoder")).unwrap();
        let dll = dll_dir.join("d3d9.dll");
        std::fs::copy(source_dll, &dll).unwrap();
        let key = load_cache_key(&dll).unwrap();
        let root = temporary.path().join("mods").join("mod with spaces");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(
            root.join("scripts/main.ts"),
            "export function onEnable() { simoder.log('worker'); }",
        )
        .unwrap();
        let (receiver, _job) = start_with_dll(&root, "scripts/main.ts", &dll, &key).unwrap();
        let result = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        assert!(result.javascript.contains("worker"));
        assert!(!result.cache_hit);
        assert!(temporary.path().join("mods/cache/typescript").is_dir());
        let restored_key = load_cache_key(&dll).unwrap();
        assert_eq!(key, restored_key);
        let (receiver, _job) =
            start_with_dll(&root, "scripts/main.ts", &dll, &restored_key).unwrap();
        let cached = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        assert!(cached.cache_hit);
        assert_eq!(cached.javascript, result.javascript);
        let scheduler =
            simoder_scripting::ScriptScheduler::new(simoder_scripting::FaultPolicy::Regular);
        let definition = |source| {
            crate::base_hot_reload::javascript_definition(
                "test.worker",
                "scripts/__compiled.js".into(),
                source,
                Vec::new(),
                simoder_scripting::ScriptLimits {
                    budget_ms: 20,
                    ..Default::default()
                },
            )
        };
        let candidate = scheduler
            .stage_script(
                &definition(result.javascript),
                simoder_scripting::PropHostAccess::Detached,
            )
            .unwrap();
        assert_eq!(
            scheduler.commit_staged(&candidate).unwrap().startup_logs,
            ["worker"]
        );
        std::fs::write(
            root.join("scripts/main.ts"),
            "export function onEnable() { simoder.log('reloaded'); }",
        )
        .unwrap();
        let (receiver, _job) = start_with_dll(&root, "scripts/main.ts", &dll, &key).unwrap();
        let changed = receiver
            .recv_timeout(std::time::Duration::from_secs(30))
            .unwrap()
            .unwrap();
        let candidate = scheduler
            .stage_script(
                &definition(changed.javascript),
                simoder_scripting::PropHostAccess::Detached,
            )
            .unwrap();
        let active = scheduler.commit_staged(&candidate).unwrap();
        assert_eq!(active.startup_logs, ["reloaded"]);
        std::fs::write(root.join("scripts/main.ts"), "export function onEnable( {;").unwrap();
        let (receiver, _job) = start_with_dll(&root, "scripts/main.ts", &dll, &key).unwrap();
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(30))
                .unwrap()
                .is_err()
        );
        assert_eq!(
            scheduler.status_snapshot("test.worker").unwrap().identity,
            active.identity
        );
    }

    /// Concurrent first use shares one durable key and rejects a damaged key.
    #[test]
    fn persistent_key_is_atomic_and_validated() {
        let temporary = tempfile::tempdir().unwrap();
        std::fs::create_dir(temporary.path().join("simoder")).unwrap();
        let dll_dir = temporary.path().join("SimCity");
        std::fs::create_dir(&dll_dir).unwrap();
        let dll = dll_dir.join("d3d9.dll");
        let handles: Vec<_> = (0..4)
            .map(|_| {
                let dll = dll.clone();
                std::thread::spawn(move || load_cache_key(&dll))
            })
            .collect();
        let keys: Vec<_> = handles
            .into_iter()
            .map(|handle| handle.join().unwrap().unwrap())
            .collect();
        assert!(keys.iter().all(|key| key == &keys[0]));
        std::fs::write(
            temporary.path().join("simoder/typescript-cache.key"),
            b"invalid",
        )
        .unwrap();
        assert!(load_cache_key(&dll).is_err());
    }

    /// A valid cache hit returns the bundle directly without spawning a worker process.
    #[test]
    fn cache_hit_skips_worker_process() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("mods").join("cached_mod");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(
            root.join("scripts/main.ts"),
            "export function onEnable() { simoder.log('cached'); }",
        )
        .unwrap();
        let key = [19; 32];
        let compiled =
            simoder_typescript::compile_cached_with_key(&root, "scripts/main.ts", &key).unwrap();
        let missing_dll = temporary.path().join("nonexistent-d3d9.dll");
        let (receiver, job) =
            start_cached_or_with_dll(&root, "scripts/main.ts", &missing_dll, &key).unwrap();
        assert!(job.is_none());
        let cached = receiver.recv().unwrap().unwrap();
        assert!(cached.cache_hit);
        assert_eq!(cached.javascript, compiled.javascript);
    }

    /// Closing the job terminates a worker that is still compiling.
    #[test]
    #[ignore = "requires SIMODER_TYPESCRIPT_TEST_DLL pointing to a freshly built proxy DLL"]
    fn closing_job_stops_worker() {
        let dll = PathBuf::from(std::env::var_os("SIMODER_TYPESCRIPT_TEST_DLL").expect("DLL path"));
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("mods").join("slow");
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(
            root.join("scripts/main.ts"),
            "const value = 42;\n".repeat(200_000),
        )
        .unwrap();
        let (receiver, job) = start_with_dll(&root, "scripts/main.ts", &dll, &[43; 32]).unwrap();
        drop(job);
        assert!(
            receiver
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap()
                .is_err()
        );
    }
}
