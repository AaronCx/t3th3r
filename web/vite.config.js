// Builds the three files that the hub includes. They are in Git, so that cargo needs no Node.
import { svelte } from '@sveltejs/vite-plugin-svelte';
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

// The packages that may be in the page, and where their licenses are. Both are MIT, which wants
// its whole text in every copy.
const LICENSES = { 'esm-env': 'LICENSE', svelte: 'LICENSE.md' };

const mark = {
  name: 'mark',
  enforce: 'post',
  generateBundle(_, files) {
    const script = files['page.js'];
    const html = files['index.html'];
    const scripts = Object.keys(script.modules).filter((file) => script.modules[file].renderedLength > 0);
    // A style has no length in the script, and one from an @import is no module at all.
    const styles = this.getWatchFiles().filter((file) => /\.css(\?|$)/.test(file));
    // The last folder counts, because npm can put a package into the folder of another one.
    const names = [...scripts, ...styles].map((file) => file.match(/.*node_modules\/((?:@[^/]+\/)?[^/]+)/)?.[1]);
    const texts = [...new Set(names.filter(Boolean))].sort().map((name) => {
      if (!LICENSES[name]) this.error(`${name} is new in the page. Check its license first.`);
      const license = new URL(`node_modules/${name}/${LICENSES[name]}`, import.meta.url);
      return `${name}\n\n${readFileSync(license, 'utf8')}`;
    });
    script.code = `/*!\n${texts.join('\n')}*/\n${script.code}`;
    // The number changes with the files, so an open page can notice a new hub.
    const hash = createHash('sha256').update(script.code).update(files['page.css'].source);
    const number = hash.digest('hex').slice(0, 12);
    html.source = html.source.replace(/\/page\.(js|css)/g, `$&?v=${number}`);
    html.fileName = 'page.html';
  },
};

export default {
  plugins: [svelte({ configFile: false }), mark],
  build: {
    outDir: '../crates/hub/src/server',
    // The folder holds the Rust sources of the server, too.
    emptyOutDir: false,
    // The policy of the page allows no data in an address.
    assetsInlineLimit: 0,
    cssCodeSplit: false,
    modulePreload: false,
    target: 'safari17',
    rollupOptions: { output: { entryFileNames: 'page.js', assetFileNames: 'page.[ext]' } },
  },
};
