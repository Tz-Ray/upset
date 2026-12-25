import assert from 'node:assert/strict';
import { test } from 'node:test';
import { columns, rows, toBit, toCell } from '../src/memory.ts';
import { describe, distance, duration, find, tilt } from '../src/names.ts';
import type { Region } from '../src/pair.ts';

const regions: Region[] = [
    { task: 'board', kind: 'board', size: 256 },
    { task: 'attitude', kind: 'registers', size: 128 },
    { task: 'attitude', kind: 'memory', size: 1024 },
];

test('bits have names', () => {
    const name = (byte: number, bit: number): string => describe(find(regions, byte, bit));
    assert.equal(name(0, 0), 'Bit 0 of the board, which copy of the state is the newest');
    assert.equal(name(32 + 5, 7), 'Bit 15 of the board, state, second copy: height');
    assert.equal(name(84, 0), 'Bit 0 of the board, command, second copy: checksum');
    assert.equal(name(88 + 16 * 2, 0), 'Bit 0 of the board, attitude: rounds');
    assert.equal(name(204, 0), 'Bit 0 of the board, the map that science makes');
    assert.equal(name(208, 0), 'Bit 0 of the board, not used');
    assert.equal(name(256 + 3, 7), 'Bit 31 of pc, a register of attitude');
    assert.equal(name(256 + 127, 7), 'Bit 31 of t6, a register of attitude');
    assert.equal(name(384 + 1023, 0), 'Bit 24 of the word at 1020 in the memory of attitude');
    assert.throws(() => name(1408, 0), RangeError);
});

test('weights have names too, but only if the network flies', () => {
    const guidance: Region[] = [{ task: 'guidance', kind: 'memory', size: 1024 }];
    const weights = Int8Array.from({ length: 66 }, (_, i) => i - 30);
    assert.equal(describe(find(guidance, 944, 7), weights), 'Bit 7 of a weight: how much neuron 1 heeds how far it is off the site, now −30, flipped 98');
    assert.equal(describe(find(guidance, 944 + 11, 0), weights), 'Bit 0 of a weight: what neuron 2 does by itself, now −19, flipped −20');
    assert.equal(describe(find(guidance, 944 + 48, 1), weights), 'Bit 1 of a weight: how much neuron 1 counts in braking, now 18, flipped 16');
    assert.equal(describe(find(guidance, 944 + 65, 0), weights), 'Bit 0 of a weight: which way it leans if all neurons are silent, now 35, flipped 34');
    assert.equal(describe(find(guidance, 944, 7)), 'Bit 7 of the word at 944 in the memory of guidance');
    assert.equal(describe(find(guidance, 944 + 66, 0), weights), 'Bit 16 of the word at 1008 in the memory of guidance');
});

test('every bit has one place, and every place one bit', () => {
    for (const region of regions) {
        const seen = new Set<string>();
        for (let offset = 0; offset < region.size; offset++) {
            for (let bit = 0; bit < 8; bit++) {
                const cell = toCell(region, offset, bit);
                assert.ok(cell.column >= 0 && cell.column < columns(region) && cell.row >= 0 && cell.row < rows(region));
                assert.deepEqual(toBit(region, cell.column, cell.row), { offset, bit });
                seen.add(`${cell.column} ${cell.row}`);
            }
        }
        assert.equal(seen.size, region.size * 8);
    }
    assert.deepEqual(toCell(regions[1] as Region, 3, 7), { column: 0, row: 0 }, 'bit 31 is on the left');
});

test('numbers for people', () => {
    assert.deepEqual([64, 90_000, 3_210_000, 88_000_000, 14_000_000_000].map(duration), ['1 µs', '90 µs', '3.2 ms', '88 ms', '14.0 s']);
    assert.deepEqual([0.0001, -0.004, 0.52, 3.14, 251.7].map(distance), ['less than a millimetre', '4 mm', '52 cm', '3.1 m', '252 m']);
    assert.deepEqual([0, -1e-6, 0.5, -3, -50].map(tilt), ['0.0°', '0.0°', '28.6°', '-171.9°', '15.2°']);
});
