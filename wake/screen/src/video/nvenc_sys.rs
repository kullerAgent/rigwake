//! Our call layer for the NVIDIA encoder library that the graphics driver installs
//! (nvEncodeAPI64.dll). Nothing of NVIDIA's is in this repo: the layouts come from
//! nvenc_layout.rs, which the layout probe made from NVIDIA's public header.
use std::ffi::c_void;
use std::marker::PhantomData;

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
use windows::core::{GUID, s, w};

use crate::video::nvenc_layout::{
    API_VERSION_AS_MAX_SUPPORTED, OFF_FN_CREATE_BITSTREAM_BUFFER, OFF_FN_DESTROY_BITSTREAM_BUFFER,
    OFF_FN_DESTROY_ENCODER, OFF_FN_ENCODE_PICTURE, OFF_FN_GET_ENCODE_GUID_COUNT, OFF_FN_GET_ENCODE_GUIDS,
    OFF_FN_GET_LAST_ERROR_STRING, OFF_FN_GET_PRESET_CONFIG_EX, OFF_FN_INITIALIZE_ENCODER, OFF_FN_LOCK_BITSTREAM,
    OFF_FN_MAP_INPUT_RESOURCE, OFF_FN_OPEN_SESSION_EX, OFF_FN_RECONFIGURE_ENCODER, OFF_FN_REGISTER_RESOURCE,
    OFF_FN_UNLOCK_BITSTREAM, OFF_FN_UNMAP_INPUT_RESOURCE, OFF_FN_UNREGISTER_RESOURCE, OFF_FN_VERSION,
    SIZE_NV_ENCODE_API_FUNCTION_LIST, SUCCESS, VER_FUNCTION_LIST,
};
use crate::video::source::OneThread;

/// The encoder library, loaded, with its calls read from its table.
///
/// It holds nothing of a graphics device, but an encoder session belongs to the thread
/// that opened it, so the library stays on one thread as well.
///
/// Dropping it unloads the code that every call and every session lives in. So whoever
/// opens a session owns the `Library` and ends the session before the `Library` goes:
/// the encoder does both in its own `Drop`.
pub struct Library {
    calls: Calls,
    // Held only to be dropped: that unloads the library, after `calls` is gone.
    _module: Module,
    _one_thread: OneThread,
}

/// The loaded module. Dropping it unloads the library.
struct Module(HMODULE);

impl Drop for Module {
    fn drop(&mut self) {
        // SAFETY: the module was loaded by `Library::load` and is freed only here, once.
        let _ = unsafe { FreeLibrary(self.0) };
    }
}

#[derive(Debug)]
pub enum LoadError {
    /// nvEncodeAPI64.dll isn't in the system folder: no NVIDIA driver.
    NoLibrary,
    /// The driver is older than the interface version our layouts were made for.
    TooOld,
    /// The library lacks a call the helper needs.
    Incomplete,
    /// A call returned this status.
    Failed(u32),
}

/// `NvEncodeAPIGetMaxSupportedVersion`: the newest interface version the driver offers.
type GetMaxSupportedVersion = unsafe extern "system" fn(version: *mut u32) -> u32;
/// `NvEncodeAPICreateInstance`: fills in the table of calls.
type CreateInstance = unsafe extern "system" fn(list: *mut c_void) -> u32;

impl Library {
    pub fn load() -> Result<Library, LoadError> {
        // SAFETY: the name is a constant zero-ended wide string, and only the system folder
        // is searched, so a file of that name beside the program is never loaded.
        let module = unsafe { LoadLibraryExW(w!("nvEncodeAPI64.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32) }
            .map_err(|_| LoadError::NoLibrary)?;
        // From here on, dropping `module` unloads the library again.
        let module = Module(module);

        // SAFETY: the module is loaded and the name is a constant zero-ended string.
        let get_max = unsafe { GetProcAddress(module.0, s!("NvEncodeAPIGetMaxSupportedVersion")) }
            .ok_or(LoadError::TooOld)?;
        // SAFETY: the header declares this export as taking one `uint32_t*` and returning
        // the status (a C enum, 32 bits), with Windows' system calling convention.
        let get_max: GetMaxSupportedVersion = unsafe { std::mem::transmute(get_max) };
        let mut version = 0u32;
        // SAFETY: the call writes one u32 to `version`, which lives through the call.
        let status = unsafe { get_max(&mut version) };
        if status != SUCCESS {
            return Err(LoadError::Failed(status));
        }
        if version < API_VERSION_AS_MAX_SUPPORTED {
            return Err(LoadError::TooOld);
        }

        // SAFETY: as above.
        let create = unsafe { GetProcAddress(module.0, s!("NvEncodeAPICreateInstance")) }
            .ok_or(LoadError::Incomplete)?;
        // SAFETY: the header declares this export as taking a pointer to the function list
        // and returning the status, with the system calling convention.
        let create: CreateInstance = unsafe { std::mem::transmute(create) };
        let mut table = Block::zeroed(SIZE_NV_ENCODE_API_FUNCTION_LIST);
        table.put_u32(OFF_FN_VERSION, VER_FUNCTION_LIST);
        // SAFETY: the block is zeroed, `SIZE_NV_ENCODE_API_FUNCTION_LIST` bytes long (the
        // size the header's function list has, as the probe measured it), 8-byte aligned,
        // carries the list's version, and lives through the call, which writes only inside it.
        let status = unsafe { create(table.ptr()) };
        if status != SUCCESS {
            return Err(LoadError::Failed(status));
        }
        Ok(Library { calls: Calls::read(&table)?, _module: module, _one_thread: PhantomData })
    }

    /// The encoder's calls. Every one is there: `load` fails if the driver left one out.
    pub fn calls(&self) -> &Calls {
        &self.calls
    }
}

/// The encoder's calls, as the library wrote them into its table. Each is the address of
/// code inside the library, so it is good only while its `Library` lives: call them
/// through `Library::calls` and don't keep copies.
pub struct Calls {
    pub open_session_ex: OpenSessionEx,
    pub get_encode_guid_count: GetEncodeGuidCount,
    pub get_encode_guids: GetEncodeGuids,
    pub get_preset_config_ex: GetPresetConfigEx,
    pub initialize_encoder: WithParams,
    pub create_bitstream_buffer: WithParams,
    pub destroy_bitstream_buffer: WithHandle,
    pub register_resource: WithParams,
    pub unregister_resource: WithHandle,
    pub map_input_resource: WithParams,
    pub unmap_input_resource: WithHandle,
    pub encode_picture: WithParams,
    pub lock_bitstream: WithParams,
    pub unlock_bitstream: WithHandle,
    pub reconfigure_encoder: WithParams,
    pub destroy_encoder: DestroyEncoder,
    pub get_last_error_string: GetLastErrorString,
}

impl Calls {
    /// Reads the calls from a table that the library has filled in.
    fn read(table: &Block) -> Result<Calls, LoadError> {
        /// One call's address as the type `F`. An empty slot is `Incomplete`.
        ///
        /// # Safety
        /// `F` must be the function-pointer type that the header declares for the slot at
        /// `offset`.
        unsafe fn slot<F: Copy>(table: &Block, offset: usize) -> Result<F, LoadError> {
            const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
            let address = table.get_ptr(offset);
            if address.is_null() {
                return Err(LoadError::Incomplete);
            }
            // SAFETY: `F` is a function pointer (the caller's promise), as large as a data
            // pointer (checked above), and the address isn't null.
            Ok(unsafe { std::mem::transmute_copy::<*mut c_void, F>(&address) })
        }

        // SAFETY: each slot is paired with the type the header declares for it. The
        // comments on `WithParams` and `WithHandle` list the calls that share those types.
        unsafe {
            Ok(Calls {
                open_session_ex: slot(table, OFF_FN_OPEN_SESSION_EX)?,
                get_encode_guid_count: slot(table, OFF_FN_GET_ENCODE_GUID_COUNT)?,
                get_encode_guids: slot(table, OFF_FN_GET_ENCODE_GUIDS)?,
                get_preset_config_ex: slot(table, OFF_FN_GET_PRESET_CONFIG_EX)?,
                initialize_encoder: slot(table, OFF_FN_INITIALIZE_ENCODER)?,
                create_bitstream_buffer: slot(table, OFF_FN_CREATE_BITSTREAM_BUFFER)?,
                destroy_bitstream_buffer: slot(table, OFF_FN_DESTROY_BITSTREAM_BUFFER)?,
                register_resource: slot(table, OFF_FN_REGISTER_RESOURCE)?,
                unregister_resource: slot(table, OFF_FN_UNREGISTER_RESOURCE)?,
                map_input_resource: slot(table, OFF_FN_MAP_INPUT_RESOURCE)?,
                unmap_input_resource: slot(table, OFF_FN_UNMAP_INPUT_RESOURCE)?,
                encode_picture: slot(table, OFF_FN_ENCODE_PICTURE)?,
                lock_bitstream: slot(table, OFF_FN_LOCK_BITSTREAM)?,
                unlock_bitstream: slot(table, OFF_FN_UNLOCK_BITSTREAM)?,
                reconfigure_encoder: slot(table, OFF_FN_RECONFIGURE_ENCODER)?,
                destroy_encoder: slot(table, OFF_FN_DESTROY_ENCODER)?,
                get_last_error_string: slot(table, OFF_FN_GET_LAST_ERROR_STRING)?,
            })
        }
    }
}

/// Makes a Windows GUID from the 16 bytes of a `GUID_…` constant.
pub fn guid(bytes: [u8; 16]) -> GUID {
    // The probe printed the GUID's bytes as they lie in memory, where the first three
    // fields are little-endian on this machine.
    GUID::from_values(
        u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        u16::from_le_bytes([bytes[4], bytes[5]]),
        u16::from_le_bytes([bytes[6], bytes[7]]),
        [bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14], bytes[15]],
    )
}

// The calls' types. All but the last return NVIDIA's status; `SUCCESS` (0) is success.
// The header gives every call Windows' system calling convention.
pub type OpenSessionEx = unsafe extern "system" fn(params: *mut c_void, encoder: *mut *mut c_void) -> u32;
pub type GetEncodeGuidCount = unsafe extern "system" fn(encoder: *mut c_void, count: *mut u32) -> u32;
pub type GetEncodeGuids =
    unsafe extern "system" fn(encoder: *mut c_void, guids: *mut GUID, size: u32, count: *mut u32) -> u32;
pub type GetPresetConfigEx = unsafe extern "system" fn(
    encoder: *mut c_void,
    codec: GUID,
    preset: GUID,
    tuning: u32,
    preset_config: *mut c_void,
) -> u32;
/// Initialize, create a bitstream buffer, register a resource, map an input, encode a picture, lock a bitstream, reconfigure.
pub type WithParams = unsafe extern "system" fn(encoder: *mut c_void, params: *mut c_void) -> u32;
/// Destroy a bitstream buffer, unregister a resource, unmap an input, unlock a bitstream.
pub type WithHandle = unsafe extern "system" fn(encoder: *mut c_void, handle: *mut c_void) -> u32;
pub type DestroyEncoder = unsafe extern "system" fn(encoder: *mut c_void) -> u32;
pub type GetLastErrorString = unsafe extern "system" fn(encoder: *mut c_void) -> *const std::ffi::c_char;

/// A zeroed block of bytes standing in for one of the encoder's structures. Fields are
/// written and read at the offsets in nvenc_layout.rs. It is 8-byte aligned.
pub struct Block {
    words: Vec<u64>,
    size: usize,
}

impl Block {
    pub fn zeroed(size: usize) -> Block {
        Block { words: vec![0u64; size.div_ceil(8)], size }
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// For handing the block to the encoder.
    pub fn ptr(&mut self) -> *mut c_void {
        self.words.as_mut_ptr().cast()
    }

    pub fn bytes(&self, offset: usize, len: usize) -> &[u8] {
        // SAFETY: `words` holds `size.div_ceil(8) * 8 >= size` initialised bytes, any byte
        // pattern is a valid u8, and the slice borrows `self`, so it can't outlive the words.
        let all = unsafe { std::slice::from_raw_parts(self.words.as_ptr().cast::<u8>(), self.size) };
        &all[offset..offset + len]
    }

    pub fn put_bytes(&mut self, offset: usize, bytes: &[u8]) {
        // SAFETY: as in `bytes`; the slice borrows `self` mutably, so nothing else reads the
        // words meanwhile, and any bytes written make valid u64s.
        let all = unsafe { std::slice::from_raw_parts_mut(self.words.as_mut_ptr().cast::<u8>(), self.size) };
        all[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    pub fn get_u32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.bytes(offset, 4).try_into().unwrap())
    }

    pub fn put_u32(&mut self, offset: usize, value: u32) {
        self.put_bytes(offset, &value.to_le_bytes());
    }

    pub fn get_u64(&self, offset: usize) -> u64 {
        u64::from_le_bytes(self.bytes(offset, 8).try_into().unwrap())
    }

    pub fn put_u64(&mut self, offset: usize, value: u64) {
        self.put_bytes(offset, &value.to_le_bytes());
    }

    pub fn get_ptr(&self, offset: usize) -> *mut c_void {
        self.get_u64(offset) as usize as *mut c_void
    }

    pub fn put_ptr(&mut self, offset: usize, value: *mut c_void) {
        self.put_u64(offset, value as usize as u64);
    }

    /// Sets one flag. `flag` is (the word's offset, the bit's mask), a `FLAG_…` constant.
    pub fn set_flag(&mut self, flag: (usize, u32)) {
        let word = self.get_u32(flag.0);
        self.put_u32(flag.0, word | flag.1);
    }

    pub fn clear_flag(&mut self, flag: (usize, u32)) {
        let word = self.get_u32(flag.0);
        self.put_u32(flag.0, word & !flag.1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_block_is_all_zero_and_aligned() {
        let mut block = Block::zeroed(12);
        assert_eq!(block.size(), 12);
        assert_eq!(block.bytes(0, 12), &[0u8; 12]);
        assert_eq!(block.ptr() as usize % 8, 0);
    }

    #[test]
    fn values_come_back_from_where_they_were_put() {
        let mut block = Block::zeroed(32);
        block.put_u32(4, 0xdead_beef);
        block.put_ptr(8, 0x1234_5678_9abc_usize as *mut c_void);
        block.put_bytes(16, &[1, 2, 3]);
        assert_eq!(block.get_u32(4), 0xdead_beef);
        assert_eq!(block.bytes(4, 4), &[0xef, 0xbe, 0xad, 0xde]);
        assert_eq!(block.get_ptr(8) as usize, 0x1234_5678_9abc);
        assert_eq!(block.bytes(16, 4), &[1, 2, 3, 0]);
        assert_eq!(block.get_u32(0), 0);
    }

    #[test]
    fn a_flag_changes_only_its_own_bit() {
        let mut block = Block::zeroed(16);
        block.put_u32(8, 0b0101);
        block.set_flag((8, 0b1000));
        assert_eq!(block.get_u32(8), 0b1101);
        block.clear_flag((8, 0b0100));
        assert_eq!(block.get_u32(8), 0b1001);
        assert_eq!(block.get_u32(12), 0);
    }

    #[test]
    #[should_panic]
    fn writing_past_the_end_panics() {
        Block::zeroed(12).put_u32(10, 1);
    }

    #[test]
    fn a_guid_lies_in_memory_as_the_bytes_it_was_made_from() {
        use crate::video::nvenc_layout::{GUID_CODEC_H264, GUID_H264_PROFILE_BASELINE};
        for bytes in [GUID_CODEC_H264, GUID_H264_PROFILE_BASELINE] {
            // SAFETY: a GUID is 16 plain bytes with no padding, so any GUID is a valid [u8; 16].
            let seen: [u8; 16] = unsafe { std::mem::transmute(guid(bytes)) };
            assert_eq!(seen, bytes);
        }
    }

    #[test]
    fn the_made_versions_agree_with_each_other() {
        use crate::video::nvenc_layout::*;
        // The header's number is major | minor << 24; the driver reports major << 4 | minor.
        assert_eq!(API_VERSION_AS_MAX_SUPPORTED, ((API_VERSION & 0xff) << 4) | (API_VERSION >> 24));
        // A structure's version is the interface's number, its own number in bits 16 to 23,
        // and 7 in bits 28 to 30.
        for version in [
            VER_FUNCTION_LIST, VER_OPEN_SESSION, VER_PRESET_CONFIG, VER_CONFIG, VER_RC_PARAMS, VER_INITIALIZE,
            VER_RECONFIGURE, VER_CREATE_BITSTREAM, VER_REGISTER_RESOURCE, VER_MAP_INPUT, VER_PIC_PARAMS,
            VER_LOCK_BITSTREAM,
        ] {
            assert_eq!(version & 0x0f00_ffff, API_VERSION, "{version:#010x}");
            assert_eq!(version >> 28 & 0x7, 0x7, "{version:#010x}");
        }
    }

    #[test]
    fn the_library_loads_where_an_nvidia_card_drives_the_monitor() {
        let gpu = crate::video::source::Gpu::for_main_monitor().expect("a graphics device");
        if !gpu.nvidia {
            eprintln!("skipped: the main monitor isn't on an NVIDIA card");
            return;
        }
        // `load` fails unless the driver filled in every call the helper uses.
        let library = Library::load().expect("the encoder library");
        let calls = library.calls();
        assert_ne!(calls.open_session_ex as usize, calls.destroy_encoder as usize);
    }
}
