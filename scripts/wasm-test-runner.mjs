// Runs a `cargo test --target wasm32-unknown-unknown` binary in Node, without
// the wasm-bindgen CLI. `scripts/check.sh test` uses it for the replays.
//
// The tests must be pure logic: any import they call throws. A panic stops
// the module, so the first failing test ends the run. Its message is lost (the
// target has no output), but the stack names the test.
import { readFileSync } from "node:fs";

// A panic's own frames use up Node's usual 10 before reaching the test's name.
Error.stackTraceLimit = 100;

const [file, ...rest] = process.argv.slice(2);
// Cargo adds --quiet itself when it's set to be quiet.
const args = rest.filter((arg) => arg !== "--quiet");
if (args.length > 0) {
  // There's no way to pass them on, and running everything would mislead.
  console.error(`this runner always runs every test: it can't take ${args.join(" ")}`);
  process.exit(1);
}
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
