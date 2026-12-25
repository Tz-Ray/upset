import machine from 'virtual:machine';
import { Brain, WEIGHTS } from './brain.ts';
import { BitMap, type Place, holds, keyed } from './memory.ts';
import { describe, distance, duration, find, tilt } from './names.ts';
import { type End, type Listed, afterFlip, foretell, listed, news } from './news.ts';
import { type Craft, Pair } from './pair.ts';
import { draw } from './scene.ts';
import './style.css';

const MS = 1e6;
const get = <T extends HTMLElement>(id: string): T => {
    const element = document.getElementById(id);
    if (!element) throw new Error(`the page has no ${id}`);
    return element as T;
};
const play = get<HTMLButtonElement>('play'), speed = get<HTMLSelectElement>('speed'), rate = get<HTMLSelectElement>('rate');
const about = get('what'), then = get('then'), fate = get('fate'), log = get<HTMLOListElement>('log'), scene = get<HTMLCanvasElement>('scene');

const pair = await Pair.load(Uint8Array.from(atob(machine), (c) => c.charCodeAt(0)));

let running = true;
let seed = 1;
/** Time of the machine at which the next bit flips by itself */
let nextHit = Infinity;
/** The bit the pointer or the keys are at */
let cursor: Place | undefined;
/** When the two began to be different; undefined while they are the same */
let since: number | undefined;
/** What was found out about the end, by flying ahead */
let known: End | undefined;
/** The same for the twin */
let landing: End | undefined;
let told: Listed = listed(pair.look().hit);
let trail: { hit: [number, number][]; twin: [number, number][] } = { hit: [], twin: [] };
let over = false;
/** Until then (on the clock on the wall) time goes slowly, so that one can see what a flip does. */
let slowly = 0;

// ---------------------------------------------------------------------------------------------------------------- what is shown

const maps: BitMap[] = [];
/** The number of the first weight, if a network flies */
const firstWeight = pair.regions.slice(0, pair.regions.findIndex((r) => r.task === 'guidance' && r.kind === 'memory')).reduce((sum, r) => sum + r.size, WEIGHTS.from);
/** Whether the network flies in this landing */
let network = false;
const brain = new Brain((weight) => choose(weight === undefined ? undefined : { byte: firstWeight + weight, bit: 7 }), (weight) => flip(firstWeight + weight, 7));
get('brain').append(brain.svg);
{
    const place = get('regions'), cards = new Map<string, HTMLElement>();
    let first = 0;
    for (const region of pair.regions) {
        const name = region.kind === 'board' ? 'The board, which all tasks share' : region.task;
        const map = new BitMap(region, first, region.kind === 'board' ? name : `${region.kind} of ${region.task}`);
        maps.push(map);
        first += region.size;
        let card = cards.get(name);
        if (!card) {
            card = document.createElement('div');
            card.className = region.kind === 'board' ? 'region board' : 'region';
            const title = document.createElement('h3');
            title.textContent = name.charAt(0).toUpperCase() + name.slice(1);
            const row = document.createElement('div');
            row.className = 'maps';
            card.append(title, row);
            cards.set(name, card);
            place.append(card);
        }
        const figure = document.createElement('div'), label = document.createElement('span');
        if (region.kind !== 'board') label.textContent = region.kind;
        figure.append(map.canvas, label);
        card.querySelector('.maps')?.append(figure);
        listen(map);
    }
}

/** Whole pixels for each bit, as large as the cards allow. On a phone the memory of a task goes below its registers. */
function layout(): void {
    const card = document.querySelector<HTMLElement>('.region:last-child .maps');
    if (!card) return;
    const beside = Math.floor(card.clientWidth / (32 + 4 + 128)), below = Math.floor(card.clientWidth / 128);
    const cell = Math.min(3, Math.max(1, beside, Math.min(2, below)));
    get('regions').style.setProperty('--cell', `${cell}px`);
    for (const map of maps) {
        map.canvas.style.width = `${map.canvas.width * cell}px`;
        map.canvas.style.height = `${map.canvas.height * cell}px`;
    }
}

function listen(map: BitMap): void {
    const { canvas } = map;
    canvas.addEventListener('pointermove', (e) => choose(map.at(e.clientX, e.clientY)));
    canvas.addEventListener('pointerleave', () => choose(undefined));
    canvas.addEventListener('click', (e) => {
        if (e.detail === 0) return; // from the keyboard
        choose(map.at(e.clientX, e.clientY));
        if (cursor) flip(cursor.byte, cursor.bit);
    });
    canvas.addEventListener('focus', () => {
        if (canvas.matches(':focus-visible')) choose(keyed(map, cursor));
    });
    canvas.addEventListener('blur', () => {
        // It is still the active one if only the window has lost the focus.
        if (document.activeElement !== canvas && holds(map, cursor)) choose(undefined);
    });
    canvas.addEventListener('keydown', (e) => {
        const step = e.shiftKey ? 8 : 1;
        const by = { ArrowLeft: [-step, 0], ArrowRight: [step, 0], ArrowUp: [0, -step], ArrowDown: [0, step] }[e.key];
        const here = keyed(map, cursor);
        if (by) choose(map.move(here, by[0] ?? 0, by[1] ?? 0));
        else if (e.key !== 'Enter' && e.key !== ' ') return;
        else if (here === cursor) flip(here.byte, here.bit);
        else choose(here); // the pointer had taken the cursor away, so first show which bit it is
        e.preventDefault();
    });
}

function choose(bit: Place | undefined): void {
    cursor = bit;
    tell();
}

/** What is under the cursor, and what the program will do with it. A screen reader speaks the first when it changes, but not the second, which
 * changes all the time. */
function tell(): void {
    const is = cursor ? `${name(cursor.byte, cursor.bit)}.` : 'Point at a bit to see what it is, and click to flip it.';
    if (about.textContent !== is) about.textContent = is;
    then.textContent = cursor && !over ? soon(cursor.byte) : '';
}

function soon(byte: number): string {
    const access = pair.nextAccess(byte);
    if (!access) return 'Nothing will read it soon.';
    if (access.reads) return `It will be read in ${duration(access.nanoseconds)}.`;
    return `It will be overwritten in ${duration(access.nanoseconds)}, before anybody reads it. A flip would do nothing.`;
}

const name = (byte: number, bit: number): string => describe(find(pair.regions, byte, bit), network ? brain.weights : undefined);

/** Where the lander believes to be, from the newer copy on the board: STATE in names.ts, with 16 bits after the point */
function belief(memory: Uint8Array): { x: number; y: number; vx: number; vy: number } {
    const board = new DataView(memory.buffer, memory.byteOffset);
    const copy = 4 + (board.getUint32(0, true) & 1) * 28;
    const [x = 0, y = 0, vx = 0, vy = 0] = [0, 4, 8, 12].map((offset) => board.getInt32(copy + offset, true) / 65536);
    return { x, y, vx, vy };
}

const cells = (['This one', 'Its twin'] as const).map((name) => {
    const row = document.createElement('tr'), head = document.createElement('th');
    head.scope = 'row';
    head.textContent = name;
    row.append(head);
    const values = Array.from({ length: 4 }, () => row.appendChild(document.createElement('td')));
    get('numbers').append(row);
    return values;
});

function numbers(craft: Craft, values: HTMLTableCellElement[]): void {
    const show = [
        `${Math.max(0, craft.y).toFixed(craft.y < 100 ? 1 : 0)} m`,
        `${Math.hypot(craft.vx, craft.vy).toFixed(1)} m/s`,
        tilt(craft.tilt),
        Math.abs(craft.x) < 0.0005 ? '0 mm' : distance(craft.x),
    ];
    for (const [i, text] of show.entries()) if (values[i]) values[i].textContent = text;
}

function say(what: string, time = pair.time): void {
    const item = document.createElement('li'), when = document.createElement('time');
    when.textContent = `${(time / 1e9).toFixed(3)} s`;
    item.append(when, what);
    log.prepend(item);
    while (log.children.length > 60) log.lastChild?.remove();
}

// ------------------------------------------------------------------------------------------------------------------- what happens

function flip(byte: number, bit: number, quiet = false): void {
    const what = name(byte, bit);
    if (over || !pair.flip(byte, bit)) return;
    since ??= pair.time;
    known = undefined;
    if (quiet) return;
    slowly = performance.now() + 2500;
    told = afterFlip(told);
    say(`Flipped: ${what.charAt(0).toLowerCase()}${what.slice(1).replace(/, now (\S+), flipped (\S+)$/, ', from $1 to $2')}.`);
}

function schedule(): void {
    const perSecond = Number(rate.value);
    nextHit = perSecond === 0 ? Infinity : pair.time - (Math.log(1 - Math.random()) / perSecond) * 1e9;
}

function fly(nanoseconds: number): void {
    const end = pair.time + nanoseconds;
    while (nextHit <= end) {
        pair.advance(Math.max(0, nextHit - pair.time));
        flip(Math.floor(Math.random() * pair.bytes), Math.floor(Math.random() * 8), Number(rate.value) >= 100);
        schedule();
    }
    pair.advance(Math.max(0, end - pair.time));
}

/** Flies ahead for some milliseconds of this frame, first with the one that was hit. */
function lookAhead(milliseconds: number): void {
    const stop = performance.now() + milliseconds;
    const unknown = since !== undefined && Number(rate.value) === 0;
    while (performance.now() < stop) {
        if (unknown && !known) {
            const end = pair.lookAhead('hit', 20);
            if (end.outcome !== 'flying') known = end;
        } else if (!landing) {
            const end = pair.lookAhead('twin', 20);
            if (end.outcome !== 'flying') landing = end;
        } else return;
    }
}

function begin(): void {
    network = get<HTMLSelectElement>('pilot').value === 'network';
    get('brain').hidden = !network;
    pair.start(seed, network, get<HTMLInputElement>('restarts').checked, get<HTMLInputElement>('renewals').checked);
    [since, known, landing, over, told, trail] = [undefined, undefined, undefined, false, listed(pair.look().hit), { hit: [], twin: [] }];
    log.replaceChildren();
    say('The landing begins.');
    schedule();
    tell();
    run(true);
}

function run(on: boolean): void {
    running = on;
    play.textContent = on ? 'Pause' : 'Play';
}

/** How fast time goes: as chosen, but at most 1/50 for a while after a flip, and then faster and faster again */
function pace(now: number): number {
    return Math.min(Number(speed.value), now < slowly ? 0.02 : 0.02 * Math.exp((now - slowly) / 250));
}

let last = performance.now(), named = 0, noted = -1;
function frame(now: number): void {
    const passed = Math.min(50, now - last);
    last = now;
    if (running && !over) fly(passed * MS * pace(now));
    const { twin, hit, memory, twinMemory, touched } = pair.look();
    const fade = running ? Math.exp(-passed / 150) : 1;
    for (const map of maps) map.draw(memory, twinMemory, touched, fade, cursor);
    if (network) {
        const part = (all: Uint8Array): Uint8Array => all.subarray(firstWeight, firstWeight + WEIGHTS.count);
        const at = cursor ? cursor.byte - firstWeight : -1;
        brain.draw(part(memory), part(twinMemory), belief(memory), at >= 0 && at < WEIGHTS.count ? at : undefined);
    }
    const { listed: after, lines } = news(told, hit, pair.time);
    told = after;
    for (const line of lines) say(line.what, line.time);
    if (since !== undefined && !over && pair.same()) {
        say(`Nothing is left of it, ${duration(pair.time - since)} later.`);
        since = known = undefined;
    }
    if (!over) lookAhead(10);
    const tenth = Math.floor(pair.time / 1e8);
    if (tenth !== noted) {
        noted = tenth;
        trail.hit.push([hit.x, hit.y]);
        trail.twin.push([twin.x, twin.y]);
    }
    if (!over && hit.outcome !== 'flying' && twin.outcome !== 'flying') {
        over = true;
        known = { outcome: hit.outcome, x: hit.x };
        landing = { outcome: twin.outcome, x: twin.x };
        tell();
    }
    draw(scene, hit, twin, trail);
    cells.forEach((values, i) => numbers(i === 0 ? hit : twin, values));
    fate.textContent = foretell({ hit, different: since !== undefined, flips: pair.flips, rate: Number(rate.value), known, landing });
    if (cursor && now - named > 250) {
        named = now;
        tell();
    }
    requestAnimationFrame(frame);
}

play.addEventListener('click', () => run(!running));
get('back').addEventListener('click', () => {
    pair.back(1000 * MS);
    trail.hit.length = trail.twin.length = Math.min(trail.hit.length, Math.ceil(pair.time / 1e8));
    [over, known, noted] = [false, undefined, Math.floor(pair.time / 1e8)];
    since = pair.same() ? undefined : pair.time;
    told = listed(pair.look().hit);
    say(`Back to ${(pair.time / 1e9).toFixed(1)} s.`);
    schedule();
    tell();
});
get('random').addEventListener('click', () => flip(Math.floor(Math.random() * pair.bytes), Math.floor(Math.random() * 8)));
get('again').addEventListener('click', () => {
    seed++;
    begin();
});
rate.addEventListener('change', schedule);
addEventListener('resize', layout);
layout();
begin();
if (matchMedia('(prefers-reduced-motion: reduce)').matches) run(false);
requestAnimationFrame(frame);
