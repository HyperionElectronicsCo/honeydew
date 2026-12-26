# HUPB Native SDK example

This is a minimal Android ARM64 instrument built against HUPB Native ABI v1.

## Build with the Android NDK

From the repository root, with the Android NDK installed:

```sh
cmake -S examples/hupb-native -B build/hupb-native \
  -DCMAKE_TOOLCHAIN_FILE="$ANDROID_NDK_HOME/build/cmake/android.toolchain.cmake" \
  -DANDROID_ABI=arm64-v8a \
  -DANDROID_PLATFORM=26
cmake --build build/hupb-native --config Release
```

The shared object is `libhupb_sine_instrument.so`. Copy it to Honeydew's app-specific
external-storage directory, `Android/data/dev.daijro.honeydew/files/plugins/native/`,
or the app-private `files/plugins/native/` directory. The Android app build includes the
HUPB Native ABI v1 loader and scanner.

This sample demonstrates metadata, lifecycle, a simple oscillator, note events, one normalized
parameter and opaque state. The Android CI workflow compiles this module and packages it with
the ARM64 APK artifacts. A successful cross-compile does not replace runtime validation on a
physical Android device; plugin discovery, audio playback and state round-tripping still need
to be exercised on-device. It intentionally has no editor or external dependencies beyond
Android's C math library.
