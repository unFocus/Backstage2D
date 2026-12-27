// Runs a `cargo test --target wasm32-unknown-unknown` binary in Node, without
// the wasm-bindgen CLI. `scripts/check.sh test` uses it for the replays.
//
// The tests must be pure logic: any import they call throws. A panic stops
// the module, so the first failing test ends the run. Its message is lost (the
// target has no output), but the stack names the test.
import { readFileSync } from "node:fs";

const file = process.argv[2];
const module = new WebAssembly.Module(readFileSync(file));
const imports = {};
for (const { module: from, name } of WebAssembly.Module.imports(module)) {
  (imports[from] ??= {})[name] = () => {
    throw new Error(`the test called ${from}.${name}, which this runner doesn't provide`);
  };
}
const { exports } = new WebAssembly.Instance(module, imports);

let status;
try {
  status = exports.main(0, 0);
} catch (error) {
  console.error(error);
  console.error("\nA wasm32 test failed: the stack above names it. Run it natively for its message.");
  process.exit(1);
}
if (status !== 0) {
  console.error(`the tests ended with status ${status}`);
  process.exit(1);
}
console.log("wasm32 tests passed");
