import { afterAll, beforeAll, beforeEach, describe, expect, test } from "bun:test";
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readdirSync, readFileSync, renameSync, rmSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";

// The real ocr.py runs against a stand-in `paddleocr` module: "recognising" a file reads commands from it.
const dir = mkdtempSync(join(tmpdir(), "winrpc-ocr-"));
const log = join(dir, "log");
writeFileSync(join(dir, "paddleocr.py"), `
import os, sys, time
__version__ = "3.0.0"
def log(line):
    with open(os.environ["OCR_TEST_LOG"], "a", encoding="utf-8") as f: f.write(line + "\\n")
class PaddleOCR:
    def __init__(self, lang, **_):
        log("load " + lang + (" serve" if "--serve" in sys.argv else " oneshot"))
        if lang == "broken": sys.exit(3)
        if lang == "no-serve" and "--serve" in sys.argv: sys.exit(3)
    def predict(self, path):
        log("read " + path)
        with open(path, encoding="utf-8") as f: text = f.read()
        if text == "die" and "--serve" in sys.argv: os._exit(9)
        if text == "hang": time.sleep(60)
        if text == "stray": print("a library's own message", flush=True)
        if text == "bad": raise ValueError("cannot decode")
        return [{"rec_texts": [text], "rec_scores": [0.9], "rec_polys": [[(1, 2), (30, 2), (30, 9), (1, 9)]]}]
`);
process.env.OCR_TEST_LOG = log;
process.env.PYTHONPATH = dir;
process.env.PYTHONDONTWRITEBYTECODE = "1";
process.env.PYTHONUTF8 = "0"; // as on Windows, where the standard streams use the code page
process.env.PYTHONIOENCODING = "cp1252";
process.env.IM_UI_LOCK_PATH ??= join(dir, "im-ui.lock");
process.env.WINRPC_TOKEN ??= "test-token-0123456789abcdef";

const { getOcrWorker, OcrTimeout, OcrWorker, OcrWorkerLost } = await import("../src/ocr");
const { ownImagePath, pruneImages, TMP_DIR } = await import("../src/screenshot");
const { captureBackend } = await import("../src/native-capture");
const { makeApp } = await import("../src/server");
const app = makeApp();

const image = (name: string, text: string) => {
  const path = join(dir, name);
  writeFileSync(path, text);
  return path;
};
const lines = (start: string) => readFileSync(log, "utf8").split("\n").filter((l) => l.startsWith(start));
const request = (path: string, init: RequestInit = {}) =>
  app.handle(new Request(`http://local${path}`, {
    ...init,
    headers: { authorization: `Bearer ${process.env.WINRPC_TOKEN}`, ...init.headers as Record<string, string> },
  }));
async function ocr(path: string, lang: string) {
  const res = await request(`/ocr?lang=${lang}`, {
    method: "POST", headers: { "content-type": "application/json" }, body: JSON.stringify({ path }),
  });
  return { status: res.status, body: await res.json() as any };
}

beforeEach(() => writeFileSync(log, ""));
afterAll(() => {
  for (const lang of ["one", "die", "bad", "up", "utf"]) getOcrWorker(lang).kill();
  rmSync(dir, { recursive: true, force: true });
});

describe("OCR worker", () => {
  test("/ocr loads the model once for several requests", async () => {
    const path = image("a.png", "hello");
    for (let i = 0; i < 3; i++) {
      const r = await ocr(path, "one");
      expect(r).toMatchObject({ status: 200, body: { ok: true, text: "hello", boxes: [{ x1: 1, y1: 2, x2: 30, y2: 9 }] } });
    }
    expect(lines("load")).toEqual(["load one serve"]);
    expect(existsSync(path)).toBe(true); // the caller's file
  });

  test("a path outside ASCII, with spaces at its ends, arrives as it is", async () => {
    const r = await getOcrWorker("utf").recognize(image(" 画面 é.png", "文字"));
    expect(r.text).toBe("文字");
  });

  test("a worker that died is replaced, and /ocr answers without it", async () => {
    await expect(getOcrWorker("die").recognize(image("die.png", "die"))).rejects.toBeInstanceOf(OcrWorkerLost);
    expect((await getOcrWorker("die").recognize(image("a.png", "hello"))).text).toBe("hello");
    expect(await ocr(image("die.png", "die"), "die")).toMatchObject({ status: 200, body: { text: "die" } });
    expect(await ocr(image("a.png", "hello"), "no-serve")).toMatchObject({ status: 200, body: { text: "hello" } });
  });

  test("an image that can't be read is an error, not an empty result, and the worker stays", async () => {
    const worker = getOcrWorker("bad");
    const bad = image("bad.png", "bad");
    await expect(worker.recognize(bad)).rejects.toThrow("OCR failed: ValueError: cannot decode");
    const r = await ocr(bad, "bad");
    expect(r.status).toBe(500);
    expect(r.body.error).toContain("OCR process failed (code 1)");
    expect(getOcrWorker("bad")).toBe(worker);
    expect((await worker.recognize(image("a.png", "hello"))).text).toBe("hello");
  });

  test("a hung or confused worker ends, so a late reply never answers the next image", async () => {
    const hung = new OcrWorker("one", { requestMs: 300 });
    const first = hung.recognize(image("hang.png", "hang"));
    const second = hung.recognize(image("a.png", "hello"));
    await expect(first).rejects.toBeInstanceOf(OcrTimeout);
    const err = await second.catch((e) => e);
    expect(err).toBeInstanceOf(OcrWorkerLost);
    expect(err).not.toBeInstanceOf(OcrTimeout);
    const confused = new OcrWorker("one");
    await expect(confused.recognize(image("stray.png", "stray"))).rejects.toBeInstanceOf(OcrWorkerLost);
    expect([hung.alive, confused.alive]).toEqual([false, false]);
  });

  test("an unused worker exits, but not while it works or is asked for", async () => {
    const worker = new OcrWorker("one", { idleMs: 250 });
    expect((await worker.recognize(image("a.png", "hello"))).text).toBe("hello");
    for (let i = 0; i < 5; i++) { await Bun.sleep(100); worker.touch(); }
    expect(worker.alive).toBe(true);
    await Bun.sleep(500);
    expect(worker.alive).toBe(false);
  });
});

describe("image files", () => {
  test("an uploaded image is deleted once it is read, also when that fails", async () => {
    for (const [text, status] of [["hello", 200], ["bad", 500]] as const) {
      writeFileSync(log, "");
      const res = await request("/ocr?lang=up", { method: "POST", headers: { "content-type": "image/png" }, body: text });
      expect(res.status).toBe(status);
      const path = lines("read")[0]!.slice("read ".length);
      expect(path).toStartWith(join(TMP_DIR, "ocr-input-"));
      expect(existsSync(path)).toBe(false);
    }
  });

  test("pruneImages deletes only winrpc's own images that are over a day old", async () => {
    const day = 24 * 60 * 60_000, now = Date.now();
    const id = crypto.randomUUID();
    const old = [`screenshot-${now - day - 1000}-${id}.png`, `ocr-input-${now - day - 1000}-${id}.png`];
    const kept = [
      `screenshot-${now - day + 60_000}-${id}.png`, `screenshot-${now - 2 * day}.png`, `my-screenshot-${now - 2 * day}-${id}.png`,
      `screenshot-${now - 2 * day}-${id}.png.bak`, "screenshot-login.png", "other.png",
    ];
    const sub = join(dir, "prune");
    mkdirSync(sub);
    for (const name of [...old, ...kept]) writeFileSync(join(sub, name), "");
    await pruneImages(sub, now);
    expect(readdirSync(sub).sort()).toEqual(kept.sort());
    await pruneImages(join(dir, "missing")); // no throw
    // and it knows the names the server makes
    const [shot, input] = [ownImagePath("screenshot"), ownImagePath("ocr-input")].map((p) => p.slice(TMP_DIR.length + 1));
    for (const name of [shot!, input!]) writeFileSync(join(sub, name), "");
    await pruneImages(sub, now + 2 * day);
    expect(readdirSync(sub)).not.toContain(shot);
    expect(readdirSync(sub)).not.toContain(input);
  });

  test("the start-up log says which capture is used, and why not the native one", () => {
    const exe = image("winrpc.exe", "");
    expect(captureBackend({ WINRPC_CAPTURE_EXE: exe }, "win32")).toBe(`native worker (${exe})`);
    expect(captureBackend({ WINRPC_CAPTURE_EXE: exe + "x" }, "win32")).toContain(`PowerShell, slower (no native worker at ${exe}x`);
    expect(captureBackend({ WINRPC_CAPTURE_EXE: exe, WINRPC_NO_NATIVE: "1" }, "win32")).toStartWith("PowerShell (");
    expect(captureBackend({}, "linux")).toContain("Windows only");
  });
});

// A shell script stands in for powershell.exe, so not on Windows: there the captures would be real.
describe.skipIf(process.platform === "win32")("/ocr-stream", () => {
  const screen = join(dir, "screen");
  const shots = join(dir, "shots");
  const show = (text: string) => { writeFileSync(screen + ".new", text); renameSync(screen + ".new", screen); };
  mkdirSync(join(dir, "bin"));
  writeFileSync(join(dir, "bin", "powershell"), `#!/bin/sh
while [ $# -gt 0 ]; do [ "$1" = -Dest ] && cp "${screen}" "$2" && echo "$2" >> "${shots}"; shift; done
echo screenshot-ok
`);
  chmodSync(join(dir, "bin", "powershell"), 0o755);

  let server: ReturnType<typeof Bun.spawn>;
  let base = "";
  beforeAll(async () => {
    const probe = Bun.serve({ port: 0, hostname: "127.0.0.1", fetch: () => new Response() });
    base = `http://127.0.0.1:${probe.port}`;
    await probe.stop(true);
    server = Bun.spawn([process.execPath, join(import.meta.dir, "..", "src", "index.ts")], {
      cwd: dir,
      env: { ...process.env, PATH: `${join(dir, "bin")}:${process.env.PATH}`, HOST: "127.0.0.1", PORT: new URL(base).port, WINRPC_UPDATES: "off" },
      stdout: "ignore",
      stderr: "ignore",
    });
    await until(() => fetch(`${base}/health`).then((r) => r.ok, () => false));
  });
  afterAll(() => server.kill());

  /** What the stream sends while `during` runs. */
  async function stream(lang: string, during: (sent: () => string) => Promise<void>) {
    writeFileSync(shots, "");
    const abort = new AbortController();
    const res = await fetch(`${base}/ocr-stream?lang=${lang}&interval=20`, {
      headers: { authorization: `Bearer ${process.env.WINRPC_TOKEN}` }, signal: abort.signal,
    });
    let text = "";
    const reading = (async () => { for await (const c of res.body!) text += new TextDecoder().decode(c); })().catch(() => {});
    try {
      await during(() => text);
    } finally {
      abort.abort();
      await reading;
      await Bun.sleep(150); // the tick that was running
    }
    return { text, shots: readFileSync(shots, "utf8").trim().split("\n") };
  }
  const until = async (what: () => boolean | Promise<boolean>) => {
    for (const end = Date.now() + 4000; !(await what()); await Bun.sleep(10)) if (Date.now() > end) throw new Error("timed out");
  };
  const taken = () => readFileSync(shots, "utf8").split("\n").length - 1;

  test("reads a frame only when it changed, and deletes every frame", async () => {
    show("one");
    const s = await stream("stream", async (sent) => {
      await until(() => sent().includes('"one"') && taken() >= 5);
      expect(lines("read").length).toBe(1);
      show("two");
      await until(() => sent().includes('data: + 1 2 30 9 "two"'));
    });
    expect(s.text).toContain('data: - 1 2 30 9 "one"');
    expect(lines("read").length).toBe(2);
    expect(s.shots.length).toBeGreaterThanOrEqual(6);
    expect(s.shots.filter((p) => existsSync(p))).toEqual([]);
  });

  test("goes on after a frame that failed and a worker that died", async () => {
    show("one");
    await stream("strm-bad", async (sent) => {
      await until(() => sent().includes('"one"'));
      show("bad");
      await until(() => sent().includes("event: error\ndata: Error: OCR failed: ValueError"));
      expect(sent()).not.toContain("data: -"); // a failed read is not an empty screen
      show("die");
      await until(() => sent().includes("ocr worker"));
      show("two");
      await until(() => sent().includes('"two"'));
    });
  });

  test("says so and ends when the worker keeps dying", async () => {
    show("one");
    const s = await stream("broken", () => until(() => lines("load").length >= 3).then(() => Bun.sleep(300)));
    expect(s.text.match(/event: error/g)?.length).toBe(3);
    expect(lines("load").length).toBe(3);
  });
});
