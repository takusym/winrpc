import { mkdirSync } from "fs";
import { join } from "path";
import { captureNative } from "./native-capture";
import { runPowerShellFile } from "./powershell";

const PS_DIR = join(import.meta.dir, "ps");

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
  const tmpDir = process.platform === "win32" ? "C:\\tmp" : "/tmp";
  mkdirSync(tmpDir, { recursive: true });
  const dest = opts.outPath ?? join(tmpDir, `screenshot-${Date.now()}-${crypto.randomUUID()}.png`);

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
