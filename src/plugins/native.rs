//! HUPB Native ABI v1 runtime for Android ARM64.
//!
//! Native libraries execute in-process and are not sandboxed. Only load user-installed libraries
//! from the app-private native plugin directory after ELF and ABI preflight.
#![cfg(target_os = "android")]

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use os_host::{Descriptor, Format, Kind, Library, ParamInfo, Plugin, SharedPlugin};
use os_engine::{HostedEffect, Instrument};

const ABI_VERSION: u32 = 1;
const MAX_BLOCK: usize = 8192;
const MAX_EVENTS: usize = 512;
const MAX_STATE: u32 = 16 * 1024 * 1024;
const MAX_STRING_BYTES: usize = 4096;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct NoteEvent {
    frame_offset: u32,
    key: u8,
    velocity: u8,
    channel: u8,
    kind: u8,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct ParameterEvent {
    frame_offset: u32,
    id: u32,
    value: f32,
}

#[repr(C)]
struct ParameterInfo {
    struct_size: u32,
    id: u32,
    name: *const std::ffi::c_char,
    unit: *const std::ffi::c_char,
    default_value: f32,
    flags: u32,
    steps: u32,
}

#[repr(C)]
struct PluginDescriptor {
    struct_size: u32,
    abi_version: u32,
    id: *const std::ffi::c_char,
    name: *const std::ffi::c_char,
    vendor: *const std::ffi::c_char,
    version: *const std::ffi::c_char,
    kind: u32,
    input_channels: u32,
    output_channels: u32,
    flags: u32,
}

type Create = unsafe extern "C" fn(u32, u32) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Activate = unsafe extern "C" fn(*mut c_void, u32, u32) -> i32;
type Deactivate = unsafe extern "C" fn(*mut c_void);
type Process = unsafe extern "C" fn(
    *mut c_void, *const f32, *const f32, *mut f32, *mut f32, u32,
    *const NoteEvent, u32, *const ParameterEvent, u32
) -> i32;
type ParameterCount = unsafe extern "C" fn(*mut c_void) -> u32;
type ParameterInfoFn = unsafe extern "C" fn(*mut c_void, u32, *mut ParameterInfo) -> i32;
type ParameterGet = unsafe extern "C" fn(*mut c_void, u32) -> f32;
type ParameterSet = unsafe extern "C" fn(*mut c_void, u32, f32) -> i32;
type SaveState = unsafe extern "C" fn(*mut c_void, *mut u8, u32) -> u32;
type LoadState = unsafe extern "C" fn(*mut c_void, *const u8, u32) -> i32;
type IsActive = unsafe extern "C" fn(*mut c_void) -> i32;
type Query = unsafe extern "C" fn(u32, *mut PluginDescriptor, *mut PluginApi) -> i32;

#[repr(C)]
#[derive(Clone, Copy)]
struct PluginApi {
    struct_size: u32,
    abi_version: u32,
    create: Option<Create>,
    destroy: Option<Destroy>,
    activate: Option<Activate>,
    deactivate: Option<Deactivate>,
    process: Option<Process>,
    parameter_count: Option<ParameterCount>,
    parameter_info: Option<ParameterInfoFn>,
    parameter_get: Option<ParameterGet>,
    parameter_set: Option<ParameterSet>,
    save_state: Option<SaveState>,
    load_state: Option<LoadState>,
    is_active: Option<IsActive>,
}

pub struct NativeLibrary {
    path: PathBuf,
    // Keep the module mapped for as long as any plugin instance exists.
    _module: libloading::Library,
    api: PluginApi,
    descriptors: Vec<Descriptor>,
}

unsafe impl Send for NativeLibrary {}
unsafe impl Sync for NativeLibrary {}

impl NativeLibrary {
    pub fn load(path: &Path) -> Result<Arc<Self>, String> {
        let module = unsafe { os_host::load_module(path)? };
        let query = unsafe {
            let symbol = module.get::<Query>(b"hupb_plugin_query\0")
                .map_err(|e| format!("{}: missing HUPB entry point: {e}", path.display()))?;
            *symbol
        };
        let mut raw_desc: PluginDescriptor = unsafe { std::mem::zeroed() };
        raw_desc.struct_size = std::mem::size_of::<PluginDescriptor>() as u32;
        let mut raw_api: PluginApi = unsafe { std::mem::zeroed() };
        raw_api.struct_size = std::mem::size_of::<PluginApi>() as u32;
        let ok = unsafe { query(ABI_VERSION, &mut raw_desc, &mut raw_api) };
        if ok == 0 || raw_desc.abi_version != ABI_VERSION || raw_api.abi_version != ABI_VERSION {
            return Err(format!("{}: incompatible HUPB ABI (host v{ABI_VERSION})", path.display()));
        }
        if raw_desc.struct_size < std::mem::size_of::<PluginDescriptor>() as u32
            || raw_api.struct_size < std::mem::size_of::<PluginApi>() as u32 {
            return Err(format!("{}: HUPB structures are smaller than ABI v1", path.display()));
        }
        let channels_ok = match raw_desc.kind {
            1 => raw_desc.input_channels == 0 && raw_desc.output_channels == 2,
            2 => raw_desc.input_channels == 2 && raw_desc.output_channels == 2,
            _ => false,
        };
        if raw_desc.flags != 0 || !channels_ok {
            return Err(format!("{}: unsupported HUPB v1 channel layout or flags", path.display()));
        }
        let required = [
            raw_api.create.is_some(), raw_api.destroy.is_some(), raw_api.activate.is_some(),
            raw_api.deactivate.is_some(), raw_api.process.is_some(), raw_api.parameter_count.is_some(),
            raw_api.parameter_info.is_some(), raw_api.parameter_get.is_some(), raw_api.parameter_set.is_some(),
        ];
        if required.iter().any(|v| !v) {
            return Err(format!("{}: HUPB plugin omitted a required callback", path.display()));
        }
        let id = unsafe { c_string(raw_desc.id, "id")? };
        let name = unsafe { c_string(raw_desc.name, "name")? };
        let vendor = unsafe { c_string(raw_desc.vendor, "vendor")? };
        let version = unsafe { c_string(raw_desc.version, "version")? };
        let kind = match raw_desc.kind {
            1 => Kind::Instrument,
            2 => Kind::Effect,
            _ => return Err(format!("{}: unsupported HUPB plugin kind", path.display())),
        };
        let desc = Descriptor {
            format: Format::Native,
            id,
            name,
            vendor,
            version,
            features: vec!["HUPB Native".into(), "Android ARM64".into()],
            kind,
            path: path.to_path_buf(),
        };
        Ok(Arc::new(Self {
            path: path.to_path_buf(),
            _module: module,
            api: raw_api,
            descriptors: vec![desc],
        }))
    }

}

unsafe fn c_string(ptr: *const std::ffi::c_char, field: &str) -> Result<String, String> {
    if ptr.is_null() {
        return Err(format!("HUPB descriptor has a null {field}"));
    }
    // Bound metadata reads: a missing terminator must not trigger an unbounded CStr scan.
    let len = unsafe { libc::strnlen(ptr, MAX_STRING_BYTES) };
    if len == MAX_STRING_BYTES {
        return Err(format!("HUPB {field} exceeds {MAX_STRING_BYTES} bytes or is not terminated"));
    }
    let bytes = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len) };
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| format!("HUPB {field} is not UTF-8"))
}

/// Owns a just-created plugin instance until the host has finished constructing its adapter.
/// This prevents callback errors during parameter discovery from leaking the native instance.
struct PendingInstance {
    instance: *mut c_void,
    destroy: Destroy,
}

impl PendingInstance {
    fn release(mut self) -> *mut c_void {
        let instance = self.instance;
        self.instance = std::ptr::null_mut();
        instance
    }
}

impl Drop for PendingInstance {
    fn drop(&mut self) {
        if !self.instance.is_null() {
            unsafe { (self.destroy)(self.instance) };
        }
    }
}

impl Library for NativeLibrary {
    fn path(&self) -> &Path { &self.path }
    fn plugins(&self) -> &[Descriptor] {
                &self.descriptors
    }
    fn create(self: Arc<Self>, id: &str) -> Result<SharedPlugin, String> {
        let desc = self.descriptors.iter().find(|p| p.id == id)
            .ok_or_else(|| format!("HUPB plugin {id} not found"))?.clone();
        let api = self.api;
        let create = api.create.ok_or("HUPB create callback missing")?;
        let module = os_host::guard::module_named(&self.path);
        let instance = os_host::guard::call(&module, || unsafe { create(48_000, MAX_BLOCK as u32) })
            .map_err(|code| format!("{}: plugin create crashed ({})", desc.name, os_host::guard::describe(code)))?;
        if instance.is_null() { return Err(format!("{}: HUPB create failed", desc.name)); }
        let destroy = api.destroy.ok_or("HUPB destroy callback missing")?;
        let pending_instance = PendingInstance { instance, destroy };
        let mut param_ids = Vec::new();
        if let (Some(count), Some(info)) = (api.parameter_count, api.parameter_info) {
            let count = os_host::guard::call(&module, || unsafe { count(instance) })
                .map_err(|code| format!("{}: parameter enumeration crashed ({})", desc.name, os_host::guard::describe(code)))?.min(4096);
            param_ids.reserve(count as usize);
            for index in 0..count {
                let mut raw: ParameterInfo = unsafe { std::mem::zeroed() };
                raw.struct_size = std::mem::size_of::<ParameterInfo>() as u32;
                let info_ok = os_host::guard::call(&module, || unsafe { info(instance, index, &mut raw) })
                    .map_err(|code| format!("{}: parameter metadata crashed ({})", desc.name, os_host::guard::describe(code)))?;
                let valid = info_ok != 0
                    && raw.struct_size >= std::mem::size_of::<ParameterInfo>() as u32
                    && raw.flags & !0x7 == 0
                    && raw.default_value.is_finite();
                param_ids.push(valid.then_some(raw.id));
            }
        }
        let plugin = NativePlugin {
            desc,
            _module: self.clone(),
            api,
            instance: pending_instance.release(),
            active: false,
            param_ids,
            events: Vec::with_capacity(MAX_EVENTS),
            parameter_events: Vec::with_capacity(MAX_EVENTS),
            scratch_left: vec![0.0; MAX_BLOCK],
            scratch_right: vec![0.0; MAX_BLOCK],
        };
        Ok(os_host::share(plugin, module))
    }
}

struct NativePlugin {
    desc: Descriptor,
    _module: Arc<NativeLibrary>,
    api: PluginApi,
    instance: *mut c_void,
    active: bool,
    param_ids: Vec<Option<u32>>,
    events: Vec<NoteEvent>,
    parameter_events: Vec<ParameterEvent>,
    scratch_left: Vec<f32>,
    scratch_right: Vec<f32>,
}

unsafe impl Send for NativePlugin {}

impl Drop for NativePlugin {
    fn drop(&mut self) {
        unsafe {
            if self.active {
                if let Some(deactivate) = self.api.deactivate { deactivate(self.instance); }
            }
            if let Some(destroy) = self.api.destroy { destroy(self.instance); }
        }
    }
}

impl NativePlugin {
    fn send_events(&mut self, offset: u32, key: u8, velocity: u8, kind: u8) {
        if self.events.len() < MAX_EVENTS {
            self.events.push(NoteEvent { frame_offset: offset, key, velocity, channel: 0, kind });
        }
    }
    fn process_block(&mut self, input_l: *const f32, input_r: *const f32,
                     output_l: *mut f32, output_r: *mut f32, frames: usize) -> bool {
        if !self.active || frames > MAX_BLOCK {
            self.events.clear();
            self.parameter_events.clear();
            return false;
        }
        let Some(process) = self.api.process else { return false };
        if frames == 0 {
            self.events.clear();
            self.parameter_events.clear();
            return true;
        }
        self.events.retain(|event| (event.frame_offset as usize) < frames);
        self.parameter_events.retain(|event| {
            (event.frame_offset as usize) < frames && event.value.is_finite()
        });
        self.events.sort_unstable_by_key(|event| event.frame_offset);
        self.parameter_events.sort_unstable_by_key(|event| event.frame_offset);
        let events = if self.events.is_empty() { std::ptr::null() } else { self.events.as_ptr() };
        let parameter_events = if self.parameter_events.is_empty() {
            std::ptr::null()
        } else {
            self.parameter_events.as_ptr()
        };
        let ok = unsafe { process(
            self.instance, input_l, input_r, output_l, output_r, frames as u32,
            events, self.events.len() as u32,
            parameter_events, self.parameter_events.len() as u32,
        ) };
        self.events.clear();
        self.parameter_events.clear();
        if ok == 0 {
            return false;
        }
        let left = unsafe { std::slice::from_raw_parts(output_l, frames) };
        let right = unsafe { std::slice::from_raw_parts(output_r, frames) };
        left.iter().chain(right).all(|sample| sample.is_finite())
    }
}

impl Instrument for NativePlugin {
    fn note_on(&mut self, offset: u32, key: u8, velocity: f32) {
        self.send_events(offset, key, (velocity.clamp(0.0, 1.0) * 127.0).round() as u8, 1);
    }
    fn note_off(&mut self, offset: u32, key: u8) {
        self.send_events(offset, key, 0, 0);
    }
    fn process(&mut self, _rate: u32, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        if !self.process_block(std::ptr::null(), std::ptr::null(), left.as_mut_ptr(), right.as_mut_ptr(), frames) {
            left[..frames].fill(0.0);
            right[..frames].fill(0.0);
            self.events.clear();
            self.parameter_events.clear();
        }
    }
    fn active(&self) -> bool {
        self.active && self.api.is_active.map_or(true, |f| unsafe {
            f(self.instance) != 0
        })
    }
    fn reset(&mut self) {
        self.events.clear();
        self.parameter_events.clear();
    }
    fn param(&mut self, offset: u32, index: u32, value: f64) {
        if !value.is_finite() || self.parameter_events.len() >= MAX_EVENTS {
            return;
        }
        if let Some(Some(id)) = self.param_ids.get(index as usize) {
            self.parameter_events.push(ParameterEvent {
                frame_offset: offset,
                id: *id,
                value: value.clamp(0.0, 1.0) as f32,
            });
        }
    }
}

impl HostedEffect for NativePlugin {
    fn process_fx(&mut self, _rate: u32, left: &mut [f32], right: &mut [f32]) {
        let frames = left.len().min(right.len());
        if frames > MAX_BLOCK {
            self.events.clear();
            self.parameter_events.clear();
            return;
        }
        self.scratch_left[..frames].copy_from_slice(&left[..frames]);
        self.scratch_right[..frames].copy_from_slice(&right[..frames]);
        let ok = self.process_block(self.scratch_left.as_ptr(), self.scratch_right.as_ptr(),
            left.as_mut_ptr(), right.as_mut_ptr(), frames);
        if !ok {
            left[..frames].copy_from_slice(&self.scratch_left[..frames]);
            right[..frames].copy_from_slice(&self.scratch_right[..frames]);
        }
    }
    fn reset_fx(&mut self) {
        self.events.clear();
        self.parameter_events.clear();
    }
    fn param_fx(&mut self, offset: u32, index: u32, value: f64) {
        self.param(offset, index, value);
    }
}

impl Plugin for NativePlugin {
    fn desc(&self) -> &Descriptor { &self.desc }
    fn activate(&mut self, rate: u32) -> bool {
        if self.active {
            unsafe { if let Some(f) = self.api.deactivate { f(self.instance); } }
            self.active = false;
        }
        let Some(activate) = self.api.activate else { return false };
        let ok = unsafe { activate(self.instance, rate, MAX_BLOCK as u32) } != 0;
        if ok { self.active = true; }
        ok
    }
    fn idle(&mut self) {}
    fn has_editor(&self) -> bool { false }
    fn editor_open(&self) -> bool { false }
    fn open_editor(&mut self, _parent: *mut c_void, _scale: f32) -> Result<(u32,u32), String> {
        Err("HUPB Native ABI v1 does not define plugin editors".into())
    }
    fn editor_size(&self) -> Option<(u32,u32)> { None }
    fn close_editor(&mut self) {}
    fn save_state(&self) -> Option<Vec<u8>> {
        let save = self.api.save_state?;
        let size = unsafe { save(self.instance, std::ptr::null_mut(), 0) };
        if size == 0 || size > MAX_STATE { return None; }
        let mut data = vec![0u8; size as usize];
        let written = unsafe { save(self.instance, data.as_mut_ptr(), size) };
        if written == size { Some(data) } else { None }
    }
    fn load_state(&mut self, data: &[u8]) -> bool {
        if data.len() > MAX_STATE as usize { return false; }
        self.api.load_state.is_some_and(|f| unsafe { f(self.instance, data.as_ptr(), data.len() as u32) != 0 })
    }
    fn param_count(&self) -> usize {
        self.api.parameter_count.map_or(0, |f| unsafe { f(self.instance) as usize }.min(4096))
    }
    fn param_info(&self, index: usize) -> Option<ParamInfo> {
        if index >= self.param_count() { return None; }
        let f = self.api.parameter_info?;
        let mut raw: ParameterInfo = unsafe { std::mem::zeroed() };
        raw.struct_size = std::mem::size_of::<ParameterInfo>() as u32;
        if unsafe { f(self.instance, index as u32, &mut raw) } == 0 { return None; }
        if raw.struct_size < std::mem::size_of::<ParameterInfo>() as u32
            || raw.flags & !0x7 != 0
            || !raw.default_value.is_finite()
            || !(0.0..=1.0).contains(&raw.default_value)
            || ((raw.flags & 4 != 0) != (raw.steps > 0))
        {
            return None;
        }
        let name = unsafe { c_string(raw.name, "parameter name").ok()? };
        let unit = if raw.unit.is_null() {
            String::new()
        } else {
            unsafe { c_string(raw.unit, "parameter unit").ok()? }
        };
        Some(ParamInfo {
            id: raw.id, name, unit, group: String::new(), min: 0.0, max: 1.0,
            default: f64::from(raw.default_value.clamp(0.0, 1.0)), steps: raw.steps,
            automatable: raw.flags & 1 != 0, read_only: raw.flags & 2 != 0,
            hidden: false, bypass: false, enumerated: raw.steps > 0,
        })
    }
    fn param_value(&self, id: u32) -> Option<f64> {
        self.api.parameter_get.and_then(|f| {
            let value = unsafe { f(self.instance, id) } as f64;
            (value.is_finite() && (0.0..=1.0).contains(&value)).then_some(value)
        })
    }
    fn set_param(&mut self, id: u32, value: f64) -> bool {
        value.is_finite()
            && self.api.parameter_set.is_some_and(|f| unsafe {
                f(self.instance, id, value.clamp(0.0, 1.0) as f32) != 0
            })
    }
}

