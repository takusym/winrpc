import { join } from "path";
import { existsSync } from "fs";

export interface OcrBox {
  text: string;
  confidence: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export interface OcrResult {
  ok: boolean;
  boxes: OcrBox[];
  text: string;
}

const SCRIPT_DIR = join(import.meta.dir, "..");
const OCR_PY = join(SCRIPT_DIR, "ocr.py");

// Candidate python executables in priority order
const PYTHON_CANDIDATES = [
  "C:\\Users\\snomi\\AppData\\Local\\Programs\\Python\\Python310\\python.exe",
  "C:\\Users\\snomi\\AppData\\Local\\Programs\\Python\\Python311\\python.exe",
  "C:\\Users\\snomi\\AppData\\Local\\Programs\\Python\\Python312\\python.exe",
  "C:\\Python310\\python.exe",
  "C:\\Python311\\python.exe",
  "C:\\Python312\\python.exe",
  "python3",
  "python",
];

let _pythonExe: string | null = null;

function findPython(): string {
  if (_pythonExe) return _pythonExe;
  for (const cand of PYTHON_CANDIDATES) {
    if (!cand.includes("\\") || existsSync(cand)) {
      _pythonExe = cand;
      return cand;
    }
  }
  return "python";
}

export async function runOcr(imagePath: string, lang = "ch"): Promise<OcrResult> {
  const py = findPython();
  const proc = Bun.spawn([py, OCR_PY, imagePath, lang], {
    stdout: "pipe",
    stderr: "pipe",
    cwd: SCRIPT_DIR,
    env: {
      ...process.env,
      PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK: "True",
    },
  });
  const [stdout, stderr, code] = await Promise.all([
    new Response(proc.stdout).text(),
    new Response(proc.stderr).text(),
    proc.exited,
  ]);
  if (code !== 0) {
    throw new Error(`OCR process failed (code ${code}): ${stderr.slice(0, 500)}`);
  }
  const boxes: OcrBox[] = JSON.parse(stdout);
  const text = boxes.map((b) => b.text).join("\n");
  return { ok: true, boxes, text };
}

// ── warm worker (keeps the PaddleOCR model loaded between images) ─────────────
// `python ocr.py --serve <lang>` loads the model once, then answers one JSON line
// per JSON line it reads. Re-spawning per image would reload the model (seconds).

/** The worker is gone (it never started, exited, hung or was stopped); the next getOcrWorker() starts another. */
export class OcrWorkerLost extends Error {}
/** The worker did not answer in time and was killed. */
export class OcrTimeout extends OcrWorkerLost {}

export interface OcrWorkerLimits {
  /** Loading the model, which the first run may have to download. */
  startMs: number;
  /** One image. */
  requestMs: number;
  /** Unused for this long, the worker exits and frees its RAM / GPU memory. */
  idleMs: number;
}
const LIMITS: OcrWorkerLimits = { startMs: 10 * 60_000, requestMs: 2 * 60_000, idleMs: 2 * 60_000 };

export class OcrWorker {
  private proc;
  private reader: ReadableStreamDefaultReader<Uint8Array>;
  private buf = "";
  private dec = new TextDecoder();
  private queue: Promise<unknown> = Promise.resolve();
  private ready: Promise<unknown>;
  private limits: OcrWorkerLimits;
  private pending = 0;
  private idle?: ReturnType<typeof setTimeout>;
  private lost?: OcrWorkerLost;

  constructor(lang: string, limits: Partial<OcrWorkerLimits> = {}) {
    this.limits = { ...LIMITS, ...limits };
    const py = findPython();
    this.proc = Bun.spawn([py, OCR_PY, "--serve", lang], {
      stdin: "pipe",
      stdout: "pipe",
      stderr: "inherit",
      cwd: SCRIPT_DIR,
      env: { ...process.env, PADDLE_PDX_DISABLE_MODEL_SOURCE_CHECK: "True" },
      onExit: (_, code, signal) => { this.stop(new OcrWorkerLost(`ocr worker exited (${signal ?? `code ${code}`})`)); },
    });
    this.reader = this.proc.stdout.getReader();
    this.ready = this.reply(this.limits.startMs).then((r) => {
      if (r?.ready !== true) throw this.stop(new OcrWorkerLost("ocr worker sent an invalid reply"));
    });
    this.ready.catch(() => {}); // recognize() reports it
    this.touch();
  }

  /** False once the process has ended or is being stopped. */
  get alive(): boolean {
    return !this.lost;
  }

  /** Put off the idle shutdown. */
  touch() {
    clearTimeout(this.idle);
    if (this.pending > 0 || this.lost) return;
    this.idle = setTimeout(() => this.kill(), this.limits.idleMs);
    this.idle.unref();
  }

  private async readLine(): Promise<string> {
    let i: number;
    while ((i = this.buf.indexOf("\n")) < 0) {
      const { value, done } = await this.reader.read();
      if (done) throw new OcrWorkerLost("ocr worker stdout closed");
      this.buf += this.dec.decode(value, { stream: true });
    }
    const line = this.buf.slice(0, i);
    this.buf = this.buf.slice(i + 1);
    return line;
  }

  /**
   * The next reply line. Anything but a reply in time ends the worker: a late or stray line would
   * otherwise be taken for the answer to the next image.
   */
  private async reply(timeoutMs: number): Promise<any> {
    let timer: ReturnType<typeof setTimeout> | undefined;
    const deadline = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new OcrTimeout(`ocr worker did not answer in ${timeoutMs / 1000}s`)), timeoutMs);
    });
    try {
      return JSON.parse(await Promise.race([this.readLine(), deadline]));
    } catch (e) {
      throw this.stop(e instanceof OcrWorkerLost ? e : new OcrWorkerLost("ocr worker sent an invalid reply"));
    } finally {
      clearTimeout(timer);
    }
  }

  /** OCR an image path through the warm process (serialized — one image at a time). */
  recognize(imagePath: string): Promise<OcrResult> {
    this.pending += 1;
    clearTimeout(this.idle);
    const run = async (): Promise<OcrResult> => {
      await this.ready;
      if (this.lost) throw new OcrWorkerLost(this.lost.message); // not this image's timeout
      try {
        this.proc.stdin.write(JSON.stringify({ path: imagePath }) + "\n");
        await this.proc.stdin.flush();
      } catch {
        throw this.stop(new OcrWorkerLost("ocr worker stdin closed"));
      }
      const r = await this.reply(this.limits.requestMs);
      if (typeof r?.error === "string") throw new Error(`OCR failed: ${r.error}`);
      if (!Array.isArray(r?.boxes)) throw this.stop(new OcrWorkerLost("ocr worker sent an invalid reply"));
      const boxes = r.boxes as OcrBox[];
      return { ok: true, boxes, text: boxes.map((b) => b.text).join("\n") };
    };
    const next = this.queue.then(run).finally(() => {
      this.pending -= 1;
      this.touch();
    });
    this.queue = next.catch(() => undefined);
    return next;
  }

  /** End the process; the first reason is the one every waiting and later request gets. */
  private stop(reason: OcrWorkerLost): OcrWorkerLost {
    if (!this.lost) {
      this.lost = reason;
      clearTimeout(this.idle);
      try { this.proc.kill(); } catch {}
    }
    return this.lost;
  }

  kill() {
    this.stop(new OcrWorkerLost("ocr worker stopped"));
  }
}

const _workers = new Map<string, OcrWorker>();
/** The warm worker for `lang`, started if there is none or the last one ended. */
export function getOcrWorker(lang = "ch"): OcrWorker {
  let w = _workers.get(lang);
  if (!w?.alive) { w = new OcrWorker(lang); _workers.set(lang, w); }
  w.touch();
  return w;
}

/**
 * OCR one image: through the warm worker, else in a process of its own as before (the worker could not
 * start or died, or it could not read this image: the one-shot run then gives the full error). Not after a
 * timeout: the one-shot run has no limit and would most likely hang on the same image.
 */
export async function ocrImage(imagePath: string, lang = "ch"): Promise<OcrResult> {
  try {
    return await getOcrWorker(lang).recognize(imagePath);
  } catch (e) {
    if (e instanceof OcrTimeout) throw e;
    return runOcr(imagePath, lang);
  }
}

// ── diff (appeared / disappeared text boxes between two frames) ───────────────
export interface BoxDiff { added: OcrBox[]; removed: OcrBox[] }

// PaddleOCR re-detects boxes for the SAME static text a few dozen px apart frame
// to frame (the animated HUD shifts detection regions). So match by exact text +
// center within a tolerance, not by a coordinate bucket — otherwise static
// labels churn every frame. A genuinely changed string (different text) won't
// match and correctly diffs as removed+added.
const DEFAULT_TOL = 50; // px center distance
const center = (b: OcrBox): [number, number] => [(b.x1 + b.x2) / 2, (b.y1 + b.y2) / 2];

export function diffBoxes(prev: OcrBox[], cur: OcrBox[], tol = DEFAULT_TOL): BoxDiff {
  const nonEmpty = (bs: OcrBox[]) => bs.filter((b) => b.text.trim().length > 0);
  const p = nonEmpty(prev), c = nonEmpty(cur);
  const matched = new Set<number>();
  const added: OcrBox[] = [];
  for (const cb of c) {
    const [cx, cy] = center(cb);
    let hit = -1;
    for (let i = 0; i < p.length; i++) {
      if (matched.has(i) || p[i]!.text !== cb.text) continue;
      const [px, py] = center(p[i]!);
      if (Math.abs(px - cx) <= tol && Math.abs(py - cy) <= tol) { hit = i; break; }
    }
    if (hit >= 0) matched.add(hit);
    else added.push(cb);
  }
  const removed = p.filter((_, i) => !matched.has(i));
  return { added, removed };
}
