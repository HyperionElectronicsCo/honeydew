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

The shared object is `libhupb_sine_instrument.so`. Copy it to Honeydew's app-private
`files/plugins/native/` directory only after a host build that implements ABI v1 is available.

This sample demonstrates metadata, lifecycle, a simple oscillator, note events, one normalized
parameter and opaque state. It is an ABI example, not a claim that the current Honeydew Android
build can load it yet. It intentionally has no editor or external dependencies beyond Android's
C math library.
