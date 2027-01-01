// Opens a web bundle in headless Chrome with software WebGPU, and checks that
// it starts and draws. Plain Node (22 or later), no packages.
//
//   node scripts/web-smoke.mjs <bundle folder> [--moves] [--shots <folder>]
//
// It fails on a page error or a panic, when the page shows its error card, and
// when the page stays (nearly) one flat colour. The page hides "Loading…"
// before WebGPU is ready, so only the pixels show that it is. `--moves`: two
// screenshots must differ too, for a movie that plays by itself.
//
// `CHROME` names the browser (default: `google-chrome`). Screenshots go to
// `target/web-smoke/`, or the folder given.

import { spawn } from "node:child_process";
import { mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { basename, extname, join, normalize, resolve } from "node:path";
import { parseArgs } from "node:util";

// Generous: the CPU compiles every shader and draws every pixel, and a page
// busy with that answers late.
const START_MS = 180_000;
const ANSWER_MS = 90_000;
// Small, for the same reason.
const SIZE = { width: 480, height: 320 };
const TYPES = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };

const sleep = (ms) => new Promise((done) => setTimeout(done, ms));

/** Serves `root` on a free local port. */
async function serve(root) {
  const server = createServer(async (request, response) => {
    const path = normalize(decodeURIComponent(new URL(request.url, "http://localhost").pathname));
    // Chrome asks for it by itself; bundles have none.
    if (path === "/favicon.ico") return response.writeHead(204).end();
    try {
      const bytes = await readFile(join(root, path === "/" ? "index.html" : path));
      const type = TYPES[extname(path) || ".html"] ?? "application/octet-stream";
      response.writeHead(200, { "content-type": type }).end(bytes);
    } catch {
      response.writeHead(404).end();
    }
  });
  await new Promise((done) => server.listen(0, "127.0.0.1", done));
  return server;
}

/** Starts Chrome, and gives the address of its DevTools once it says so. */
async function startChrome(profile) {
  const chrome = spawn(process.env.CHROME ?? "google-chrome", [
    "--headless=new",
    "--remote-debugging-port=0",
    `--user-data-dir=${profile}`,
    "--no-first-run",
    "--mute-audio",
    // All of these: with fewer, Chrome finds no adapter, or loses the device.
    "--enable-unsafe-webgpu",
    "--use-webgpu-adapter=swiftshader",
    "--enable-unsafe-swiftshader",
    "--enable-features=Vulkan",
    "--use-vulkan=swiftshader",
    "--use-angle=swiftshader",
    "about:blank",
  ]);
  const address = await new Promise((done, fail) => {
    let log = "";
    chrome.stderr.on("data", (data) => {
      log += data;
      const found = log.match(/DevTools listening on (ws:\S+)/);
      if (found) done(found[1]);
    });
    chrome.on("error", fail);
    chrome.on("exit", (code) => fail(new Error(`Chrome exited with ${code}:\n${log}`)));
    setTimeout(() => fail(new Error(`Chrome didn't start:\n${log}`)), ANSWER_MS).unref();
  });
  return { chrome, address };
}

/** A DevTools connection: `send` asks, `listen` hears every event. */
async function connect(address) {
  const socket = new WebSocket(address);
  await new Promise((done, fail) => {
    socket.onopen = done;
    socket.onerror = () => fail(new Error("couldn't connect to DevTools"));
  });
  const waiting = new Map();
  const listeners = [];
  let last = 0;
  socket.onmessage = ({ data }) => {
    const message = JSON.parse(data);
    if (!message.id) return listeners.forEach((listener) => listener(message));
    const { done, fail } = waiting.get(message.id);
    waiting.delete(message.id);
    message.error ? fail(new Error(message.error.message)) : done(message.result);
  };
  const send = (method, params = {}, sessionId) =>
    new Promise((done, fail) => {
      const id = ++last;
      waiting.set(id, { done, fail });
      socket.send(JSON.stringify({ id, method, params, sessionId }));
      setTimeout(() => fail(new Error(`no answer to ${method}`)), ANSWER_MS).unref();
    });
  return { send, listen: (listener) => listeners.push(listener), close: () => socket.close() };
}

/** What a page event says is wrong, if anything. */
function problem({ method, params }) {
  switch (method) {
    case "Runtime.exceptionThrown":
      return params.exceptionDetails.exception?.description ?? params.exceptionDetails.text;
    case "Runtime.consoleAPICalled":
      return params.type === "error"
        ? params.args.map((arg) => arg.value ?? arg.description).join(" ")
        : undefined;
    case "Log.entryAdded":
      return params.entry.level === "error" ? `${params.entry.text} ${params.entry.url ?? ""}` : undefined;
    case "Inspector.targetCrashed":
      return "the page crashed";
  }
}

// Run in the page, which can decode its own screenshot: the share of pixels
// that aren't the commonest colour.
const DRAWN = async (png) => {
  const image = await createImageBitmap(await (await fetch(`data:image/png;base64,${png}`)).blob());
  const context = new OffscreenCanvas(image.width, image.height).getContext("2d");
  context.drawImage(image, 0, 0);
  const pixels = new Uint32Array(context.getImageData(0, 0, image.width, image.height).data.buffer);
  const counts = new Map();
  for (const pixel of pixels) counts.set(pixel, (counts.get(pixel) ?? 0) + 1);
  return 1 - Math.max(...counts.values()) / pixels.length;
};

async function check(folder, { moves, shots }) {
  const name = basename(resolve(folder));
  const server = await serve(resolve(folder));
  const profile = await mkdtemp(join(tmpdir(), "web-smoke-"));
  let chrome, devtools;
  try {
    let address;
    ({ chrome, address } = await startChrome(profile));
    devtools = await connect(address);
    const { targetId } = await devtools.send("Target.createTarget", { url: "about:blank" });
    const { sessionId } = await devtools.send("Target.attachToTarget", { targetId, flatten: true });
    const page = (method, params) => devtools.send(method, params, sessionId);
    const problems = [];
    devtools.listen((event) => {
      const found = problem(event);
      if (found) problems.push(found);
    });
    for (const domain of ["Runtime", "Log", "Page", "Inspector"]) await page(`${domain}.enable`);
    await page("Emulation.setDeviceMetricsOverride", { ...SIZE, deviceScaleFactor: 1, mobile: false });
    await page("Page.navigate", { url: `http://127.0.0.1:${server.address().port}/` });

    const ask = async (expression) => {
      const { result, exceptionDetails } = await page("Runtime.evaluate", {
        expression,
        awaitPromise: true,
        returnByValue: true,
      });
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
      return result.value;
    };
    const shoot = async (which) => {
      const { data } = await page("Page.captureScreenshot", { format: "png" });
      await mkdir(shots, { recursive: true });
      await writeFile(join(shots, `${name}-${which}.png`), Buffer.from(data, "base64"));
      return data;
    };
    // The error card, or "Loading…" while it's up.
    const card = () =>
      ask(`(() => { const s = document.getElementById("status");
        return !s ? "no page yet" : s.hidden ? "" : s.innerText.replace(/\\s+/g, " "); })()`);
    const stop = () => {
      if (problems.length) throw new Error(problems.join("\n"));
    };

    const deadline = Date.now() + START_MS;
    let first, drawn, shown;
    for (;;) {
      stop();
      shown = await card();
      first = await shoot("first");
      drawn = shown ? 0 : await ask(`(${DRAWN})("${first}")`);
      if (drawn > 0.01) break;
      if (Date.now() > deadline) throw new Error(shown ? `the page says: ${shown}` : "the page stayed blank");
      await sleep(250);
    }
    while (moves) {
      await sleep(250);
      stop();
      if ((await shoot("later")) !== first) break;
      if (Date.now() > deadline) throw new Error("nothing moves");
    }
    // Errors can come after the first frames.
    await sleep(1000);
    shown = await card();
    stop();
    if (shown) throw new Error(`the page says: ${shown}`);
    console.log(`${name}: ok, ${(drawn * 100).toFixed(0)}% of the page isn't its commonest colour`);
  } finally {
    if (chrome && chrome.exitCode === null) {
      const gone = new Promise((done) => chrome.once("exit", done));
      // Asked first: killing a wrapper, like Flatpak's, leaves Chrome running.
      await devtools?.send("Browser.close").catch(() => {});
      await Promise.race([gone, sleep(5000)]);
      if (chrome.exitCode === null) chrome.kill("SIGKILL");
    }
    devtools?.close();
    server.close();
    await rm(profile, { recursive: true, force: true, maxRetries: 5 });
  }
}

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: { moves: { type: "boolean" }, shots: { type: "string", default: "target/web-smoke" } },
});
if (positionals.length !== 1) {
  console.error("usage: node scripts/web-smoke.mjs <bundle folder> [--moves] [--shots <folder>]");
  process.exit(2);
}
try {
  await check(positionals[0], values);
  process.exit(0);
} catch (error) {
  console.error(`${positionals[0]}: ${error.message}`);
  process.exit(1);
}
