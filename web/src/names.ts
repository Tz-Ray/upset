/** What a bit is for, in words. */

import { WEIGHTS, meaning } from './brain.ts';
import type { Region } from './pair.ts';

/** The place of the pc is that of x0, which is always 0. */
const REGISTERS = ['pc', 'ra', 'sp', 'gp', 'tp', 't0', 't1', 't2', 's0', 's1', 'a0', 'a1', 'a2', 'a3', 'a4', 'a5', 'a6', 'a7',
    's2', 's3', 's4', 's5', 's6', 's7', 's8', 's9', 's10', 's11', 't3', 't4', 't5', 't6'];
export const TASKS = ['world', 'supervisor', 'attitude', 'estimator', 'guidance', 'science', 'telemetry'];

/** struct board of demo/lander/flight.h, word by word */
const STATE = ['x', 'height', 'speed to the side', 'speed upwards', 'count of the radar', 'time', 'checksum'];
const COMMAND = ['thrust', 'tilt', 'checksum'];
const BOARD = [
    'which copy of the state is the newest',
    ...['first', 'second'].flatMap((copy) => STATE.map((f) => `state, ${copy} copy: ${f}`)),
    'which copy of the command is the newest',
    ...['first', 'second'].flatMap((copy) => COMMAND.map((f) => `command, ${copy} copy: ${f}`)),
    ...TASKS.flatMap((t) => ['rounds', 'rounds seen by the supervisor', 'time without a round', 'faults seen by the supervisor'].map((f) => `${t}: ${f}`)),
    'last round of the supervisor',
    'the map that science makes',
];

export interface Bit {
    readonly region: Region;
    /** Which one of `regions` that is */
    readonly index: number;
    /** From the start of the region */
    readonly offset: number;
    /** Within its word of 32 */
    readonly bit: number;
}

export function find(regions: readonly Region[], byte: number, bit: number): Bit {
    let offset = byte;
    for (const [index, region] of regions.entries()) {
        if (offset < region.size) return { region, index, offset, bit: (offset % 4) * 8 + bit };
        offset -= region.size;
    }
    throw new RangeError(`there is no byte ${byte}`);
}

/** `weights`: those of the network, if it is that which flies */
export function describe({ region, offset, bit }: Bit, weights?: Int8Array): string {
    const word = Math.floor(offset / 4);
    const value = region.task === 'guidance' && region.kind === 'memory' ? weights?.[offset - WEIGHTS.from] : undefined;
    if (value !== undefined) {
        const other = ((value ^ (1 << (bit % 8))) << 24) >> 24;
        return `Bit ${bit % 8} of a weight: ${meaning(offset - WEIGHTS.from)}, now ${value}, flipped ${other}`.replaceAll('-', '−');
    }
    switch (region.kind) {
        case 'registers': return `Bit ${bit} of ${REGISTERS[word]}, a register of ${region.task}`;
        case 'board': return `Bit ${bit} of the board, ${BOARD[word] ?? 'not used'}`;
        case 'memory': return `Bit ${bit} of the word at ${word * 4} in the memory of ${region.task}`;
    }
}

/** From 3 200 000 ns to "3.2 ms" */
export function duration(nanoseconds: number): string {
    const ms = nanoseconds / 1e6;
    if (ms < 0.1) return `${Math.max(1, Math.round(ms * 1000))} µs`;
    if (ms < 10) return `${ms.toFixed(1)} ms`;
    if (ms < 1000) return `${Math.round(ms)} ms`;
    return `${(ms / 1000).toFixed(1)} s`;
}

/** From radians, and without the whole turns of one that tumbles */
export function tilt(radians: number): string {
    const turns = radians / (2 * Math.PI);
    return `${((turns - Math.round(turns)) * 360).toFixed(1).replace(/^-(0\.0)$/, '$1')}°`;
}

export function distance(metres: number): string {
    const m = Math.abs(metres);
    if (m < 0.0005) return 'less than a millimetre';
    if (m < 0.01) return `${Math.round(m * 1000)} mm`;
    if (m < 1) return `${Math.round(m * 100)} cm`;
    return `${m.toFixed(m < 10 ? 1 : 0)} m`;
}
