//! The importer on macOS: looks shared surfaces up by their ports, as
//! another process would, and reads them on the CPU.
#![expect(
    clippy::unwrap_used,
    reason = "test helpers fail the test on any error"
)]

use catchlight_frame_share::{MODIFIER_LINEAR, Pool};
use objc2_io_surface::{IOSurfaceLockOptions, IOSurfaceRef};

pub struct Importer {
    pub modifiers: Vec<u64>,
}

impl Importer {
    #[expect(clippy::unnecessary_wraps, reason = "the Linux importer can fail")]
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            modifiers: vec![MODIFIER_LINEAR],
        })
    }

    /// Looks buffer `index` of `pool` up and returns its pixels, tightly
    /// packed, top row first.
    pub fn read(&self, pool: &Pool, index: usize) -> Vec<u8> {
        let plane = &pool.buffers[index].planes[0];
        let surface = IOSurfaceRef::lookup_from_mach_port(plane.handle.as_raw()).unwrap();
        assert_eq!(
            (surface.width(), surface.height()),
            (pool.width as usize, pool.height as usize)
        );
        assert_eq!(surface.bytes_per_row(), plane.stride as usize);
        // SAFETY: test code; the lock is released below.
        let locked = unsafe { surface.lock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
        assert_eq!(locked, 0, "could not lock a shared surface");
        let base = surface.base_address().as_ptr().cast::<u8>();
        let row = pool.width as usize * 4;
        let mut pixels = Vec::with_capacity(row * pool.height as usize);
        for y in 0..pool.height as usize {
            // SAFETY: the surface is locked and holds `height` rows of
            // `stride` bytes, each at least `row` long.
            let start = unsafe { base.add(plane.offset as usize + y * plane.stride as usize) };
            // SAFETY: as above.
            pixels.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row) });
        }
        // SAFETY: balances the lock above.
        unsafe { surface.unlock(IOSurfaceLockOptions::ReadOnly, std::ptr::null_mut()) };
        pixels
    }
}
