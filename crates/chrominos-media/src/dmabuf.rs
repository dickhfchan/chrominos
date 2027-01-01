//! A picture's GPU memory as the kernel shares it between programs, for
//! the window to hand to the compositor (ADR-0082).

use std::os::fd::OwnedFd;

/// A plane of a [`DmaBuf`].
#[derive(Debug)]
pub struct Plane {
    /// The memory.
    pub fd: OwnedFd,
    /// Where the plane starts in it, in bytes.
    pub offset: u32,
    /// Bytes from one row to the next.
    pub stride: u32,
}

/// An NV12 picture: 8-bit luma, then chroma pairs at half the size.
#[derive(Debug)]
pub struct DmaBuf {
    /// How the pixels are laid out (a DRM format modifier).
    pub modifier: u64,
    /// The luma plane and the chroma plane.
    pub planes: [Plane; 2],
}
