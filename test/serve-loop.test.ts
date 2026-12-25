import { afterAll, describe, expect, test } from "bun:test";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "fs";
import { tmpdir } from "os";
import { join } from "path";

// The real supervisor script, with shell scripts for `git` and bun, and its C:\tmp files in a directory of
// this test. Needs PowerShell; not on Windows, where the stand-ins (and winget) would be the real programs.
const pwsh = process.platform === "win32" ? null : Bun.which("pwsh");

describe.skipIf(!pwsh)("serve-loop.ps1", () => {
  const dir = mkdtempSync(join(tmpdir(), "winrpc-loop-"));
  afterAll(() => rmSync(dir, { recursive: true, force: true }));

  test("restarts at once after a redeploy, and waits longer after each quick crash", async () => {
    const bin = join(dir, "bin"), starts = join(dir, "starts"), ends = join(dir, "ends");
    mkdirSync(bin);
    mkdirSync(join(dir, "node_modules"));
    writeFileSync(starts, "");
    writeFileSync(ends, "");
    const program = (name: string, body: string) => writeFileSync(join(bin, name), `#!/bin/sh\n${body}\n`, { mode: 0o755 });
    program("git", `case "$1" in rev-parse) echo 0123456789abcdef;; ls-remote) printf '0123456789abcdef\\trefs/heads/main\\n';; esac`);
    // The first server runs for a while and is asked to redeploy (exit 2); every later one crashes at once.
    program("bun", `
date +%s%3N >> "${starts}"
code=1
[ "$(wc -l < "${starts}")" -eq 1 ] && sleep 6 && code=2
date +%s%3N >> "${ends}"
exit $code`);
    const script = readFileSync(join(import.meta.dir, "..", "scripts", "serve-loop.ps1"), "utf8");
    writeFileSync(join(dir, "serve-loop.ps1"), script.replaceAll("C:\\tmp\\", `${dir}/`));

    const loop = Bun.spawn([pwsh!, "-NoProfile", "-NonInteractive", "-File", join(dir, "serve-loop.ps1")], {
      env: { ...process.env, PATH: `${bin}:${process.env.PATH}`, WINRPC_DIR: dir, WIN_BUN_EXE: join(bin, "bun"), AHK_EXE: join(bin, "bun") },
      stdout: "ignore",
      stderr: "ignore",
    });
    const times = (file: string) => readFileSync(file, "utf8").trim().split("\n").map(Number);
    try {
      for (const end = Date.now() + 50_000; times(starts).length < 4 && Date.now() < end; ) await Bun.sleep(100);
    } finally {
      loop.kill();
      await loop.exited;
    }
    const [s, e] = [times(starts), times(ends)];
    const waits = [1, 2, 3].map((i) => s[i]! - e[i - 1]!);
    console.log("ms from exit to next start:", waits.join(", "));
    expect(waits[0]).toBeLessThan(1900); // the poll takes up to 15 s, the pause was 2 s
    expect(waits[1]).toBeGreaterThanOrEqual(1900);
    expect(waits[1]).toBeLessThan(3900);
    expect(waits[2]).toBeGreaterThanOrEqual(3900);
    expect(readFileSync(join(dir, "winrpc-serve-loop.log"), "utf8")).toContain("winrpc exited (code=2, upstreamChanged=False), restarting in 0s");
  }, 60_000);
});
