/** The built page in a headless Chrome, driven through its debugging port, so that the tests need no other package. */

import { spawn } from 'node:child_process';
import { existsSync, mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { delimiter, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const PAGE = new URL('../dist/index.html', import.meta.url);
const PATHS = (process.env.PATH ?? '').split(delimiter);
const CHROME = process.env.CHROME ?? ['google-chrome', 'chromium'].flatMap((name) => PATHS.map((path) => join(path, name))).find((file) => existsSync(file));

/** Why these tests cannot run here. On a CI machine they have to. */
export const missing = process.env.CI ? false : !CHROME ? 'there is no Chrome; its path can be in $CHROME' : !existsSync(fileURLToPath(PAGE)) && 'needs npm run build first';

const KEYS = { Tab: 9, Enter: 13, ArrowDown: 40 } as const;
const wait = (milliseconds: number): Promise<void> => new Promise((done) => setTimeout(done, milliseconds));

export interface Browser {
    /** The value of an expression in the page */
    js<T>(expression: string): Promise<T>;
    until(expression: string): Promise<void>;
    key(name: keyof typeof KEYS): Promise<void>;
    width(pixels: number): Promise<void>;
    close(): Promise<void>;
}

export async function open(): Promise<Browser> {
    const profile = mkdtempSync(join(tmpdir(), 'upset-'));
    const chrome = spawn(CHROME ?? 'google-chrome', ['--headless=new', '--no-sandbox', '--no-first-run', '--remote-debugging-port=0', `--user-data-dir=${profile}`, PAGE.href]);
    const ended = new Promise((done) => chrome.on('close', done));
    const address = await new Promise<string>((done, fail) => {
        let text = '';
        chrome.stderr.on('data', (more) => {
            const found = /ws:\/\/(\S+?)\//.exec((text += more));
            if (found?.[1]) done(found[1]);
        });
        chrome.on('error', fail);
        chrome.on('close', () => fail(new Error(`Chrome has ended: ${text}`)));
    });
    const target = async (): Promise<string> => {
        const all = (await (await fetch(`http://${address}/json`)).json()) as { type: string; webSocketDebuggerUrl: string }[];
        return all.find((t) => t.type === 'page')?.webSocketDebuggerUrl ?? wait(100).then(target);
    };
    const socket = new WebSocket(await target());
    await new Promise((done) => socket.addEventListener('open', done, { once: true }));
    type Answer = { id?: number; error?: { message: string }; result?: { result?: { value?: unknown }; exceptionDetails?: unknown } };
    const waiting = new Map<number, (answer: Answer) => void>();
    let last = 0;
    socket.addEventListener('message', ({ data }) => {
        const answer = JSON.parse(String(data)) as Answer;
        if (answer.id !== undefined) waiting.get(answer.id)?.(answer);
    });
    const call = async (method: string, params: object = {}): Promise<Answer> => {
        const id = ++last;
        const answer = await new Promise<Answer>((done) => {
            waiting.set(id, done);
            socket.send(JSON.stringify({ id, method, params }));
        });
        if (answer.error) throw new Error(`${method}: ${answer.error.message}`);
        return answer;
    };
    const js = async <T>(expression: string): Promise<T> => {
        const { result } = await call('Runtime.evaluate', { expression, awaitPromise: true, returnByValue: true });
        if (result?.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
        return result?.result?.value as T;
    };
    const until = async (expression: string): Promise<void> => {
        for (let i = 0; !(await js(expression)); i++) {
            if (i === 300) throw new Error(`still not true: ${expression}`);
            await wait(100);
        }
    };
    await until(`document.querySelectorAll('#log li').length > 0`);
    return {
        js,
        until,
        async key(name) {
            const key = { key: name, code: name, windowsVirtualKeyCode: KEYS[name], ...(name === 'Enter' && { text: '\r' }) };
            await call('Input.dispatchKeyEvent', { type: 'keyDown', ...key });
            await call('Input.dispatchKeyEvent', { type: 'keyUp', ...key });
        },
        async width(pixels) {
            await call('Emulation.setDeviceMetricsOverride', { width: pixels, height: 900, deviceScaleFactor: 1, mobile: false });
            await until(`innerWidth === ${pixels}`);
        },
        async close() {
            chrome.kill();
            await ended;
            rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
        },
    };
}
