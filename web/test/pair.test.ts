/** The compiled machine, as the page uses it. Needs `npm run machine` first. */

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { Pair } from '../src/pair.ts';

const machine = readFileSync(new URL('../../target/wasm32-unknown-unknown/wasm/web.wasm', import.meta.url));
const MS = 1e6;

test('two landings, and a flip in one of them', async () => {
    const pair = await Pair.load(machine);
    assert.equal(pair.regions.length, 13);
    assert.equal(pair.bytes, 7168);
    pair.start(2, false, false);
    pair.advance(1000 * MS);
    assert.equal(pair.time, 1000 * MS);
    assert.ok(pair.same());
    const before = pair.look();
    assert.deepEqual(before.hit, before.twin);
    assert.ok(before.touched.some((how) => how & 1) && before.touched.some((how) => how & 2));

    const pc = 256 + 128 + 3; // the highest byte of the pc of the task for the attitude
    assert.ok(pair.nextAccess(pc)?.reads);
    assert.ok(pair.flip(pc, 6));
    assert.ok(!pair.same());
    const after = pair.look();
    assert.equal((after.memory[pc] ?? 0) ^ (after.twinMemory[pc] ?? 0), 64);
    let fate = pair.lookAhead('hit', 1000);
    while (fate.outcome === 'flying') fate = pair.lookAhead('hit', 1000);
    assert.equal(fate.outcome, 'crashed');

    pair.advance(200_000 * MS);
    const end = pair.look();
    assert.equal(end.hit.outcome, 'crashed');
    assert.equal(end.hit.x, fate.x);
    assert.equal(end.twin.outcome, 'landed');
    assert.equal(end.hit.faults[2], 1);

    pair.start(2, false, false);
    assert.equal(pair.time, 0);
    assert.ok(pair.same());
});
