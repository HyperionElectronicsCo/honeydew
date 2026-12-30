# Android VST3 bundles (experimental)

Honeydew now compiles its existing VST3 host core for Android ARM64. This is a custom host-platform port, not an officially supported Steinberg target.

## Bundle layout

Place each plugin bundle in either:

- `files/plugins/vst3/PluginName.vst3/` (app-private), or
- `Android/data/dev.daijro.honeydew/files/plugins/vst3/PluginName.vst3/` (USB copy location).

The module must be:

    PluginName.vst3/
      Contents/
        aarch64-android/
          PluginName.so

The host resolves the module as `Contents/aarch64-android/<bundle-name>.so`.

## Build requirements

- Build the plugin from source using the Android NDK for `arm64-v8a`.
- Use Android API level 26 or newer.
- Rebuild every non-system dependency for Android ARM64.
- Export the standard VST3 module entry points, including `ModuleEntry` where required and `GetPluginFactory`.
- Keep VST3 class IDs stable and provide stereo audio buses for the current Honeydew rack engine.
- Do not copy Windows, macOS or Linux VST3 binaries into this folder. Their executable format, ABI and dependencies are incompatible.

## Editor behavior

Android has no X11, Win32 or Cocoa plugin window. The Android host advertises a private headless platform identity so conventional desktop editor views are not attached to a fake native handle. Plugin parameters are still available through Honeydew's generic rack controls, including automation and saved state where the plugin exposes them.

A future native editor bridge needs a plugin-side Android UI contract (or a VSTGUI Android backend) and a real Android Surface/ANativeWindow lifecycle. This release does not pretend that desktop editor views are embedded.

## Support status

This is experimental. Steinberg's current SDK platform matrix lists Windows, macOS, iOS and Linux, but not Android. The VST3 interfaces are portable enough to build a headless host core, but individual plugins may assume desktop OS APIs, POSIX libraries or a supported VSTGUI platform. A plugin must be specifically ported and tested for Android.
