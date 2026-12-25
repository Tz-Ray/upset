/** The two landings, which run in crates/web/src/lib.rs. */

export interface Region {
    readonly task: string;
    readonly kind: 'board' | 'registers' | 'memory';
    readonly size: number;
}

export const OUTCOMES = ['flying', 'landed', 'crashed', 'lost', 'panic'] as const;
export type Outcome = (typeof OUTCOMES)[number];

/** Metres, seconds, radians */
export interface Craft {
    readonly x: number;
    readonly y: number;
    readonly vx: number;
    readonly vy: number;
    readonly tilt: number;
    readonly thrust: number;
    /** Its own clock, which stops at the end */
    readonly milliseconds: number;
    readonly outcome: Outcome;
    /** How often each of the 7 tasks was stopped by the kernel, and how often it got stuck, as the supervisor counts */
    readonly faults: readonly number[];
    readonly stuck: readonly number[];
}

interface Machine {
    readonly memory: WebAssembly.Memory;
    contents(which: number): number;
    start(seed: number, network: number, restarts: number, renewals: number): void;
    advance(nanoseconds: number): void;
    back(nanoseconds: number): void;
    time(): number;
    flip(byte: number, bit: number): number;
    flips(): number;
    next_access(byte: number): number;
    same(): number;
    look_ahead(twin: number, milliseconds: number): number;
    ahead_x(): number;
    update(): void;
    numbers(which: number): number;
    regions(): number;
    regions_length(): number;
}

/** What happens to a byte next */
export interface Access {
    readonly nanoseconds: number;
    readonly reads: boolean;
}

export class Pair {
    readonly regions: readonly Region[];
    readonly bytes: number;
    readonly #wasm: Machine;

    private constructor(instance: WebAssembly.Instance) {
        this.#wasm = instance.exports as unknown as Machine;
        const at = this.#wasm.regions(), length = this.#wasm.regions_length();
        const text = new Uint8Array(this.#wasm.memory.buffer, at, length);
        this.regions = JSON.parse(new TextDecoder().decode(text)) as Region[];
        this.bytes = this.regions.reduce((sum, r) => sum + r.size, 0);
    }

    static async load(machine: BufferSource): Promise<Pair> {
        return new Pair((await WebAssembly.instantiate(machine)).instance);
    }

    /** `network`: eight neurons fly instead of formulas. */
    start(seed: number, network: boolean, restarts: boolean, renewals: boolean): void {
        this.#wasm.start(seed, Number(network), Number(restarts), Number(renewals));
    }

    /** Since the beginning, in nanoseconds */
    get time(): number {
        return this.#wasm.time();
    }

    advance(nanoseconds: number): void {
        this.#wasm.advance(nanoseconds);
    }

    back(nanoseconds: number): void {
        this.#wasm.back(nanoseconds);
    }

    /** Whether there was something to flip. */
    flip(byte: number, bit: number): boolean {
        return this.#wasm.flip(byte, bit) !== 0;
    }

    /** How many bits were flipped so far, without those that going back has undone */
    get flips(): number {
        return this.#wasm.flips();
    }

    /** What the program does with this byte next, if it does something within 300 ms. */
    nextAccess(byte: number): Access | undefined {
        const n = this.#wasm.next_access(byte);
        return n === 0 ? undefined : { nanoseconds: Math.abs(n), reads: n > 0 };
    }

    same(): boolean {
        return this.#wasm.same() !== 0;
    }

    /** A copy of one of the two flies ahead, a bit further with each call. */
    lookAhead(which: 'hit' | 'twin', milliseconds: number): { outcome: Outcome; x: number } {
        const outcome = OUTCOMES[this.#wasm.look_ahead(Number(which === 'twin'), milliseconds)] ?? 'panic';
        return { outcome, x: this.#wasm.ahead_x() };
    }

    /** The state of the two now. What was touched is counted from the last call on. */
    look(): { twin: Craft; hit: Craft; memory: Uint8Array; twinMemory: Uint8Array; touched: Uint8Array } {
        this.#wasm.update();
        // A call can move the memory, so first the call and then the view.
        const bytes = (which: number): Uint8Array => {
            const at = this.#wasm.contents(which);
            return new Uint8Array(this.#wasm.memory.buffer, at, this.bytes);
        };
        return { twin: this.#craft(0), hit: this.#craft(1), twinMemory: bytes(0), memory: bytes(1), touched: bytes(2) };
    }

    #craft(which: number): Craft {
        const at = this.#wasm.numbers(which);
        const n = Array.from(new Float64Array(this.#wasm.memory.buffer, at, 23));
        const [x = 0, y = 0, vx = 0, vy = 0, tilt = 0, thrust = 0] = n;
        return { x, y, vx, vy, tilt, thrust, milliseconds: n[7] ?? 0, outcome: OUTCOMES[n[8] ?? 0] ?? 'panic', faults: n.slice(9, 16), stuck: n.slice(16, 23) };
    }
}
