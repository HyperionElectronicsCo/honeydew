//! Honeydew Universal Plugin Bridge (HUPB).
//!
//! This module is the format-neutral compatibility and inspection layer. It deliberately does not
//! attempt to load an arbitrary shared object: a native library is executable code and must first
//! pass format, ABI and dependency checks. Actual CLAP instantiation remains in os-clap.
use std::io::Read;
use std::path::{Path, PathBuf};

/// Container/API family advertised by a plugin artifact.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PluginFormat {
    Clap,
    Vst2,
    Vst3,
    AndroidNative,
    Unknown,
}

/// CPU ABI encoded in an ELF shared object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ElfAbi {
    Arm64,
    Arm32,
    X86_64,
    X86,
    Other(u16),
    NotElf,
}

/// Result of checking an artifact for the current Android ARM64 runtime.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compatibility {
    /// A CLAP binary with an AArch64 ELF header; Android dependencies still need runtime validation.
    AndroidArm64Candidate,
    /// A native Android library with an AArch64 ELF header; it needs the HUPB native ABI before it can be hosted.
    NativeArm64Candidate,
    RebuildForAndroidArm64,
    UnsupportedFormat,
    WrongArchitecture,
    NotAPluginBinary,
}

/// Information presented by the compatibility browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginArtifact {
    pub path: PathBuf,
    pub format: PluginFormat,
    pub abi: ElfAbi,
    pub compatibility: Compatibility,
    pub explanation: String,
}

/// Source project hints used by the conversion planner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceKind {
    Rust,
    CMake,
    AndroidNdk,
    Vst3Sdk,
    Unknown,
}

/// A non-executing conversion plan. HUPB never relabels a desktop binary as Android-compatible.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversionPlan {
    pub source: SourceKind,
    pub target: &'static str,
    pub can_attempt: bool,
    pub steps: Vec<&'static str>,
    pub limitation: &'static str,
}

/// Infer a format from common plugin file and bundle suffixes.
pub fn detect_format(path: &Path) -> PluginFormat {
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if name.ends_with(".clap") || name.ends_with(".clap.so") {
        PluginFormat::Clap
    } else if name.ends_with(".vst3") || name.ends_with(".vst3.so") {
        PluginFormat::Vst3
    } else if name.ends_with(".vst") || name.ends_with(".dll") {
        PluginFormat::Vst2
    } else if name.ends_with(".hplug") || name.ends_with(".android-plugin") || name.ends_with(".so")
    {
        PluginFormat::AndroidNative
    } else {
        PluginFormat::Unknown
    }
}

/// Read the ELF machine field without loading or executing the candidate library.
pub fn elf_abi(bytes: &[u8]) -> ElfAbi {
    if bytes.len() < 20 || &bytes[..4] != b"\x7fELF" || bytes[4] != 2 {
        return ElfAbi::NotElf;
    }
    let little = match bytes[5] {
        1 => true,
        _ => return ElfAbi::NotElf,
    };
    let machine = if little {
        u16::from_le_bytes([bytes[18], bytes[19]])
    } else {
        u16::from_be_bytes([bytes[18], bytes[19]])
    };
    match machine {
        183 => ElfAbi::Arm64,
        40 => ElfAbi::Arm32,
        62 => ElfAbi::X86_64,
        3 => ElfAbi::X86,
        other => ElfAbi::Other(other),
    }
}

/// Inspect an artifact's file header and classify it for an Android ARM64 build.
/// This is a conservative preflight check, not proof that Android's linker can resolve every dependency.
pub fn inspect(path: &Path) -> Result<PluginArtifact, std::io::Error> {
    // Read only the ELF identification and machine fields: plugin binaries can be hundreds of megabytes.
    let mut bytes = [0u8; 20];
    let mut file = std::fs::File::open(path)?;
    file.read_exact(&mut bytes)?;
    let format = detect_format(path);
    let abi = elf_abi(&bytes);
    let (compatibility, explanation) = match (format, abi) {
        (PluginFormat::Clap, ElfAbi::Arm64) => (
            Compatibility::AndroidArm64Candidate,
            "AArch64 CLAP candidate. Check Android NDK/API-level dependencies and validate it in an isolated runtime before enabling it.".into(),
        ),
        (PluginFormat::AndroidNative, ElfAbi::Arm64) => (
            Compatibility::NativeArm64Candidate,
            "AArch64 native library. It must export the documented HUPB entry points; an arbitrary .so is not a plugin.".into(),
        ),
        (PluginFormat::Vst2 | PluginFormat::Vst3, _) => (
            Compatibility::RebuildForAndroidArm64,
            "Desktop VST binaries are not Android binaries. Rebuild from source for Android ARM64 and provide an Android-capable adapter.".into(),
        ),
        (PluginFormat::Clap | PluginFormat::AndroidNative, ElfAbi::Arm32 | ElfAbi::X86 | ElfAbi::X86_64 | ElfAbi::Other(_)) => (
            Compatibility::WrongArchitecture,
            "The binary is not Android ARM64. Obtain or build an AArch64 Android variant.".into(),
        ),
        (PluginFormat::Unknown, _) => (
            Compatibility::UnsupportedFormat,
            "The file extension does not identify a supported plugin format.".into(),
        ),
        (_, ElfAbi::NotElf) => (
            Compatibility::NotAPluginBinary,
            "The artifact is not an ELF shared library; bundles and archives must be unpacked before inspection.".into(),
        ),
        _ => (
            Compatibility::WrongArchitecture,
            "The binary architecture is not supported by this Android ARM64 build.".into(),
        ),
    };
    Ok(PluginArtifact {
        path: path.to_owned(),
        format,
        abi,
        compatibility,
        explanation,
    })
}

/// Android's private plugin locations. The caller supplies its app-private files directory;
/// HUPB never scans arbitrary shared-storage paths or executes files during discovery.
pub fn android_plugin_dirs(files_dir: &Path) -> Vec<PathBuf> {
    let root = files_dir.join("plugins");
    vec![root.join("clap"), root.join("vst3"), root.join("native")]
}

/// Produce a conservative source-to-Android conversion plan.
pub fn conversion_plan(source: SourceKind, format: PluginFormat) -> ConversionPlan {
    let can_attempt = matches!(
        source,
        SourceKind::Rust | SourceKind::CMake | SourceKind::AndroidNdk
    );
    let mut steps = vec![
        "Inspect source license and confirm redistribution/porting rights.",
        "Inventory platform APIs, linked libraries and CPU-specific code.",
        "Build all native dependencies for aarch64-linux-android with the selected NDK/API level.",
        "Export the target plugin ABI and package the Android ARM64 artifact.",
        "Run ABI, dependency, audio-thread and lifecycle validation on a physical device.",
    ];
    if format == PluginFormat::Vst3 || source == SourceKind::Vst3Sdk {
        steps.insert(2, "Port or replace desktop-only VST3 SDK services; Android is not an officially listed VST3 target.");
    }
    ConversionPlan {
        source,
        target: "aarch64-linux-android",
        can_attempt,
        steps,
        limitation: if can_attempt {
            "A build plan is not a successful conversion. Source completeness, licenses and Android-compatible dependencies determine whether the port can work."
        } else {
            "A closed binary without source cannot be generally converted. Obtain source or an Android-native build from the vendor."
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn elf(machine: u16) -> [u8; 20] {
        let mut b = [0u8; 20];
        b[..4].copy_from_slice(b"\x7fELF");
        b[4] = 2; // ELF64
        b[5] = 1; // little endian
        b[18..20].copy_from_slice(&machine.to_le_bytes());
        b
    }

    #[test]
    fn recognizes_arm64_and_desktop_abis() {
        assert_eq!(elf_abi(&elf(183)), ElfAbi::Arm64);
        assert_eq!(elf_abi(&elf(62)), ElfAbi::X86_64);
        assert_eq!(elf_abi(b"not an elf"), ElfAbi::NotElf);
    }

    #[test]
    fn detects_formats_without_loading_code() {
        assert_eq!(detect_format(Path::new("synth.clap")), PluginFormat::Clap);
        assert_eq!(detect_format(Path::new("legacy.vst3")), PluginFormat::Vst3);
        assert_eq!(
            detect_format(Path::new("effect.so")),
            PluginFormat::AndroidNative
        );
        assert_eq!(detect_format(Path::new("legacy.dll")), PluginFormat::Vst2);
    }

    #[test]
    fn conversion_never_promises_closed_binary_conversion() {
        let p = conversion_plan(SourceKind::Unknown, PluginFormat::Vst3);
        assert!(!p.can_attempt);
        assert!(p.limitation.contains("without source"));
    }
}
