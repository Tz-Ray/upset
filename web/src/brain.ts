/** Draws the network of eight neurons that can fly the lander. Its weights are read out of the memory of the task, like everything else. */

/** From the start of the memory of guidance; WEIGHTS in crates/flight/src/lib.rs, struct brain of the lander */
export const WEIGHTS = { from: 944, count: 66 };
const SENSES = 5, NEURONS = 8;
const FIRST_OUTER = NEURONS * (SENSES + 1);

/** Which line of the drawing a weight is: from a sense or from the number 1 to a neuron, or from there to an act. */
export function place(weight: number): { layer: 'inner' | 'outer'; from: number; to: number } {
    if (weight < FIRST_OUTER) return { layer: 'inner', from: weight % (SENSES + 1), to: Math.floor(weight / (SENSES + 1)) };
    const rest = weight - FIRST_OUTER;
    return { layer: 'outer', from: rest % (NEURONS + 1), to: Math.floor(rest / (NEURONS + 1)) };
}

const HEEDS = ['how far it is off the site', 'its speed to the side', 'its height', 'its speed upwards', 'the last 16 m'];
const ACTS = ['braking', 'leaning'], ALONE = ['how hard it brakes', 'which way it leans'];

/** What a weight is for, in words */
export function meaning(weight: number): string {
    const { layer, from, to } = place(weight);
    if (layer === 'inner') return from < SENSES ? `how much neuron ${to + 1} heeds ${HEEDS[from]}` : `what neuron ${to + 1} does by itself`;
    return from < NEURONS ? `how much neuron ${from + 1} counts in ${ACTS[to]}` : `${ALONE[to]} if all neurons are silent`;
}

/** What the neurons answer, from -1 to 1. `state`: metres and metres a second, as the lander believes them to be. See brain.c there. */
export function answers(weights: Int8Array, state: { x: number; y: number; vx: number; vy: number }): number[] {
    const within = (value: number, most: number): number => Math.min(most, Math.max(-most, value));
    const height = Math.min(4000, Math.max(0, state.y));
    const senses = [within(state.x, 64) / 32, within(state.vx, 256) / 8, Math.sqrt(height) / 8, within(state.vy, 256) / 16, Math.min(height, 16) / 8, 1];
    return Array.from({ length: NEURONS }, (_, n) =>
        within(senses.reduce((sum, s, i) => sum + s * (weights[n * (SENSES + 1) + i] ?? 0), 0) / 32, 1));
}

const SVG = 'http://www.w3.org/2000/svg';
const [WIDTH, HEIGHT] = [352, 268];
const LABELS = [['Off the site'], ['Speed', 'sideways'], ['Height'], ['Speed', 'upwards'], ['Last 16 m'], ['Always 1']];
const LEFT = 78, MIDDLE = 196, RIGHT = 300, RADIUS = 9;
const row = (i: number, count: number): number => ((i + 0.5) * HEIGHT) / count;

function make<K extends keyof SVGElementTagNameMap>(name: K, attributes: Record<string, string | number>, into: Element): SVGElementTagNameMap[K] {
    const element = document.createElementNS(SVG, name);
    for (const [key, value] of Object.entries(attributes)) element.setAttribute(key, String(value));
    into.append(element);
    return element;
}

export class Brain {
    readonly svg: SVGSVGElement;
    /** As they were drawn last */
    weights = new Int8Array(WEIGHTS.count);
    readonly #lines: SVGPathElement[];
    readonly #neurons: SVGCircleElement[];
    #drawn = '';

    /** `point` and `hit` are called with the number of a weight. */
    constructor(point: (weight: number | undefined) => void, hit: (weight: number) => void) {
        const svg = (this.svg = document.createElementNS(SVG, 'svg'));
        svg.setAttribute('viewBox', `0 0 ${WIDTH} ${HEIGHT}`);
        svg.setAttribute('role', 'img');
        svg.setAttribute('aria-label', 'The network: 66 lines, one for each weight. The same bits are in the memory of guidance, where the keyboard reaches them.');
        const lines = make('g', { class: 'lines' }, svg), targets = make('g', { class: 'targets' }, svg);
        this.#lines = Array.from({ length: WEIGHTS.count }, (_, weight) => {
            const { layer, from, to } = place(weight);
            const [x1, y1, x2, y2] = layer === 'inner'
                ? [LEFT, row(from, SENSES + 1), MIDDLE, row(to, NEURONS)]
                : from < NEURONS ? [MIDDLE, row(from, NEURONS), RIGHT, HEIGHT * (to + 1) / 3] : [RIGHT, HEIGHT * (to + 1) / 3 + (to ? 30 : -30), RIGHT, HEIGHT * (to + 1) / 3];
            const d = `M${x1} ${y1}L${x2} ${y2}`;
            const target = make('path', { d }, targets);
            target.addEventListener('pointerenter', () => point(weight));
            target.addEventListener('pointerleave', () => point(undefined));
            target.addEventListener('click', () => hit(weight));
            return make('path', { d }, lines);
        });
        for (const [i, words] of LABELS.entries()) {
            const text = make('text', { x: LEFT - 8, y: row(i, SENSES + 1) - (words.length - 1) * 7, 'text-anchor': 'end' }, svg);
            for (const [n, word] of words.entries()) make('tspan', { x: LEFT - 8, dy: n ? 14 : 4 }, text).textContent = word;
        }
        for (const [a, word] of ['Brake', 'Lean'].entries()) make('text', { x: RIGHT + 8, y: HEIGHT * (a + 1) / 3 + 4 }, svg).textContent = word;
        this.#neurons = Array.from({ length: NEURONS }, (_, n) => {
            make('circle', { cx: MIDDLE, cy: row(n, NEURONS), r: RADIUS, class: 'cell' }, svg);
            return make('circle', { cx: MIDDLE, cy: row(n, NEURONS), r: 0, class: 'answer' }, svg);
        });
    }

    draw(memory: Uint8Array, twin: Uint8Array, state: { x: number; y: number; vx: number; vy: number }, pointed: number | undefined): void {
        const now = `${memory.join()} ${twin.join()} ${pointed}`;
        this.weights = Int8Array.from(memory, (w) => (w << 24) >> 24);
        if (now !== this.#drawn) {
            this.#drawn = now;
            for (const [i, line] of this.#lines.entries()) {
                const weight = this.weights[i] ?? 0;
                line.setAttribute('stroke-width', weight === 0 && i !== pointed ? '0' : (Math.abs(weight) / 127 * 4.5 + 0.3).toFixed(2));
                line.setAttribute('class', [weight < 0 && 'less', memory[i] !== twin[i] && 'differs', i === pointed && 'pointed'].filter(Boolean).join(' '));
            }
        }
        for (const [n, answer] of answers(this.weights, state).entries()) {
            this.#neurons[n]?.setAttribute('r', (Math.abs(answer) * RADIUS).toFixed(1));
            this.#neurons[n]?.setAttribute('class', answer < 0 ? 'answer less' : 'answer');
        }
    }
}
