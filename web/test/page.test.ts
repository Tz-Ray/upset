/** The built page in a browser: what the keyboard does, and whether everything has its place. Needs `npm run build` first, and Chrome. */

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { after, before, test } from 'node:test';
import { type Browser, missing, open } from './browser.ts';

let page: Browser;
const skip = missing;
before(async () => {
    if (!skip) page = await open();
});
after(() => page?.close());

test('the page has the notices of what others wrote', { skip }, () => {
    const [built, notices] = ['../dist/index.html', '../notices.txt'].map((file) => readFileSync(new URL(file, import.meta.url), 'utf8'));
    assert.ok(notices && built?.includes(notices.trim()));
});

const text = (selector: string): Promise<string> => page.js(`document.querySelector(${JSON.stringify(selector)}).textContent`);

test('Enter flips the bit that the page names', { skip }, async () => {
    await page.js(`document.getElementById('play').click()`);
    const tab = async (to: string): Promise<void> => {
        for (let i = 0; i < 30; i++) {
            await page.key('Tab');
            if (await page.js(`(document.activeElement.getAttribute('aria-label') ?? '').startsWith(${JSON.stringify(to)})`)) return;
        }
        assert.fail(`the keyboard does not get to ${to}`);
    };
    await tab('registers of supervisor');
    assert.equal(await text('#what'), 'Bit 7 of pc, a register of supervisor.');
    for (let i = 0; i < 3; i++) await page.key('ArrowDown');
    assert.equal(await text('#what'), 'Bit 7 of gp, a register of supervisor.');
    await tab('registers of attitude');
    assert.equal(await text('#what'), 'Bit 7 of pc, a register of attitude.');
    await page.key('Enter');
    assert.equal(await text('#log li'), `${await text('#log time')}Flipped: bit 7 of pc, a register of attitude.`);

    // A screen reader hears what it is, but not how the time runs.
    await page.js(`window.spoken = 0; new MutationObserver((all) => { window.spoken += all.length; })
        .observe(document.querySelector('#about [aria-live]'), { childList: true, characterData: true, subtree: true })`);
    const soon = await text('#then');
    await page.js(`document.getElementById('play').click()`);
    await page.until(`document.getElementById('then').textContent !== ${JSON.stringify(soon)}`);
    assert.equal(await page.js('window.spoken'), 0);
    await page.js(`document.getElementById('play').focus()`);
    assert.equal(await text('#what'), 'Point at a bit to see what it is, and click to flip it.');
    assert.equal(await text('#then'), '');
});

test('the table stays in its column', { skip }, async () => {
    for (const width of [320, 360, 375, 390, 901, 950, 1000, 1060, 1100, 1280]) {
        await page.width(width);
        const [right, column, all] = await page.js<[number, number, number]>(`(() => {
            const widest = ['1470 m', '119.1 m/s', '-171.9°', '252 m'];
            for (const [i, cell] of document.querySelectorAll('#numbers td').entries()) cell.textContent = widest[i % 4];
            const end = (selector) => document.querySelector(selector).getBoundingClientRect().right;
            return [end('table'), end('.flight'), document.documentElement.scrollWidth];
        })()`);
        assert.ok(right <= column + 0.5, `at ${width}: the table ends at ${right}, its column at ${column}`);
        assert.ok(all <= width, `at ${width}: the page is ${all} wide`);
    }
});

test('pointing at a line of the network does not move the drawing', { skip }, async () => {
    await page.js(`document.getElementById('pilot').value = 'network'; document.getElementById('again').click(); document.getElementById('play').click()`);
    for (const width of [390, 1140, 1280, 1440, 1920]) {
        await page.width(width);
        const [count, moved] = await page.js<[number, number]>(`(() => {
            const top = () => document.querySelector('#brain svg').getBoundingClientRect().top, lines = [...document.querySelectorAll('#brain .targets path')];
            const before = top(), after = lines.map((line) => {
                line.dispatchEvent(new PointerEvent('pointerenter'));
                document.getElementById('then').textContent = 'It will be overwritten in 88 ms, before anybody reads it. A flip would do nothing.'; // the longest
                const there = top();
                line.dispatchEvent(new PointerEvent('pointerleave'));
                return there;
            });
            return [after.length, after.filter((there) => there !== before).length];
        })()`);
        assert.equal(count, 66);
        assert.equal(moved, 0, `at ${width}`);
    }
});
