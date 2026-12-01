import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmod,
  mkdir,
  mkdtemp,
  readFile,
  readlink,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { delimiter, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("../", import.meta.url));

test("install-native-macos.sh atomically installs bundle, stamps MonocodeGitCommit, and links CLI", {
  skip: process.platform === "win32",
}, async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "monocode-install-macos-"));
  t.after(() => rm(directory, { recursive: true, force: true }));
  const bin = join(directory, "bin");
  const cliDir = join(directory, "cli-bin");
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
      "--cli-dir",
      cliDir,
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

  const cliLink = join(cliDir, "monocode");
  assert.equal(
    await readlink(cliLink),
    join(dest, "Contents", "Resources", "bin", "monocode"),
  );
  const cliVersion = spawnSync(cliLink, ["--version"], { encoding: "utf8" });
  assert.ifError(cliVersion.error);
  assert.equal(cliVersion.status, 0, cliVersion.stderr);
  assert.equal(cliVersion.stdout.trim(), "Monocode Native 0.16.0");

  // Unrelated files at `<cli-dir>/monocode` must never be overwritten.
  const protectedDir = join(directory, "protected-bin");
  await mkdir(protectedDir, { recursive: true });
  const unrelated = join(protectedDir, "monocode");
  await writeFile(unrelated, "#!/bin/sh\necho keep-me\n");
  await chmod(unrelated, 0o755);

  const reinstall = spawnSync(
    "bash",
    [
      "scripts/install-native-macos.sh",
      "--skip-build",
      "--no-pull",
      "--no-relaunch",
      "--dest",
      dest,
      "--cli-dir",
      protectedDir,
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
  assert.ifError(reinstall.error);
  assert.equal(reinstall.status, 0, reinstall.stdout + reinstall.stderr);
  assert.ok(reinstall.stderr.includes("Skipping CLI symlink"));
  assert.equal(await readFile(unrelated, "utf8"), "#!/bin/sh\necho keep-me\n");
});

test("install-native-macos.sh --pull builds remote branch from a clean worktree without touching dirty local checkout", {
  skip: process.platform === "win32",
}, async (t) => {
  const directory = await mkdtemp(join(tmpdir(), "monocode-install-pull-"));
  t.after(() => rm(directory, { recursive: true, force: true }));

  const gitEnv = {
    ...process.env,
    GIT_AUTHOR_NAME: "Test",
    GIT_AUTHOR_EMAIL: "test@example.com",
    GIT_COMMITTER_NAME: "Test",
    GIT_COMMITTER_EMAIL: "test@example.com",
  };
  const git = (cwd, args) => {
    const res = spawnSync("git", args, { cwd, env: gitEnv, encoding: "utf8" });
    assert.ifError(res.error);
    assert.equal(res.status, 0, `git ${args.join(" ")} failed:\n${res.stdout}\n${res.stderr}`);
    return res.stdout.trim();
  };

  const bare = join(directory, "origin.git");
  const repo = join(directory, "repo");
  const other = join(directory, "other");
  const bin = join(directory, "bin");
  const target = join(directory, "target");
  const dest = join(directory, "Applications", "Monocode Native.app");
  const cargoLog = join(directory, "cargo-env.log");

  await mkdir(bare, { recursive: true });
  await mkdir(bin, { recursive: true });
  git(bare, ["init", "--bare", "-b", "main"]);
  git(directory, ["clone", bare, repo]);

  // Seed a minimal checkout with the real install script and a stub bundler.
  await mkdir(join(repo, "scripts"), { recursive: true });
  await mkdir(join(repo, "crates", "monocode-gpui"), { recursive: true });
  const installScript = await readFile(join(root, "scripts", "install-native-macos.sh"), "utf8");
  await writeFile(join(repo, "scripts", "install-native-macos.sh"), installScript);
  await chmod(join(repo, "scripts", "install-native-macos.sh"), 0o755);
  await writeFile(
    join(repo, "scripts", "bundle-native-macos.sh"),
    `#!/usr/bin/env bash
set -euo pipefail
profile="$1"
target_dir="$2"
version="$3"
bundle="$target_dir/$profile/Monocode Native.app"
mkdir -p "$bundle/Contents/MacOS"
cp "$target_dir/$profile/monocode-gpui" "$bundle/Contents/MacOS/monocode-gpui"
cat > "$bundle/Contents/Info.plist" <<PLIST
<plist><dict>
<key>MonocodeNativeVersion</key><string>$version</string>
<key>MonocodeGitCommit</key><string>\${MONOCODE_NATIVE_GIT_SHORT_SHA:-}</string>
<key>MonocodeRepoRoot</key><string>\${MONOCODE_NATIVE_REPO_ROOT:-}</string>
<key>MonocodeBundleSource</key><string>$(cd "$(dirname "$0")/.." && cat shared.txt)</string>
</dict></plist>
PLIST
`,
  );
  await chmod(join(repo, "scripts", "bundle-native-macos.sh"), 0o755);
  await writeFile(
    join(repo, "crates", "monocode-gpui", "Cargo.toml"),
    '[package]\nname = "monocode-gpui"\nversion = "0.16.0"\n',
  );
  await writeFile(join(repo, "shared.txt"), "base-content\n");

  git(repo, ["add", "."]);
  git(repo, ["commit", "-m", "Initial commit"]);
  git(repo, ["push", "-u", "origin", "main"]);
  const baseSha = git(repo, ["rev-parse", "HEAD"]);

  // Push a newer commit to origin/main from another clone.
  git(directory, ["clone", bare, other]);
  await writeFile(
    join(other, "crates", "monocode-gpui", "Cargo.toml"),
    '[package]\nname = "monocode-gpui"\nversion = "0.17.0"\n',
  );
  await writeFile(join(other, "shared.txt"), "remote-content\n");
  git(other, ["add", "."]);
  git(other, ["commit", "-m", "Remote update"]);
  git(other, ["push", "origin", "main"]);
  const remoteSha = git(other, ["rev-parse", "HEAD"]);
  const remoteShortSha = remoteSha.slice(0, 8);

  // Dirty the local checkout with conflicting edits AND switch to a feature branch.
  git(repo, ["checkout", "-b", "feature/wip"]);
  await writeFile(
    join(repo, "crates", "monocode-gpui", "Cargo.toml"),
    '[package]\nname = "monocode-gpui"\nversion = "0.99.0-dirty"\n',
  );
  await writeFile(join(repo, "shared.txt"), "local-conflicting-edit\n");

  for (const [name, script] of [
    ["uname", "#!/bin/sh\nprintf 'Darwin\\n'\n"],
    ["ditto", "#!/bin/sh\ncp -R \"$1\" \"$2\"\n"],
    [
      "cargo",
      `#!/bin/sh
set -eu
printf 'PWD=%s\nCARGO_TARGET_DIR=%s\nREPO_ROOT=%s\nGIT_SHA=%s\n' "$(pwd)" "$CARGO_TARGET_DIR" "$MONOCODE_NATIVE_REPO_ROOT" "$MONOCODE_NATIVE_GIT_SHA" > "${cargoLog}"
mkdir -p "$CARGO_TARGET_DIR/release"
printf '#!/bin/sh\nexit 0\n' > "$CARGO_TARGET_DIR/release/monocode-gpui"
chmod 755 "$CARGO_TARGET_DIR/release/monocode-gpui"
`,
    ],
  ]) {
    await writeFile(join(bin, name), script);
    await chmod(join(bin, name), 0o755);
  }

  const installed = spawnSync(
    "bash",
    [
      "scripts/install-native-macos.sh",
      "--pull",
      "--no-relaunch",
      "--no-cli",
      "--remote",
      "origin",
      "--branch",
      "main",
      "--dest",
      dest,
    ],
    {
      cwd: repo,
      env: {
        ...gitEnv,
        CARGO_TARGET_DIR: target,
        PATH: `${bin}${delimiter}${process.env.PATH}`,
      },
      encoding: "utf8",
    },
  );
  assert.ifError(installed.error);
  assert.equal(installed.status, 0, installed.stdout + installed.stderr);
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=pulling"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=building"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=bundling"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=installing"));
  assert.ok(installed.stdout.includes("MONOCODE_INSTALL_STAGE=done"));

  // Built from the fetched remote commit, not the dirty checkout.
  const plist = await readFile(join(dest, "Contents", "Info.plist"), "utf8");
  assert.ok(plist.includes("<key>MonocodeNativeVersion</key><string>0.17.0</string>"), plist);
  assert.ok(plist.includes(`<key>MonocodeGitCommit</key><string>${remoteShortSha}</string>`), plist);
  assert.ok(plist.includes("<key>MonocodeBundleSource</key><string>remote-content</string>"), plist);

  const cargoInfo = await readFile(cargoLog, "utf8");
  assert.ok(cargoInfo.includes(`CARGO_TARGET_DIR=${target}`), cargoInfo);
  assert.ok(cargoInfo.includes(`GIT_SHA=${remoteSha}`), cargoInfo);
  assert.ok(!cargoInfo.includes(`PWD=${repo}\n`), `cargo should run in temp worktree, got:\n${cargoInfo}`);
  const canonicalRepo = git(repo, ["rev-parse", "--show-toplevel"]);
  assert.ok(cargoInfo.includes(`REPO_ROOT=${canonicalRepo}`), cargoInfo);

  // Local checkout and branch remain completely untouched, and temp worktree is cleaned up.
  assert.equal(git(repo, ["symbolic-ref", "--short", "HEAD"]), "feature/wip");
  assert.equal(git(repo, ["rev-parse", "HEAD"]), baseSha);
  assert.equal(await readFile(join(repo, "shared.txt"), "utf8"), "local-conflicting-edit\n");
  const worktrees = git(repo, ["worktree", "list", "--porcelain"])
    .split("\n")
    .filter((line) => line.startsWith("worktree "));
  assert.equal(worktrees.length, 1, `expected temporary worktree cleanup, got: ${worktrees.join(", ")}`);
});

