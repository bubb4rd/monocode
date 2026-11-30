import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));

test("install-native-macos.sh atomically installs bundle and stamps MonocodeGitCommit", {
  skip: process.platform === "win32",
}, async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "monocode-install-macos-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const bin = join(directory, "bin");
  const target = join(directory, "target");
  const release = join(target, "release");
  const dest = join(directory, "Applications", "Monocode Native.app");
  await mkdir(bin, { recursive: true });
  await mkdir(release, { recursive: true });

  // Fake existing installation to verify atomic replacement.
  await mkdir(join(dest, "Contents"), { recursive: true });
  await writeFile(join(dest, "Contents", "stale.txt"), "old-install");

  const executable = join(release, "monocode-gpui");
  await writeFile(executable, "#!/bin/sh\nprintf 'Monocode Native 0.16.0\\n'\n");
  await chmod(executable, 0o755);

  for (const [name, script] of [
    ["uname", "#!/bin/sh\nprintf 'Darwin\\n'\n"],
    ["codesign", "#!/bin/sh\nexit 0\n"],
    ["ditto", "#!/bin/sh\ncp -R \"$1\" \"$2\"\n"],
  ]) {
    await writeFile(join(bin, name), script);
    await chmod(join(bin, name), 0o755);
  }

  const installed = spawnSync(
    "bash",
    [
      "scripts/install-native-macos.sh",
      "--skip-build",
      "--no-pull",
      "--no-relaunch",
      "--dest",
      dest,
    ],
    {
      cwd: root,
      env: {
        ...process.env,
        CARGO_TARGET_DIR: target,
        PATH: `${bin}${delimiter}${process.env.PATH}`,
      },
      encoding: "utf8",
    },
  );
  assert.ifError(installed.error);
  assert.equal(installed.status, 0, installed.stdout + installed.stderr);
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=bundling"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=installing"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=done"));

  const plist = await readFile(join(dest, "Contents", "Info.plist"), "utf8");
  assert.ok(plist.includes("<key>MonocodeDataMode</key><string>monocode-data</string>"));
  assert.ok(plist.includes("<key>MonocodeGitCommit</key><string>"));
  await assert.rejects(readFile(join(dest, "Contents", "stale.txt")));
});
