//! The last `clip render` of each review clip, kept beside the remembered
//! session, so a pixel of what it drew turns into a world point without
//! its camera and frame size given again.

use std::path::PathBuf;

use catchlight_editor_protocol::{Camera, ClipRenderInfo, SessionId};

/// Past this many, the oldest renders are forgotten.
const MOST_KEPT: usize = 64;

fn path() -> Option<PathBuf> {
    Some(crate::current::state_path().parent()?.join("renders.json"))
}

fn key(session: SessionId, clip: u64) -> String {
    format!("{}/{clip}", session.0)
}

/// Kept in the order remembered, oldest first.
type Kept = Vec<(String, ClipRenderInfo)>;

fn read() -> Kept {
    path()
        .and_then(|path| std::fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// Keeps `render` as the last of `clip`'s; a failure to write is ignored,
/// since a later pixel can still be given with its camera.
pub fn remember(session: SessionId, clip: u64, render: &ClipRenderInfo) {
    let mut kept = read();
    let key = key(session, clip);
    kept.retain(|(k, _)| *k != key);
    kept.push((key, render.clone()));
    let extra = kept.len().saturating_sub(MOST_KEPT);
    kept.drain(..extra);
    if let (Some(path), Ok(bytes)) = (path(), serde_json::to_vec(&kept)) {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(path, bytes);
    }
}

/// The last render of `clip` in `session`, if any is kept.
pub fn recall(session: SessionId, clip: u64) -> Option<ClipRenderInfo> {
    read()
        .into_iter()
        .rev()
        .find(|(k, _)| *k == key(session, clip))
        .map(|(_, render)| render)
}

/// The cell of `render` that pixel `at` of its PNG falls in: its camera,
/// its size and `at` within it.
pub fn cell_at(render: &ClipRenderInfo, at: [f32; 2]) -> Option<(Camera, [u32; 2], [f32; 2])> {
    let [w, h] = render.cell.map(|side| side as f32);
    render.cells.iter().find_map(|cell| {
        let (x, y) = (at[0] - cell.x as f32, at[1] - cell.y as f32);
        ((0.0..w).contains(&x) && (0.0..h).contains(&y)).then_some((
            cell.camera,
            render.cell,
            [x, y],
        ))
    })
}

#[cfg(test)]
mod tests {
    use catchlight_editor_protocol::SheetCell;

    use super::*;

    #[test]
    fn a_pixel_of_a_sheet_is_found_in_its_cell() {
        let camera = |x: f32| Camera {
            center: [x, 0.0],
            height: 100.0,
        };
        let cell = |x: u32, c: f32| SheetCell {
            time: 0.0,
            frame: 0,
            camera: camera(c),
            x,
            y: 0,
            version: None,
        };
        let render = ClipRenderInfo {
            width: 204,
            height: 100,
            columns: 2,
            cell: [100, 100],
            revision: Some(1),
            focus: None,
            cells: vec![cell(0, 1.0), cell(104, 2.0)],
            beside: None,
            version: None,
        };
        assert_eq!(
            cell_at(&render, [150.0, 40.0]),
            Some((camera(2.0), [100, 100], [46.0, 40.0]))
        );
        assert_eq!(cell_at(&render, [102.0, 40.0]), None, "the gap");
    }
}
