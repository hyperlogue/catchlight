use catchlight_core::Model;

use super::expr::Hole;
use super::expression_guides::MouthGuide;
use super::motion_fit::{self, DEFAULT_AMPLITUDE, DEFAULT_DAMPING, combined_folds};
use super::sway_map::Maps;
use super::{hair_sway, mouth_follow, speech};
use crate::error::Result;
use crate::rigmeasure::{hair_folds, hair_parts};

pub fn fit_mouth(model: &mut Model, drawn: Option<(&MouthGuide, &Hole)>) -> Result<()> {
    let mut fitted = model.clone();
    mouth_follow::calibrate(&mut fitted)?;
    if let Some((guides, hole)) = drawn {
        speech::write(&mut fitted, guides, hole)?;
    }
    *model = fitted;
    Ok(())
}

pub fn fit_hair(model: &mut Model) -> Result<()> {
    fit_hair_with(model, DEFAULT_AMPLITUDE, DEFAULT_DAMPING, &Maps::default())
}

/// Fit a fresh copy of the pre-fit model for each variation.
pub fn fit_hair_with(model: &mut Model, amplitude: f64, damping: f64, maps: &Maps) -> Result<()> {
    if !amplitude.is_finite() || amplitude < 0.0 || !damping.is_finite() || damping <= 0.0 {
        return Err(crate::RigError::Rig(
            "expected finite nonnegative amplitude and positive damping".into(),
        ));
    }
    let calibration = HairFit::new(model, amplitude, damping, maps)?;
    *model = calibration.at(amplitude)?;
    Ok(())
}

/// Amplitudes below the calibration amplitude share the same painted
/// chains and envelope trials. Damping changes those trials.
pub(crate) struct HairFit<'a> {
    base: &'a Model,
    maps: &'a Maps,
    damping: f64,
    painted: Option<hair_sway::Calibration>,
}

impl<'a> HairFit<'a> {
    pub(crate) fn new(
        base: &'a Model,
        amplitude: f64,
        damping: f64,
        maps: &'a Maps,
    ) -> Result<Self> {
        let painted = hair_sway::calibrate(base, amplitude, damping, maps)?;
        Ok(Self {
            base,
            maps,
            damping,
            painted,
        })
    }

    pub(crate) fn at(&self, amplitude: f64) -> Result<Model> {
        let mut fitted = if let Some(painted) = &self.painted
            && let Some((model, _)) = painted.at(amplitude, self.maps)?
        {
            model
        } else {
            let mut model = self.base.clone();
            fit_spines(&mut model, amplitude, self.damping)?;
            model
        };
        motion_fit::fit_drive(&mut fitted)?;
        Ok(fitted)
    }
}

fn fit_spines(model: &mut Model, amplitude: f64, damping: f64) -> Result<()> {
    let parts = hair_parts(model);
    if parts.is_empty() {
        return Ok(());
    }
    let folds = hair_folds(model, &parts, false)?;
    motion_fit::fit_compression(model, folds)?;
    let reference = motion_fit::calibration_amplitude(amplitude);
    motion_fit::scale_responses(model, reference, damping)?;
    let folds = hair_folds(model, &parts, false)?;
    let burst = motion_fit::fit_envelope(model, folds, false)?;
    let release = hair_folds(model, &parts, true)?;
    motion_fit::fit_envelope(model, combined_folds(burst, &release), true)?;
    if amplitude != reference {
        motion_fit::scale_fitted(model, amplitude / reference)?;
        let folds = motion_fit::all_folds(model, &parts)?;
        motion_fit::fit_envelope(model, folds, true)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use catchlight_core::formats::clm::{TextureAlpha, TextureEncoding};
    use catchlight_core::{ModelTexture, TexId};

    use super::*;
    use crate::rig::fixture::{hair, head, node};
    use crate::rigmeasure::hair_responses;

    fn folds(model: &Model) -> bool {
        let folds = motion_fit::all_folds(model, &hair_parts(model)).unwrap_or_default();
        folds.is_empty() || motion_fit::any_squeezed(&folds)
    }

    #[test]
    fn hair_gets_painted_chains_or_keeps_its_spines() {
        let mut painted = hair(0.1, 0.02).unwrap();
        fit_hair(&mut painted).unwrap();
        assert!(hair_responses(&painted).len() > 2);
        assert!(!folds(&painted));

        for amplitude in [DEFAULT_AMPLITUDE, 6.0] {
            let mut spines = hair(1.4, 0.05).unwrap();
            spines.delete_node(&node("face").unwrap()).unwrap();
            fit_hair_with(&mut spines, amplitude, DEFAULT_DAMPING, &Maps::default()).unwrap();
            assert_eq!(hair_responses(&spines).len(), 2);
            assert!(!folds(&spines));
        }
    }

    #[test]
    fn custom_damping_reaches_the_original_strands_without_painted_chains() {
        let mut model = hair(0.1, 0.02).unwrap();
        model.delete_node(&node("face").unwrap()).unwrap();
        fit_hair_with(&mut model, DEFAULT_AMPLITUDE, 1.5, &Maps::default()).unwrap();
        assert_eq!(hair_responses(&model)[1].2.damping_ratio, 0.75);
    }

    #[test]
    fn no_sway_maps_fit_the_hair_as_before() {
        let mut plain = hair(0.1, 0.02).unwrap();
        let mut empty = plain.clone();
        fit_hair(&mut plain).unwrap();
        fit_hair_with(
            &mut empty,
            DEFAULT_AMPLITUDE,
            DEFAULT_DAMPING,
            &Maps::default(),
        )
        .unwrap();
        assert_eq!(plain.to_clm_bytes().unwrap(), empty.to_clm_bytes().unwrap());
    }

    #[test]
    fn a_model_without_hair_or_lips_is_unchanged() {
        let mut model = head().unwrap();
        let before = model.to_clm_bytes().unwrap();
        fit_mouth(&mut model, None).unwrap();
        fit_hair(&mut model).unwrap();
        assert_eq!(model.to_clm_bytes().unwrap(), before);
    }

    #[test]
    fn a_failed_fit_changes_nothing() {
        let mut model = hair(0.1, 0.02).unwrap();
        let broken = ModelTexture {
            encoding: TextureEncoding::Png,
            alpha: TextureAlpha::Straight,
            data: vec![1, 2, 3].into(),
        };
        let fringe = node("fringe").unwrap();
        let id = TexId::new("tex-broken").unwrap();
        model.add_texture_with_id(id, &fringe, broken).unwrap();
        let before = model.to_clm_bytes().unwrap();
        assert!(fit_hair(&mut model).is_err());
        assert_eq!(model.to_clm_bytes().unwrap(), before);
    }
}
