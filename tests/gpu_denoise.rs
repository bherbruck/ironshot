#![cfg(all(feature = "gpu", not(target_arch = "wasm32")))]

use ironshot::{Frame, celadon::Settings, gpu::trace::GpuPathTracer};

#[test]
#[ignore = "requires a GPU"]
fn denoise_resolves_linear_and_display_without_changing_history() {
    let film = Settings::default();
    let scene = film.scene().unwrap();
    let camera = film.camera(57. / 120.);
    let mut gpu = GpuPathTracer::headless(2, 2).unwrap();
    let mut capture = |enabled, reset| {
        let mut frame = Frame::new(96, 54).unwrap();
        frame.enable_linear();
        if reset {
            gpu.reset();
        }
        gpu.set_denoise(enabled);
        gpu.render_progressive(&scene, &camera, &mut frame).unwrap();
        assert_eq!(gpu.accumulated_samples(), if reset { 2 } else { 4 });
        frame
    };
    let a = capture(false, true);
    let b = capture(false, false);
    let clean = capture(true, true);
    let restored = capture(false, false);
    assert_ne!(clean.rgba(), a.rgba());
    assert_ne!(clean.linear(), a.linear());
    assert_eq!(clean.depth(), a.depth());
    assert_eq!(clean.ids(), a.ids());
    assert!(
        clean
            .rgba()
            .as_chunks::<4>()
            .0
            .iter()
            .zip(a.rgba().as_chunks::<4>().0)
            .all(|(a, b)| a[3] == b[3])
    );
    assert_eq!(restored.rgba(), b.rgba());
    assert_eq!(restored.linear(), b.linear());
}
