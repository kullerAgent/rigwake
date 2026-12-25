//! The graphics device that drives the main monitor, and the `FrameSource` interface:
//! "give me the current frame as a GPU texture", with the pointer's news alongside.

use std::fmt;
use std::marker::PhantomData;
use std::sync::Once;

use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, E_ACCESSDENIED, HMODULE};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
    DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, DXGI_ERROR_NOT_FOUND, DXGI_ERROR_SESSION_DISCONNECTED, DXGI_OUTPUT_DESC,
    IDXGIAdapter1, IDXGIFactory1, IDXGIOutput, IDXGIOutput1, IDXGIOutput6,
};
use windows::Win32::Graphics::Gdi::{DEVMODEW, ENUM_CURRENT_SETTINGS, EnumDisplaySettingsW};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::core::{Interface, PCWSTR};

use crate::cursor::ShapeInfo;

/// Makes a type neither `Send` nor `Sync`. The `windows` library marks Direct3D's
/// objects as free to cross threads, but the device's context, and Direct2D drawing
/// through it, are only safe on one thread at a time. So a `Gpu` and everything built on
/// it hold one of these and stay on the thread that made them.
pub(crate) type OneThread = PhantomData<*const ()>;

/// The graphics device for the card that drives the main monitor. It belongs to the
/// thread that made it: the video thread makes its own `Gpu`, source and encoder.
pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    pub output: IDXGIOutput1,
    /// The main monitor's size in pixels.
    pub width: u32,
    pub height: u32,
    /// True when the card that drives the main monitor is NVIDIA's (vendor 0x10DE).
    pub nvidia: bool,
    /// True when the main monitor was in HDR mode when the `Gpu` was made.
    hdr: bool,
    _one_thread: OneThread,
}

/// Why a source gave no frame. Each kind asks for its own repair.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The capture was lost: Windows switched to another desktop (the lock screen, an
    /// admin prompt) or gave the monitor to a full-screen program, or the source isn't
    /// open. Open it again on the same `Gpu` and texture; the encoder can stay.
    Lost,
    /// The graphics device is gone: the driver was reset or the card removed, or the
    /// pattern's Direct2D device was lost. The `Gpu`, the source and the encoder must
    /// all be made again.
    DeviceLost,
    /// The desktop's size, rotation or pixel format no longer fits the texture, after a
    /// change of display mode for example. Everything is made again at the new size.
    Resized,
    /// Windows won't let this program capture right now: the lock screen or an admin
    /// prompt is showing, the session is disconnected, or too many programs capture at
    /// once. Trying again can work, but only after a pause, and with longer pauses as it
    /// goes on: some of these last for hours.
    Refused,
    /// Anything else, with the call's name and Windows' words.
    Other(String),
}

/// What a frame brought of the pointer. Both parts are None when nothing changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PointerUpdate {
    /// x, y and visible, in desktop pixels, as Windows places the pointer: where the
    /// shape's top left corner goes, so the point it points with is x, y plus the shape's
    /// hot spot. Some when the pointer moved, was shown or hidden, or changed its shape.
    pub position: Option<(i32, i32, bool)>,
    /// A new shape, with its bytes as Windows gave them.
    pub shape: Option<(ShapeInfo, Vec<u8>)>,
}

/// What `FrameSource::frame` found.
pub struct Captured {
    /// False when nothing changed since the last call.
    pub fresh: bool,
    /// The pointer's news. The pattern has a made-up pointer, so it has some too.
    pub pointer: PointerUpdate,
}

/// Why no `Gpu` could be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GpuError {
    /// No monitor shows the desktop's top left corner: the monitor is off or unplugged.
    NoMonitor,
    /// The main monitor can't be used as it is: an odd size, or a size not in pixels.
    Unsupported(String),
    /// A call failed, with its name and Windows' words.
    Other(String),
}

impl fmt::Display for GpuError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GpuError::NoMonitor => write!(f, "no main monitor was found"),
            GpuError::Unsupported(text) | GpuError::Other(text) => write!(f, "{text}"),
        }
    }
}

pub trait FrameSource {
    /// The source's own BGRA texture, the same one for its whole life.
    fn texture(&self) -> &ID3D11Texture2D;
    /// Brings the texture up to date for tick `index`.
    fn frame(&mut self, index: u64) -> Result<Captured, SourceError>;
}

/// NVIDIA's PCI vendor number.
const NVIDIA_VENDOR: u32 = 0x10DE;

/// Turns a Windows error into this module's error text: what failed, then Windows' words.
pub(crate) fn failed(what: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |error| format!("{what}: {error}")
}

/// The same, as a `GpuError::Other`.
fn gpu_failed(what: &'static str) -> impl Fn(windows::core::Error) -> GpuError {
    move |error| GpuError::Other(failed(what)(error))
}

/// Sorts a capture or drawing call's error by what it asks for. The sources share it,
/// whichever call meets the error first.
pub(crate) fn source_error(what: &'static str, error: windows::core::Error) -> SourceError {
    let code = error.code();
    if code == DXGI_ERROR_ACCESS_LOST {
        SourceError::Lost
    } else if code == DXGI_ERROR_DEVICE_REMOVED || code == DXGI_ERROR_DEVICE_RESET || code == D2DERR_RECREATE_TARGET {
        SourceError::DeviceLost
    } else if code == E_ACCESSDENIED
        || code == DXGI_ERROR_SESSION_DISCONNECTED
        || code == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE
    {
        SourceError::Refused
    } else {
        SourceError::Other(failed(what)(error))
    }
}

/// Makes this process DPI-aware, so that Windows gives sizes in pixels. Only the first
/// call does anything; `Gpu::for_main_monitor` calls it too.
pub fn make_dpi_aware() {
    static DPI_AWARE: Once = Once::new();
    DPI_AWARE.call_once(|| {
        // SAFETY: takes a constant and changes only this process's DPI setting. Its
        // result is ignored: it fails when the setting was already made.
        let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    });
}

/// Checks the main monitor's size: even, and the same as its display mode's, which is
/// in pixels. A desktop size that differs from the mode's isn't in pixels.
fn check_size(width: u32, height: u32, mode_width: u32, mode_height: u32) -> Result<(), GpuError> {
    if width % 2 != 0 || height % 2 != 0 {
        return Err(GpuError::Unsupported("the monitor's size isn't even".to_string()));
    }
    if mode_width != width || mode_height != height {
        return Err(GpuError::Unsupported("the monitor's size isn't in pixels".to_string()));
    }
    Ok(())
}

/// The adapter and output that show the main monitor, with the output's description.
fn find_main_output() -> Result<(IDXGIAdapter1, IDXGIOutput, DXGI_OUTPUT_DESC), GpuError> {
    // SAFETY: no arguments; the call only returns a new factory object.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(gpu_failed("CreateDXGIFactory1"))?;
    for adapter_index in 0.. {
        // SAFETY: `factory` is alive; the call only returns an adapter or an error.
        let adapter = match unsafe { factory.EnumAdapters1(adapter_index) } {
            Ok(adapter) => adapter,
            Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(error) => return Err(gpu_failed("EnumAdapters1")(error)),
        };
        for output_index in 0.. {
            // SAFETY: `adapter` is alive; the call only returns an output or an error.
            let output = match unsafe { adapter.EnumOutputs(output_index) } {
                Ok(output) => output,
                Err(error) if error.code() == DXGI_ERROR_NOT_FOUND => break,
                Err(error) => return Err(gpu_failed("EnumOutputs")(error)),
            };
            // SAFETY: `output` is alive; the call fills and returns a plain structure.
            let desc = unsafe { output.GetDesc() }.map_err(gpu_failed("IDXGIOutput::GetDesc"))?;
            let place = desc.DesktopCoordinates;
            if desc.AttachedToDesktop.as_bool() && place.left == 0 && place.top == 0 {
                return Ok((adapter, output, desc));
            }
        }
    }
    Err(GpuError::NoMonitor)
}

/// True when the output shows HDR: Windows then gives it the HDR10 colour space. An
/// output too old to say is taken as not HDR.
fn shows_hdr(output: &IDXGIOutput) -> bool {
    let Ok(output) = output.cast::<IDXGIOutput6>() else { return false };
    // SAFETY: `output` is alive; the call fills and returns a plain structure.
    match unsafe { output.GetDesc1() } {
        Ok(desc) => desc.ColorSpace == DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020,
        Err(_) => false,
    }
}

impl Gpu {
    /// Finds the main monitor and makes a device on the card that drives it. It makes
    /// this process DPI-aware first, so that Windows gives sizes in pixels.
    pub fn for_main_monitor() -> Result<Gpu, GpuError> {
        make_dpi_aware();

        let (adapter, output, desc) = find_main_output()?;
        let place = desc.DesktopCoordinates;
        let (width, height) = ((place.right - place.left) as u32, (place.bottom - place.top) as u32);
        let mut mode = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
        // SAFETY: `desc.DeviceName` is a zero-ended wide string that lives through the call,
        // and `mode` is a DEVMODEW whose `dmSize` says its size; the call writes only `mode`.
        let read = unsafe { EnumDisplaySettingsW(PCWSTR(desc.DeviceName.as_ptr()), ENUM_CURRENT_SETTINGS, &mut mode) };
        if !read.as_bool() {
            return Err(GpuError::Other("the monitor's display mode couldn't be read".to_string()));
        }
        check_size(width, height, mode.dmPelsWidth, mode.dmPelsHeight)?;
        let hdr = shows_hdr(&output);

        // SAFETY: `adapter` is alive; the call fills and returns a plain structure.
        let nvidia = unsafe { adapter.GetDesc1() }.map_err(gpu_failed("GetDesc1"))?.VendorId == NVIDIA_VENDOR;

        let mut device = None;
        let mut context = None;
        // SAFETY: `adapter` is alive, the feature level slice lives through the call, and the
        // call writes only the two `Option`s it is given.
        unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&[D3D_FEATURE_LEVEL_11_0]),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .map_err(gpu_failed("D3D11CreateDevice"))?;
        let device = device.ok_or_else(|| GpuError::Other("D3D11CreateDevice gave no device".to_string()))?;
        let context = context.ok_or_else(|| GpuError::Other("D3D11CreateDevice gave no context".to_string()))?;

        let output = output.cast::<IDXGIOutput1>().map_err(gpu_failed("IDXGIOutput1"))?;
        Ok(Gpu { device, context, output, width, height, nvidia, hdr, _one_thread: PhantomData })
    }

    /// True when the main monitor was in HDR mode when this `Gpu` was made.
    pub fn hdr(&self) -> bool {
        self.hdr
    }

    /// A BGRA texture of the monitor's size that can be drawn to and given to the encoder.
    pub fn new_frame_texture(&self) -> Result<ID3D11Texture2D, String> {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: self.width,
            Height: self.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: 0,
        };
        let mut texture = None;
        // SAFETY: `desc` lives through the call, there is no initial data, and the call
        // writes only `texture`.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(failed("CreateTexture2D"))?;
        texture.ok_or_else(|| "CreateTexture2D gave no texture".to_string())
    }

    /// One pixel as [r, g, b]. Slow; for tests only, so no program holds a pixel reader.
    #[cfg(test)]
    pub fn read_pixel(&self, texture: &ID3D11Texture2D, x: u32, y: u32) -> Result<[u8; 3], String> {
        use windows::Win32::Graphics::Direct3D11::{
            D3D11_BOX, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE, D3D11_USAGE_STAGING,
        };

        let desc = D3D11_TEXTURE2D_DESC {
            Width: 1,
            Height: 1,
            MipLevels: 1,
            ArraySize: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: D3D11_USAGE_STAGING,
            BindFlags: 0,
            CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
            MiscFlags: 0,
        };
        let mut staging = None;
        // SAFETY: `desc` lives through the call, there is no initial data, and the call
        // writes only `staging`.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut staging)) }
            .map_err(failed("CreateTexture2D (staging)"))?;
        let staging = staging.ok_or("CreateTexture2D gave no staging texture")?;

        let one = D3D11_BOX { left: x, top: y, front: 0, right: x + 1, bottom: y + 1, back: 1 };
        // SAFETY: both textures are alive and BGRA; `one` lives through the call. A box
        // outside the source makes the copy do nothing, never write out of bounds.
        unsafe { self.context.CopySubresourceRegion(&staging, 0, 0, 0, 0, texture, 0, Some(&one)) };

        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        // SAFETY: `staging` is alive and made for CPU reads; the call writes only `mapped`.
        unsafe { self.context.Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped)) }.map_err(failed("Map"))?;
        // SAFETY: while mapped, `pData` points at the one BGRA pixel: four readable bytes.
        let bgra = unsafe { std::ptr::read(mapped.pData as *const [u8; 4]) };
        // SAFETY: `staging` is alive and mapped just above.
        unsafe { self.context.Unmap(&staging, 0) };
        Ok([bgra[2], bgra[1], bgra[0]])
    }
}

#[cfg(test)]
mod tests {
    use windows::Win32::Foundation::E_FAIL;
    use windows::Win32::Graphics::Dxgi::DXGI_ERROR_INVALID_CALL;
    use windows::core::Error;

    use super::*;

    #[test]
    fn capture_errors_sort_into_lost_device_lost_refused() {
        for (code, sorted) in [
            (DXGI_ERROR_ACCESS_LOST, SourceError::Lost),
            (DXGI_ERROR_DEVICE_REMOVED, SourceError::DeviceLost),
            (DXGI_ERROR_DEVICE_RESET, SourceError::DeviceLost),
            (D2DERR_RECREATE_TARGET, SourceError::DeviceLost),
            (E_ACCESSDENIED, SourceError::Refused),
            (DXGI_ERROR_SESSION_DISCONNECTED, SourceError::Refused),
            (DXGI_ERROR_NOT_CURRENTLY_AVAILABLE, SourceError::Refused),
        ] {
            assert_eq!(source_error("AcquireNextFrame", Error::from_hresult(code)), sorted, "{code:?}");
        }
        // Anything else keeps the call's name and Windows' words.
        for code in [DXGI_ERROR_INVALID_CALL, E_FAIL] {
            match source_error("AcquireNextFrame", Error::from_hresult(code)) {
                SourceError::Other(text) => assert!(text.starts_with("AcquireNextFrame: "), "{text}"),
                other => panic!("{code:?} sorted as {other:?}"),
            }
        }
    }

    #[test]
    fn gpu_errors_are_typed() {
        assert_eq!(check_size(1280, 720, 1280, 720), Ok(()));
        // An odd size: the encoder needs even ones.
        for (width, height) in [(1281, 720), (1280, 721), (1, 1)] {
            let refused = check_size(width, height, width, height);
            assert!(matches!(refused, Err(GpuError::Unsupported(_))), "{width} x {height}: {refused:?}");
        }
        // A size that isn't in pixels: the desktop's units differ from the display mode's.
        assert!(matches!(check_size(1280, 720, 1600, 900), Err(GpuError::Unsupported(_))));
        assert_eq!(GpuError::NoMonitor.to_string(), "no main monitor was found");
        assert_eq!(GpuError::Unsupported("the monitor's size isn't even".into()).to_string(), "the monitor's size isn't even");
        assert_eq!(GpuError::Other("D3D11CreateDevice: failed".into()).to_string(), "D3D11CreateDevice: failed");
    }
}
