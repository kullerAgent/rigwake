/* The NVENC layout probe.
 *
 * The helper talks to the NVIDIA encoder through structures whose layout is set by
 * NVIDIA's public header, nvEncodeAPI.h. That header is not kept in this repo. This
 * small program is compiled against a copy the owner downloaded (see "The NVIDIA
 * header" in wake/screen/README.md) and prints, as Rust constants, exactly what the C
 * compiler sees: structure sizes, field offsets, flag bits, version numbers, a few
 * enum values and four GUIDs. wake\tools\screen.ps1 layout saves the output as
 * src/video/nvenc_layout.rs, which is committed. So no layout is ever typed by hand.
 *
 * Only what the helper uses is listed. To use another field, add a line here and run
 * the layout action again.
 */
#define __USE_MINGW_ANSI_STDIO 1
#include <stddef.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>
#include "nvEncodeAPI.h"

/* The helper is a 64-bit program, so the layouts must be the 64-bit ones. */
_Static_assert(sizeof(void *) == 8, "build the layout probe as a 64-bit program");

#define SIZE(T)          print_size(#T, sizeof(T))
#define OFF(NAME, T, f)  printf("pub const OFF_%s: usize = %zu;\n", NAME, offsetof(T, f))
#define VALUE(NAME, v)   printf("pub const %s: u32 = 0x%08x;\n", NAME, (unsigned)(v))
/* A flag is probed twice: set to 1 in a copy of all zeros, which shows its lowest bit,
 * and set to 0 in a copy of all ones, which shows every bit it has. */
#define FLAG(NAME, T, f) do { \
        T one, zero; \
        memset(&one, 0, sizeof one); one.f = 1; \
        memset(&zero, 0xff, sizeof zero); zero.f = 0; \
        print_flag(NAME, &one, &zero, sizeof one); \
    } while (0)

/* Where the probe finds something the helper doesn't expect, it prints a line that stops
 * the helper's build, so a wrong layout is never used quietly. */

/* Every structure listed holds pointers, so its size is a whole number of 8-byte words. */
static void print_size(const char *type, size_t size) {
    printf("pub const SIZE_%s: usize = %zu;\n", type, size);
    if (size % 8 != 0) {
        printf("compile_error!(\"the layout probe found a size that isn't a multiple of 8: %s\");\n", type);
    }
}

/* A flag is one bit in a 32-bit word: prints the word's offset and the bit's mask. `one`
 * has the flag set in a structure of zeros; `zero` has it cleared in a structure of ones,
 * so the bits cleared there are all the field's bits. A field of more than one bit stops
 * the build: setting it to 1 would set only its lowest bit. */
static void print_flag(const char *name, const void *one, const void *zero, size_t size) {
    const unsigned char *set = (const unsigned char *)one;
    const unsigned char *cleared = (const unsigned char *)zero;
    unsigned bits = 0;
    for (size_t at = 0; at < size; at += 1) {
        for (unsigned char byte = (unsigned char)~cleared[at]; byte != 0; byte &= (unsigned char)(byte - 1)) bits += 1;
    }
    for (size_t at = 0; at + 4 <= size; at += 4) {
        uint32_t word;
        memcpy(&word, set + at, 4);
        if (word != 0) {
            printf("pub const FLAG_%s: (usize, u32) = (%zu, 0x%08x);\n", name, at, (unsigned)word);
            if (bits != 1 || (word & (word - 1)) != 0) {
                printf("compile_error!(\"the layout probe found more than one bit for %s\");\n", name);
            }
            return;
        }
    }
    printf("compile_error!(\"the layout probe found no bit for %s\");\n", name);
}

/* A GUID as the 16 bytes it has in memory. */
static void print_guid(const char *name, const GUID *guid) {
    const unsigned char *bytes = (const unsigned char *)guid;
    printf("pub const GUID_%s: [u8; 16] = [", name);
    for (int i = 0; i < 16; i += 1) printf("%s0x%02x", i ? ", " : "", bytes[i]);
    printf("];\n");
}

int main(void) {
    printf("// Made by wake\\tools\\screen.ps1 layout from nvEncodeAPI.h, API %d.%d. Don't edit it by hand.\n",
           NVENCAPI_MAJOR_VERSION, NVENCAPI_MINOR_VERSION);
    printf("#![allow(dead_code)]\n\n");

    /* Versions. */
    VALUE("API_VERSION", NVENCAPI_VERSION);
    VALUE("API_VERSION_AS_MAX_SUPPORTED", (NVENCAPI_MAJOR_VERSION << 4) | NVENCAPI_MINOR_VERSION);
    VALUE("VER_FUNCTION_LIST", NV_ENCODE_API_FUNCTION_LIST_VER);
    VALUE("VER_OPEN_SESSION", NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS_VER);
    VALUE("VER_PRESET_CONFIG", NV_ENC_PRESET_CONFIG_VER);
    VALUE("VER_CONFIG", NV_ENC_CONFIG_VER);
    VALUE("VER_RC_PARAMS", NV_ENC_RC_PARAMS_VER);
    VALUE("VER_INITIALIZE", NV_ENC_INITIALIZE_PARAMS_VER);
    VALUE("VER_RECONFIGURE", NV_ENC_RECONFIGURE_PARAMS_VER);
    VALUE("VER_CREATE_BITSTREAM", NV_ENC_CREATE_BITSTREAM_BUFFER_VER);
    VALUE("VER_REGISTER_RESOURCE", NV_ENC_REGISTER_RESOURCE_VER);
    VALUE("VER_MAP_INPUT", NV_ENC_MAP_INPUT_RESOURCE_VER);
    VALUE("VER_PIC_PARAMS", NV_ENC_PIC_PARAMS_VER);
    VALUE("VER_LOCK_BITSTREAM", NV_ENC_LOCK_BITSTREAM_VER);

    /* Values. */
    VALUE("SUCCESS", NV_ENC_SUCCESS);
    VALUE("DEVICE_TYPE_DIRECTX", NV_ENC_DEVICE_TYPE_DIRECTX);
    VALUE("INPUT_RESOURCE_TYPE_DIRECTX", NV_ENC_INPUT_RESOURCE_TYPE_DIRECTX);
    VALUE("BUFFER_USAGE_INPUT_IMAGE", NV_ENC_INPUT_IMAGE);
    VALUE("BUFFER_FORMAT_ARGB", NV_ENC_BUFFER_FORMAT_ARGB);
    VALUE("RC_CBR", NV_ENC_PARAMS_RC_CBR);
    VALUE("TUNING_ULTRA_LOW_LATENCY", NV_ENC_TUNING_INFO_ULTRA_LOW_LATENCY);
    VALUE("MULTI_PASS_DISABLED", NV_ENC_MULTI_PASS_DISABLED);
    VALUE("PIC_STRUCT_FRAME", NV_ENC_PIC_STRUCT_FRAME);
    VALUE("PIC_TYPE_IDR", NV_ENC_PIC_TYPE_IDR);
    VALUE("PIC_FLAG_FORCEIDR", NV_ENC_PIC_FLAG_FORCEIDR);
    VALUE("PIC_FLAG_OUTPUT_SPSPPS", NV_ENC_PIC_FLAG_OUTPUT_SPSPPS);
    VALUE("PIC_FLAG_EOS", NV_ENC_PIC_FLAG_EOS);
    VALUE("INFINITE_GOPLENGTH", NVENC_INFINITE_GOPLENGTH);
    VALUE("LEVEL_AUTOSELECT", NV_ENC_LEVEL_AUTOSELECT);

    /* GUIDs. */
    print_guid("CODEC_H264", &NV_ENC_CODEC_H264_GUID);
    print_guid("PRESET_P4", &NV_ENC_PRESET_P4_GUID);
    print_guid("H264_PROFILE_HIGH", &NV_ENC_H264_PROFILE_HIGH_GUID);
    print_guid("H264_PROFILE_BASELINE", &NV_ENC_H264_PROFILE_BASELINE_GUID);

    /* The function list: one pointer per call. */
    SIZE(NV_ENCODE_API_FUNCTION_LIST);
    OFF("FN_VERSION", NV_ENCODE_API_FUNCTION_LIST, version);
    OFF("FN_OPEN_SESSION_EX", NV_ENCODE_API_FUNCTION_LIST, nvEncOpenEncodeSessionEx);
    OFF("FN_GET_ENCODE_GUID_COUNT", NV_ENCODE_API_FUNCTION_LIST, nvEncGetEncodeGUIDCount);
    OFF("FN_GET_ENCODE_GUIDS", NV_ENCODE_API_FUNCTION_LIST, nvEncGetEncodeGUIDs);
    OFF("FN_GET_PRESET_CONFIG_EX", NV_ENCODE_API_FUNCTION_LIST, nvEncGetEncodePresetConfigEx);
    OFF("FN_INITIALIZE_ENCODER", NV_ENCODE_API_FUNCTION_LIST, nvEncInitializeEncoder);
    OFF("FN_CREATE_BITSTREAM_BUFFER", NV_ENCODE_API_FUNCTION_LIST, nvEncCreateBitstreamBuffer);
    OFF("FN_DESTROY_BITSTREAM_BUFFER", NV_ENCODE_API_FUNCTION_LIST, nvEncDestroyBitstreamBuffer);
    OFF("FN_REGISTER_RESOURCE", NV_ENCODE_API_FUNCTION_LIST, nvEncRegisterResource);
    OFF("FN_UNREGISTER_RESOURCE", NV_ENCODE_API_FUNCTION_LIST, nvEncUnregisterResource);
    OFF("FN_MAP_INPUT_RESOURCE", NV_ENCODE_API_FUNCTION_LIST, nvEncMapInputResource);
    OFF("FN_UNMAP_INPUT_RESOURCE", NV_ENCODE_API_FUNCTION_LIST, nvEncUnmapInputResource);
    OFF("FN_ENCODE_PICTURE", NV_ENCODE_API_FUNCTION_LIST, nvEncEncodePicture);
    OFF("FN_LOCK_BITSTREAM", NV_ENCODE_API_FUNCTION_LIST, nvEncLockBitstream);
    OFF("FN_UNLOCK_BITSTREAM", NV_ENCODE_API_FUNCTION_LIST, nvEncUnlockBitstream);
    OFF("FN_RECONFIGURE_ENCODER", NV_ENCODE_API_FUNCTION_LIST, nvEncReconfigureEncoder);
    OFF("FN_DESTROY_ENCODER", NV_ENCODE_API_FUNCTION_LIST, nvEncDestroyEncoder);
    OFF("FN_GET_LAST_ERROR_STRING", NV_ENCODE_API_FUNCTION_LIST, nvEncGetLastErrorString);

    /* Opening a session. */
    SIZE(NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS);
    OFF("OPEN_VERSION", NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, version);
    OFF("OPEN_DEVICE_TYPE", NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, deviceType);
    OFF("OPEN_DEVICE", NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, device);
    OFF("OPEN_API_VERSION", NV_ENC_OPEN_ENCODE_SESSION_EX_PARAMS, apiVersion);

    /* The preset's settings, and the settings structure inside it. */
    SIZE(NV_ENC_PRESET_CONFIG);
    OFF("PRESET_VERSION", NV_ENC_PRESET_CONFIG, version);
    OFF("PRESET_CONFIG", NV_ENC_PRESET_CONFIG, presetCfg);
    SIZE(NV_ENC_CONFIG);
    OFF("CONFIG_VERSION", NV_ENC_CONFIG, version);
    OFF("CONFIG_PROFILE_GUID", NV_ENC_CONFIG, profileGUID);
    OFF("CONFIG_GOP_LENGTH", NV_ENC_CONFIG, gopLength);
    OFF("CONFIG_FRAME_INTERVAL_P", NV_ENC_CONFIG, frameIntervalP);
    OFF("CONFIG_RC_VERSION", NV_ENC_CONFIG, rcParams.version);
    OFF("CONFIG_RC_MODE", NV_ENC_CONFIG, rcParams.rateControlMode);
    OFF("CONFIG_RC_AVERAGE_BITRATE", NV_ENC_CONFIG, rcParams.averageBitRate);
    OFF("CONFIG_RC_MAX_BITRATE", NV_ENC_CONFIG, rcParams.maxBitRate);
    OFF("CONFIG_RC_VBV_BUFFER_SIZE", NV_ENC_CONFIG, rcParams.vbvBufferSize);
    OFF("CONFIG_RC_VBV_INITIAL_DELAY", NV_ENC_CONFIG, rcParams.vbvInitialDelay);
    OFF("CONFIG_RC_MULTI_PASS", NV_ENC_CONFIG, rcParams.multiPass);
    FLAG("CONFIG_RC_ENABLE_AQ", NV_ENC_CONFIG, rcParams.enableAQ);
    FLAG("CONFIG_RC_ENABLE_LOOKAHEAD", NV_ENC_CONFIG, rcParams.enableLookahead);
    FLAG("CONFIG_RC_ZERO_REORDER_DELAY", NV_ENC_CONFIG, rcParams.zeroReorderDelay);
    OFF("CONFIG_H264_LEVEL", NV_ENC_CONFIG, encodeCodecConfig.h264Config.level);
    OFF("CONFIG_H264_IDR_PERIOD", NV_ENC_CONFIG, encodeCodecConfig.h264Config.idrPeriod);
    FLAG("CONFIG_H264_REPEAT_SPSPPS", NV_ENC_CONFIG, encodeCodecConfig.h264Config.repeatSPSPPS);
    FLAG("CONFIG_H264_OUTPUT_AUD", NV_ENC_CONFIG, encodeCodecConfig.h264Config.outputAUD);
    FLAG("CONFIG_H264_DISABLE_SPSPPS", NV_ENC_CONFIG, encodeCodecConfig.h264Config.disableSPSPPS);
    OFF("CONFIG_H264_VUI_SIGNAL_TYPE_PRESENT", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.videoSignalTypePresentFlag);
    OFF("CONFIG_H264_VUI_VIDEO_FORMAT", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.videoFormat);
    OFF("CONFIG_H264_VUI_FULL_RANGE", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.videoFullRangeFlag);
    OFF("CONFIG_H264_VUI_COLOUR_DESCRIPTION_PRESENT", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.colourDescriptionPresentFlag);
    OFF("CONFIG_H264_VUI_COLOUR_PRIMARIES", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.colourPrimaries);
    OFF("CONFIG_H264_VUI_TRANSFER", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.transferCharacteristics);
    OFF("CONFIG_H264_VUI_COLOUR_MATRIX", NV_ENC_CONFIG, encodeCodecConfig.h264Config.h264VUIParameters.colourMatrix);

    /* Starting and reconfiguring the encoder. */
    SIZE(NV_ENC_INITIALIZE_PARAMS);
    OFF("INIT_VERSION", NV_ENC_INITIALIZE_PARAMS, version);
    OFF("INIT_ENCODE_GUID", NV_ENC_INITIALIZE_PARAMS, encodeGUID);
    OFF("INIT_PRESET_GUID", NV_ENC_INITIALIZE_PARAMS, presetGUID);
    OFF("INIT_ENCODE_WIDTH", NV_ENC_INITIALIZE_PARAMS, encodeWidth);
    OFF("INIT_ENCODE_HEIGHT", NV_ENC_INITIALIZE_PARAMS, encodeHeight);
    OFF("INIT_DAR_WIDTH", NV_ENC_INITIALIZE_PARAMS, darWidth);
    OFF("INIT_DAR_HEIGHT", NV_ENC_INITIALIZE_PARAMS, darHeight);
    OFF("INIT_FRAME_RATE_NUM", NV_ENC_INITIALIZE_PARAMS, frameRateNum);
    OFF("INIT_FRAME_RATE_DEN", NV_ENC_INITIALIZE_PARAMS, frameRateDen);
    OFF("INIT_ENABLE_ENCODE_ASYNC", NV_ENC_INITIALIZE_PARAMS, enableEncodeAsync);
    OFF("INIT_ENABLE_PTD", NV_ENC_INITIALIZE_PARAMS, enablePTD);
    OFF("INIT_ENCODE_CONFIG", NV_ENC_INITIALIZE_PARAMS, encodeConfig);
    OFF("INIT_MAX_ENCODE_WIDTH", NV_ENC_INITIALIZE_PARAMS, maxEncodeWidth);
    OFF("INIT_MAX_ENCODE_HEIGHT", NV_ENC_INITIALIZE_PARAMS, maxEncodeHeight);
    OFF("INIT_TUNING_INFO", NV_ENC_INITIALIZE_PARAMS, tuningInfo);
    SIZE(NV_ENC_RECONFIGURE_PARAMS);
    OFF("RECONFIGURE_VERSION", NV_ENC_RECONFIGURE_PARAMS, version);
    OFF("RECONFIGURE_INIT_PARAMS", NV_ENC_RECONFIGURE_PARAMS, reInitEncodeParams);
    FLAG("RECONFIGURE_RESET_ENCODER", NV_ENC_RECONFIGURE_PARAMS, resetEncoder);
    FLAG("RECONFIGURE_FORCE_IDR", NV_ENC_RECONFIGURE_PARAMS, forceIDR);

    /* Buffers and frames. */
    SIZE(NV_ENC_CREATE_BITSTREAM_BUFFER);
    OFF("BITSTREAM_VERSION", NV_ENC_CREATE_BITSTREAM_BUFFER, version);
    OFF("BITSTREAM_BUFFER", NV_ENC_CREATE_BITSTREAM_BUFFER, bitstreamBuffer);
    SIZE(NV_ENC_REGISTER_RESOURCE);
    OFF("REGISTER_VERSION", NV_ENC_REGISTER_RESOURCE, version);
    OFF("REGISTER_RESOURCE_TYPE", NV_ENC_REGISTER_RESOURCE, resourceType);
    OFF("REGISTER_WIDTH", NV_ENC_REGISTER_RESOURCE, width);
    OFF("REGISTER_HEIGHT", NV_ENC_REGISTER_RESOURCE, height);
    OFF("REGISTER_PITCH", NV_ENC_REGISTER_RESOURCE, pitch);
    OFF("REGISTER_RESOURCE_TO_REGISTER", NV_ENC_REGISTER_RESOURCE, resourceToRegister);
    OFF("REGISTER_REGISTERED_RESOURCE", NV_ENC_REGISTER_RESOURCE, registeredResource);
    OFF("REGISTER_BUFFER_FORMAT", NV_ENC_REGISTER_RESOURCE, bufferFormat);
    OFF("REGISTER_BUFFER_USAGE", NV_ENC_REGISTER_RESOURCE, bufferUsage);
    SIZE(NV_ENC_MAP_INPUT_RESOURCE);
    OFF("MAP_VERSION", NV_ENC_MAP_INPUT_RESOURCE, version);
    OFF("MAP_REGISTERED_RESOURCE", NV_ENC_MAP_INPUT_RESOURCE, registeredResource);
    OFF("MAP_MAPPED_RESOURCE", NV_ENC_MAP_INPUT_RESOURCE, mappedResource);
    OFF("MAP_MAPPED_BUFFER_FORMAT", NV_ENC_MAP_INPUT_RESOURCE, mappedBufferFmt);
    SIZE(NV_ENC_PIC_PARAMS);
    OFF("PIC_VERSION", NV_ENC_PIC_PARAMS, version);
    OFF("PIC_INPUT_WIDTH", NV_ENC_PIC_PARAMS, inputWidth);
    OFF("PIC_INPUT_HEIGHT", NV_ENC_PIC_PARAMS, inputHeight);
    OFF("PIC_INPUT_PITCH", NV_ENC_PIC_PARAMS, inputPitch);
    OFF("PIC_ENCODE_PIC_FLAGS", NV_ENC_PIC_PARAMS, encodePicFlags);
    OFF("PIC_INPUT_TIME_STAMP", NV_ENC_PIC_PARAMS, inputTimeStamp);
    OFF("PIC_INPUT_BUFFER", NV_ENC_PIC_PARAMS, inputBuffer);
    OFF("PIC_OUTPUT_BITSTREAM", NV_ENC_PIC_PARAMS, outputBitstream);
    OFF("PIC_BUFFER_FORMAT", NV_ENC_PIC_PARAMS, bufferFmt);
    OFF("PIC_PICTURE_STRUCT", NV_ENC_PIC_PARAMS, pictureStruct);
    SIZE(NV_ENC_LOCK_BITSTREAM);
    OFF("LOCK_VERSION", NV_ENC_LOCK_BITSTREAM, version);
    OFF("LOCK_OUTPUT_BITSTREAM", NV_ENC_LOCK_BITSTREAM, outputBitstream);
    OFF("LOCK_SIZE_IN_BYTES", NV_ENC_LOCK_BITSTREAM, bitstreamSizeInBytes);
    OFF("LOCK_BUFFER_PTR", NV_ENC_LOCK_BITSTREAM, bitstreamBufferPtr);
    OFF("LOCK_PICTURE_TYPE", NV_ENC_LOCK_BITSTREAM, pictureType);
    FLAG("LOCK_DO_NOT_WAIT", NV_ENC_LOCK_BITSTREAM, doNotWait);
    return 0;
}
