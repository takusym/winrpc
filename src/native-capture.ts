import { existsSync } from "node:fs";
import { join } from "node:path";
import type { ScreenshotOptions } from "./screenshot";

const checkoutWorker = join(import.meta.dir, "..", "rs", "target", "release", "winrpc.exe");

function spawnWorker(executable: string) {
  const process = Bun.spawn([executable, "__capture-worker"], {
    stdin: "pipe",
    stdout: "pipe",
    stderr: "inherit",
    windowsHide: true,
  });
  const reader = process.stdout.getReader();
  const decoder = new TextDecoder();
  let buffered = "";

  async function nextLine(): Promise<string> {
    for (;;) {
      const newline = buffered.indexOf("\n");
      if (newline >= 0) {
        const line = buffered.slice(0, newline).trimEnd();
        buffered = buffered.slice(newline + 1);
        return line;
      }

      const chunk = await reader.read();
      if (chunk.done) throw new Error("capture worker exited");
      buffered += decoder.decode(chunk.value, { stream: true });
    }
  }

  return { process, nextLine };
}

let worker: ReturnType<typeof spawnWorker> | undefined;
let unavailable = false;
let queued: Promise<unknown> = Promise.resolve();

async function readReply(current: NonNullable<typeof worker>, timeout: number): Promise<string> {
  let timer: ReturnType<typeof setTimeout> | undefined;
  const deadline = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error("capture worker timed out")), timeout);
  });
  try {
    return await Promise.race([current.nextLine(), deadline]);
  } finally {
    clearTimeout(timer);
  }
}

/**
 * How this server takes screenshots, for its start-up log: a missing worker is otherwise only noticeable
 * as slow captures.
 */
export function captureBackend(env: Record<string, string | undefined> = process.env, platform: string = process.platform): string {
  if (platform !== "win32") return "none (Windows only)";
  if (env.WINRPC_NO_NATIVE !== undefined) return "PowerShell (WINRPC_NO_NATIVE is set)";
  const executable = env.WINRPC_CAPTURE_EXE ?? checkoutWorker;
  return existsSync(executable)
    ? `native worker (${executable})`
    : `PowerShell, slower (no native worker at ${executable}; build it or set WINRPC_CAPTURE_EXE)`;
}

async function capture(options: ScreenshotOptions, dest: string): Promise<boolean> {
  if (process.platform !== "win32" || process.env.WINRPC_NO_NATIVE !== undefined || unavailable) {
    return false;
  }
  if (!worker || worker.process.exitCode !== null) {
    const executable = process.env.WINRPC_CAPTURE_EXE ?? checkoutWorker;
    if (!existsSync(executable)) return false;
    let candidate;
    try {
      candidate = spawnWorker(executable);
      if (await readReply(candidate, 3_000) !== "winrpc-capture/1") {
        throw new Error("unsupported capture worker protocol");
      }
      worker = candidate;
    } catch (error) {
      candidate?.process.kill();
      unavailable = true;
      console.warn("[winrpc] Native capture unavailable:", error);
      return false;
    }
  }

  const current = worker;
  let reply: { ok: boolean; error?: string };
  try {
    current.process.stdin.write(JSON.stringify({
      dest,
      window: options.window,
      process: options.process,
      foreground: options.foreground !== false,
      crop: options.crop,
      maxWidth: options.maxWidth,
    }) + "\n");
    await current.process.stdin.flush();
    reply = JSON.parse(await readReply(current, 45_000));
    if (typeof reply?.ok !== "boolean" || (!reply.ok && typeof reply.error !== "string")) {
      throw new Error("invalid capture worker reply");
    }
  } catch (error) {
    current.process.kill();
    worker = undefined;
    throw new Error("Screenshot failed: " + (error instanceof Error ? error.message : String(error)));
  }
  if (!reply.ok) throw new Error("Screenshot failed: " + reply.error);
  return true;
}

/** One request at a time on the private worker pipe, including full-screen captures. */
export function captureNative(options: ScreenshotOptions, dest: string): Promise<boolean> {
  const result = queued.then(() => capture(options, dest));
  queued = result.catch(() => {});
  return result;
}
