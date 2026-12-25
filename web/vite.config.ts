import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import { defineConfig, type Plugin } from 'vite';

const hash = (text: string): string => `'sha256-${createHash('sha256').update(text).digest('base64')}'`;
const MACHINE = new URL('../target/wasm32-unknown-unknown/wasm/web.wasm', import.meta.url);
/** Of what others have written and Rust compiles into the machine */
const NOTICES = readFileSync(new URL('notices.txt', import.meta.url), 'utf8').trim();

/** `import machine from 'virtual:machine'` gives the compiled machine as base64. */
function machine(): Plugin {
    return {
        name: 'machine',
        resolveId: (id) => (id === 'virtual:machine' ? '\0machine' : undefined),
        load: (id) => (id === '\0machine' ? `export default ${JSON.stringify(readFileSync(MACHINE).toString('base64'))}` : undefined),
    };
}

/** Puts script and style into the page, which then needs no other file, and may not fetch any. */
function single(): Plugin {
    return {
        name: 'single-file',
        enforce: 'post',
        generateBundle(_, bundle) {
            const files = Object.values(bundle);
            const page = files.find((f) => f.fileName === 'index.html');
            const script = files.find((f) => f.type === 'chunk');
            const style = files.find((f) => f.fileName.endsWith('.css'));
            if (page?.type !== 'asset' || script?.type !== 'chunk' || style?.type !== 'asset') throw new Error('expected one page, one script and one style');
            const code = script.code.trim().replaceAll('</script', '<\\/script').replaceAll('<!--', '<\\!--');
            const css = String(style.source).trim();
            const policy = `default-src 'none'; script-src ${hash(code)} 'wasm-unsafe-eval'; style-src ${hash(css)}; base-uri 'none'; form-action 'none'`;
            page.source = String(page.source)
                .replace(/\s*<script type="module"[^>]*><\/script>/, '')
                .replace(/\s*<link rel="stylesheet"[^>]*>/, '')
                .replace('<meta name="viewport"', () => `<meta http-equiv="Content-Security-Policy" content="${policy}">\n<meta name="viewport"`)
                .replace('</head>', () => `<!--\n${NOTICES}\n-->\n<style>${css}</style>\n</head>`)
                .replace('</body>', () => `<script type="module">${code}</script>\n</body>`);
            for (const f of [script, style]) delete bundle[f.fileName];
        },
    };
}

export default defineConfig({
    base: './',
    build: { target: 'es2023', modulePreload: false, assetsInlineLimit: 1e6 },
    plugins: [machine(), single()],
});
