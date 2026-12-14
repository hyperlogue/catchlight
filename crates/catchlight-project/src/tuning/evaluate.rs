use super::{Control, Property, Result, Sample, TuningDefinition, TuningValue, invalid};
use std::collections::HashSet;

/// A model-independent set of writes, before rebasing manual corrections.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelPatch {
    pub writes: Vec<(Property, Sample)>,
}

fn interval(keys: &[f64], value: f64) -> Result<(usize, f64)> {
    if keys.len() < 2
        || keys.iter().any(|k| !k.is_finite())
        || keys
            .windows(2)
            .any(|k| k[0] >= k[1] || !(k[1] - k[0]).is_finite())
        || !(keys[0]..=keys[keys.len() - 1]).contains(&value)
    {
        return Err(invalid(
            "expected increasing keys and a value within their range",
        ));
    }
    let i = keys.partition_point(|k| *k < value).saturating_sub(1);
    Ok((i, (value - keys[i]) / (keys[i + 1] - keys[i])))
}

impl Control {
    fn weights(&self, value: &TuningValue) -> Result<(usize, Vec<(usize, f64)>)> {
        match (self, value) {
            (Self::Choice { options, .. }, TuningValue::Choice(id)) => {
                let mut seen = HashSet::new();
                if options.iter().any(|s| s.is_empty() || !seen.insert(s)) {
                    return Err(invalid("empty or duplicate choice"));
                }
                let i = options
                    .iter()
                    .position(|x| x == id)
                    .ok_or_else(|| invalid(format!("unknown choice {id}")))?;
                Ok((options.len(), vec![(i, 1.0)]))
            }
            (Self::Slider { keys, .. }, TuningValue::Slider(value)) => {
                let (i, t) = interval(keys, *value)?;
                Ok((keys.len(), vec![(i, 1.0 - t), (i + 1, t)]))
            }
            (Self::Grid { x_keys, y_keys, .. }, TuningValue::Grid([x, y])) => {
                let (i, u) = interval(x_keys, *x)?;
                let (j, v) = interval(y_keys, *y)?;
                let width = x_keys.len();
                let count = width
                    .checked_mul(y_keys.len())
                    .ok_or_else(|| invalid("grid too large"))?;
                let a = j * width + i;
                let b = a + width;
                Ok((
                    count,
                    vec![
                        (a, (1.0 - u) * (1.0 - v)),
                        (a + 1, u * (1.0 - v)),
                        (b, (1.0 - u) * v),
                        (b + 1, u * v),
                    ],
                ))
            }
            _ => Err(invalid("wrong value type for control")),
        }
    }

    pub(super) fn check(&self, value: &TuningValue) -> Result<()> {
        self.weights(&self.default_value())?;
        self.weights(value)?;
        Ok(())
    }
}

pub(super) fn check_id(id: &str) -> Result<()> {
    catchlight_core::id::validate_id(id).map_err(invalid)?;
    if id.contains('/') {
        return Err(invalid("tuning ID must be one path component"));
    }
    Ok(())
}

pub fn evaluate(definition: &TuningDefinition, value: &TuningValue) -> Result<ModelPatch> {
    check_id(&definition.id)?;
    if definition.targets.is_empty() {
        return Err(invalid("empty tuning"));
    }
    let control = &definition.control;
    control.weights(&control.default_value())?;
    let (count, weights) = control.weights(value)?;
    let mut seen = HashSet::new();
    let mut writes = Vec::with_capacity(definition.targets.len());
    for target in &definition.targets {
        let property = &target.property;
        if !seen.insert(property) {
            return Err(invalid(format!("duplicate target {property:?}")));
        }
        let samples = &target.samples;
        if samples.len() != count {
            return Err(invalid(format!(
                "expected {count} samples for {property:?}"
            )));
        }
        for sample in samples {
            property.validate(sample)?;
            if let (Sample::Numbers(first), Sample::Numbers(values)) = (&samples[0], sample)
                && values.len() != first.len()
            {
                return Err(invalid("incompatible sample lengths"));
            }
        }
        let output = if matches!(control, Control::Choice { .. }) {
            samples[weights[0].0].clone()
        } else {
            let Some(Sample::Numbers(first)) = samples.first() else {
                return Err(invalid("sliders and grids require numeric targets"));
            };
            let mut numbers = vec![0.0; first.len()];
            for (index, weight) in &weights {
                let Sample::Numbers(values) = &samples[*index] else {
                    return Err(invalid("expected numeric sample"));
                };
                for (sum, v) in numbers.iter_mut().zip(values) {
                    *sum += weight * f64::from(*v);
                }
            }
            Sample::Numbers(numbers.into_iter().map(|x| x as f32).collect())
        };
        property.validate(&output)?;
        writes.push((property.clone(), output));
    }
    Ok(ModelPatch { writes })
}

impl ModelPatch {
    /// Apply to a scratch model or an export. Project selections and edit
    /// checks belong to the project-level selection operations.
    pub fn apply_to(&self, model: &mut catchlight_core::Model) -> Result<()> {
        let mut next = model.clone();
        for (property, value) in &self.writes {
            property.write(&mut next, value)?;
            if property.capture(&next)? != *value {
                return Err(invalid(format!("could not set {property:?}")));
            }
        }
        *model = next;
        Ok(())
    }
}
