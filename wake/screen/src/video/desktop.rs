//! The desktop source: the main monitor's picture, through DXGI Desktop Duplication.
//! Each new picture is copied on the graphics card into the source's own texture, which
//! the encoder reads. Nothing here reads a pixel back or keeps a picture anywhere else.
//!
//! The texture is made first and the capture opened on it afterwards, and opened again
//! after a lock or an admin prompt. So the encoder, made on the texture, lives through both.

use std::marker::PhantomData;

use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11DeviceContext, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED};
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO, DXGI_OUTDUPL_POINTER_SHAPE_INFO,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR, DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR,
    DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME, IDXGIOutputDuplication, IDXGIResource,
};
use windows::core::Interface;

use crate::cursor::{ShapeInfo, ShapeKind};
use crate::video::source::{Captured, FrameSource, Gpu, OneThread, PointerUpdate, SourceError, source_error};

/// The desktop source: the main monitor, through DXGI Desktop Duplication.
pub struct Desktop {
    /// The capture, while it is open.
    duplication: Option<IDXGIOutputDuplication>,
    /// The helper's own texture, the same one for the source's whole life. It keeps the
    /// last picture when nothing new comes, and while the capture is closed.
    texture: ID3D11Texture2D,
    /// What `texture` is: the size and pixel format a desktop picture must have to be copied.
    texture_desc: D3D11_TEXTURE2D_DESC,
    /// False until a picture that Windows says was really shown is in `texture`, since
    /// the capture was last opened.
    have_picture: bool,
    /// The `Gpu`'s context, which copies each picture into `texture`.
    context: ID3D11DeviceContext,
    /// Where a new pointer shape is read to. Kept, so a shape doesn't cost a new buffer.
    shape_buffer: Vec<u8>,
    /// The copy goes through the `Gpu`'s context, so the source stays on its thread.
    _one_thread: OneThread,
}

/// The kind of a pointer shape of DXGI's `type`. None for a type Windows may add later.
fn shape_kind(shape_type: u32) -> Option<ShapeKind> {
    let shape_type = shape_type as i32;
    if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 {
        Some(ShapeKind::Monochrome)
    } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 {
        Some(ShapeKind::Color)
    } else if shape_type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 {
        Some(ShapeKind::MaskedColor)
    } else {
        None
    }
}

/// Reads the new pointer shape into `buffer` and returns it with a copy of its bytes.
/// It can only be read while a frame is held. A shape that can't be read is left out:
/// the picture goes on without it, and the frame's release says if the capture was lost.
fn read_shape(
    duplication: &IDXGIOutputDuplication,
    size: u32,
    buffer: &mut Vec<u8>,
) -> Option<(ShapeInfo, Vec<u8>)> {
    buffer.resize(size as usize, 0);
    let mut required = 0u32;
    let mut info = DXGI_OUTDUPL_POINTER_SHAPE_INFO::default();
    // SAFETY: the duplication is alive and holds the frame the caller acquired; `buffer`
    // has `size` writable bytes, the size given; `required` and `info` live through the
    // call, which writes only these three.
    unsafe { duplication.GetFramePointerShape(size, buffer.as_mut_ptr().cast(), &mut required, &mut info) }.ok()?;
    let shape = ShapeInfo {
        kind: shape_kind(info.Type)?,
        width: info.Width,
        height: info.Height,
        pitch: info.Pitch,
        hot_x: info.HotSpot.x,
        hot_y: info.HotSpot.y,
    };
    let used = (required as usize).min(buffer.len());
    Some((shape, buffer[..used].to_vec()))
}

impl Desktop {
    /// Makes the source's texture, at the monitor's size. Nothing is captured until `open`.
    pub fn new(gpu: &Gpu) -> Result<Desktop, String> {
        let texture = gpu.new_frame_texture()?;
        let mut texture_desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is alive and the call writes only `texture_desc`.
        unsafe { texture.GetDesc(&mut texture_desc) };
        Ok(Desktop {
            duplication: None,
            texture,
            texture_desc,
            have_picture: false,
            context: gpu.context.clone(),
            shape_buffer: Vec::new(),
            _one_thread: PhantomData,
        })
    }

    /// Starts capturing into the texture, closing the capture before if it is open.
    /// `gpu` must be the one the source was made with. A desktop whose size isn't the
    /// texture's, or that is turned, is `Resized`.
    pub fn open(&mut self, gpu: &Gpu) -> Result<(), SourceError> {
        // Windows gives a program one capture of a monitor at a time.
        self.close();
        if gpu.context.as_raw() != self.context.as_raw() {
            return Err(SourceError::Other("the desktop source was opened with another graphics device".to_string()));
        }
        // SAFETY: the output and the device are alive; the call only returns a new
        // duplication object or an error.
        let duplication = unsafe { gpu.output.DuplicateOutput(&gpu.device) }
            .map_err(|error| source_error("DuplicateOutput", error))?;

        // An early check, before any picture comes: the desktop must have the texture's
        // size and must not be turned. `copy` checks each picture itself as well.
        // SAFETY: the duplication is alive; the call fills and returns a plain structure.
        let desc = unsafe { duplication.GetDesc() };
        let mode = desc.ModeDesc;
        if mode.Width != self.texture_desc.Width
            || mode.Height != self.texture_desc.Height
            || (desc.Rotation != DXGI_MODE_ROTATION_IDENTITY && desc.Rotation != DXGI_MODE_ROTATION_UNSPECIFIED)
        {
            return Err(SourceError::Resized);
        }
        self.duplication = Some(duplication);
        // Every picture is copied again until one that was really shown comes, so the
        // texture doesn't go on showing what was there before a lock.
        self.have_picture = false;
        Ok(())
    }

    /// Stops capturing, for a pause or a lock. The texture keeps its last picture.
    pub fn close(&mut self) {
        self.duplication = None;
    }

    /// Copies the acquired picture into the source's own texture, on the graphics card.
    fn copy(&self, resource: Option<IDXGIResource>) -> Result<(), SourceError> {
        let resource = resource.ok_or_else(|| SourceError::Other("AcquireNextFrame gave no picture".to_string()))?;
        let picture = resource
            .cast::<ID3D11Texture2D>()
            .map_err(|error| SourceError::Other(format!("the desktop picture as a texture: {error}")))?;
        // A copy between textures that don't fit does nothing and reports nothing, and the
        // encoder would go on sending the old picture. So the picture itself is checked:
        // a desktop whose size or pixel format changed (an HDR desktop can do this) needs
        // everything made again.
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the picture is alive and the call writes only `desc`.
        unsafe { picture.GetDesc(&mut desc) };
        let own = &self.texture_desc;
        if desc.Width != own.Width || desc.Height != own.Height || desc.Format != own.Format {
            return Err(SourceError::Resized);
        }
        // SAFETY: both textures are alive, on the same device, and of the same size and
        // format (checked just above); the call copies on the graphics card and reads
        // nothing back.
        unsafe { self.context.CopyResource(&self.texture, &picture) };
        Ok(())
    }
}

impl FrameSource for Desktop {
    fn texture(&self) -> &ID3D11Texture2D {
        &self.texture
    }

    /// Takes the newest picture and the pointer's news, if there are any. With nothing
    /// new the texture keeps the last picture. A closed source gives `Lost`.
    fn frame(&mut self, _index: u64) -> Result<Captured, SourceError> {
        let Some(duplication) = self.duplication.as_ref() else {
            return Err(SourceError::Lost);
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;
        // SAFETY: the duplication is alive; `info` and `resource` live through the call,
        // which writes only them. A timeout of 0 means it doesn't wait.
        match unsafe { duplication.AcquireNextFrame(0, &mut info, &mut resource) } {
            Ok(()) => {}
            Err(error) if error.code() == DXGI_ERROR_WAIT_TIMEOUT => {
                return Ok(Captured { fresh: false, pointer: PointerUpdate::default() });
            }
            Err(error) => return Err(source_error("AcquireNextFrame", error)),
        }

        // From here a frame is held, and it is released exactly once below, on every path.
        //
        // The pointer's news first. Its place comes with every frame that saw it move;
        // its shape can only be read between taking the frame and giving it back.
        let mut pointer = PointerUpdate::default();
        if info.LastMouseUpdateTime != 0 {
            // Where the shape's top left corner goes, not the point it points with: the
            // worker adds the shape's hot spot. Windows sets this time for a new shape too,
            // so a shape comes with its place.
            let at = info.PointerPosition;
            pointer.position = Some((at.Position.x, at.Position.y, at.Visible.as_bool()));
        }
        if info.PointerShapeBufferSize > 0 {
            pointer.shape = read_shape(duplication, info.PointerShapeBufferSize, &mut self.shape_buffer);
        }

        // A frame with no present time brings nothing new in the picture (for example only
        // the pointer moved, and the pointer isn't part of the picture). Until a picture
        // with a present time has been copied, every picture is copied whatever its time
        // says: on a still desktop none may ever come, and the texture would stay empty.
        let shown = info.LastPresentTime != 0;
        let fresh = shown || !self.have_picture;
        let copied = if fresh { self.copy(resource.take()) } else { Ok(()) };
        drop(resource);
        // SAFETY: the duplication is alive and holds the frame acquired above, which no
        // reference outlives: the picture and its texture were dropped before this.
        let released = unsafe { duplication.ReleaseFrame() }.map_err(|error| source_error("ReleaseFrame", error));
        // The release's error first: it can say the capture is lost, which matters more.
        released?;
        copied?;
        self.have_picture |= shown;
        Ok(Captured { fresh, pointer })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn pointer_shape_types_are_sorted() {
        assert_eq!(shape_kind(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32), Some(ShapeKind::Monochrome));
        assert_eq!(shape_kind(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_COLOR.0 as u32), Some(ShapeKind::Color));
        assert_eq!(shape_kind(DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32), Some(ShapeKind::MaskedColor));
        for unknown in [0, 3, 5, 8, u32::MAX] {
            assert_eq!(shape_kind(unknown), None, "{unknown}");
        }
    }

    /// Copies the desktop's pictures on the graphics card for half a second. Nothing of
    /// them is read back: only the calls' results are checked.
    #[test]
    fn thirty_frames_come_without_an_error() {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        let mut desktop = Desktop::new(&gpu).expect("the desktop source's texture");
        // Before `open` there is nothing to capture from.
        assert!(matches!(desktop.frame(0), Err(SourceError::Lost)));
        match desktop.open(&gpu) {
            Ok(()) => {}
            Err(SourceError::Refused) => {
                eprintln!("skipped: Windows refuses capture right now");
                return;
            }
            Err(error) => panic!("the desktop source: {error:?}"),
        }
        // `Lost` from a frame means the desktop switched under the test (a lock, an admin prompt).
        let mut frame = |index: u64| {
            let captured = desktop.frame(index).unwrap_or_else(|error| panic!("frame {index}: {error:?}"));
            std::thread::sleep(Duration::from_millis(16));
            captured
        };
        // The first picture, so that the copy runs at least once. On a quite still desktop
        // Windows may take its time with it: up to two seconds are given.
        let mut index = 0;
        let mut got_picture = false;
        while !got_picture && index < 125 {
            got_picture = frame(index).fresh;
            index += 1;
        }
        if !got_picture {
            eprintln!("skipped: no picture came in two seconds; the desktop may be quite still");
            return;
        }
        for _ in 0..30 {
            frame(index);
            index += 1;
        }

        // Closed, it captures nothing; opened again on the same texture, it goes on.
        desktop.close();
        assert!(matches!(desktop.frame(index), Err(SourceError::Lost)));
        match desktop.open(&gpu) {
            Ok(()) => {}
            Err(SourceError::Refused) => {
                eprintln!("skipped the reopen: Windows refuses capture right now");
                return;
            }
            Err(error) => panic!("the desktop source, opened again: {error:?}"),
        }
        for _ in 0..5 {
            desktop.frame(index).unwrap_or_else(|error| panic!("frame {index} after the reopen: {error:?}"));
            index += 1;
            std::thread::sleep(Duration::from_millis(16));
        }
    }
}
