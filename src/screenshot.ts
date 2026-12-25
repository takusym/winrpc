import { mkdirSync } from "fs";
import { readdir, unlink } from "fs/promises";
import { join } from "path";
import { captureNative } from "./native-capture";
import { runPowerShellFile } from "./powershell";

const PS_DIR = join(import.meta.dir, "ps");

/** Where captures and uploaded images go. Shared with other tools on Windows. */
export const TMP_DIR = process.platform === "win32" ? "C:\\tmp" : "/tmp";

/** A path of winrpc's own for one image; pruneImages() recognises the name. */
export function ownImagePath(kind: "screenshot" | "ocr-input"): string {
  return join(TMP_DIR, `${kind}-${Date.now()}-${crypto.randomUUID()}.png`);
}

// Only the exact names ownImagePath() makes: the directory holds other tools' files, and files a caller named.
const OWN_IMAGE = /^(?:screenshot|ocr-input)-(\d{13})-[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}\.png$/;
const KEEP_IMAGES_MS = 24 * 60 * 60_000;
const PRUNE_EVERY_MS = 60 * 60_000;
let nextPrune = 0;

/** Delete winrpc's own images older than a day (a client may read X-Screenshot-Path until then). */
export async function pruneImages(dir = TMP_DIR, now = Date.now()): Promise<void> {
  for (const name of await readdir(dir).catch(() => [])) {
    const made = OWN_IMAGE.exec(name)?.[1];
    if (made && now - Number(made) > KEEP_IMAGES_MS) await unlink(join(dir, name)).catch(() => {});
  }
}

export interface ScreenshotOptions {
  /** Output PNG path. Defaults to a timestamped file under the temp dir. */
  outPath?: string;
  /** Capture only the window whose title contains this substring (case-insensitive). */
  window?: string;
  /** Capture only the window owned by a process with this name (e.g. "OxygenNotIncluded"). */
  process?: string;
  /** Bring the matched window to the foreground (and restore if minimized) before capture. Default true when targeting a window. */
  foreground?: boolean;
  /** Crop to a rectangle "x,y,w,h" relative to the captured area. Values <= 1 are fractions of the screen/window size; otherwise pixels. */
  crop?: string;
  /** Downscale the result to at most this width (px), preserving aspect ratio. 0/undefined = no scaling. */
  maxWidth?: number;
}

/**
 * Capture the full primary screen, or a specific window if `window`/`process`
 * is given. Returns the saved PNG path.
 *
 * Uses the native Windows worker when available, with the PowerShell scripts
 * as a fallback for installations that lack the native binary.
 */
export async function takeScreenshot(opts: ScreenshotOptions = {}): Promise<string> {
  mkdirSync(TMP_DIR, { recursive: true });
  const dest = opts.outPath ?? ownImagePath("screenshot");
  if (Date.now() >= nextPrune) {
    nextPrune = Date.now() + PRUNE_EVERY_MS;
    void pruneImages(); // in the background: it must not delay the capture
  }

  if (await captureNative(opts, dest)) return dest;

  let r: Awaited<ReturnType<typeof runPowerShellFile>>;
  if (opts.window || opts.process) {
    const args = ["-Dest", dest];
    if (opts.process) args.push("-ProcName", opts.process);
    if (opts.window) args.push("-TitleMatch", opts.window);
    if (opts.foreground !== false) args.push("-Foreground"); // default true for window capture
    if (opts.crop) args.push("-Crop", opts.crop);
    if (opts.maxWidth) args.push("-MaxWidth", String(opts.maxWidth));
    r = await runPowerShellFile(join(PS_DIR, "screenshot-window.ps1"), args, { timeout: 45_000 });
  } else {
    const args = ["-Dest", dest];
    if (opts.crop) args.push("-Crop", opts.crop);
    if (opts.maxWidth) args.push("-MaxWidth", String(opts.maxWidth));
    r = await runPowerShellFile(join(PS_DIR, "screenshot-screen.ps1"), args, { timeout: 45_000 });
  }

  if (!r.ok || !r.stdout.includes("screenshot-ok")) {
    const reason = r.stdout.match(/screenshot-err:(\S+)/)?.[1] ?? r.stderr;
    throw new Error(`Screenshot failed: ${reason}`);
  }
  return dest;
}
