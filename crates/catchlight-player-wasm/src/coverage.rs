//! The alpha mask behind `Viewport::alpha_at`: a reduced copy of the last
//! frame's alpha, kept on the CPU because WebGPU reads nothing back
//! synchronously.

/// A mask has about this many cells at most, so refreshing one copies about
/// a megabyte whatever the canvas measures.
const MAX_CELLS: u64 = 1 << 18;

/// Texels read along each axis of a cell. Cells wider than this are sampled
/// with gaps, which takes a frame beyond 4096 × 4096.
const MAX_TAPS: u32 = 8;

/// How a frame is divided into mask cells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grid {
    /// Frame pixels per cell, along each axis.
    pub cell: u32,
    pub step: u32,
    pub taps: u32,
    /// Cells per axis; the last of each may hang over the frame's edge.
    pub size: (u32, u32),
}

impl Grid {
    pub fn of((width, height): (u32, u32)) -> Self {
        let pixels = u64::from(width) * u64::from(height);
        let mut cell = 1u32;
        while pixels > MAX_CELLS * u64::from(cell) * u64::from(cell) {
            cell += 1;
        }
        let taps = cell.min(MAX_TAPS);
        Self {
            cell,
            step: cell.div_ceil(taps),
            taps,
            size: (width.div_ceil(cell).max(1), height.div_ceil(cell).max(1)),
        }
    }
}

#[derive(Debug, Default)]
pub struct Coverage {
    alpha: Vec<u8>,
    grid: Option<Grid>,
    /// The frame the mask was taken from, in pixels.
    frame: (u32, u32),
    /// Which drawn frame the mask shows; zero for none.
    pub serial: u64,
}

impl Coverage {
    /// The frame the mask was taken from, in pixels; zero before the first.
    pub const fn frame(&self) -> (u32, u32) {
        self.frame
    }

    pub fn clear(&mut self) {
        self.alpha.clear();
        self.grid = None;
        self.frame = (0, 0);
        self.serial = 0;
    }

    /// `texels` is the mask as read back: RGBA rows `bytes_per_row` apart.
    pub fn store(
        &mut self,
        grid: Grid,
        frame: (u32, u32),
        texels: &[u8],
        bytes_per_row: usize,
        serial: u64,
    ) {
        let (columns, rows) = (grid.size.0 as usize, grid.size.1 as usize);
        self.alpha.clear();
        for row in 0..rows {
            let Some(line) = texels.get(row * bytes_per_row..row * bytes_per_row + columns * 4)
            else {
                self.clear();
                return;
            };
            self.alpha
                .extend(line.as_chunks::<4>().0.iter().map(|texel| texel[0]));
        }
        self.grid = Some(grid);
        self.frame = frame;
        self.serial = serial;
    }

    /// The greatest alpha within the ellipse of `radius` about `center`, both
    /// in pixels of the frame the mask was taken from, origin top-left. Zero
    /// outside the frame.
    pub fn greatest(&self, center: (f32, f32), radius: (f32, f32)) -> u8 {
        let Some(grid) = self.grid else {
            return 0;
        };
        let Some(disc) = Disc::new(center, radius) else {
            return 0;
        };
        let cell = grid.cell as f32;
        let (width, height) = (self.frame.0 as f32, self.frame.1 as f32);
        let Some((left, right)) = span(disc.x - disc.rx, disc.x + disc.rx, cell, grid.size.0)
        else {
            return 0;
        };
        let Some((top, bottom)) = span(disc.y - disc.ry, disc.y + disc.ry, cell, grid.size.1)
        else {
            return 0;
        };
        let mut greatest = 0;
        for row in top..=bottom {
            for column in left..=right {
                let x = column as f32 * cell;
                let y = row as f32 * cell;
                if disc.touches((x, y), ((x + cell).min(width), (y + cell).min(height))) {
                    let at = row as usize * grid.size.0 as usize + column as usize;
                    greatest = greatest.max(self.alpha.get(at).copied().unwrap_or(0));
                }
            }
        }
        greatest
    }
}

/// Whether the ellipse of `radius` about `center` reaches a frame of `size`
/// pixels: what [`Coverage::greatest`] asks of a frame that is opaque
/// throughout.
pub fn touches(size: (u32, u32), center: (f32, f32), radius: (f32, f32)) -> bool {
    Disc::new(center, radius)
        .is_some_and(|disc| disc.touches((0.0, 0.0), (size.0 as f32, size.1 as f32)))
}

struct Disc {
    x: f32,
    y: f32,
    rx: f32,
    ry: f32,
}

impl Disc {
    fn new((x, y): (f32, f32), (rx, ry): (f32, f32)) -> Option<Self> {
        [x, y, rx, ry]
            .iter()
            .all(|value| value.is_finite())
            .then(|| Self {
                x,
                y,
                rx: rx.max(0.0),
                ry: ry.max(0.0),
            })
    }

    /// The rectangle holds its top-left edges and not its bottom-right ones,
    /// as pixels do.
    fn touches(&self, (left, top): (f32, f32), (right, bottom): (f32, f32)) -> bool {
        if left >= right || top >= bottom {
            return false;
        }
        if self.x >= left && self.x < right && self.y >= top && self.y < bottom {
            return true;
        }
        if self.rx <= 0.0 || self.ry <= 0.0 {
            return false;
        }
        let dx = (self.x - self.x.clamp(left, right)) / self.rx;
        let dy = (self.y - self.y.clamp(top, bottom)) / self.ry;
        dx * dx + dy * dy <= 1.0
    }
}

/// The cells `from..=to` covers along one axis of `count` cells.
fn span(from: f32, to: f32, cell: f32, count: u32) -> Option<(u32, u32)> {
    let last = (to / cell).floor();
    if last < 0.0 || count == 0 {
        return None;
    }
    // Float-to-int casts saturate, so a far-off `to` is the last cell.
    let first = (from / cell).floor().max(0.0) as u32;
    let last = (last as u32).min(count - 1);
    (first <= last).then_some((first, last))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mask over `frame` whose cells hold `alpha`, row by row.
    fn mask(frame: (u32, u32), alpha: &[u8]) -> Coverage {
        let grid = Grid::of(frame);
        let row = grid.size.0 as usize * 4;
        // Padded as a GPU copy is, to show the stride is honoured.
        let stride = row + 12;
        let mut texels = vec![0u8; stride * grid.size.1 as usize];
        for (index, &value) in alpha.iter().enumerate() {
            let (column, line) = (index % grid.size.0 as usize, index / grid.size.0 as usize);
            texels[line * stride + column * 4..][..4].fill(value);
        }
        let mut coverage = Coverage::default();
        coverage.store(grid, frame, &texels, stride, 1);
        coverage
    }

    #[test]
    fn a_small_frame_keeps_every_pixel() {
        let grid = Grid::of((400, 500));
        assert_eq!((grid.cell, grid.taps, grid.step), (1, 1, 1));
        assert_eq!(grid.size, (400, 500));
    }

    #[test]
    fn a_large_frame_is_reduced_to_about_the_cell_budget() {
        let grid = Grid::of((3840, 2160));
        assert_eq!(grid.cell, 6);
        assert_eq!((grid.taps, grid.step), (6, 1));
        assert_eq!(grid.size, (640, 360));

        let huge = Grid::of((8192, 8192));
        assert_eq!((huge.cell, huge.taps, huge.step), (16, 8, 2));
    }

    #[test]
    fn a_point_reads_the_cell_it_falls_in() {
        let coverage = mask((3, 2), &[10, 20, 30, 40, 50, 60]);
        assert_eq!(coverage.greatest((0.0, 0.0), (0.0, 0.0)), 10);
        assert_eq!(coverage.greatest((1.5, 0.99), (0.0, 0.0)), 20);
        assert_eq!(coverage.greatest((2.99, 1.0), (0.0, 0.0)), 60);
    }

    #[test]
    fn nothing_is_painted_outside_the_frame_or_before_the_first_mask() {
        let coverage = mask((3, 2), &[255; 6]);
        assert_eq!(coverage.greatest((-0.01, 0.0), (0.0, 0.0)), 0);
        assert_eq!(coverage.greatest((3.0, 1.0), (0.0, 0.0)), 0);
        assert_eq!(coverage.greatest((1.0, 2.0), (0.0, 0.0)), 0);
        assert_eq!(coverage.greatest((f32::NAN, 1.0), (1.0, 1.0)), 0);
        assert_eq!(coverage.greatest((1e30, 1.0), (1.0, 1.0)), 0);
        assert_eq!(Coverage::default().greatest((1.0, 1.0), (5.0, 5.0)), 0);
    }

    #[test]
    fn a_radius_takes_the_greatest_alpha_it_reaches() {
        let mut alpha = [0u8; 25];
        alpha[2 * 5 + 4] = 200;
        alpha[2 * 5 + 3] = 90;
        let coverage = mask((5, 5), &alpha);
        // From the middle of cell (1, 2): the painted cells start 1.5 and
        // 2.5 away.
        assert_eq!(coverage.greatest((1.5, 2.5), (1.4, 1.4)), 0);
        assert_eq!(coverage.greatest((1.5, 2.5), (1.5, 1.5)), 90);
        assert_eq!(coverage.greatest((1.5, 2.5), (2.5, 2.5)), 200);
    }

    #[test]
    fn a_radius_is_an_ellipse_when_the_axes_differ() {
        let mut alpha = [0u8; 25];
        alpha[0] = 90;
        let coverage = mask((5, 5), &alpha);
        // The corner cell ends one away along each axis from (2, 2).
        assert_eq!(coverage.greatest((2.0, 2.0), (1.0, 5.0)), 0);
        assert_eq!(coverage.greatest((2.0, 2.0), (1.5, 1.5)), 90);
    }

    #[test]
    fn a_radius_reaches_in_from_outside_the_frame() {
        let coverage = mask((3, 2), &[0, 0, 70, 0, 0, 0]);
        assert_eq!(coverage.greatest((5.0, 0.5), (1.9, 1.9)), 0);
        assert_eq!(coverage.greatest((5.0, 0.5), (2.1, 2.1)), 70);
        assert_eq!(coverage.greatest((-2.0, 0.5), (2.1, 2.1)), 0);
    }

    #[test]
    fn a_reduced_mask_is_addressed_in_frame_pixels() {
        let frame = (1024, 1024);
        let grid = Grid::of(frame);
        assert_eq!((grid.cell, grid.size), (2, (512, 512)));
        let mut alpha = vec![0u8; 512 * 512];
        alpha[100 * 512 + 300] = 255;
        let coverage = mask(frame, &alpha);
        assert_eq!(coverage.frame(), frame);
        assert_eq!(coverage.greatest((600.0, 200.0), (0.0, 0.0)), 255);
        assert_eq!(coverage.greatest((601.9, 201.9), (0.0, 0.0)), 255);
        assert_eq!(coverage.greatest((602.0, 200.0), (0.0, 0.0)), 0);
        assert_eq!(coverage.greatest((599.9, 200.0), (0.0, 0.0)), 0);
    }

    #[test]
    fn the_last_cell_stops_at_the_frames_edge() {
        // 601 × 601 is over the budget, so cells are 2 wide and the last
        // column holds a single pixel.
        let frame = (601, 601);
        let grid = Grid::of(frame);
        assert_eq!((grid.cell, grid.size), (2, (301, 301)));
        let coverage = mask(frame, &vec![255u8; 301 * 301]);
        assert_eq!(coverage.greatest((600.5, 10.0), (0.0, 0.0)), 255);
        assert_eq!(coverage.greatest((601.0, 10.0), (0.0, 0.0)), 0);
    }

    #[test]
    fn a_short_readback_leaves_no_mask() {
        let mut coverage = mask((3, 2), &[255; 6]);
        coverage.store(Grid::of((3, 2)), (3, 2), &[255; 8], 12, 2);
        assert_eq!((coverage.serial, coverage.frame()), (0, (0, 0)));
        assert_eq!(coverage.greatest((1.0, 1.0), (0.0, 0.0)), 0);
    }

    #[test]
    fn an_opaque_frame_is_touched_wherever_the_disc_reaches_it() {
        assert!(touches((4, 3), (0.0, 0.0), (0.0, 0.0)));
        assert!(touches((4, 3), (3.9, 2.9), (0.0, 0.0)));
        assert!(!touches((4, 3), (4.0, 1.0), (0.0, 0.0)));
        assert!(!touches((4, 3), (-1.0, 1.0), (0.5, 0.5)));
        assert!(touches((4, 3), (-1.0, 1.0), (1.0, 1.0)));
        assert!(!touches((0, 0), (0.0, 0.0), (5.0, 5.0)));
    }
}
