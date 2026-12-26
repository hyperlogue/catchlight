//! Independent work on every core, or in order where there are no threads.

#[cfg(not(target_arch = "wasm32"))]
pub fn map<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Send + Sync) -> Vec<R> {
    use rayon::prelude::*;
    items.par_iter().map(f).collect()
}

#[cfg(target_arch = "wasm32")]
pub fn map<T, R>(items: &[T], f: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(f).collect()
}

/// `f` of each cell of a grid, handed out in runs, for work as small as a
/// pixel's.
#[cfg(not(target_arch = "wasm32"))]
pub fn cells<R: Send>(h: usize, w: usize, f: impl Fn((usize, usize)) -> R + Send + Sync) -> Vec<R> {
    use rayon::prelude::*;
    let items = (0..h * w).into_par_iter().with_min_len(1024);
    // One division for each run and not for each cell.
    let next = |next: &mut Option<(usize, usize)>, i| {
        let (y, x) = next.unwrap_or_else(|| (i / w, i % w));
        *next = Some(if x + 1 < w { (y, x + 1) } else { (y + 1, 0) });
        f((y, x))
    };
    items.map_init(|| None, next).collect()
}

#[cfg(target_arch = "wasm32")]
pub fn cells<R>(h: usize, w: usize, f: impl Fn((usize, usize)) -> R) -> Vec<R> {
    let cells = (0..h).flat_map(|y| (0..w).map(move |x| (y, x)));
    cells.map(f).collect()
}

/// `f` of each item, handed out in runs like [`cells`].
#[cfg(not(target_arch = "wasm32"))]
pub fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Send + Sync) -> Vec<R> {
    use rayon::prelude::*;
    items.par_iter().with_min_len(1024).map(f).collect()
}

#[cfg(target_arch = "wasm32")]
pub fn each<T, R>(items: &[T], f: impl Fn(&T) -> R) -> Vec<R> {
    items.iter().map(f).collect()
}

/// Runs `f` on every `size` items of `data`, with scratch space it can reuse.
#[cfg(not(target_arch = "wasm32"))]
pub fn chunks<T: Send, S>(
    data: &mut [T],
    size: usize,
    scratch: impl Fn() -> S + Send + Sync,
    f: impl Fn(&mut S, usize, &mut [T]) + Send + Sync,
) {
    use rayon::prelude::*;
    let least = (1024 / size.max(1)).max(1);
    let chunks = data.par_chunks_mut(size.max(1)).with_min_len(least);
    let chunks = chunks.enumerate();
    chunks.for_each_init(scratch, |scratch, (i, chunk)| f(scratch, i, chunk));
}

#[cfg(target_arch = "wasm32")]
pub fn chunks<T, S>(
    data: &mut [T],
    size: usize,
    scratch: impl Fn() -> S,
    f: impl Fn(&mut S, usize, &mut [T]),
) {
    let mut scratch = scratch();
    for (i, chunk) in data.chunks_mut(size.max(1)).enumerate() {
        f(&mut scratch, i, chunk);
    }
}

/// Runs `f` on every `size` items of `data`.
pub fn runs<T: Send>(data: &mut [T], size: usize, f: impl Fn(usize, &mut [T]) + Send + Sync) {
    chunks(data, size, || (), |(), i, run| f(i, run));
}

#[cfg(not(target_arch = "wasm32"))]
pub fn join<A: Send, B: Send>(
    a: impl FnOnce() -> A + Send,
    b: impl FnOnce() -> B + Send,
) -> (A, B) {
    rayon::join(a, b)
}

#[cfg(target_arch = "wasm32")]
pub fn join<A, B>(a: impl FnOnce() -> A, b: impl FnOnce() -> B) -> (A, B) {
    (a(), b())
}
