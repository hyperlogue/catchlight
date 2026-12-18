use super::{
    BINDINGS, EXTENSIONS, FILES, FORMAT_KEY, META, MODEL, MODELS, ModelEntry, NODES, ORDER, PARAMS,
    ProjectError, RecordKey, Records, SECTIONS, TEXTURES, WELDS, at, encode, meta,
};

type Step = fn(&mut Records) -> Result<(), ProjectError>;

// Append one step per breaking change. Step n produces format n + 1.
// The first writer and the multi-model writer both stamped format 1.
const STEPS: &[Step] = &[single_model];

/// The format new Projects are saved in.
pub const FORMAT: u32 = STEPS.len() as u32;

/// Upgrade before looking for blobs. Return the keys the first save must
/// put or delete even if the Project has no edits.
pub fn migrate(records: &mut Records, format: u32) -> Result<Vec<RecordKey>, ProjectError> {
    let from = match format {
        0 => {
            return Err(ProjectError::BadRecord {
                collection: META.into(),
                key: FORMAT_KEY.into(),
                why: "project formats start at 1".into(),
            });
        }
        1 if is_single_model(records) => 0,
        found if found > FORMAT => return Err(ProjectError::NewerFormat { found }),
        found => found,
    };
    apply(records, from, &STEPS[from as usize..])
}

fn is_single_model(records: &Records) -> bool {
    [ORDER, WELDS, SECTIONS]
        .into_iter()
        .any(|key| records.contains_key(&at(MODEL, key)))
}

fn apply(records: &mut Records, from: u32, steps: &[Step]) -> Result<Vec<RecordKey>, ProjectError> {
    if steps.is_empty() {
        return Ok(Vec::new());
    }
    let mut next = records.clone();
    for (version, step) in (from + 1..).zip(steps) {
        step(&mut next)?;
        let (key, value) = meta(version)?;
        next.insert(key, value);
    }
    let changed = records
        .iter()
        .filter(|(key, value)| next.get(*key) != Some(*value))
        .map(|(key, _)| key)
        .chain(next.keys().filter(|key| !records.contains_key(*key)))
        .cloned()
        .collect();
    *records = next;
    Ok(changed)
}

fn single_model(records: &mut Records) -> Result<(), ProjectError> {
    for ((collection, key), value) in std::mem::take(records) {
        let key = match collection.as_str() {
            MODEL if matches!(key.as_str(), ORDER | WELDS | SECTIONS) => format!("m1/{key}"),
            NODES | PARAMS | BINDINGS | TEXTURES | EXTENSIONS => format!("m1/{key}"),
            MODEL | MODELS | FILES => {
                return Err(ProjectError::BadRecord {
                    collection,
                    key,
                    why: "mixed single-model and multi-model project records".into(),
                });
            }
            _ => key,
        };
        records.insert((collection, key), value);
    }
    let entry = ModelEntry {
        name: "model".into(),
    };
    records.insert(at(MODELS, "m1"), encode(&entry)?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::records::format;

    #[test]
    fn a_chain_installs_only_the_final_result() -> Result<(), ProjectError> {
        let mut records = Records::from([meta(1)?]);
        let before = records.clone();
        let second: Step = |records| {
            assert_eq!(format(records)?, Some(1));
            records.insert(at(META, "temporary"), vec![1]);
            Ok(())
        };
        let failed = apply(&mut records, 1, &[second, |_| Err(ProjectError::NoProject)]);
        assert!(failed.is_err());
        assert_eq!(records, before);

        let third: Step = |records| {
            assert_eq!(format(records)?, Some(2));
            assert_eq!(records.remove(&at(META, "temporary")), Some(vec![1]));
            Ok(())
        };
        assert_eq!(
            apply(&mut records, 1, &[second, third])?,
            [at(META, FORMAT_KEY)]
        );
        assert_eq!(format(&records)?, Some(3));
        Ok(())
    }
}
