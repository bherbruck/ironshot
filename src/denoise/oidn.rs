//! Dynamic binding to the [OIDN 2 C API](https://www.openimagedenoise.org/documentation.html).
use anyhow::{Context, Result, ensure};
use glam::Vec3;
use std::path::Path;

/// Device preference for Intel Open Image Denoise 2.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(feature = "cli", derive(clap::ValueEnum))]
#[repr(i32)]
pub enum OidnDevice {
    #[default]
    Auto = 0,
    Cpu = 1,
    Cuda = 3,
    Hip = 4,
    Sycl = 2,
    Metal = 5,
}

/// Reusable, synchronous Open Image Denoise RT filter for linear HDR images.
/// Keep this object on its creating thread. A change of size or guide layout
/// rebuilds the filter while retaining the device.
pub struct Oidn {
    device: ffi::Device,
}

impl Oidn {
    /// Load the main OpenImageDenoise library from an absolute path.
    ///
    /// Loading a library executes native code. Supply only a trusted OIDN 2
    /// installation, including its adjacent device modules and dependencies.
    /// Never take this path from an untrusted scene or project.
    pub fn new(path: &Path, device: OidnDevice) -> Result<Self> {
        ensure!(path.is_absolute(), "OIDN library path must be absolute");
        ensure!(path.is_file(), "missing OIDN library at {}", path.display());
        Ok(Self {
            device: ffi::Device::new(path, device)
                .with_context(|| format!("initializing OIDN {device:?} from {}", path.display()))?,
        })
    }

    /// Denoise one tightly packed RGB image in scanline order. Optional clean
    /// guides are diffuse albedo in [0, 1] and signed normals in [-1, 1].
    /// Each plane must contain exactly width × height finite pixels.
    pub fn filter(
        &mut self,
        width: u32,
        height: u32,
        color: &[Vec3],
        guides: Option<(&[Vec3], &[Vec3])>,
    ) -> Result<Vec<Vec3>> {
        let size = Layout::new(width, height, guides.is_some())?;
        validate(color, size.pixels, "color", 0., f32::MAX)?;
        if let Some((albedo, normal)) = guides {
            validate(albedo, size.pixels, "albedo", 0., 1.)?;
            validate(normal, size.pixels, "normal", -1.000001, 1.000001)?;
        }
        let mut output = vec![Vec3::ZERO; size.pixels];
        self.device.execute(size, color, guides, &mut output)?;
        ensure!(
            output.iter().all(|p| p.is_finite()),
            "OIDN returned nonfinite pixels"
        );
        Ok(output)
    }
}

fn validate(data: &[Vec3], pixels: usize, name: &str, low: f32, high: f32) -> Result<()> {
    ensure!(data.len() == pixels, "incorrect OIDN {name} pixel count");
    if let Some(i) = data
        .iter()
        .position(|p| !p.is_finite() || p.min_element() < low || p.max_element() > high)
    {
        anyhow::bail!("invalid OIDN {name} at pixel {i}");
    }
    Ok(())
}

#[derive(Clone, Copy, Eq, PartialEq)]
struct Layout {
    width: usize,
    height: usize,
    pixels: usize,
    bytes: usize,
    guided: bool,
}

impl Layout {
    fn new(width: u32, height: u32, guided: bool) -> Result<Self> {
        let (width, height) = (width as usize, height as usize);
        let pixels = width.checked_mul(height).context("OIDN image too large")?;
        let bytes = pixels
            .checked_mul(size_of::<Vec3>())
            .filter(|&n| n > 0 && n <= isize::MAX as usize)
            .context("invalid OIDN image dimensions")?;
        Ok(Self {
            width,
            height,
            pixels,
            bytes,
            guided,
        })
    }
}

// All native calls are confined to this module. The signatures and enum
// values correspond to include/OpenImageDenoise/oidn.h (OIDN 2).
#[allow(unsafe_code)]
mod ffi {
    use super::*;
    use libloading::Library;
    use std::{
        ffi::{CStr, c_char, c_int, c_void},
        ptr::{self, NonNull},
        rc::Rc,
    };

    // Native glam::Vec3 is repr(C) with three consecutive f32 fields.
    const _: () = assert!(size_of::<Vec3>() == 3 * size_of::<f32>());
    const FLOAT3: c_int = 3;
    const STORAGE_DEVICE: c_int = 2;
    type Raw = *mut c_void;
    type Release = unsafe extern "C" fn(Raw);

    struct Api {
        new_device: unsafe extern "C" fn(c_int) -> Raw,
        get_int: unsafe extern "C" fn(Raw, *const c_char) -> c_int,
        error: unsafe extern "C" fn(Raw, *mut *const c_char) -> c_int,
        commit_device: unsafe extern "C" fn(Raw),
        release_device: Release,
        new_filter: unsafe extern "C" fn(Raw, *const c_char) -> Raw,
        set_bool: unsafe extern "C" fn(Raw, *const c_char, bool),
        set_image:
            unsafe extern "C" fn(Raw, *const c_char, Raw, c_int, usize, usize, usize, usize, usize),
        commit_filter: unsafe extern "C" fn(Raw),
        execute: unsafe extern "C" fn(Raw),
        release_filter: Release,
        new_buffer: unsafe extern "C" fn(Raw, usize, c_int) -> Raw,
        write: unsafe extern "C" fn(Raw, usize, usize, *const c_void),
        read: unsafe extern "C" fn(Raw, usize, usize, Raw),
        release_buffer: Release,
        #[cfg(windows)]
        _modules: Vec<Library>,
        _library: Library,
    }

    #[cfg(windows)]
    fn load(path: &Path) -> Result<Library> {
        use libloading::os::windows::{
            LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32, Library as WinLibrary,
        };
        // SAFETY: load only absolute paths within the trusted installation.
        // Search for dependencies beside the DLL and in the system directory.
        let flags = LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32;
        Ok(unsafe { WinLibrary::load_with_flags(path, flags)? }.into())
    }

    #[cfg(not(windows))]
    fn load(path: &Path) -> Result<Library> {
        // SAFETY: the path names a trusted native OIDN installation.
        Ok(unsafe { Library::new(path)? })
    }

    impl Api {
        fn load(path: &Path) -> Result<Self> {
            let library = load(path)?;
            // On Windows OIDN loads its plugins later with LoadLibraryW, which
            // can miss sibling dependencies like Blender's tbb.dll. Preload
            // available plugins using the same restricted search as the main
            // DLL. Missing backends are optional, and device creation reports
            // a requested backend that is unavailable.
            #[cfg(windows)]
            let modules = ["cpu", "cuda", "hip", "sycl"]
                .map(|name| path.with_file_name(format!("OpenImageDenoise_device_{name}.dll")))
                .into_iter()
                .filter(|p| p.is_file())
                .filter_map(|p| load(&p).ok())
                .collect();

            // SAFETY: resolve only the documented C signatures above. Each
            // native handle retains this table and its owning library.
            macro_rules! symbol {
                ($name:literal) => {
                    *unsafe { library.get($name.as_bytes()) }.context($name)?
                };
            }
            Ok(Self {
                new_device: symbol!("oidnNewDevice"),
                get_int: symbol!("oidnGetDeviceInt"),
                error: symbol!("oidnGetDeviceError"),
                commit_device: symbol!("oidnCommitDevice"),
                release_device: symbol!("oidnReleaseDevice"),
                new_filter: symbol!("oidnNewFilter"),
                set_bool: symbol!("oidnSetFilterBool"),
                set_image: symbol!("oidnSetFilterImage"),
                commit_filter: symbol!("oidnCommitFilter"),
                execute: symbol!("oidnExecuteFilter"),
                release_filter: symbol!("oidnReleaseFilter"),
                new_buffer: symbol!("oidnNewBufferWithStorage"),
                write: symbol!("oidnWriteBuffer"),
                read: symbol!("oidnReadBuffer"),
                release_buffer: symbol!("oidnReleaseBuffer"),
                #[cfg(windows)]
                _modules: modules,
                _library: library,
            })
        }

        fn check(&self, device: Raw, operation: &str) -> Result<()> {
            let mut message = ptr::null();
            // SAFETY: a live device, or NULL for a failed oidnNewDevice.
            // The output pointer is writable and the message remains valid
            // until the next error query on this thread.
            let code = unsafe { (self.error)(device, &mut message) };
            if code != 0 {
                let detail = if message.is_null() {
                    "no details".into()
                } else {
                    // SAFETY: OIDN supplies a NUL-terminated error string.
                    unsafe { CStr::from_ptr(message) }.to_string_lossy()
                };
                anyhow::bail!("OIDN {operation} failed ({code}): {detail}");
            }
            Ok(())
        }
    }

    /// One owning reference. Never cloned, including on partial initialization.
    struct Handle {
        ptr: NonNull<c_void>,
        release: Release,
        api: Rc<Api>,
    }

    impl Handle {
        fn own(
            api: &Rc<Api>,
            raw: Raw,
            release: Release,
            device: Raw,
            operation: &str,
        ) -> Result<Self> {
            let owned = NonNull::new(raw).map(|ptr| Self {
                ptr,
                release,
                api: Rc::clone(api),
            });
            api.check(device, operation)?;
            owned.with_context(|| format!("OIDN {operation} returned a null handle"))
        }

        fn raw(&self) -> Raw {
            self.ptr.as_ptr()
        }
    }

    impl Drop for Handle {
        fn drop(&mut self) {
            // SAFETY: exactly one matching release per successful creation.
            // api retains the loaded code until the release call returns.
            unsafe { (self.release)(self.raw()) };
        }
    }

    pub(super) struct Device {
        // Field order drops filters and their buffers before the device.
        filter: Option<Filter>,
        handle: Handle,
    }

    struct Filter {
        handle: Handle,
        output: Handle,
        color: Handle,
        guides: Option<(Handle, Handle)>,
        layout: Layout,
    }

    impl Device {
        pub(super) fn new(path: &Path, kind: OidnDevice) -> Result<Self> {
            let api = Rc::new(Api::load(path)?);
            // SAFETY: kind has the OIDNDeviceType discriminants.
            let raw = unsafe { (api.new_device)(kind as c_int) };
            let handle = Handle::own(&api, raw, api.release_device, raw, "device creation")?;
            // SAFETY: the device is live and the property is a static C string.
            let major = unsafe { (api.get_int)(raw, c"versionMajor".as_ptr()) };
            api.check(raw, "version query")?;
            ensure!(major == 2, "expected OIDN 2, found major version {major}");
            // SAFETY: a newly created device is committed exactly once.
            unsafe { (api.commit_device)(raw) };
            api.check(raw, "device commit")?;
            Ok(Self {
                filter: None,
                handle,
            })
        }

        fn prepare(&self, layout: Layout) -> Result<Filter> {
            let device = self.handle.raw();
            let api = &self.handle.api;
            // SAFETY: the device is committed, and RT is a static C string.
            let raw = unsafe { (api.new_filter)(device, c"RT".as_ptr()) };
            let handle = Handle::own(api, raw, api.release_filter, device, "RT filter creation")?;
            let bind = |name: &CStr| -> Result<Handle> {
                // SAFETY: buffers belong to this device and have exactly
                // width * height packed FLOAT3 pixels. OIDN infers the strides.
                let buffer = unsafe { (api.new_buffer)(device, layout.bytes, STORAGE_DEVICE) };
                let buffer =
                    Handle::own(api, buffer, api.release_buffer, device, "buffer allocation")?;
                unsafe {
                    (api.set_image)(
                        raw,
                        name.as_ptr(),
                        buffer.raw(),
                        FLOAT3,
                        layout.width,
                        layout.height,
                        0,
                        0,
                        0,
                    );
                }
                api.check(device, "image binding")?;
                Ok(buffer)
            };
            let color = bind(c"color")?;
            let output = bind(c"output")?;
            let guides = if layout.guided {
                Some((bind(c"albedo")?, bind(c"normal")?))
            } else {
                None
            };
            // SAFETY: all handles are live and no operation is in flight.
            unsafe {
                (api.set_bool)(raw, c"hdr".as_ptr(), true);
                (api.set_bool)(raw, c"cleanAux".as_ptr(), layout.guided);
            }
            api.check(device, "filter parameters")?;
            // SAFETY: this filter has all the required image bindings.
            unsafe { (api.commit_filter)(raw) };
            api.check(device, "filter commit")?;
            Ok(Filter {
                handle,
                output,
                color,
                guides,
                layout,
            })
        }

        pub(super) fn execute(
            &mut self,
            layout: Layout,
            color: &[Vec3],
            guides: Option<(&[Vec3], &[Vec3])>,
            output: &mut [Vec3],
        ) -> Result<()> {
            if self.filter.as_ref().is_none_or(|f| f.layout != layout) {
                // Free the old allocation before building a potentially large replacement.
                self.filter = None;
                self.filter = Some(self.prepare(layout)?);
            }
            let filter = self.filter.as_ref().expect("prepared OIDN filter");
            let device = self.handle.raw();
            let api = &self.handle.api;
            let upload = |buffer: &Handle, data: &[Vec3]| -> Result<()> {
                ensure!(
                    size_of_val(data) == layout.bytes,
                    "OIDN input size mismatch"
                );
                // SAFETY: synchronous copy from a fully initialized, packed
                // RGB slice into an equally sized device buffer.
                unsafe { (api.write)(buffer.raw(), 0, layout.bytes, data.as_ptr().cast()) };
                api.check(device, "image upload")
            };
            upload(&filter.color, color)?;
            if let (Some((a, n)), Some((albedo, normal))) = (&filter.guides, guides) {
                upload(a, albedo)?;
                upload(n, normal)?;
            }
            // SAFETY: execution is synchronous and all bound buffers remain live.
            unsafe { (api.execute)(filter.handle.raw()) };
            api.check(device, "filter execution")?;
            ensure!(
                size_of_val(output) == layout.bytes,
                "OIDN output size mismatch"
            );
            // SAFETY: the entire exclusive slice is writable, all f32 bit
            // patterns are valid, and the synchronous read retains no pointer.
            unsafe {
                (api.read)(
                    filter.output.raw(),
                    0,
                    layout.bytes,
                    output.as_mut_ptr().cast(),
                )
            };
            api.check(device, "image download")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_relative_paths_and_invalid_planes_before_native_calls() {
        assert!(Oidn::new(Path::new("OpenImageDenoise.dll"), OidnDevice::Cpu).is_err());
        assert!(Layout::new(0, 2, false).is_err());
        assert!(Layout::new(u32::MAX, u32::MAX, true).is_err());
        assert!(validate(&[Vec3::ONE], 2, "color", 0., f32::MAX).is_err());
        assert!(validate(&[Vec3::NAN], 1, "color", 0., f32::MAX).is_err());
        assert!(validate(&[-Vec3::X], 1, "normal", -1., 1.).is_ok());
    }
}
