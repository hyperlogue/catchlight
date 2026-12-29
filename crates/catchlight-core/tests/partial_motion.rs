//! A tick works out only what moved since the last. Requires the Lan Git LFS
//! object.

use catchlight_core::{Mat4, Model, ModelFormat, NodeKind, Puppet, Vec2, load_model};

fn puppet(model: &Model) -> Puppet {
    let mut puppet = Puppet::new(model);
    // Springs remember, and so differ from those of a fresh puppet.
    puppet.set_motion_responses_enabled(false);
    puppet
}

/// Every node's transform and z, then its opacity and its offsets if it draws.
fn frame(puppet: &Puppet) -> Vec<(Mat4, f32, f32, Vec<Vec2>)> {
    puppet
        .iter()
        .map(|(id, node)| {
            let opacity = match &node.kind {
                NodeKind::Part(part) => part.opacity,
                NodeKind::Composite(composite) => composite.opacity,
                _ => 1.0,
            };
            let offsets = puppet.combined_deform(id).unwrap_or_default().to_vec();
            (
                puppet.transforms().get(id),
                puppet.accumulated_z(id),
                opacity,
                offsets,
            )
        })
        .collect()
}

#[test]
fn a_puppet_that_moved_bit_by_bit_is_where_a_fresh_one_is() {
    let path = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/characters/lan.clm"
    );
    let bytes = std::fs::read(path).unwrap();
    let model = load_model(&bytes, ModelFormat::Clm).unwrap();
    let ids = model.param_ids();
    let mut moved = puppet(&model);
    for step in 0..24 {
        for (i, id) in ids.iter().enumerate() {
            // Most stay where they are.
            if (step * 7 + i * 5) % 11 < 2 {
                let param = model.param(id).unwrap();
                let share = ((step * 5 + i * 3) % 17) as f32 / 16.0;
                moved.set_param_value(id, param.min + (param.max - param.min) * share);
            }
        }
        moved.tick(&model, 1.0 / 60.0);

        let mut fresh = puppet(&model);
        fresh.apply_pose(&moved.pose());
        fresh.tick(&model, 1.0 / 60.0);

        for (a, b) in frame(&moved).iter().zip(&frame(&fresh)) {
            assert!(
                a.0.abs_diff_eq(b.0, 1e-4),
                "step {step}: {} not {}",
                a.0,
                b.0
            );
            assert!((a.1 - b.1).abs() < 1e-6 && (a.2 - b.2).abs() < 1e-6);
            let apart = a.3.iter().zip(&b.3).map(|(a, b)| a.distance(*b));
            let worst = apart.fold(0.0, f32::max);
            assert!(worst < 1e-3, "step {step}: {worst} units apart");
        }
    }
}
