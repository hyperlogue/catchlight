//! What a pointer finds on a canvas: [`HitTester`].

use std::cell::RefCell;

use catchlight_player::HitArea;
use wasm_bindgen::prelude::*;

use crate::player::SharedScene;
use crate::{Player, Viewport};

/// Holds the alpha of a player's textures, which is why a page makes one
/// only when it means to ask.
#[wasm_bindgen]
pub struct HitTester {
    scene: SharedScene,
    tester: RefCell<catchlight_player::HitTester>,
}

impl std::fmt::Debug for HitTester {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HitTester")
            .field("tester", &self.tester)
            .finish_non_exhaustive()
    }
}

#[wasm_bindgen]
impl HitTester {
    /// Hits nothing until [`Self::prepare`] has been called for each of
    /// [`Self::textures`]. `threshold` is the least alpha, 0..=255, that
    /// counts; alpha is kept at one texel per `detail` by `detail` of a
    /// texture.
    #[wasm_bindgen(constructor)]
    #[must_use]
    pub fn new(player: &Player, threshold: u8, detail: u32) -> Self {
        Self {
            scene: player.scene(),
            tester: RefCell::new(catchlight_player::HitTester::new(threshold, detail)),
        }
    }

    /// How many textures are needed for the active pose.
    #[must_use]
    pub fn textures(&self) -> u32 {
        let scene = self.scene.borrow();
        scene.scene.playback().puppet().render_textures().len() as u32
    }

    /// Decodes one texture's alpha. Tens of milliseconds for a large one, so a
    /// page spreads the calls over tasks.
    pub fn prepare(&self, index: u32) {
        let scene = self.scene.borrow();
        let (model, puppet) = scene.scene.playback().model_and_puppet();
        if let Some(t) = puppet.render_textures().get(index as usize) {
            self.tester.borrow_mut().prepare(model, t.0 as usize);
        }
    }

    /// Whether the model, as posed now, draws within the radii of `(x, y)` on
    /// `viewport`, sampling every `spacing`. All are fractions of the canvas:
    /// `(0, 0)` its top-left and `(1, 1)` its bottom-right.
    #[must_use]
    #[expect(clippy::too_many_arguments, reason = "a flat wasm boundary")]
    pub fn hit(
        &self,
        viewport: &Viewport,
        x: f32,
        y: f32,
        radius_x: f32,
        radius_y: f32,
        spacing_x: f32,
        spacing_y: f32,
    ) -> bool {
        let Some((center, extent)) = viewport.world() else {
            return false;
        };
        // A frame in flight holds the scene; it answers on the next move.
        let Ok(scene) = self.scene.try_borrow() else {
            return false;
        };
        let area = HitArea {
            center: center + glam::Vec2::new(x - 0.5, 0.5 - y) * extent,
            radius: glam::Vec2::new(radius_x, radius_y) * extent,
            spacing: glam::Vec2::new(spacing_x, spacing_y) * extent,
        };
        let (model, puppet) = scene.scene.playback().model_and_puppet();
        self.tester.borrow_mut().hit(model, puppet, area)
    }

    /// What draws at `(x, y)` on `viewport`, fractions of the canvas as
    /// [`Self::hit`] takes them, as posed now: JSON
    /// `{ parts: [{ id, name, zones }], band }`, the parts front to back.
    /// `undefined` where nothing draws. For a press, not every move.
    #[must_use]
    pub fn touch(&self, viewport: &Viewport, x: f32, y: f32) -> Option<String> {
        let (center, extent) = viewport.world()?;
        let scene = self.scene.try_borrow().ok()?;
        let point = center + glam::Vec2::new(x - 0.5, 0.5 - y) * extent;
        let (model, puppet) = scene.scene.playback().model_and_puppet();
        let touch = self.tester.borrow_mut().touch(model, puppet, point)?;
        serde_json::to_string(&touch).ok()
    }
}
