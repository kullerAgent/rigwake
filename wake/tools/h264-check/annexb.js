// Reads raw H.264 byte streams ("Annex B"): NAL units separated by 00 00 01 start codes.
// Pure, so it is tested with node --test.

const SLICE = 1;
const IDR = 5;
const SEI = 6;
const SPS = 7;
const PPS = 8;
const AUD = 9;

/**
 * Every NAL unit in the stream: `at` is where its start code begins, `start` and `end`
 * bound its own bytes, `type` is its nal_unit_type.
 */
export function scanNals(bytes) {
  const found = [];
  for (let i = 0; i + 2 < bytes.length; i += 1) {
    if (bytes[i] !== 0 || bytes[i + 1] !== 0 || bytes[i + 2] !== 1) continue;
    found.push({ at: i > 0 && bytes[i - 1] === 0 ? i - 1 : i, start: i + 3 });
    i += 2;
  }
  const nals = [];
  found.forEach((nal, n) => {
    let end = n + 1 < found.length ? found[n + 1].at : bytes.length;
    while (end > nal.start && bytes[end - 1] === 0) end -= 1; // Zeros before the next start code.
    if (end > nal.start) nals.push({ at: nal.at, start: nal.start, end, type: bytes[nal.start] & 0x1f });
  });
  return nals;
}

/**
 * The stream cut into access units (one coded picture each), start codes included.
 * `key` is true when the unit holds an IDR slice.
 */
export function accessUnits(bytes) {
  const units = [];
  let from = -1;
  let hasSlice = false;
  let key = false;
  const close = (to) => {
    if (from >= 0 && hasSlice) units.push({ data: bytes.subarray(from, to), key });
  };
  for (const nal of scanNals(bytes)) {
    const slice = nal.type === SLICE || nal.type === IDR;
    // A slice header starts with first_mb_in_slice. In a picture's first slice it is 0,
    // which is coded as a single 1 bit.
    const firstSlice = slice && nal.end > nal.start + 1 && (bytes[nal.start + 1] & 0x80) !== 0;
    const opener = firstSlice || nal.type === AUD || nal.type === SEI || nal.type === SPS || nal.type === PPS;
    if (from < 0 || (hasSlice && opener)) {
      close(nal.at);
      from = nal.at;
      hasSlice = false;
      key = false;
    }
    if (slice) {
      hasSlice = true;
      if (nal.type === IDR) key = true;
    }
  }
  close(bytes.length);
  return units;
}

/** WebCodecs' codec string, from the first SPS: "avc1." plus profile, flags and level in hex. */
export function codecString(bytes) {
  const sps = scanNals(bytes).find((nal) => nal.type === SPS && nal.end - nal.start >= 4);
  if (!sps) return null;
  const hex = (byte) => byte.toString(16).padStart(2, '0');
  return `avc1.${hex(bytes[sps.start + 1])}${hex(bytes[sps.start + 2])}${hex(bytes[sps.start + 3])}`;
}
