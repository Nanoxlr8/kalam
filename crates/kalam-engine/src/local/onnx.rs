//! The few ONNX Runtime calls we need, over its C interface. The library is loaded at run time from the model folder,
//! never from System32, which has an older one of the same name.
use libloading::Library;
use ort_sys as sys;
use std::ffi::{c_char, c_void, CStr};
use std::marker::PhantomData;
use std::path::Path;
use std::ptr::null_mut;
use std::sync::Arc;

/// Oldest interface with everything used here. Both runtimes we install (1.28 and 1.32) still offer it.
const API_VERSION: u32 = 17;

pub type Result<T> = std::result::Result<T, String>;

/// The loaded library and its environment. Lives as long as the helper process.
pub struct Runtime {
    api: &'static sys::OrtApi,
    env: *mut sys::OrtEnv,
    memory: *mut sys::OrtMemoryInfo,
    pub version: String,
}

// SAFETY: the C interface allows calls from any thread; `env` and `memory` are only read after creation.
unsafe impl Send for Runtime {}
unsafe impl Sync for Runtime {}

/// ONNX Runtime prints to the standard streams by default, and ours carry the protocol. Errors reach us as statuses anyway.
unsafe extern "system" fn discard_log(
    _: *mut c_void,
    _: sys::OrtLoggingLevel,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
    _: *const c_char,
) {
}

impl Runtime {
    pub fn load(library: &Path) -> Result<Arc<Runtime>> {
        let lib = open_library(library).map_err(|e| format!("cannot load {}: {e}", library.display()))?;
        // SAFETY: the symbol has this signature in every release; the library is never unloaded (see `forget`), so
        // everything it hands out stays valid.
        let (api, version) = unsafe {
            let base = lib
                .get::<unsafe extern "system" fn() -> *const sys::OrtApiBase>(b"OrtGetApiBase\0")
                .map_err(|e| format!("not an ONNX Runtime library: {e}"))?();
            let base = base.as_ref().ok_or("ONNX Runtime has no interface")?;
            let version = CStr::from_ptr((base.GetVersionString)()).to_string_lossy().into_owned();
            let api = (base.GetApi)(API_VERSION).as_ref();
            (api.ok_or_else(|| format!("ONNX Runtime {version} is too old"))?, version)
        };
        std::mem::forget(lib);
        let (mut env, mut memory) = (null_mut(), null_mut());
        // SAFETY: plain creation calls, results checked.
        unsafe {
            check(
                api,
                (api.CreateEnvWithCustomLogger)(
                    discard_log,
                    null_mut(),
                    sys::OrtLoggingLevel::ORT_LOGGING_LEVEL_FATAL,
                    c"kalam".as_ptr(),
                    &mut env,
                ),
            )?;
            // Microsoft's Windows build reports usage through Windows telemetry unless told not to.
            check(api, (api.DisableTelemetryEvents)(env))?;
            let (kind, purpose) = (sys::OrtAllocatorType::OrtDeviceAllocator, sys::OrtMemType::OrtMemTypeDefault);
            check(api, (api.CreateCpuMemoryInfo)(kind, purpose, &mut memory))?;
        }
        Ok(Arc::new(Runtime { api, env, memory, version }))
    }

    fn check(&self, status: sys::OrtStatusPtr) -> Result<()> {
        check(self.api, status)
    }
}

fn check(api: &sys::OrtApi, status: sys::OrtStatusPtr) -> Result<()> {
    if status.0.is_null() {
        return Ok(());
    }
    // SAFETY: a non-null status is ours to read once and release.
    unsafe {
        let message = CStr::from_ptr((api.GetErrorMessage)(status.0)).to_string_lossy().into_owned();
        (api.ReleaseStatus)(status.0);
        Err(message)
    }
}

#[cfg(windows)]
fn open_library(path: &Path) -> std::result::Result<Library, libloading::Error> {
    use libloading::os::windows as w;
    // SAFETY: we load a file whose hash we checked when we installed it.
    // Its own folder first, then System32; never the current directory or PATH.
    unsafe { w::Library::load_with_flags(path, w::LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | w::LOAD_LIBRARY_SEARCH_SYSTEM32) }
        .map(Library::from)
}

#[cfg(not(windows))]
fn open_library(path: &Path) -> std::result::Result<Library, libloading::Error> {
    // SAFETY: as above.
    unsafe { Library::new(path) }
}

pub struct SessionOptions {
    pub threads: usize,
    /// Keep a second copy of the weights, laid out for the CPU: about twice as fast, about 40 % more memory.
    pub prepack: bool,
}

pub struct Session {
    runtime: Arc<Runtime>,
    raw: *mut sys::OrtSession,
}

// SAFETY: `Run` may be called from any thread.
unsafe impl Send for Session {}

impl Session {
    pub fn open(runtime: &Arc<Runtime>, model: &Path, options: &SessionOptions) -> Result<Session> {
        let api = runtime.api;
        let path = os_path(model)?;
        let mut opts = null_mut();
        let mut raw = null_mut();
        // SAFETY: `opts` is created here, used here and released here; `path` outlives the call.
        unsafe {
            runtime.check((api.CreateSessionOptions)(&mut opts))?;
            let mut done = runtime.check((api.SetIntraOpNumThreads)(opts, options.threads as i32));
            done = done.and_then(|()| runtime.check((api.SetInterOpNumThreads)(opts, 1)));
            // Without the arena, memory used for a long phrase goes back to Windows after it.
            done = done.and_then(|()| runtime.check((api.DisableCpuMemArena)(opts)));
            let entries: [(&CStr, &CStr); 2] = [
                // Waiting threads sleep instead of burning CPU.
                (c"session.intra_op.allow_spinning", c"0"),
                (c"session.disable_prepacking", if options.prepack { c"0" } else { c"1" }),
            ];
            for (key, value) in entries {
                done = done.and_then(|()| runtime.check((api.AddSessionConfigEntry)(opts, key.as_ptr(), value.as_ptr())));
            }
            done = done.and_then(|()| runtime.check((api.CreateSession)(runtime.env, path.as_ptr(), opts, &mut raw)));
            (api.ReleaseSessionOptions)(opts);
            done?;
        }
        Ok(Session { runtime: runtime.clone(), raw })
    }

    /// `outputs` that are `Some` are written in place; the others are allocated by the runtime.
    pub fn run(
        &self,
        inputs: &[(&CStr, &Tensor)],
        output_names: &[&CStr],
        outputs: &mut [Option<Tensor>],
        stop: &Stop,
    ) -> Result<()> {
        if output_names.len() != outputs.len() {
            return Err("output names and values differ in number".into());
        }
        let in_names: Vec<_> = inputs.iter().map(|(n, _)| n.as_ptr()).collect();
        let in_values: Vec<_> = inputs.iter().map(|(_, t)| t.raw as *const sys::OrtValue).collect();
        let out_names: Vec<_> = output_names.iter().map(|n| n.as_ptr()).collect();
        let mut out_values: Vec<_> = outputs.iter().map(|t| t.as_ref().map_or(null_mut(), |t| t.raw)).collect();
        // SAFETY: all arrays have the lengths given and live until the call returns.
        let status = unsafe {
            (self.runtime.api.Run)(
                self.raw,
                stop.raw,
                in_names.as_ptr(),
                in_values.as_ptr(),
                in_values.len(),
                out_names.as_ptr(),
                out_names.len(),
                out_values.as_mut_ptr(),
            )
        };
        for (slot, raw) in outputs.iter_mut().zip(out_values) {
            if slot.is_none() && !raw.is_null() {
                *slot = Some(Tensor { runtime: self.runtime.clone(), raw, _data: PhantomData });
            }
        }
        self.runtime.check(status)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        // SAFETY: created by `CreateSession`, released once.
        unsafe { (self.runtime.api.ReleaseSession)(self.raw) }
    }
}

/// Lets another thread stop a running `Session::run`, which then fails between two operations of the model.
pub struct Stop {
    runtime: Arc<Runtime>,
    raw: *mut sys::OrtRunOptions,
}

// SAFETY: the only thing done from another thread is setting the terminate flag, which the C interface allows during `Run`.
unsafe impl Send for Stop {}
unsafe impl Sync for Stop {}

impl Stop {
    pub fn new(runtime: &Arc<Runtime>) -> Result<Stop> {
        let mut raw = null_mut();
        // SAFETY: plain creation call.
        runtime.check(unsafe { (runtime.api.CreateRunOptions)(&mut raw) })?;
        Ok(Stop { runtime: runtime.clone(), raw })
    }

    pub fn stop(&self) {
        // SAFETY: `raw` is valid until drop. Cannot fail on a valid pointer; if it did, the phrase would simply finish.
        let _ = self.runtime.check(unsafe { (self.runtime.api.RunOptionsSetTerminate)(self.raw) });
    }
}

impl Drop for Stop {
    fn drop(&mut self) {
        // SAFETY: created by `CreateRunOptions`, released once.
        unsafe { (self.runtime.api.ReleaseRunOptions)(self.raw) }
    }
}

mod element {
    pub trait Element: Copy {
        const KIND: ort_sys::ONNXTensorElementDataType;
    }
    impl Element for f32 {
        const KIND: ort_sys::ONNXTensorElementDataType =
            ort_sys::ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_FLOAT;
    }
    impl Element for i64 {
        const KIND: ort_sys::ONNXTensorElementDataType =
            ort_sys::ONNXTensorElementDataType::ONNX_TENSOR_ELEMENT_DATA_TYPE_INT64;
    }
}
use element::Element;

/// A tensor over our own memory (`'a`), or one the runtime allocated.
pub struct Tensor<'a> {
    runtime: Arc<Runtime>,
    raw: *mut sys::OrtValue,
    _data: PhantomData<&'a mut [f32]>,
}

impl<'a> Tensor<'a> {
    pub fn over<T: Element>(runtime: &Arc<Runtime>, data: &'a mut [T], shape: &[i64]) -> Result<Tensor<'a>> {
        let mut raw = null_mut();
        // SAFETY: `data` is borrowed mutably for as long as the tensor lives. The runtime checks length against shape.
        runtime.check(unsafe {
            (runtime.api.CreateTensorWithDataAsOrtValue)(
                runtime.memory,
                data.as_mut_ptr().cast(),
                std::mem::size_of_val(data),
                shape.as_ptr(),
                shape.len(),
                T::KIND,
                &mut raw,
            )
        })?;
        Ok(Tensor { runtime: runtime.clone(), raw, _data: PhantomData })
    }
}

impl Drop for Tensor<'_> {
    fn drop(&mut self) {
        // SAFETY: created by us or given to us by `Run`, released once.
        unsafe { (self.runtime.api.ReleaseValue)(self.raw) }
    }
}

#[cfg(windows)]
fn os_path(path: &Path) -> Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    Ok(path.as_os_str().encode_wide().chain([0]).collect())
}

#[cfg(not(windows))]
fn os_path(path: &Path) -> Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;
    std::ffi::CString::new(path.as_os_str().as_bytes()).map_err(|_| "bad path".into())
}
