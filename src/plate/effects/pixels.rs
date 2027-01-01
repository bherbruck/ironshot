//! The browser has no Rayon worker pool. Keep pixel order and operation
//! boundaries identical across targets, including the scratch row used by
//! light wrap. A native worker can reuse that row across several scanlines.
#[cfg(not(target_arch = "wasm32"))]
use rayon::prelude::*;

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn read<T: Sync>(data: &[T]) -> impl IndexedParallelIterator<Item = &T> {
    data.par_iter()
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn read<T>(data: &[T]) -> std::slice::Iter<'_, T> {
    data.iter()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write<T: Send>(data: &mut [T]) -> impl IndexedParallelIterator<Item = &mut T> {
    data.par_iter_mut()
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn write<T>(data: &mut [T]) -> std::slice::IterMut<'_, T> {
    data.iter_mut()
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn indices(len: usize) -> impl IndexedParallelIterator<Item = usize> {
    (0..len).into_par_iter()
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn indices(len: usize) -> std::ops::Range<usize> {
    0..len
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn rows<T: Send>(
    data: &mut [T],
    width: usize,
) -> impl IndexedParallelIterator<Item = &mut [T]> {
    data.par_chunks_mut(width)
}
#[cfg(target_arch = "wasm32")]
pub(crate) fn rows<T>(data: &mut [T], width: usize) -> std::slice::ChunksMut<'_, T> {
    data.chunks_mut(width)
}

pub(super) fn rows_with_scratch<T: Send + Default + Copy>(
    data: &mut [T],
    width: usize,
    fill: impl Fn(&mut [T], usize, &mut [T]) + Send + Sync,
) {
    let lines = rows(data, width).enumerate();
    let init = || vec![T::default(); width];
    #[cfg(not(target_arch = "wasm32"))]
    lines.for_each_init(init, |scratch, (y, line)| fill(scratch, y, line));
    #[cfg(target_arch = "wasm32")]
    {
        let mut scratch = init();
        for (y, line) in lines {
            fill(&mut scratch, y, line);
        }
    }
}
