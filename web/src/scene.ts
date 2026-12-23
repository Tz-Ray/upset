/** The lander that was hit, its twin as an outline, and the ways they came. */

import type { Craft } from './pair.ts';

export interface Trail {
    readonly hit: readonly (readonly [number, number])[];
    readonly twin: readonly (readonly [number, number])[];
}

function body(c: CanvasRenderingContext2D, size: number, outline: boolean): void {
    c.lineWidth = Math.max(1.5, size * 0.06);
    c.strokeStyle = outline ? 'rgba(255, 255, 255, .75)' : '#e8e4de';
    c.beginPath();
    for (const side of [-1, 1]) {
        c.moveTo(side * size * 0.28, size * 0.05);
        c.lineTo(side * size * 0.5, size * 0.47);
        c.moveTo(side * size * 0.38, size * 0.48);
        c.lineTo(side * size * 0.62, size * 0.48);
    }
    if (outline) {
        c.rect(-size * 0.36, -size * 0.16, size * 0.72, size * 0.34);
        c.rect(-size * 0.24, -size * 0.42, size * 0.48, size * 0.26);
    }
    c.stroke();
    if (outline) return;
    c.fillStyle = '#d9d4cc';
    c.fillRect(-size * 0.36, -size * 0.16, size * 0.72, size * 0.34);
    c.fillStyle = '#c89a3c';
    c.fillRect(-size * 0.24, -size * 0.42, size * 0.48, size * 0.28);
}

function flame(c: CanvasRenderingContext2D, size: number, thrust: number): void {
    const length = size * (0.25 + thrust * 0.17);
    const fire = c.createLinearGradient(0, size * 0.2, 0, size * 0.2 + length);
    fire.addColorStop(0, '#fff3c9');
    fire.addColorStop(0.4, '#ffb04a');
    fire.addColorStop(1, 'rgba(230, 90, 30, 0)');
    c.fillStyle = fire;
    c.beginPath();
    c.moveTo(-size * 0.13, size * 0.2);
    c.lineTo(size * 0.13, size * 0.2);
    c.lineTo(0, size * 0.2 + length);
    c.fill();
}

function wreck(c: CanvasRenderingContext2D, size: number): void {
    for (let i = 0; i < 26; i++) {
        const angle = i * 2.4, r = size * (0.3 + ((i * 37) % 19) / 9);
        c.fillStyle = ['#2b1a14', '#5d3524', '#c4562a', '#f0a04b'][i % 4] ?? '#2b1a14';
        c.beginPath();
        c.arc(Math.cos(angle) * r, -Math.abs(Math.sin(angle)) * r * 0.8, size * (0.12 + ((i * 13) % 7) / 24), 0, 7);
        c.fill();
    }
}

export function draw(canvas: HTMLCanvasElement, hit: Craft, twin: Craft, trail: Trail): void {
    const c = canvas.getContext('2d');
    if (!c) return;
    const ratio = window.devicePixelRatio || 1, w = canvas.clientWidth, h = canvas.clientHeight;
    if (canvas.width !== Math.round(w * ratio) || canvas.height !== Math.round(h * ratio)) {
        canvas.width = Math.round(w * ratio);
        canvas.height = Math.round(h * ratio);
    }
    c.setTransform(ratio, 0, 0, ratio, 0, 0);
    const sky = c.createLinearGradient(0, 0, 0, h);
    sky.addColorStop(0, '#3c2320');
    sky.addColorStop(0.6, '#8e5238');
    sky.addColorStop(1, '#d39a6b');
    c.fillStyle = sky;
    c.fillRect(0, 0, w, h);

    const y = Math.max(0, hit.y);
    const ground = h * 0.87, scale = ground / Math.max(42, y * 1.3 + 14), reach = w / scale;
    const camera = Math.sign(hit.x) * Math.max(0, Math.abs(hit.x) - reach * 0.3);
    const sx = (x: number): number => w / 2 + (x - camera) * scale;
    const sy = (height: number): number => ground - height * scale;

    c.fillStyle = '#693826';
    c.beginPath();
    c.moveTo(0, ground);
    for (let px = 0; px < w + 6; px += 6) {
        const u = (px / w) * 7 + (camera * 0.4 * scale) / w + 16;
        c.lineTo(px, ground - h * 0.08 * (0.55 + 0.3 * Math.sin(u * 1.3) + 0.15 * Math.sin(u * 3.1 + 1)));
    }
    c.lineTo(w + 6, ground);
    c.fill();
    c.fillStyle = '#4f2719';
    c.fillRect(0, ground, w, h - ground);
    c.fillStyle = '#f3dfc8'; // the site, 40 m wide
    c.fillRect(sx(-20), ground, 40 * scale, Math.max(2, 0.4 * scale));

    for (const [way, colour, dash] of [[trail.twin, 'rgba(255, 255, 255, .45)', [2, 5]], [trail.hit, 'rgba(255, 190, 130, .9)', []]] as const) {
        c.strokeStyle = colour;
        c.setLineDash([...dash]);
        c.beginPath();
        for (const [px, py] of way) c.lineTo(sx(px), sy(Math.max(0, py)));
        c.stroke();
    }
    c.setLineDash([]);

    const size = Math.max(4 * scale, 18);
    for (const [craft, outline] of [[hit, false], [twin, true]] as const) {
        const crashed = craft.outcome === 'crashed';
        c.save();
        c.translate(sx(craft.x), sy(Math.max(0, craft.y)) - (crashed ? 0 : size * 0.5));
        if (crashed && !outline) wreck(c, size);
        else {
            c.rotate(craft.tilt);
            if (!outline && craft.outcome === 'flying') flame(c, size, craft.thrust);
            body(c, size, outline);
        }
        c.restore();
    }
}
