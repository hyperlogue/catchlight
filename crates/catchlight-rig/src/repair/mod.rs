mod ears;

use crate::layers::Layers;

type Repair = fn(&mut Layers);

const REPAIRS: &[Repair] = &[];

const FINISHES: &[Repair] = &[ears::restore_ears];

pub fn repair(layers: &mut Layers) {
    for repair in REPAIRS {
        let original = layers.parts.len();
        repair(layers);
        layers.place_additions(original);
    }
    for finish in FINISHES {
        finish(layers);
    }
}
