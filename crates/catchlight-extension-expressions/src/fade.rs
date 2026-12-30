//! Expressions eased in and out rather than switched: [`Fades`].

use catchlight_core::SortedMap;

use crate::Weights;

/// The expression a program shows, easing in as the ones before it ease out.
/// Each has the weight its ease has reached, which [`Self::raise`] gives a
/// frame's weights; never written to the model.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fades {
    fades: SortedMap<String, Fade>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Fade {
    from: f32,
    to: f32,
    /// Seconds into the ease, and how many it takes.
    elapsed: f32,
    seconds: f32,
    /// Seconds `to` is kept once reached, before it eases out again over
    /// `seconds`; `None` keeps it.
    hold: Option<f32>,
}

impl Fade {
    fn weight(&self) -> f32 {
        let t = if self.seconds > 0.0 {
            (self.elapsed / self.seconds).clamp(0.0, 1.0)
        } else {
            1.0
        };
        // Smoothstep: no jump in speed at either end.
        self.from + (self.to - self.from) * t * t * (3.0 - 2.0 * t)
    }

    const fn arrived(&self) -> bool {
        self.elapsed >= self.seconds
    }
}

/// A NaN or a negative time counts as none.
fn seconds(seconds: f32) -> f32 {
    if seconds > 0.0 { seconds } else { 0.0 }
}

impl Fades {
    /// Eases `name` over `seconds` from the weight it has now to `weight`,
    /// clamped to 0..1, and every other expression out. With `hold` it stays
    /// there that many seconds and then eases out as well. A NaN weight
    /// changes nothing.
    pub fn show(&mut self, name: &str, weight: f32, seconds: f32, hold: Option<f32>) {
        if weight.is_nan() {
            return;
        }
        self.clear(seconds);
        let from = self.weight(name);
        let fade = Fade {
            from,
            to: weight.clamp(0.0, 1.0),
            elapsed: 0.0,
            seconds: self::seconds(seconds),
            hold: hold.map(self::seconds),
        };
        match self.fades.get_mut(name) {
            Some(slot) => *slot = fade,
            None => {
                self.fades.insert(name.to_owned(), fade);
            }
        }
        self.settle();
    }

    /// Eases every expression out over `seconds`.
    pub fn clear(&mut self, seconds: f32) {
        for fade in self.fades.values_mut() {
            *fade = Fade {
                from: fade.weight(),
                to: 0.0,
                elapsed: 0.0,
                seconds: self::seconds(seconds),
                hold: None,
            };
        }
        self.settle();
    }

    /// Moves every ease on by `dt` seconds. Returns whether any has further
    /// to go, counting one that waits to ease out.
    pub fn step(&mut self, dt: f32) -> bool {
        if dt.is_nan() || dt <= 0.0 {
            return self.moving();
        }
        for fade in self.fades.values_mut() {
            fade.elapsed += dt;
            let Some(hold) = fade.hold else {
                continue;
            };
            let over = fade.elapsed - fade.seconds - hold;
            if over >= 0.0 {
                *fade = Fade {
                    from: fade.to,
                    to: 0.0,
                    elapsed: over,
                    seconds: fade.seconds,
                    hold: None,
                };
            }
        }
        self.settle();
        self.moving()
    }

    /// The weight `name` has now; 0 for one that is not shown.
    #[must_use]
    pub fn weight(&self, name: &str) -> f32 {
        self.fades.get(name).map_or(0.0, Fade::weight)
    }

    /// Whether nothing is shown or still easing out.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.fades.is_empty()
    }

    /// Raises each expression in `expressions` to at least its weight now.
    pub fn raise(&self, expressions: &mut Weights) {
        for (name, fade) in &self.fades {
            let weight = fade.weight();
            if weight > 0.0 && expressions.get(name).is_none_or(|w| w < weight) {
                expressions.set(name, weight);
            }
        }
    }

    fn moving(&self) -> bool {
        self.fades
            .values()
            .any(|fade| !fade.arrived() || fade.hold.is_some())
    }

    /// Forgets what has eased all the way out.
    fn settle(&mut self) {
        self.fades
            .retain(|_, fade| !(fade.arrived() && fade.to == 0.0 && fade.hold.is_none()));
    }
}
