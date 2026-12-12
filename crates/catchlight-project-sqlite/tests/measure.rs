#![expect(
    clippy::unwrap_used,
    clippy::panic,
    reason = "a test aborts on a broken fixture"
)]
//! What a large, image-heavy Project costs in a `.clp`. Ignored: it writes
//! about 200 MB and prints timings, and asserts only what must hold.
//!
//! `assets/characters/*.clm` are Git LFS objects.

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use catchlight_core::Model;
use catchlight_project::{
    Autosave, BlobHash, Change, Contents, Files, Project, ProjectModel, ProjectStore, Record,
    Timing,
};
use catchlight_project_sqlite::ClpFile;

const BLOBS: usize = 48;
const BLOB_BYTES: usize = 4 << 20;

/// Bytes that do not compress, as encoded images do not.
fn noise(seed: u64, len: usize) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut bytes = Vec::with_capacity(len + 8);
    while bytes.len() < len {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.extend_from_slice(&state.to_le_bytes());
    }
    bytes.truncate(len);
    bytes
}

fn percentile(sorted: &[Duration], of: usize) -> Duration {
    sorted[(sorted.len() * of / 100).min(sorted.len() - 1)]
}

fn size(path: &Path, suffix: &str) -> u64 {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    std::fs::metadata(name).map_or(0, |found| found.len())
}

/// Bytes this process has had written to storage, where the system says.
fn written() -> Option<u64> {
    let io = std::fs::read_to_string("/proc/self/io").ok()?;
    io.lines()
        .find_map(|line| line.strip_prefix("write_bytes: "))?
        .parse()
        .ok()
}

fn peak_memory() -> Option<String> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("VmHWM:"))
        .map(|found| found.trim().to_string())
}

/// Moves the default of some param the model lets be set.
fn nudge(model: &mut Model, nth: usize) {
    let params = model.param_ids().to_vec();
    for offset in 0..params.len() {
        let param = params[(nth + offset) % params.len()].clone();
        let held = model.param(&param).unwrap();
        let (min, max, now) = (held.min, held.max, held.default);
        let next = if (now - max).abs() < f32::EPSILON {
            min
        } else {
            max
        };
        if model.set_param_default(&param, next).is_ok() {
            return;
        }
    }
    panic!("no param of the model can be set");
}

#[test]
#[ignore = "timing measurement; writes about 200 MB and prints what a large project costs"]
fn what_a_large_image_heavy_project_costs() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("large.clp");
    let clm = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters/lan.clm");
    let mut model = Model::from_clm_bytes(&std::fs::read(clm).unwrap()).unwrap();
    let contents = |model: &Model| Contents::of("model", model.clone());

    // The model, and beside it what authoring keeps: originals and layers.
    let file = ClpFile::create(&path).unwrap();
    let started = Instant::now();
    let mut project = Project::create(&file, &contents(&model)).unwrap();
    println!("create, model only: {:?}", started.elapsed());
    let started = Instant::now();
    let mut hashes = Vec::new();
    for nth in 0..BLOBS {
        let bytes = noise(nth as u64 + 1, BLOB_BYTES);
        let hash = BlobHash::of(&bytes);
        file.put_blob(hash, &bytes).unwrap();
        hashes.push(hash);
    }
    let took = started.elapsed();
    println!(
        "put {BLOBS} blobs of {} MiB: {took:?}, {:.0} MiB/s",
        BLOB_BYTES >> 20,
        (BLOBS * BLOB_BYTES) as f64 / f64::from(1 << 20) / took.as_secs_f64()
    );
    let named: Vec<Change> = hashes
        .iter()
        .map(|hash| {
            Change::Put(Record {
                collection: "measure.asset".into(),
                key: hash.to_string(),
                value: Vec::new(),
            })
        })
        .collect();
    let at = file.commit(project.revision(), &named).unwrap();
    drop(file);
    println!(
        ".clp: {:.1} MiB, closed with wal {} and shm {} bytes",
        size(&path, "") as f64 / f64::from(1 << 20),
        size(&path, "-wal"),
        size(&path, "-shm")
    );

    let started = Instant::now();
    let file = ClpFile::open(&path).unwrap();
    let (opened, held) = Project::open(&file).unwrap();
    println!(
        "open: {:?}, peak memory {:?}",
        started.elapsed(),
        peak_memory()
    );
    assert_eq!(opened.revision(), at);
    assert!(
        model
            .authored_eq(&held.models.values().next().unwrap().model)
            .unwrap()
    );
    project = opened;

    let mut reads: Vec<Duration> = hashes
        .iter()
        .map(|hash| {
            let started = Instant::now();
            let part = file
                .get_blob(*hash, Some(1 << 20..(1 << 20) + (64 << 10)))
                .unwrap();
            assert_eq!(part.len(), 64 << 10);
            started.elapsed()
        })
        .collect();
    reads.sort();
    println!(
        "64 KiB out of the middle of a blob: p50 {:?}, p95 {:?}",
        percentile(&reads, 50),
        percentile(&reads, 95)
    );
    let started = Instant::now();
    assert_eq!(file.get_blob(hashes[0], None).unwrap().len(), BLOB_BYTES);
    println!("a whole 4 MiB blob: {:?}", started.elapsed());

    // Small edits, each one a save.
    let before = written();
    let mut logical = 0;
    let mut saves = Vec::new();
    for nth in 0..200 {
        nudge(&mut model, nth);
        let started = Instant::now();
        let plan = project.plan(&contents(&model)).unwrap().unwrap();
        logical += plan.record_bytes();
        let revision = file.commit(plan.expected, &plan.changes).unwrap();
        project.saved(plan, revision);
        saves.push(started.elapsed());
    }
    saves.sort();
    println!(
        "200 one-parameter saves: p50 {:?}, p95 {:?}, max {:?}; {logical} record bytes",
        percentile(&saves, 50),
        percentile(&saves, 95),
        saves[saves.len() - 1]
    );
    println!(
        "wal after them: {} bytes; storage writes by this process: {:?} bytes",
        size(&path, "-wal"),
        before.zip(written()).map(|(before, after)| after - before)
    );

    // What a crash leaves: the file and its log as they stand, copied away
    // while the writer still has them open.
    let crashed = dir.path().join("crashed.clp");
    for suffix in ["", "-wal"] {
        let mut from = path.as_os_str().to_owned();
        from.push(suffix);
        let mut to = crashed.as_os_str().to_owned();
        to.push(suffix);
        std::fs::copy(from, to).unwrap();
    }
    let started = Instant::now();
    let recovered = ClpFile::open(&crashed).unwrap();
    let (found, held) = Project::open(&recovered).unwrap();
    println!("recover after a crash: {:?}", started.elapsed());
    assert_eq!(found.revision(), project.revision());
    assert!(
        model
            .authored_eq(&held.models.values().next().unwrap().model)
            .unwrap()
    );
    assert_eq!(recovered.integrity().unwrap(), Vec::<String>::new());
    drop(recovered);

    // A log cut short mid-write gives an earlier save, never a broken file.
    let torn = dir.path().join("torn.clp");
    std::fs::copy(&path, &torn).unwrap();
    let mut log = std::fs::read(dir.path().join("large.clp-wal")).unwrap();
    log.truncate(log.len() * 2 / 3 + 123);
    std::fs::write(dir.path().join("torn.clp-wal"), log).unwrap();
    let recovered = ClpFile::open(&torn).unwrap();
    let (found, _) = Project::open(&recovered).unwrap();
    println!(
        "a log torn at two thirds recovers revision {} of {}",
        found.revision().0,
        project.revision().0
    );
    assert!(found.revision() <= project.revision() && found.revision() >= at);
    assert_eq!(recovered.integrity().unwrap(), Vec::<String>::new());
    drop(recovered);

    // The same edits as an editor makes them: handed to the saving thread.
    let file: Arc<dyn ProjectStore> = Arc::new(file);
    let at = project.revision();
    let id = contents(&model).models.keys().next().unwrap().clone();
    let autosave = Autosave::start(
        file.clone(),
        project,
        contents(&model),
        Timing::default(),
        |_| {},
    );
    let started = Instant::now();
    let mut handing = Vec::new();
    for nth in 0..300 {
        nudge(&mut model, nth);
        let before = Instant::now();
        autosave.changed(
            id.clone(),
            ProjectModel {
                name: "model".to_owned(),
                model: model.clone(),
                files: Files::default(),
            },
        );
        handing.push(before.elapsed());
        std::thread::sleep(Duration::from_millis(10));
    }
    let edited = started.elapsed();
    let last = autosave.flush().unwrap();
    handing.sort();
    println!(
        "300 edits over {edited:?}: handing one to the saver p95 {:?}, {} saves, flushed {:?} after the last",
        percentile(&handing, 95),
        last.0 - at.0,
        started.elapsed().checked_sub(edited).unwrap_or_default()
    );
    assert!(last.0 - at.0 >= 3, "saved while the edits kept coming");
    assert!(last.0 - at.0 <= 30, "and not once an edit");
    assert_eq!(autosave.close().unwrap(), last);
    drop(file);
    println!(
        "closed: .clp {:.1} MiB, wal {} bytes",
        size(&path, "") as f64 / f64::from(1 << 20),
        size(&path, "-wal")
    );
    assert_eq!(size(&path, "-wal"), 0);
}
