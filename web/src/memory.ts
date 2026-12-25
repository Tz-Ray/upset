/** Draws every bit as one pixel, and finds the bit under a pointer. */

import type { Region } from './pair.ts';

/** Red, green, blue on the dark ground that this has in both colour schemes */
const ZERO = [30, 33, 39] as const;
const ONE = [84, 92, 105] as const;
const READ = [66, 150, 250] as const;
const DIFFERS = [255, 138, 61] as const;
const CURSOR = [255, 255, 255] as const;

/** Words in a row */
const wide = (region: Region): number => (region.kind === 'registers' ? 1 : region.kind === 'board' ? 2 : 4);
export const columns = (region: Region): number => wide(region) * 32;
export const rows = (region: Region): number => (region.size * 8) / columns(region);

/** Bit 31 of a word is on the left, as one writes numbers. */
export function toBit(region: Region, column: number, row: number): { offset: number; bit: number } {
    const word = row * wide(region) + Math.floor(column / 32);
    const bit = 31 - (column % 32);
    return { offset: word * 4 + (bit >> 3), bit: bit & 7 };
}

export function toCell(region: Region, offset: number, bit: number): { column: number; row: number } {
    const word = offset >> 2;
    return { column: (word % wide(region)) * 32 + 31 - ((offset & 3) * 8 + bit), row: Math.floor(word / wide(region)) };
}

export interface Place {
    readonly byte: number;
    readonly bit: number;
}

type Part = Pick<BitMap, 'first' | 'region'>;
export const holds = (map: Part, cursor: Place | undefined): cursor is Place => cursor !== undefined && cursor.byte >= map.first && cursor.byte < map.first + map.region.size;

/** Where the keys are in a map: at the cursor if that is in there, or else at the first bit */
export const keyed = (map: Part, cursor: Place | undefined): Place => (holds(map, cursor) ? cursor : { byte: map.first, bit: 7 });

export class BitMap {
    readonly canvas: HTMLCanvasElement;
    readonly region: Region;
    /** The number of its first byte */
    readonly first: number;
    readonly #context: CanvasRenderingContext2D;
    readonly #image: ImageData;
    /** How long ago each byte was read, from 1 to 0 */
    readonly #glow: Float32Array;

    constructor(region: Region, first: number, label: string) {
        this.region = region;
        this.first = first;
        this.canvas = document.createElement('canvas');
        this.canvas.width = columns(region);
        this.canvas.height = rows(region);
        this.canvas.tabIndex = 0;
        this.canvas.setAttribute('role', 'application');
        this.canvas.setAttribute('aria-label', `${label}: ${region.size * 8} bits. Arrow keys choose one, Enter flips it.`);
        const context = this.canvas.getContext('2d');
        if (!context) throw new Error('this browser cannot draw');
        this.#context = context;
        this.#image = context.createImageData(this.canvas.width, this.canvas.height);
        this.#image.data.fill(255);
        this.#glow = new Float32Array(region.size);
    }

    /** `fade`: what is left of the glow since the last time. Returns how many bits differ. */
    draw(memory: Uint8Array, twin: Uint8Array, touched: Uint8Array, fade: number, cursor: Place | undefined): number {
        const { region, first } = this;
        const data = this.#image.data, words = wide(region);
        const orange: number[] = [];
        for (let offset = 0; offset < region.size; offset++) {
            const byte = first + offset;
            const value = memory[byte] ?? 0, other = value ^ (twin[byte] ?? 0);
            const glow = (this.#glow[offset] = (touched[byte] ?? 0) & 1 ? 1 : (this.#glow[offset] ?? 0) * fade) * 0.7;
            const word = offset >> 2, row = Math.floor(word / words), right = (word % words) * 32 + 31 - (offset & 3) * 8;
            for (let bit = 0; bit < 8; bit++) {
                const at = 4 * (row * words * 32 + right - bit);
                const base = (value >> bit) & 1 ? ONE : ZERO;
                if ((other >> bit) & 1) {
                    orange.push(at);
                    [data[at], data[at + 1], data[at + 2]] = DIFFERS;
                } else {
                    for (let c = 0; c < 3; c++) data[at + c] = (base[c] ?? 0) + ((READ[c] ?? 0) - (base[c] ?? 0)) * glow;
                }
            }
        }
        // A few single bits would be easy to overlook, so they get an edge.
        if (orange.length < 100) for (const at of orange) this.#edge(at, DIFFERS);
        if (holds(this, cursor)) {
            const { column, row } = toCell(region, cursor.byte - first, cursor.bit);
            this.#edge(4 * (row * words * 32 + column), CURSOR);
        }
        this.#context.putImageData(this.#image, 0, 0);
        return orange.length;
    }

    /** Tints what is around a pixel. */
    #edge(at: number, colour: readonly [number, number, number]): void {
        const { width, height, data } = this.#image;
        const column = (at / 4) % width, row = Math.floor(at / 4 / width);
        for (let y = Math.max(0, row - 1); y <= Math.min(height - 1, row + 1); y++) {
            for (let x = Math.max(0, column - 1); x <= Math.min(width - 1, column + 1); x++) {
                const near = 4 * (y * width + x);
                if (near !== at) for (let c = 0; c < 3; c++) data[near + c] = ((data[near + c] ?? 0) + (colour[c] ?? 0)) / 2;
            }
        }
    }

    /** The bit at a place on the screen */
    at(x: number, y: number): Place {
        const box = this.canvas.getBoundingClientRect();
        const within = (share: number, count: number): number => Math.min(count - 1, Math.max(0, Math.floor(share * count)));
        const { offset, bit } = toBit(this.region, within((x - box.left) / box.width, this.canvas.width), within((y - box.top) / box.height, this.canvas.height));
        return { byte: this.first + offset, bit };
    }

    /** From one bit to another one, or nothing at the border */
    move(from: Place, right: number, down: number): Place {
        const { column, row } = toCell(this.region, from.byte - this.first, from.bit);
        const c = Math.min(this.canvas.width - 1, Math.max(0, column + right)), r = Math.min(this.canvas.height - 1, Math.max(0, row + down));
        const { offset, bit } = toBit(this.region, c, r);
        return { byte: this.first + offset, bit };
    }
}
