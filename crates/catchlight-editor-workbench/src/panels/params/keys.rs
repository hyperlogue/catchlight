//! Key positions: where along a param's range a binding samples it, as
//! fractions of the range (`bindings.ts`, `ParamKeysRoot` in
//! `param-slider.tsx`).

use catchlight_editor_protocol::ParamInfo;

use crate::panels::properties::shown;

/// How near a pose must be to a key, as a fraction of the range, to count
/// as on it (`keyIndexNear`).
pub const ON_KEY: f32 = 0.005;

/// The least gap a moved key keeps from its neighbours, as a fraction of
/// the range (`between` in `param-slider.tsx`).
pub const KEY_GAP: f32 = 1e-4;

/// The param's value at key `index`; its default for an index past the end.
#[must_use]
pub fn value_at_key(param: &ParamInfo, index: usize, positions: &[f32]) -> f32 {
    positions.get(index).map_or(param.default, |position| {
        param.min + position * (param.max - param.min)
    })
}

/// `value` as a fraction of the param's range, clamped to it.
#[must_use]
pub fn normalized(param: &ParamInfo, value: f32) -> f32 {
    let span = param.max - param.min;
    if span == 0.0 {
        return 0.0;
    }
    ((value - param.min) / span).clamp(0.0, 1.0)
}

/// The key `value` sits on, the nearest within [`ON_KEY`].
#[must_use]
pub fn key_near(param: &ParamInfo, value: f32, positions: &[f32]) -> Option<usize> {
    let at = normalized(param, value);
    let mut best = None;
    let mut distance = ON_KEY;
    for (index, position) in positions.iter().enumerate() {
        let gap = (position - at).abs();
        if gap <= distance {
            distance = gap;
            best = Some(index);
        }
    }
    best
}

/// Where key `index` may move to: strictly between its neighbours by
/// [`KEY_GAP`], or the ends of the range at the ends. A key with no room
/// stays put.
#[must_use]
pub fn between(positions: &[f32], index: usize, to: f32) -> f32 {
    let Some(&here) = positions.get(index) else {
        return to;
    };
    let low = if index == 0 {
        0.0
    } else {
        positions[index - 1] + KEY_GAP
    };
    let high = if index + 1 == positions.len() {
        1.0
    } else {
        positions[index + 1] - KEY_GAP
    };
    if low >= high {
        return here;
    }
    to.clamp(low, high)
}

/// The positions a param's own strip shows when no binding is chosen: the
/// ends and the default.
#[must_use]
pub fn pose_positions(param: &ParamInfo) -> Vec<f32> {
    let mut positions = vec![0.0, normalized(param, param.default), 1.0];
    positions.sort_by(f32::total_cmp);
    positions.dedup();
    positions
}

/// One marker on a key strip.
#[derive(Debug, Clone, PartialEq)]
pub struct KeyMarker {
    pub index: usize,
    /// Along the strip, 0 to 1; while dragged, where the drag holds it.
    pub position: f32,
    /// The param's value there.
    pub value: f32,
    /// The pose sits on this key.
    pub current: bool,
    pub dragging: bool,
    pub title: String,
}

/// The markers of a strip over `positions`, with the param posed at
/// `value`. `editable` strips say a marker can be dragged.
pub(crate) fn markers(
    param: &ParamInfo,
    positions: &[f32],
    value: f32,
    editable: bool,
    dragging: Option<(usize, f32)>,
) -> Vec<KeyMarker> {
    let on = key_near(param, value, positions);
    positions
        .iter()
        .enumerate()
        .map(|(index, &position)| {
            let at = value_at_key(param, index, positions);
            let held = dragging.filter(|(i, _)| *i == index).map(|(_, at)| at);
            KeyMarker {
                index,
                position: held.unwrap_or(position),
                value: at,
                current: on == Some(index),
                dragging: held.is_some(),
                title: format!(
                    "{}{}",
                    shown(at),
                    if editable {
                        " · Drag to move this binding’s key position"
                    } else {
                        " · Click to pose"
                    }
                ),
            }
        })
        .collect()
}
