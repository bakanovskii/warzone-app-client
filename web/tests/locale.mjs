import { execFile } from "node:child_process";
import { promisify } from "node:util";
import vm from "node:vm";

// Use the same parser and catalog as the shipped JS, without rebuilding WASM.
const { stdout } = await promisify(execFile)("python3", ["-B", "tools/build/web_locales.py"], {
  cwd: new URL("../../", import.meta.url),
});
const script = new vm.Script(stdout);

export function locale(document, localStorage) {
  const page = { document, localStorage };
  script.runInNewContext(page);
  return page.WarzoneLocale;
}
