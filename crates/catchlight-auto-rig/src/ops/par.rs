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

/// `f` of `0..n`, handed out in runs, for work as small as a pixel's.
#[cfg(not(target_arch = "wasm32"))]
pub fn range<R: Send>(n: usize, f: impl Fn(usize) -> R + Send + Sync) -> Vec<R> {
    use rayon::prelude::*;
    let items = (0..n).into_par_iter().with_min_len(1024);
    items.map(f).collect()
}

#[cfg(target_arch = "wasm32")]
pub fn range<R>(n: usize, f: impl Fn(usize) -> R) -> Vec<R> {
    (0..n).map(f).collect()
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
