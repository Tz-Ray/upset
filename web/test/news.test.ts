/** What the page tells, pure functions and with the compiled machine. Needs `npm run machine` first. */

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { test } from 'node:test';
import { holds, keyed } from '../src/memory.ts';
import { type End, type Situation, afterFlip, foretell, listed, news } from '../src/news.ts';
import { Pair } from '../src/pair.ts';

const machine = readFileSync(new URL('../../target/wasm32-unknown-unknown/wasm/web.wasm', import.meta.url));
const MS = 1e6;
/** Bytes of saved registers: 32 words for each task, after the 256 bytes of the board */
const register = (task: number, number: number): number => 256 + 128 * (task - 1) + 4 * number;
const [SUPERVISOR, ATTITUDE] = [1, 2], PC = 0, A6 = 16;

/** Flies on for a while, a picture every `step`, and collects what the list gets. */
function watch(pair: Pair, before: ReturnType<typeof listed>, step: number, enough: (lines: string[]) => boolean): { lines: string[]; times: number[] } {
    const lines: string[] = [], times: number[] = [];
    let told = before;
    while (!enough(lines) && pair.time < 60_000 * MS) {
        pair.advance(step);
        const next = news(told, pair.look().hit, pair.time);
        told = next.listed;
        for (const { time, what } of next.lines) {
            lines.push(what);
            times.push(time);
        }
    }
    return { lines, times };
}

test('the crash is in the list when it happens, and once', async () => {
    const pair = await Pair.load(machine);
    pair.start(1, false, false, false);
    pair.advance(250 * MS);
    assert.ok(pair.flip(register(ATTITUDE, PC) + 3, 7));
    const { lines, times } = watch(pair, listed(pair.look().hit), 500 * MS, (all) => all.some((line) => line.startsWith('Crashed')));
    assert.deepEqual(lines, ['The supervisor says that attitude reached where it may not.', 'Crashed at 110.0 m/s.']);
    const now = pair.look();
    assert.equal(now.twin.outcome, 'flying');
    assert.ok(now.twin.y > 400, 'the twin is still high up');
    assert.equal(times[1], now.hit.milliseconds * MS, 'the time of the crash');
    assert.ok((times[1] ?? 0) < pair.time, 'and not of the picture that shows it first');

    const later = news(listed(now.hit), now.hit, pair.time + 1000 * MS);
    assert.deepEqual(later.lines, []);
    // Going back to before the crash forgets it, and it can happen again.
    pair.back(1000 * MS);
    assert.equal(listed(pair.look().hit).ended, false);
});

test('a supervisor that was hit is quoted, and only once', async () => {
    const pair = await Pair.load(machine);
    pair.start(1, false, false, false);
    pair.advance(600 * MS);
    assert.ok(pair.flip(register(SUPERVISOR, A6), 2)); // from now on it counts its rounds as failures of the world
    const until = pair.time + 200 * MS;
    const { lines } = watch(pair, afterFlip(listed(pair.look().hit)), MS, () => pair.time >= until);
    assert.ok((pair.look().hit.faults[0] ?? 0) > 10, 'it counts and counts');
    assert.deepEqual(lines, ['The supervisor says that world reached where it may not.']);
    const { hit, twin } = pair.look();
    assert.deepEqual([hit.y, hit.vy], [twin.y, twin.vy], 'and the world goes on');
});

test('failures of a task are told again after a flip that is in the list, or after a while', () => {
    const craft = (faults: number) => ({ x: 0, y: 9, vx: 0, vy: 0, tilt: 0, thrust: 0, milliseconds: 0, outcome: 'flying' as const, faults: [0, 0, faults], stuck: [0, 0, 0] });
    let told = listed(craft(0));
    const count = (faults: number, time: number): number => {
        const next = news(told, craft(faults), time * MS);
        told = next.listed;
        return next.lines.length;
    };
    assert.deepEqual([count(1, 100), count(1, 200), count(2, 300), count(3, 1200)], [1, 0, 0, 0]);
    told = afterFlip(told);
    assert.equal(count(4, 1210), 1);
    assert.equal(count(5, 2300), 1);
});

test('how it ends is said when it is known, and not promised before', () => {
    const flying: End = { outcome: 'flying', x: 0 }, crashed: End = { outcome: 'crashed', x: -150 }, landed: End = { outcome: 'landed', x: 0.5 };
    const say = (what: Partial<Situation>): string => foretell({ hit: flying, different: true, flips: 1, rate: 0, known: undefined, landing: undefined, ...what });
    assert.equal(say({ different: false, flips: 0 }), 'Both are the same, down to the last bit.');
    assert.equal(say({ different: false }), 'Both are the same again, down to the last bit. It lands like its twin.');
    assert.equal(say({}), 'They are different. Flying ahead to see how it ends…');
    assert.equal(say({ known: crashed }), 'Seen ahead of time: it crashes.');
    assert.equal(say({ known: landed, landing: { outcome: 'landed', x: 0.47 } }), 'Seen ahead of time: it lands, 3 cm from its twin.');
    // While more flips are coming, nobody knows.
    assert.equal(say({ rate: 1 }), '1 bit flipped so far. How this ends depends on where the next ones hit.');
    assert.equal(say({ rate: 1, known: landed }), '1 bit flipped so far. How this ends depends on where the next ones hit.');
    assert.equal(say({ rate: 1, different: false }), 'Both are the same again, down to the last bit, until the next flip.');
    // When it is down, everybody does, also if the twin still flies.
    assert.equal(say({ rate: 100, flips: 1766, hit: crashed }), 'It crashes.');
    assert.equal(say({ rate: 100, hit: landed, landing: { outcome: 'landed', x: 0.47 } }), 'It lands, 3 cm from its twin.');
    assert.equal(say({ rate: 1, different: false, hit: landed }), 'Both are the same again, down to the last bit. It lands like its twin.');
});

test('the keys are at the bit that the page names', () => {
    const region = { task: 'attitude', kind: 'registers', size: 128 } as const;
    const map = { first: register(ATTITUDE, 0), region };
    const elsewhere = { byte: register(SUPERVISOR, 3), bit: 7 }, inside = { byte: map.first + 127, bit: 0 };
    assert.deepEqual(keyed(map, undefined), { byte: map.first, bit: 7 });
    assert.deepEqual(keyed(map, elsewhere), { byte: map.first, bit: 7 });
    assert.equal(keyed(map, inside), inside);
    assert.deepEqual([undefined, elsewhere, { byte: map.first + 128, bit: 0 }, inside].map((place) => holds(map, place)), [false, false, false, true]);
});
