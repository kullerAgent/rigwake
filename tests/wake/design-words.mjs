// The designs' words and numbers, read from design-words.md beside this file: one design's lines,
// by its heading there. A heading that is not there throws, so no check passes on an empty text.
import { readFileSync } from 'node:fs';

const PAPER = readFileSync(new URL('./design-words.md', import.meta.url), 'utf8').replace(/\r\n/g, '\n');
const PARTS = new Map(
  [...PAPER.matchAll(/^## (.+)\n\n```\n([\s\S]*?\n)```$/gm)].map(([, heading, lines]) => [heading, lines]),
);

export const headings = [...PARTS.keys()];
export function designWords(heading) {
  const lines = PARTS.get(heading);
  if (!lines) throw new Error(`design-words.md has no part "${heading}"`);
  return lines;
}
