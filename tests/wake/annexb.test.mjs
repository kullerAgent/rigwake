import { test } from 'node:test';
import assert from 'node:assert/strict';
import { scanNals, accessUnits, codecString } from '../../wake/tools/h264-check/annexb.js';

const SC3 = [0, 0, 1];
const SC4 = [0, 0, 0, 1];
const SPS = [0x67, 0x64, 0x00, 0x33, 0xac]; // High profile, level 5.1
const PPS = [0x68, 0xee, 0x3c, 0x80];
const SEI = [0x06, 0x05, 0x01, 0x80];
const AUD = [0x09, 0xf0];
const IDR = [0x65, 0x88, 0x84, 0x21];       // first_mb_in_slice = 0
const P = [0x41, 0x9a, 0x21, 0x4c];         // first_mb_in_slice = 0
const P_MORE = [0x41, 0x1a, 0x21];          // a later slice of the same picture
const stream = (...parts) => new Uint8Array(parts.flat());

test('scanNals finds each unit behind 3- and 4-byte start codes', () => {
  const bytes = stream(SC4, SPS, SC3, PPS, SC4, IDR, [0, 0], SC3, P);
  const nals = scanNals(bytes);
  assert.deepEqual(nals.map((nal) => nal.type), [7, 8, 5, 1]);
  assert.deepEqual(nals.map((nal) => nal.at), [0, 9, 16, 25]); // The last code counts one zero before it as its own.
  assert.deepEqual(Array.from(bytes.subarray(nals[2].start, nals[2].end)), IDR); // No trailing zeros.
  assert.deepEqual(scanNals(new Uint8Array(0)), []);
  assert.deepEqual(scanNals(stream([1, 2, 3, 4])), []);
});

test('accessUnits cuts one unit per picture and marks key frames', () => {
  const bytes = stream(SC4, SPS, SC4, PPS, SC4, IDR, SC4, P, SC3, P_MORE, SC4, P);
  const units = accessUnits(bytes);
  assert.deepEqual(units.map((unit) => unit.key), [true, false, false]);
  assert.deepEqual(Array.from(units[0].data), [SC4, SPS, SC4, PPS, SC4, IDR].flat());
  assert.deepEqual(Array.from(units[1].data), [SC4, P, SC3, P_MORE].flat());
  assert.deepEqual(Array.from(units[2].data), [SC4, P].flat());
  assert.equal(units.reduce((sum, unit) => sum + unit.data.length, 0), bytes.length);
});

test('a delimiter, parameter set or SEI after a slice starts the next unit', () => {
  const withAud = accessUnits(stream(SC4, AUD, SC4, P, SC4, AUD, SC4, P));
  assert.equal(withAud.length, 2);
  assert.deepEqual(Array.from(withAud[1].data), [SC4, AUD, SC4, P].flat());
  const withSei = accessUnits(stream(SC4, P, SC4, SEI, SC4, P));
  assert.deepEqual(withSei.map((unit) => unit.data.length), [SC4.length + P.length, 2 * SC4.length + SEI.length + P.length]);
  const repeated = accessUnits(stream(SC4, SPS, SC4, PPS, SC4, IDR, SC4, SPS, SC4, PPS, SC4, IDR));
  assert.deepEqual(repeated.map((unit) => unit.key), [true, true]);
});

test('accessUnits drops a tail with no slice, and an empty stream', () => {
  assert.equal(accessUnits(stream(SC4, P, SC4, SPS, SC4, PPS)).length, 1);
  assert.deepEqual(accessUnits(new Uint8Array(0)), []);
});

test('codecString reads profile, flags and level from the first SPS', () => {
  assert.equal(codecString(stream(SC4, SPS, SC4, PPS, SC4, IDR)), 'avc1.640033');
  assert.equal(codecString(stream(SC4, [0x67, 0x42, 0xe0, 0x1f, 0x00, 0x01], SC4, P)), 'avc1.42e01f');
  assert.equal(codecString(stream(SC4, P)), null);
});
