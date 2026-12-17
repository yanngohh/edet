import { defineConfig, type Plugin } from "vite";
import { svelte } from "@sveltejs/vite-plugin-svelte";
import { readFileSync } from "fs";
import { fileURLToPath } from "url";

const pkg = JSON.parse(readFileSync(fileURLToPath(new URL("package.json", import.meta.url)), "utf8"));

/**
 * No build names a CDN. zxing-wasm's default for where to fetch its `.wasm` is
 * a jsDelivr address, the fallback of an engine nobody prepared; the scanner
 * always prepares it with the file the build emits (`src/lib/qr-decode.ts`), so
 * the default is never reached. It is taken out of the package rather than
 * trusted never to be reached, and a bundle that still names a CDN is no build.
 */
function noCdn(): Plugin {
  const address = /`https:\/\/[\w.-]*jsdelivr\.net\/[^`]*`/g;
  const refusal = '(() => { throw new Error("the engine was started without its file; start it with prepareZXingModule"); })()';
  return {
    name: "edet-no-cdn",
    apply: "build",
    transform(code, id) {
      if (!id.includes("/node_modules/zxing-wasm/")) return null;
      const bare = code.replace(address, refusal);
      return bare === code ? null : { code: bare, map: null };
    },
    generateBundle(_, bundle) {
      for (const [name, file] of Object.entries(bundle)) {
        const text = file.type === "chunk" ? file.code : typeof file.source === "string" ? file.source : "";
        if (/jsdelivr/i.test(text)) this.error(`${name} names a CDN`);
      }
    },
  };
}

export default defineConfig({
  plugins: [svelte(), noCdn()],
  define: {
    __APP_VERSION__: JSON.stringify(pkg.version),
  },
  // EDET_* env vars flow into the client: the dev harness binds each UI
  // instance to its node (EDET_NODE) and founder identity (EDET_FOUNDER).
  envPrefix: ["VITE_", "EDET_"],
  publicDir: "public",
  server: { port: 5173, strictPort: false },
});
