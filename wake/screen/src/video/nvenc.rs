//! The H.264 encoder on NVIDIA's graphics cards. It reads the frame source's texture
//! where it lies on the card and hands back one access unit per call, in Annex B form.
//! Every structure is a `Block` laid out by nvenc_layout.rs; the calls go through
//! nvenc_sys.rs.

use std::ffi::{CStr, c_void};
use std::fmt;
use std::marker::PhantomData;
use std::ptr::null_mut;

use windows::Win32::Graphics::Direct3D11::{D3D11_TEXTURE2D_DESC, ID3D11Device, ID3D11Texture2D};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::core::{GUID, Interface};

use crate::video::nvenc_layout::*;
use crate::video::nvenc_sys::{Block, Library, LoadError, guid};
use crate::video::source::{Gpu, OneThread};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    High,
    ConstrainedBaseline,
}

pub struct EncoderSettings {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// Bits per second.
    pub bitrate: u32,
    pub profile: Profile,
}

#[derive(Debug)]
pub enum EncoderError {
    /// There is no usable NVIDIA encoder: the main monitor isn't on an NVIDIA card, the
    /// library is missing, or the driver is too old. The text says which.
    NoEncoder(String),
    /// A call failed. The text names the call, its status, and the encoder's own last error text.
    Failed(String),
}

impl fmt::Display for EncoderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EncoderError::NoEncoder(text) => write!(f, "no usable encoder: {text}"),
            EncoderError::Failed(text) => write!(f, "the encoder failed: {text}"),
        }
    }
}

pub struct FrameInfo {
    pub key: bool,
}

/// One encoder session on the graphics device, with its output buffer and its
/// registered input.
///
/// The fields drop in the order they are declared, after `Drop::drop` has ended the
/// session. So the texture and the device outlive the session that uses them, and the
/// library, declared last, is unloaded only after everything else of the encoder is gone.
pub struct Encoder {
    /// The session's handle; null until it is open.
    session: *mut c_void,
    /// The output buffer's handle; null until it is made.
    buffer: *mut c_void,
    /// The registered input's handle; null until it is registered.
    registered: *mut c_void,
    /// The mapped input's handle while a picture is being encoded; null otherwise.
    mapped: *mut c_void,
    /// True once Initialize succeeded: only then is there a stream to end.
    initialized: bool,
    /// The settings (an `NV_ENC_CONFIG`), which `init` points to. Kept for `set_bitrate`.
    settings: Block,
    /// The init block (an `NV_ENC_INITIALIZE_PARAMS`). Kept for `set_bitrate`.
    init: Block,
    width: u32,
    height: u32,
    /// The frame rate the encoder is set for.
    fps: u32,
    /// Part H: the pictures a second it is fed. Its own rate, or fewer if it refused a new rate.
    pictures: u32,
    /// The next picture's time stamp: a frame counter.
    frame: u64,
    /// The registered texture, held so it lives as long as the registration.
    input: ID3D11Texture2D,
    /// Held so the device lives as long as the session opened on it.
    _device: ID3D11Device,
    /// An encoder session belongs to the thread that opened it.
    _one_thread: OneThread,
    /// Last: dropped after everything above, which lives in or uses its code.
    library: Library,
}

/// Plain words for a library that couldn't be loaded.
fn no_library(error: LoadError) -> EncoderError {
    EncoderError::NoEncoder(match error {
        LoadError::NoLibrary => "the NVIDIA encoder library isn't installed (no NVIDIA driver)".to_string(),
        LoadError::TooOld => "the NVIDIA driver is too old for this helper's encoder interface".to_string(),
        LoadError::Incomplete => "the NVIDIA encoder library lacks a call this helper needs".to_string(),
        LoadError::Failed(status) => format!("the NVIDIA encoder library failed to start, status {status}"),
    })
}

impl Encoder {
    /// `input` is the frame source's texture. It is registered once and stays on the graphics card.
    pub fn new(gpu: &Gpu, input: &ID3D11Texture2D, settings: &EncoderSettings) -> Result<Encoder, EncoderError> {
        if !gpu.nvidia {
            return Err(EncoderError::NoEncoder("the main monitor isn't on an NVIDIA card".to_string()));
        }
        if settings.width == 0 || settings.height == 0 || settings.fps == 0 || settings.bitrate == 0 {
            return Err(EncoderError::Failed("the size, frame rate and bitrate must not be zero".to_string()));
        }
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is alive and the call writes only `desc`, which lives through it.
        unsafe { input.GetDesc(&mut desc) };
        if desc.Width != settings.width || desc.Height != settings.height {
            return Err(EncoderError::Failed("the input texture isn't the size asked for".to_string()));
        }
        // The texture is registered as 8-bit BGRA below; any other format would be read wrongly.
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
            return Err(EncoderError::Failed("the input texture isn't 8-bit BGRA".to_string()));
        }
        let library = Library::load().map_err(no_library)?;

        // From here on the encoder exists, and dropping it closes whatever it has opened
        // so far, then unloads the library. So every early return below leaves nothing open.
        let mut encoder = Encoder {
            session: null_mut(),
            buffer: null_mut(),
            registered: null_mut(),
            mapped: null_mut(),
            initialized: false,
            settings: Block::zeroed(SIZE_NV_ENC_CONFIG),
            init: Block::zeroed(SIZE_NV_ENC_INITIALIZE_PARAMS),
            width: settings.width,
            height: settings.height,
            fps: settings.fps,
            pictures: settings.fps,
            frame: 0,
            input: input.clone(),
            _device: gpu.device.clone(),
            _one_thread: PhantomData,
            library,
        };
        encoder.open(gpu)?;
        encoder.check_codec()?;
        encoder.configure(settings)?;
        encoder.initialize()?;
        encoder.create_buffer()?;
        encoder.register(input)?;
        Ok(encoder)
    }

    /// The frame rate the encoder was made for.
    pub fn fps(&self) -> u32 {
        self.fps
    }

    /// The bitrate in force, in bits per second, as the target it stands for at the pictures fed.
    /// The kept settings always hold the encoder's own: `set_bitrate` puts the old one back when
    /// the encoder refuses.
    pub fn bitrate(&self) -> u32 {
        told_bitrate(self.settings.get_u32(OFF_CONFIG_RC_AVERAGE_BITRATE), self.fps, self.pictures)
    }

    /// True if `texture` is the very texture this encoder reads its pictures from.
    pub fn reads(&self, texture: &ID3D11Texture2D) -> bool {
        self.input.as_raw() == texture.as_raw()
    }

    /// A failed call's error: its name, its status and the encoder's own last error text.
    fn failure(&self, call: &str, status: u32) -> EncoderError {
        let mut text = String::new();
        if !self.session.is_null() {
            // SAFETY: the session is open. The call returns a zero-ended string owned by the
            // library, or null; it is copied at once, before any other call can change it.
            let words = unsafe { (self.library.calls().get_last_error_string)(self.session) };
            if !words.is_null() {
                // SAFETY: not null, and the library promises a zero-ended C string.
                text = unsafe { CStr::from_ptr(words) }.to_string_lossy().into_owned();
            }
        }
        if text.is_empty() {
            EncoderError::Failed(format!("{call} failed with status {status}"))
        } else {
            EncoderError::Failed(format!("{call} failed with status {status}: {text}"))
        }
    }

    /// Opens the session on the graphics device.
    fn open(&mut self, gpu: &Gpu) -> Result<(), EncoderError> {
        let mut open = Block::zeroed(SIZE_NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS);
        open.put_u32(OFF_OPEN_VERSION, VER_OPEN_SESSION);
        open.put_u32(OFF_OPEN_DEVICE_TYPE, DEVICE_TYPE_DIRECTX);
        open.put_ptr(OFF_OPEN_DEVICE, gpu.device.as_raw());
        open.put_u32(OFF_OPEN_API_VERSION, API_VERSION);
        let mut session = null_mut();
        // SAFETY: the block is the open structure at its measured size, with its version;
        // the device is alive (the encoder holds a clone); the call writes only the block
        // and `session`, which live through it.
        let status = unsafe { (self.library.calls().open_session_ex)(open.ptr(), &mut session) };
        // Even a failed open can leave a handle, which must be destroyed: `Drop` does it.
        self.session = session;
        if status != SUCCESS {
            return Err(EncoderError::NoEncoder(format!(
                "the NVIDIA encoder refused a session on this card, status {status}"
            )));
        }
        if session.is_null() {
            return Err(EncoderError::NoEncoder("the NVIDIA encoder gave no session".to_string()));
        }
        Ok(())
    }

    /// Checks that the card encodes H.264.
    fn check_codec(&mut self) -> Result<(), EncoderError> {
        let mut count = 0u32;
        // SAFETY: the session is open; the call writes one u32 to `count`.
        let status = unsafe { (self.library.calls().get_encode_guid_count)(self.session, &mut count) };
        if status != SUCCESS {
            return Err(self.failure("GetEncodeGUIDCount", status));
        }
        let mut guids = vec![GUID::zeroed(); count as usize];
        let mut filled = 0u32;
        // SAFETY: `guids` holds `count` GUIDs, the size given; the call writes at most that
        // many and one u32 to `filled`.
        let status = unsafe {
            (self.library.calls().get_encode_guids)(self.session, guids.as_mut_ptr(), count, &mut filled)
        };
        if status != SUCCESS {
            return Err(self.failure("GetEncodeGUIDs", status));
        }
        let h264 = guid(GUID_CODEC_H264);
        if !guids.iter().take(filled as usize).any(|g| *g == h264) {
            return Err(EncoderError::NoEncoder("this NVIDIA card doesn't encode H.264".to_string()));
        }
        Ok(())
    }

    /// Reads the preset and makes the settings block from it.
    fn configure(&mut self, settings: &EncoderSettings) -> Result<(), EncoderError> {
        let mut preset = Block::zeroed(SIZE_NV_ENC_PRESET_CONFIG);
        preset.put_u32(OFF_PRESET_VERSION, VER_PRESET_CONFIG);
        preset.put_u32(OFF_PRESET_CONFIG + OFF_CONFIG_VERSION, VER_CONFIG);
        // SAFETY: the session is open; the block is the preset structure at its measured
        // size with both versions set, and lives through the call, which writes only inside it.
        let status = unsafe {
            (self.library.calls().get_preset_config_ex)(
                self.session,
                guid(GUID_CODEC_H264),
                guid(GUID_PRESET_P4),
                TUNING_ULTRA_LOW_LATENCY,
                preset.ptr(),
            )
        };
        if status != SUCCESS {
            return Err(self.failure("GetEncodePresetConfigEx", status));
        }
        // The driver took the block as the structure we mean and left the version alone.
        let seen = preset.get_u32(OFF_PRESET_CONFIG + OFF_CONFIG_VERSION);
        if seen != VER_CONFIG {
            return Err(EncoderError::Failed(format!(
                "the preset's settings version reads {seen:#010x}, not {VER_CONFIG:#010x}: the layouts don't fit this driver"
            )));
        }

        let s = &mut self.settings;
        s.put_bytes(0, preset.bytes(OFF_PRESET_CONFIG, SIZE_NV_ENC_CONFIG));
        let profile = match settings.profile {
            Profile::High => GUID_H264_PROFILE_HIGH,
            Profile::ConstrainedBaseline => GUID_H264_PROFILE_BASELINE,
        };
        s.put_bytes(OFF_CONFIG_PROFILE_GUID, &profile);
        s.put_u32(OFF_CONFIG_GOP_LENGTH, INFINITE_GOPLENGTH);
        s.put_u32(OFF_CONFIG_H264_IDR_PERIOD, INFINITE_GOPLENGTH);
        s.put_u32(OFF_CONFIG_FRAME_INTERVAL_P, 1);
        s.put_u32(OFF_CONFIG_RC_MODE, RC_CBR);
        put_bitrate(s, settings.bitrate, settings.fps);
        s.set_flag(FLAG_CONFIG_RC_ENABLE_AQ);
        s.clear_flag(FLAG_CONFIG_RC_ENABLE_LOOKAHEAD);
        s.put_u32(OFF_CONFIG_H264_LEVEL, LEVEL_AUTOSELECT);
        s.set_flag(FLAG_CONFIG_H264_REPEAT_SPSPPS);
        s.clear_flag(FLAG_CONFIG_H264_OUTPUT_AUD);
        s.clear_flag(FLAG_CONFIG_H264_DISABLE_SPSPPS);
        // Colour: BT.709, limited range. The numbers are H.264's own (its annex E).
        const VIDEO_FORMAT_UNSPECIFIED: u32 = 5;
        const BT709: u32 = 1;
        s.put_u32(OFF_CONFIG_H264_VUI_SIGNAL_TYPE_PRESENT, 1);
        s.put_u32(OFF_CONFIG_H264_VUI_COLOUR_DESCRIPTION_PRESENT, 1);
        s.put_u32(OFF_CONFIG_H264_VUI_VIDEO_FORMAT, VIDEO_FORMAT_UNSPECIFIED);
        s.put_u32(OFF_CONFIG_H264_VUI_FULL_RANGE, 0);
        s.put_u32(OFF_CONFIG_H264_VUI_COLOUR_PRIMARIES, BT709);
        s.put_u32(OFF_CONFIG_H264_VUI_TRANSFER, BT709);
        s.put_u32(OFF_CONFIG_H264_VUI_COLOUR_MATRIX, BT709);
        Ok(())
    }

    /// Starts the encoder with the settings.
    fn initialize(&mut self) -> Result<(), EncoderError> {
        let (width, height) = (self.width, self.height);
        let i = &mut self.init;
        i.put_u32(OFF_INIT_VERSION, VER_INITIALIZE);
        i.put_bytes(OFF_INIT_ENCODE_GUID, &GUID_CODEC_H264);
        i.put_bytes(OFF_INIT_PRESET_GUID, &GUID_PRESET_P4);
        i.put_u32(OFF_INIT_ENCODE_WIDTH, width);
        i.put_u32(OFF_INIT_ENCODE_HEIGHT, height);
        i.put_u32(OFF_INIT_DAR_WIDTH, width);
        i.put_u32(OFF_INIT_DAR_HEIGHT, height);
        i.put_u32(OFF_INIT_MAX_ENCODE_WIDTH, width);
        i.put_u32(OFF_INIT_MAX_ENCODE_HEIGHT, height);
        i.put_u32(OFF_INIT_FRAME_RATE_NUM, self.fps);
        i.put_u32(OFF_INIT_FRAME_RATE_DEN, 1);
        i.put_u32(OFF_INIT_ENABLE_ENCODE_ASYNC, 0);
        i.put_u32(OFF_INIT_ENABLE_PTD, 1);
        i.put_u32(OFF_INIT_TUNING_INFO, TUNING_ULTRA_LOW_LATENCY);
        // The settings' bytes live in their block's own allocation, which stays where it is
        // for the encoder's life, so this pointer stays good for `set_bitrate` too.
        i.put_ptr(OFF_INIT_ENCODE_CONFIG, self.settings.ptr());
        // SAFETY: the session is open; the init block is the structure at its measured size
        // with its version, and points to the settings block, also at its measured size with
        // its version. Both live through the call.
        let status = unsafe { (self.library.calls().initialize_encoder)(self.session, self.init.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("InitializeEncoder", status));
        }
        self.initialized = true;
        Ok(())
    }

    /// Makes the output buffer.
    fn create_buffer(&mut self) -> Result<(), EncoderError> {
        let mut create = Block::zeroed(SIZE_NV_ENC_CREATE_BITSTREAM_BUFFER);
        create.put_u32(OFF_BITSTREAM_VERSION, VER_CREATE_BITSTREAM);
        // SAFETY: the session is initialized; the block is the structure at its measured
        // size with its version and lives through the call, which writes only inside it.
        let status = unsafe { (self.library.calls().create_bitstream_buffer)(self.session, create.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("CreateBitstreamBuffer", status));
        }
        self.buffer = create.get_ptr(OFF_BITSTREAM_BUFFER);
        if self.buffer.is_null() {
            return Err(EncoderError::Failed("CreateBitstreamBuffer gave no buffer".to_string()));
        }
        Ok(())
    }

    /// Registers the input texture with the session.
    fn register(&mut self, input: &ID3D11Texture2D) -> Result<(), EncoderError> {
        let mut register = Block::zeroed(SIZE_NV_ENC_REGISTER_RESOURCE);
        register.put_u32(OFF_REGISTER_VERSION, VER_REGISTER_RESOURCE);
        register.put_u32(OFF_REGISTER_RESOURCE_TYPE, INPUT_RESOURCE_TYPE_DIRECTX);
        register.put_u32(OFF_REGISTER_WIDTH, self.width);
        register.put_u32(OFF_REGISTER_HEIGHT, self.height);
        register.put_u32(OFF_REGISTER_PITCH, 0);
        register.put_ptr(OFF_REGISTER_RESOURCE_TO_REGISTER, input.as_raw());
        // NVIDIA's "ARGB" is the byte order B, G, R, A: the texture's.
        register.put_u32(OFF_REGISTER_BUFFER_FORMAT, BUFFER_FORMAT_ARGB);
        register.put_u32(OFF_REGISTER_BUFFER_USAGE, BUFFER_USAGE_INPUT_IMAGE);
        // SAFETY: the session is initialized; the block is the structure at its measured
        // size with its version; the texture is alive and the encoder holds a clone of it
        // for as long as it stays registered.
        let status = unsafe { (self.library.calls().register_resource)(self.session, register.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("RegisterResource", status));
        }
        self.registered = register.get_ptr(OFF_REGISTER_REGISTERED_RESOURCE);
        if self.registered.is_null() {
            return Err(EncoderError::Failed("RegisterResource gave no handle".to_string()));
        }
        Ok(())
    }

    /// Encodes the input texture as it is now. `out` is cleared, then filled with one access unit in Annex B form.
    pub fn encode(&mut self, force_key: bool, out: &mut Vec<u8>) -> Result<FrameInfo, EncoderError> {
        out.clear();
        if !self.mapped.is_null() {
            // An earlier unmap failed. Mapping again would lose that handle; `Drop` still has it.
            return Err(EncoderError::Failed("the input is still mapped after a failed unmap".to_string()));
        }
        let mut map = Block::zeroed(SIZE_NV_ENC_MAP_INPUT_RESOURCE);
        map.put_u32(OFF_MAP_VERSION, VER_MAP_INPUT);
        map.put_ptr(OFF_MAP_REGISTERED_RESOURCE, self.registered);
        // SAFETY: the session is ready and the resource registered; the block is the
        // structure at its measured size with its version and lives through the call.
        let status = unsafe { (self.library.calls().map_input_resource)(self.session, map.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("MapInputResource", status));
        }
        let mapped = map.get_ptr(OFF_MAP_MAPPED_RESOURCE);
        let format = map.get_u32(OFF_MAP_MAPPED_BUFFER_FORMAT);
        // Noted until it is unmapped, so `Drop` can unmap it if this call never gets there.
        self.mapped = mapped;

        let result = self.encode_mapped(mapped, format, force_key, out);

        // Unmapped on every path, also after an error.
        // SAFETY: the session is ready and `mapped` is the handle the map just gave.
        let status = unsafe { (self.library.calls().unmap_input_resource)(self.session, mapped) };
        if status == SUCCESS {
            self.mapped = null_mut();
        }
        let info = result?;
        if status != SUCCESS {
            out.clear();
            return Err(self.failure("UnmapInputResource", status));
        }
        Ok(info)
    }

    /// Encodes the mapped input and copies the picture out. The caller unmaps.
    fn encode_mapped(
        &mut self,
        mapped: *mut c_void,
        format: u32,
        force_key: bool,
        out: &mut Vec<u8>,
    ) -> Result<FrameInfo, EncoderError> {
        let mut picture = Block::zeroed(SIZE_NV_ENC_PIC_PARAMS);
        picture.put_u32(OFF_PIC_VERSION, VER_PIC_PARAMS);
        picture.put_u32(OFF_PIC_INPUT_WIDTH, self.width);
        picture.put_u32(OFF_PIC_INPUT_HEIGHT, self.height);
        picture.put_u32(OFF_PIC_INPUT_PITCH, self.width);
        let flags = if force_key { PIC_FLAG_FORCEIDR | PIC_FLAG_OUTPUT_SPSPPS } else { 0 };
        picture.put_u32(OFF_PIC_ENCODE_PIC_FLAGS, flags);
        picture.put_u64(OFF_PIC_INPUT_TIME_STAMP, self.frame);
        picture.put_ptr(OFF_PIC_INPUT_BUFFER, mapped);
        picture.put_u32(OFF_PIC_BUFFER_FORMAT, format);
        picture.put_ptr(OFF_PIC_OUTPUT_BITSTREAM, self.buffer);
        picture.put_u32(OFF_PIC_PICTURE_STRUCT, PIC_STRUCT_FRAME);
        self.frame += 1;
        // SAFETY: the session is ready, the input is mapped and the buffer made; the block
        // is the structure at its measured size with its version and lives through the call.
        let status = unsafe { (self.library.calls().encode_picture)(self.session, picture.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("EncodePicture", status));
        }

        let mut lock = Block::zeroed(SIZE_NV_ENC_LOCK_BITSTREAM);
        lock.put_u32(OFF_LOCK_VERSION, VER_LOCK_BITSTREAM);
        lock.put_ptr(OFF_LOCK_OUTPUT_BITSTREAM, self.buffer);
        // `FLAG_LOCK_DO_NOT_WAIT` stays clear, so the call waits until the picture is ready.
        // SAFETY: the session is ready and the buffer holds the picture just sent; the block
        // is the structure at its measured size with its version and lives through the call.
        let status = unsafe { (self.library.calls().lock_bitstream)(self.session, lock.ptr()) };
        if status != SUCCESS {
            return Err(self.failure("LockBitstream", status));
        }
        let size = lock.get_u32(OFF_LOCK_SIZE_IN_BYTES) as usize;
        let data = lock.get_ptr(OFF_LOCK_BUFFER_PTR);
        let key = lock.get_u32(OFF_LOCK_PICTURE_TYPE) == PIC_TYPE_IDR;
        if size > 0 && !data.is_null() {
            // SAFETY: while the buffer is locked, `data` points at `size` readable bytes of
            // the picture; they are copied before the unlock below.
            out.extend_from_slice(unsafe { std::slice::from_raw_parts(data.cast::<u8>(), size) });
        }
        // SAFETY: the session is ready and the buffer is locked just above.
        let status = unsafe { (self.library.calls().unlock_bitstream)(self.session, self.buffer) };
        if status != SUCCESS {
            out.clear();
            return Err(self.failure("UnlockBitstream", status));
        }
        if out.is_empty() {
            return Err(EncoderError::Failed("LockBitstream gave an empty picture".to_string()));
        }
        Ok(FrameInfo { key })
    }

    /// Changes the bitrate without a key frame. At fewer pictures than the encoder's own rate
    /// (Part H), the encoder is given what its own rate needs for the same bytes a second.
    pub fn set_bitrate(&mut self, bitrate: u32) -> Result<(), EncoderError> {
        if bitrate == 0 {
            return Err(EncoderError::Failed("the bitrate must not be zero".to_string()));
        }
        let old = self.settings.get_u32(OFF_CONFIG_RC_AVERAGE_BITRATE);
        put_bitrate(&mut self.settings, fed_bitrate(bitrate, self.fps, self.pictures), self.fps);
        if let Err(status) = self.reconfigure() {
            // The kept settings stay as the encoder still has them.
            put_bitrate(&mut self.settings, old, self.fps);
            return Err(self.failure("ReconfigureEncoder", status));
        }
        Ok(())
    }

    /// The pictures a second the encoder is fed: its own rate, or fewer after `set_rate`.
    pub fn pictures(&self) -> u32 {
        self.pictures
    }

    /// Part H (reading 16, Stop 5): `pictures` a second at `bitrate`, without a key frame. The
    /// encoder is told the new rate by the same call that tells it a bitrate. If it refuses that, it
    /// keeps its own rate and is given the bitrate its own rate needs for the same bytes a second:
    /// twice the target at 30 for an encoder made for 60. The pictures are fed at `pictures` either
    /// way; `bitrate()` says the target.
    pub fn set_rate(&mut self, pictures: u32, bitrate: u32) -> Result<(), EncoderError> {
        if pictures == 0 || bitrate == 0 {
            return Err(EncoderError::Failed("the frame rate and bitrate must not be zero".to_string()));
        }
        let old = self.settings.get_u32(OFF_CONFIG_RC_AVERAGE_BITRATE);
        // The new rate itself.
        self.init.put_u32(OFF_INIT_FRAME_RATE_NUM, pictures);
        put_bitrate(&mut self.settings, bitrate, pictures);
        if self.reconfigure().is_ok() {
            self.fps = pictures;
            self.pictures = pictures;
            return Ok(());
        }
        // Refused: the encoder's own rate, and the bitrate for the same bytes a second.
        self.init.put_u32(OFF_INIT_FRAME_RATE_NUM, self.fps);
        put_bitrate(&mut self.settings, fed_bitrate(bitrate, self.fps, pictures), self.fps);
        if let Err(status) = self.reconfigure() {
            put_bitrate(&mut self.settings, old, self.fps);
            return Err(self.failure("ReconfigureEncoder", status));
        }
        self.pictures = pictures;
        Ok(())
    }

    /// Gives the encoder the kept init block and settings, with neither a reset nor a key frame.
    /// The status on failure.
    fn reconfigure(&mut self) -> Result<(), u32> {
        let mut reconfigure = Block::zeroed(SIZE_NV_ENC_RECONFIGURE_PARAMS);
        reconfigure.put_u32(OFF_RECONFIGURE_VERSION, VER_RECONFIGURE);
        reconfigure.put_bytes(OFF_RECONFIGURE_INIT_PARAMS, self.init.bytes(0, SIZE_NV_ENC_INITIALIZE_PARAMS));
        reconfigure.clear_flag(FLAG_RECONFIGURE_RESET_ENCODER);
        reconfigure.clear_flag(FLAG_RECONFIGURE_FORCE_IDR);
        // SAFETY: the session is ready; the block is the structure at its measured size
        // with its version, holding a copy of the init block, which points to the kept
        // settings block. Both live through the call.
        let status = unsafe { (self.library.calls().reconfigure_encoder)(self.session, reconfigure.ptr()) };
        if status == SUCCESS { Ok(()) } else { Err(status) }
    }
}

/// Part H: the bitrate an encoder made for `fps` is given for `target` at `pictures` a second, so
/// each picture carries a `pictures`th of the target. Never 0, at most `u32::MAX`.
fn fed_bitrate(target: u32, fps: u32, pictures: u32) -> u32 {
    let fed = u64::from(target) * u64::from(fps) / u64::from(pictures.max(1));
    u32::try_from(fed).unwrap_or(u32::MAX).max(1)
}

/// The target a fed bitrate stands for: `fed_bitrate` the other way.
fn told_bitrate(fed: u32, fps: u32, pictures: u32) -> u32 {
    let told = u64::from(fed) * u64::from(pictures) / u64::from(fps.max(1));
    u32::try_from(told).unwrap_or(u32::MAX)
}

/// Writes the bitrate and a buffer of one frame into a settings block.
fn put_bitrate(settings: &mut Block, bitrate: u32, fps: u32) {
    // Never 0: the encoder reads a buffer of 0 as "choose one yourself".
    let one_frame = (bitrate / fps).max(1);
    settings.put_u32(OFF_CONFIG_RC_AVERAGE_BITRATE, bitrate);
    settings.put_u32(OFF_CONFIG_RC_MAX_BITRATE, bitrate);
    settings.put_u32(OFF_CONFIG_RC_VBV_BUFFER_SIZE, one_frame);
    settings.put_u32(OFF_CONFIG_RC_VBV_INITIAL_DELAY, one_frame);
}

impl Drop for Encoder {
    /// Unmaps an input left mapped, ends the stream, unregisters the input, destroys the
    /// buffer and then the session, each only if it exists. Their statuses are ignored: nothing more can be done. The
    /// fields, the library last, drop after this.
    fn drop(&mut self) {
        if self.session.is_null() {
            return;
        }
        let calls = self.library.calls();
        if !self.mapped.is_null() {
            // Only after a panic inside `encode`, or an unmap that failed there.
            // SAFETY: the handle came from this session's MapInputResource and was never
            // unmapped with success.
            let _ = unsafe { (calls.unmap_input_resource)(self.session, self.mapped) };
            self.mapped = null_mut();
        }
        if self.initialized {
            let mut end = Block::zeroed(SIZE_NV_ENC_PIC_PARAMS);
            end.put_u32(OFF_PIC_VERSION, VER_PIC_PARAMS);
            end.put_u32(OFF_PIC_ENCODE_PIC_FLAGS, PIC_FLAG_EOS);
            // SAFETY: the session is initialized; the block is the picture structure at its
            // measured size with its version and only the end-of-stream flag, and lives
            // through the call.
            let _ = unsafe { (calls.encode_picture)(self.session, end.ptr()) };
        }
        if !self.registered.is_null() {
            // SAFETY: the handle came from this session's RegisterResource, and the lines
            // above unmapped it if it was still mapped.
            let _ = unsafe { (calls.unregister_resource)(self.session, self.registered) };
            self.registered = null_mut();
        }
        if !self.buffer.is_null() {
            // SAFETY: the handle came from this session's CreateBitstreamBuffer and isn't
            // locked: `encode_mapped` unlocks before it returns.
            let _ = unsafe { (calls.destroy_bitstream_buffer)(self.session, self.buffer) };
            self.buffer = null_mut();
        }
        // SAFETY: the session came from this library's open call and everything made in it
        // is gone; it is destroyed only here, once.
        let _ = unsafe { (calls.destroy_encoder)(self.session) };
        self.session = null_mut();
    }
}

/// A test that opens an encoder session holds this for its whole body: a card allows
/// only a few sessions at once, and tests run side by side. Take it with
/// `lock().unwrap_or_else(|e| e.into_inner())`, so one failed test doesn't fail the rest.
#[cfg(all(test, feature = "dev"))]
pub(crate) static ONE_SESSION: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(all(test, feature = "dev"))]
mod tests {
    use super::*;
    use crate::video::pattern::{Pattern, PatternOptions};
    use crate::video::source::FrameSource;

    /// The NAL unit types in an Annex B buffer: the 5 low bits of the byte after each start code.
    fn nal_types(data: &[u8]) -> Vec<u8> {
        let mut types = Vec::new();
        let mut i = 0;
        while i + 3 < data.len() {
            if data[i] == 0 && data[i + 1] == 0 && data[i + 2] == 1 {
                types.push(data[i + 3] & 0x1f);
                i += 3;
            } else {
                i += 1;
            }
        }
        types
    }

    /// The pattern and an encoder on it, or None where there is no NVIDIA card. Bound in
    /// this order, the encoder is dropped first and the graphics device last.
    fn setup(profile: Profile, noise: bool) -> Option<(Gpu, Pattern, Encoder)> {
        let gpu = Gpu::for_main_monitor().expect("a graphics device");
        if !gpu.nvidia {
            eprintln!("skipped: the main monitor isn't on an NVIDIA card");
            return None;
        }
        let pattern = Pattern::new(&gpu, PatternOptions { noise }).expect("the pattern");
        let settings =
            EncoderSettings { width: gpu.width, height: gpu.height, fps: 60, bitrate: 15_000_000, profile };
        let encoder = Encoder::new(&gpu, pattern.texture(), &settings).expect("the encoder");
        Some((gpu, pattern, encoder))
    }

    /// Draws frame `index` and encodes it.
    fn frame(encoder: &mut Encoder, pattern: &mut Pattern, index: u64, force_key: bool) -> (FrameInfo, Vec<u8>) {
        pattern.frame(index).expect("a pattern frame");
        let mut out = Vec::new();
        let info = encoder.encode(force_key, &mut out).expect("an encoded frame");
        (info, out)
    }

    /// Encodes the frames of `range` without asking for a key frame, checks that none is
    /// one, and returns the mean size of the last 20, when the rate control has settled.
    fn settled_size(encoder: &mut Encoder, pattern: &mut Pattern, range: std::ops::Range<u64>) -> usize {
        let sizes: Vec<usize> = range
            .map(|index| {
                let (info, data) = frame(encoder, pattern, index, false);
                assert!(!info.key, "frame {index}");
                data.len()
            })
            .collect();
        let settled = &sizes[sizes.len() - 20..];
        settled.iter().sum::<usize>() / settled.len()
    }

    #[test]
    fn the_first_frame_is_a_key_frame_with_parameter_sets() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, false) else { return };
        let (info, data) = frame(&mut encoder, &mut pattern, 0, true);
        assert!(info.key);
        assert!(data.starts_with(&[0, 0, 0, 1]));
        let types = nal_types(&data);
        for t in [7, 8, 5] {
            assert!(types.contains(&t), "type {t} in {types:?}");
        }
        assert!(!types.contains(&9), "{types:?}");
    }

    #[test]
    fn later_frames_are_not_key_frames() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, false) else { return };
        frame(&mut encoder, &mut pattern, 0, true);
        for index in 1..10 {
            let (info, data) = frame(&mut encoder, &mut pattern, index, false);
            let types = nal_types(&data);
            assert!(!info.key, "frame {index}");
            assert!(types.contains(&1), "frame {index}: {types:?}");
            assert!(!types.contains(&5), "frame {index}: {types:?}");
        }
    }

    #[test]
    fn a_forced_key_frame_comes_when_asked() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, false) else { return };
        for index in 0..5 {
            frame(&mut encoder, &mut pattern, index, index == 0);
        }
        let (info, data) = frame(&mut encoder, &mut pattern, 5, true);
        assert!(info.key);
        let types = nal_types(&data);
        for t in [7, 8, 5] {
            assert!(types.contains(&t), "type {t} in {types:?}");
        }
    }

    #[test]
    fn a_new_bitrate_needs_no_key_frame() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        // With noise, so every frame has more to say than either bitrate lets it: the
        // frames' size then shows the bitrate in force. Without noise this test would pass
        // even if the new bitrate were never applied.
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, true) else { return };
        // A frame's share of a bitrate, in bytes, and whether a size is within a tenth of it.
        let share = |bitrate: usize| bitrate / 60 / 8;
        let fits = |size: usize, bitrate: usize| size.abs_diff(share(bitrate)) * 10 < share(bitrate);

        frame(&mut encoder, &mut pattern, 0, true);
        let before = settled_size(&mut encoder, &mut pattern, 1..41);
        assert!(fits(before, 15_000_000), "frames of {before} bytes at 15 Mbit/s");

        encoder.set_bitrate(8_000_000).expect("a new bitrate");
        // `settled_size` also checks that none of these is a key frame.
        let after = settled_size(&mut encoder, &mut pattern, 41..81);
        assert!(fits(after, 8_000_000), "frames of {after} bytes at 8 Mbit/s");
    }

    #[test]
    fn the_encoder_says_its_bitrate() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, false) else { return };
        assert_eq!(encoder.bitrate(), 15_000_000);
        frame(&mut encoder, &mut pattern, 0, true);
        encoder.set_bitrate(8_000_000).expect("a new bitrate");
        assert_eq!(encoder.bitrate(), 8_000_000);
        // A refused bitrate leaves the one in force.
        assert!(encoder.set_bitrate(0).is_err());
        assert_eq!(encoder.bitrate(), 8_000_000);
        frame(&mut encoder, &mut pattern, 1, false);
    }

    #[test]
    fn the_profile_is_the_one_asked_for() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        for (profile, profile_idc) in [(Profile::High, 100u8), (Profile::ConstrainedBaseline, 66u8)] {
            let Some((_gpu, mut pattern, mut encoder)) = setup(profile, false) else { return };
            let (_, data) = frame(&mut encoder, &mut pattern, 0, true);
            // The byte after the type-7 NAL's one-byte header.
            let at = data
                .windows(4)
                .position(|w| w[0] == 0 && w[1] == 0 && w[2] == 1 && w[3] & 0x1f == 7)
                .expect("a sequence parameter set");
            assert_eq!(data[at + 4], profile_idc, "{profile:?}");
            if profile == Profile::ConstrainedBaseline {
                // The next byte's second bit (constraint_set1) is what makes Baseline
                // "constrained": browsers ask for exactly that.
                assert!(data[at + 5] & 0x40 != 0, "constraint_set1 in {:#04x}", data[at + 5]);
            }
        }
    }

    // ---- Stage 3, build step 2, Part H: 30 pictures a second (reading 16, Stop 5) ----

    /// If the encoder refuses a rate, it stays at its own and is given the bitrate its own rate needs
    /// for the same bytes a second: twice the target at 30 pictures for an encoder at 60. What it
    /// says is the target again. Pure.
    #[test]
    fn a_refused_rate_gets_twice_the_target() {
        assert_eq!(fed_bitrate(2_000_000, 60, 30), 4_000_000);
        assert_eq!(told_bitrate(4_000_000, 60, 30), 2_000_000);
        // A rate it took, or the rate it was made for: the target as it is.
        for (fps, pictures) in [(30, 30), (60, 60)] {
            assert_eq!(fed_bitrate(6_000_000, fps, pictures), 6_000_000);
            assert_eq!(told_bitrate(6_000_000, fps, pictures), 6_000_000);
        }
        // There and back for every target of the modes.
        for target in [500_000, 1_500_000, 1_700_000, 5_100_000, 34_000_000] {
            assert_eq!(told_bitrate(fed_bitrate(target, 60, 30), 60, 30), target);
        }
        // No overflow, and never 0.
        assert_eq!(fed_bitrate(u32::MAX, 60, 30), u32::MAX);
        assert_eq!(fed_bitrate(1, 30, 60), 1);
    }

    /// The rate goes by the call that tells a bitrate. Whether this card takes it or not, each picture
    /// at 30 a second carries a thirtieth of the target, so the bytes a second are the target's.
    #[test]
    fn thirty_pictures_carry_the_target() {
        let _one = ONE_SESSION.lock().unwrap_or_else(|e| e.into_inner());
        // With noise, so every picture has more to say than the bitrate lets it (as
        // `a_new_bitrate_needs_no_key_frame`).
        let Some((_gpu, mut pattern, mut encoder)) = setup(Profile::High, true) else { return };
        let fits = |size: usize, bitrate: usize, pictures: usize| {
            let share = bitrate / pictures / 8;
            size.abs_diff(share) * 10 < share
        };
        frame(&mut encoder, &mut pattern, 0, true);
        encoder.set_rate(30, 4_000_000).expect("a rate of 30, one way or the other");
        assert_eq!((encoder.pictures(), encoder.bitrate()), (30, 4_000_000));
        // Stop 5: which way this card went. Either is right; the log of the tests shows it.
        let took = encoder.fps() == 30;
        assert!(took || encoder.fps() == 60, "the encoder's own rate is {}", encoder.fps());
        eprintln!("nvenc: a rate of 30 was {}", if took { "taken" } else { "refused, so it got twice the target" });
        // `settled_size` also checks that none of these is a key frame: the rate needs none.
        let size = settled_size(&mut encoder, &mut pattern, 1..41);
        assert!(fits(size, 4_000_000, 30), "pictures of {size} bytes at 4 Mbit/s and 30 a second");
        // A new bitrate keeps the rate. (Not lower: below about 14 KB a picture this card can't make
        // the noise any smaller, at 30 or at 60, so the size would show nothing of the rate.)
        encoder.set_bitrate(6_000_000).expect("a new bitrate");
        assert_eq!((encoder.pictures(), encoder.bitrate()), (30, 6_000_000));
        let size = settled_size(&mut encoder, &mut pattern, 41..81);
        assert!(fits(size, 6_000_000, 30), "pictures of {size} bytes at 6 Mbit/s and 30 a second");
        // And back to 60.
        encoder.set_rate(60, 8_000_000).expect("a rate of 60");
        assert_eq!((encoder.pictures(), encoder.fps(), encoder.bitrate()), (60, 60, 8_000_000));
        let size = settled_size(&mut encoder, &mut pattern, 81..121);
        assert!(fits(size, 8_000_000, 60), "pictures of {size} bytes at 8 Mbit/s and 60 a second");
        // Nothing is taken that the encoder can't hold.
        assert!(encoder.set_rate(0, 8_000_000).is_err() && encoder.set_rate(30, 0).is_err());
        assert_eq!((encoder.pictures(), encoder.bitrate()), (60, 8_000_000));
    }
}
