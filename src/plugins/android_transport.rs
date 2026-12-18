//! Android shared-memory backing for the HUPB audio rings.
//!
//! The file descriptor can be duplicated and passed to the isolated plugin service. The mapping itself contains only
//! the fixed-layout `SharedAudioRing`: no process-local pointers, references or allocator state cross the boundary.
//! One mapping is used per direction (host-to-worker and worker-to-host).

use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::ptr::NonNull;

use super::ipc::{SharedAudioRing, shared_audio_ring_bytes};

#[link(name = "android")]
unsafe extern "C" {
    fn ASharedMemory_create(name: *const std::ffi::c_char, size: usize) -> i32;
    fn ASharedMemory_setProt(fd: i32, prot: i32) -> i32;
    /// Returns the actual shared-memory region size. Unlike fstat(st_size), this works for
    /// Android's ashmem-backed descriptors, whose stat size may be reported as zero.
    fn ASharedMemory_getSize(fd: i32) -> usize;
}

/// An Android shared-memory file descriptor and its process-local mapping.
pub struct SharedRingMapping {
    fd: OwnedFd,
    ring: NonNull<SharedAudioRing>,
    len: usize,
}

// The ring's samples are protected by per-slot atomic ownership. The mapping lifetime owns the fd and address.
unsafe impl Send for SharedRingMapping {}
unsafe impl Sync for SharedRingMapping {}

impl SharedRingMapping {
    /// Allocates and initializes a ring in Android shared memory.
    pub fn create(name: &str) -> io::Result<Self> {
        let name = CString::new(name).map_err(|_| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                "shared-memory name contains NUL",
            )
        })?;
        let len = shared_audio_ring_bytes();
        // SAFETY: ASharedMemory_create copies the NUL-terminated name and returns an owned fd on success.
        let raw_fd = unsafe { ASharedMemory_create(name.as_ptr(), len) };
        if raw_fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: raw_fd was returned by ASharedMemory_create and is now uniquely owned.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        // SAFETY: the fd is valid and the requested protections are supported by Android shared memory.
        if unsafe { ASharedMemory_setProt(fd.as_raw_fd(), libc::PROT_READ | libc::PROT_WRITE) } != 0
        {
            return Err(io::Error::last_os_error());
        }
        let ring = map_ring(fd.as_raw_fd(), len)?;
        // The ring is newly created and not yet shared with another process.
        unsafe { ring.as_ptr().write(SharedAudioRing::new()) };
        Ok(Self { fd, ring, len })
    }

    /// Maps a duplicated descriptor received from the peer process.
    ///
    /// # Safety
    /// The descriptor must refer to a ring created by `SharedRingMapping::create`, and the creator must have
    /// initialized it before passing the descriptor. The peer must obey the ring's single-producer/single-consumer
    /// ownership contract for each direction.
    pub unsafe fn from_owned_fd(fd: OwnedFd) -> io::Result<Self> {
        let len = shared_audio_ring_bytes();
        // SAFETY: the descriptor was created by ASharedMemory_create and transferred by the trusted host process.
        // ASharedMemory_getSize is required here: ashmem descriptors can report st_size == 0 through fstat even
        // though the shared region is correctly sized.
        let actual_size = unsafe { ASharedMemory_getSize(fd.as_raw_fd()) };
        if actual_size < len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "shared ring descriptor is too small (actual {actual_size} bytes, need {len})"
                ),
            ));
        }
        let ring = map_ring(fd.as_raw_fd(), len)?;
        // SAFETY: guaranteed by this function's caller contract; validation checks the fixed ABI marker.
        if !unsafe { ring.as_ref() }.is_valid() {
            // The mapping is unmapped by Drop only after construction, so unmap explicitly on this error path.
            unsafe { libc::munmap(ring.as_ptr().cast(), len) };
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "shared ring ABI marker is invalid",
            ));
        }
        Ok(Self { fd, ring, len })
    }

    /// Borrows the mapped ring. Its slots remain safe to share through their atomic ownership protocol.
    pub fn ring(&self) -> &SharedAudioRing {
        // SAFETY: the mapping remains live for self's lifetime and is aligned by mmap.
        unsafe { self.ring.as_ref() }
    }

    /// Duplicates the descriptor for transfer to the other process.
    pub fn duplicate_fd(&self) -> io::Result<OwnedFd> {
        // SAFETY: fcntl duplicates the live descriptor; the returned fd is uniquely owned.
        let fd = unsafe { libc::fcntl(self.fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fcntl returned a new owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Size of this ABI-v1 mapping.
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for SharedRingMapping {
    fn drop(&mut self) {
        // SAFETY: this exact address and length were returned by mmap in map_ring.
        unsafe { libc::munmap(self.ring.as_ptr().cast(), self.len) };
    }
}

fn map_ring(fd: i32, len: usize) -> io::Result<NonNull<SharedAudioRing>> {
    // SAFETY: fd references at least len bytes of shared memory; mmap returns a page-aligned mapping.
    let address = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            len,
            libc::PROT_READ | libc::PROT_WRITE,
            libc::MAP_SHARED,
            fd,
            0,
        )
    };
    if address == libc::MAP_FAILED {
        return Err(io::Error::last_os_error());
    }
    if address.is_null() {
        // SAFETY: mmap succeeded at address zero; release the mapping before reporting the invalid pointer.
        unsafe { libc::munmap(address, len) };
        return Err(io::Error::other("mmap returned a null address"));
    }
    Ok(NonNull::new(address.cast()).expect("non-null mmap address"))
}
