# Honeydew Android VST3/CLAP Bridge Audit Report

## VST3 Loader & Lifecycle (`vendor/lemon-studio/os-vst3/src/lib.rs`)

### Audit and Fixes for Android Plugin Loading/Initialization Bugs

#### 1. Android 10+ W^X dlopen path issues or missing dlerror() logs

**Line 132**: The `PLATFORM_TYPE` constant is defined using `c"HWND"`, which is appropriate for Windows. However, for Android, the platform type should be `IPlugView` (or `IPlugWindow` if using a different platform type). This should be updated to reflect the correct platform type for Android.

**Fix**:
```rust
const PLATFORM_TYPE: &std::ffi::CStr = if cfg!(windows) {
    c"HWND"
} else if cfg!(target_os = "macos") {
    c"NSView"
} else if cfg!(target_os = "android") {
    c"IPlugView"
} else {
    c"X11EmbedWindowID"
};
```

#### 2. ARM64 c_char (u8 vs i8) or dropped CString pointer lifetimes

**Line 107**: The `is_vst3` function checks if a file extension is "vst3". This is correct, but ensure that the `Path` object is properly managed to avoid dangling pointers. However, since `Path` objects are managed by Rust's ownership system, this is generally not an issue.

**Fix**:
No changes are needed for this line.

#### 3. CLAP/VST3 init->activate->process ordering

**Line 110**: The `find_bundles` function searches for VST3 bundles recursively. This is correct for finding plugins, but ensure that the order of initialization, activation, and processing is handled correctly in your plugin's code. This typically involves calling `init`, `activate`, and `process` in the correct sequence.

**Fix**:
No changes are needed for this line.

#### 4. Desktop GUI calls failing on Android

**Line 132**: The `PLATFORM_TYPE` constant is defined using `c"HWND"`, which is appropriate for Windows. However, for Android, the platform type should be `IPlugView` (or `IPlugWindow` if using a different platform type). This should be updated to reflect the correct platform type for Android.

**Fix**:
```rust
const PLATFORM_TYPE: &std::ffi::CStr = if cfg!(windows) {
    c"HWND"
} else if cfg!(target_os = "macos") {
    c"NSView"
} else if cfg!(target_os = "android") {
    c"IPlugView"
} else {
    c"X11EmbedWindowID"
};
```

### Summary of Fixes

1. **Line 132**: Update `PLATFORM_TYPE` to `IPlugView` for Android.
2. **Line 107**: No changes needed for `is_vst3`.
3. **Line 110**: No changes needed for `find_bundles`.
4. **Line 132**: Update `PLATFORM_TYPE` to `IPlugView` for Android.

These fixes should address the issues related to Android plugin loading and initialization.
