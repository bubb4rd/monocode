#!/usr/bin/env bash
# Build, bundle, and atomically install Monocode Native.app on macOS.
set -euo pipefail

export PATH="$PATH:$HOME/.cargo/bin:/opt/homebrew/bin:/usr/local/bin"

if [ "$(uname -s)" != Darwin ]; then
  echo 'Monocode Native macOS installer must be run on macOS.' >&2
  exit 1
fi

repo_root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$repo_root"

do_pull=0
do_relaunch=0
skip_build=0
dest="/Applications/Monocode Native.app"
remote="${MONOCODE_NATIVE_GIT_REMOTE:-origin}"
branch="${MONOCODE_NATIVE_GIT_BRANCH:-main}"
profile="release"
jobs="${CARGO_BUILD_JOBS:-$(sysctl -n hw.ncpu 2>/dev/null || echo 4)}"

usage() {
  cat <<'EOF'
Usage: scripts/install-native-macos.sh [options]

Options:
  --pull                 Fetch and fast-forward the target branch before building
  --no-pull              Build the current HEAD without pulling (default)
  --relaunch             Quit any running Monocode Native and reopen after install
  --no-relaunch          Leave relaunching to the caller (default)
  --dest <path>          Destination .app bundle (default: /Applications/Monocode Native.app)
  --remote <name>        Git remote for --pull (default: origin)
  --branch <name>        Git branch for --pull (default: main)
  --profile <name>       Cargo profile: release or native-dev (default: release)
  --jobs <n>             Cargo parallel jobs (default: CPU count)
  --skip-build           Skip cargo build and bundle an existing binary
  -h, --help             Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --pull) do_pull=1; shift ;;
    --no-pull) do_pull=0; shift ;;
    --relaunch) do_relaunch=1; shift ;;
    --no-relaunch) do_relaunch=0; shift ;;
    --dest) dest="$2"; shift 2 ;;
    --remote) remote="$2"; shift 2 ;;
    --branch) branch="$2"; shift 2 ;;
    --profile) profile="$2"; shift 2 ;;
    --jobs) jobs="$2"; shift 2 ;;
    --skip-build) skip_build=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done

case "$profile" in
  release) cargo_profile_args=(--release); data_mode="monocode-data" ;;
  native-dev) cargo_profile_args=(--profile native-dev); data_mode="dev-data" ;;
  *) echo "Unsupported profile: $profile" >&2; exit 2 ;;
esac

if [ "$do_pull" -eq 1 ]; then
  echo "MONOCODE_INSTALL_STAGE=pulling"
  current_branch="$(git symbolic-ref --quiet --short HEAD || true)"
  if [ "$current_branch" != "$branch" ]; then
    echo "Cannot pull $remote/$branch while checked out on '${current_branch:-detached HEAD}'." >&2
    echo "Switch to '$branch' or run npm run native:install:local to build your current branch." >&2
    exit 1
  fi
  GIT_TERMINAL_PROMPT=0 git fetch --quiet "$remote" "$branch"
  if ! GIT_TERMINAL_PROMPT=0 git merge --ff-only "$remote/$branch"; then
    echo "Could not fast-forward '$branch' to '$remote/$branch'. Check git status or resolve local changes first." >&2
    exit 1
  fi
fi

git_sha="$(git rev-parse HEAD 2>/dev/null || true)"
git_short_sha="$(git rev-parse --short=8 HEAD 2>/dev/null || true)"
version="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' crates/monocode-gpui/Cargo.toml | head -n 1)"
if [ -z "$version" ]; then
  version="$(sed -n '/^\[workspace\.package\]/,/^\[/s/^version = "\([^"]*\)".*/\1/p' crates/monocode-gpui/Cargo.toml | head -n 1)"
fi
if [ -z "$version" ]; then
  echo "Could not determine monocode-gpui version from crates/monocode-gpui/Cargo.toml" >&2
  exit 1
fi

export CARGO_BUILD_JOBS="$jobs"
export MONOCODE_NATIVE_VERSION="${MONOCODE_NATIVE_VERSION:-$version}"
export MONOCODE_NATIVE_GIT_SHA="$git_sha"
export MONOCODE_NATIVE_GIT_SHORT_SHA="$git_short_sha"
export MONOCODE_NATIVE_REPO_ROOT="$repo_root"
export MONOCODE_NATIVE_GIT_REMOTE="$remote"
export MONOCODE_NATIVE_GIT_BRANCH="$branch"

target_dir="${CARGO_TARGET_DIR:-crates/monocode-gpui/target}"

if [ "$skip_build" -eq 0 ]; then
  echo "MONOCODE_INSTALL_STAGE=building"
  cargo build \
    --manifest-path crates/monocode-gpui/Cargo.toml \
    --locked \
    -p monocode-gpui \
    "${cargo_profile_args[@]}"
fi

echo "MONOCODE_INSTALL_STAGE=bundling"
bash scripts/bundle-native-macos.sh "$profile" "$target_dir" "$MONOCODE_NATIVE_VERSION" "$data_mode"

source_bundle="$target_dir/$profile/Monocode Native.app"
if [ ! -d "$source_bundle" ]; then
  echo "Expected bundle was not produced: $source_bundle" >&2
  exit 1
fi

echo "MONOCODE_INSTALL_STAGE=installing"
dest_parent="$(dirname "$dest")"
mkdir -p "$dest_parent"
stage="$(mktemp -d "$dest_parent/.monocode-install.XXXXXX")"
backup="$stage/previous.app"
staged_app="$stage/Monocode Native.app"

cleanup() {
  if [ -d "$stage" ]; then
    rm -rf "$stage"
  fi
}
trap cleanup EXIT

ditto "$source_bundle" "$staged_app"

if [ -e "$dest" ]; then
  mv "$dest" "$backup"
  if ! mv "$staged_app" "$dest"; then
    mv "$backup" "$dest" || true
    echo "Failed to replace $dest; restored previous installation." >&2
    exit 1
  fi
else
  mv "$staged_app" "$dest"
fi

# Refresh macOS bundle timestamp & LaunchServices icon cache so updated icons appear immediately.
touch "$dest"
lsregister="/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"
if [ -x "$lsregister" ]; then
  "$lsregister" -f "$dest" >/dev/null 2>&1 || true
fi

echo "MONOCODE_INSTALL_STAGE=done"
printf 'Installed: %s (v%s %s)\n' "$dest" "$MONOCODE_NATIVE_VERSION" "${git_short_sha:-unknown}"

if [ "$do_relaunch" -eq 1 ]; then
  if pgrep -f "$dest/Contents/MacOS/monocode-gpui" >/dev/null 2>&1; then
    osascript -e 'tell application id "dev.usemono.gpui" to quit' >/dev/null 2>&1 || true
    for _ in $(seq 1 25); do
      if ! pgrep -f "$dest/Contents/MacOS/monocode-gpui" >/dev/null 2>&1; then
        break
      fi
      sleep 0.2
    done
  fi
  open "$dest"
fi
