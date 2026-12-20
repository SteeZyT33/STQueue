// Run with Node 26 from the repository after installing the locked Pi runtime.
import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";

const runtime = join(process.env.LOCALAPPDATA, "STQueue", "pi", "runtime");
const adapter = readFileSync(new URL("review.mjs", import.meta.url), "utf8");
const approved = ["timing", "recurrence"];
function sample(plan) {
  return spawnSync(process.execPath,
    ["--permission", "--allow-fs-read=" + runtime, "--no-addons", "--input-type=module", "--eval", adapter],
    { cwd: runtime, env: { SystemRoot: process.env.SystemRoot }, windowsHide: true,
      encoding: "utf8", timeout: 15000,
      input: [{ approved }, plan, { duration_seconds: 12 }, { other_matching_failures_in_repo: 2 },
        { why: "Time limit reached.", check: "What limit was configured?" }].map(x => JSON.stringify(x)).join("\n") + "\n" });
}
test("Pi dispatches only registered reads and reports their order", () => {
  const result = sample(approved);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.stdout.trim().split(/\r?\n/).map(line => JSON.parse(line)),
    ["plan", { read: "timing" }, { read: "recurrence" }, { explain: approved }, "done"]);
});
test("an unregistered read cannot complete the loop", () => {
  const result = sample(["signals"]);
  assert.notEqual(result.status, 0);
  assert.equal(result.stdout.trim(), '"plan"');
});
