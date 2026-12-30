#!/usr/bin/env bash
# Checks the path lists in .github/workflows/ci.yml that decide whether a pull request runs the desktop and docker jobs.
# Runs the workflow's own commands against throwaway commits that change one file each, and looks for files the desktop
# app or the image reads that no list names.
# Run: scripts/test-ci-paths.sh
set -eu
cd "$(dirname "$0")/.."
exec python3 -I - <<'PY'
import os, re, subprocess, sys, tempfile
from pathlib import Path

# Not the caller's repository (a git hook sets GIT_DIR) nor their settings (signing, hooks).
for k in [k for k in os.environ if k.startswith("GIT_")]:
    del os.environ[k]
os.environ.update(GIT_CONFIG_GLOBAL="/dev/null", GIT_CONFIG_NOSYSTEM="1")
root = Path.cwd()
workflow = (root / ".github/workflows/ci.yml").read_text()
bad = 0


def check(ok, text):
    global bad
    bad += not ok
    print(("ok   " if ok else "FAIL ") + text)


def step(name):
    """The shell script of the `changes` job's step with this id."""
    m = re.search(rf"^      - id: {name}\n        run: \|\n((?: {{10}}.*\n)+)", workflow, re.M)
    if not m:
        sys.exit(f"FAIL no step {name} in ci.yml")
    return re.sub(r"^ {10}", "", m[1], flags=re.M)


tmp = tempfile.TemporaryDirectory()
repo = Path(tmp.name)


def git(*args):
    subprocess.run(["git", "-c", "user.name=test", "-c", "user.email=test@example.invalid", *args], cwd=repo, check=True, capture_output=True)


git("init", "-q")
git("config", "maintenance.auto", "false")  # no repack in the background while this runs
git("commit", "-q", "--allow-empty", "-m", "root")


def runs(job, path, event="pull_request"):
    """Whether the step says to run `job` for a commit that changes only `path`."""
    f = repo / path
    f.parent.mkdir(parents=True, exist_ok=True)
    f.write_text(f.read_text() + "x" if f.exists() else "x")
    git("add", "-Af")
    git("commit", "-q", "-m", path)
    out = repo / ".git/output"
    out.write_text("")
    env = {**os.environ, "GITHUB_EVENT_NAME": event, "GITHUB_OUTPUT": str(out)}
    subprocess.run(["bash", "-e", "-c", step(job)], cwd=repo, env=env, check=True, capture_output=True)
    return out.read_text().strip() == f"{job}=true"


# Every file outside desktop/ that desktop's Rust compiles in, as a literal path or after CARGO_MANIFEST_DIR.
literal = re.compile(r'include_(?:str|bytes)!\(\s*"([^"]+)"')
manifest = re.compile(r'include_(?:str|bytes)!\(\s*concat!\(\s*env!\("CARGO_MANIFEST_DIR"\),\s*"([^"]+)"')
read = set()
tracked = subprocess.run(["git", "ls-files", "-z", "desktop/*.rs"], check=True, capture_output=True, text=True).stdout
for name in filter(None, tracked.split("\0")):
    if name.startswith("desktop/vendor/"):
        continue
    text = (root / name).read_text()
    crate = next(d for d in Path(name).parents if (root / d / "Cargo.toml").exists())
    found = [Path(name).parent / p for p in literal.findall(text)] + [Path(f"{crate}{p}") for p in manifest.findall(text)]
    read |= {os.path.normpath(p) for p in found}
read = sorted(p for p in read if not p.startswith("desktop/"))
check(len(read) >= 8, f"found the files desktop compiles in ({len(read)})")
for p in read:
    check((root / p).is_file() and runs("desktop", p), f"desktop runs for {p}, which it compiles in")

# The scripts the image runs, and the scripts those run.
image, todo = set(), set(re.findall(r"scripts/[\w-]+\.sh", "\n".join(re.findall(r"^RUN (?:.*\\\n)*.*", (root / "deploy/Dockerfile").read_text(), re.M))))
while todo:
    s = todo.pop()
    image.add(s)
    code = re.sub(r"^\s*#.*", "", (root / s).read_text(), flags=re.M)
    todo |= set(re.findall(r"scripts/[\w-]+\.sh", code)) - image
for p in sorted(image) + [".dockerignore", "web/package.json", "web/package-lock.json", "deploy/Dockerfile"]:
    check((root / p).is_file() and runs("docker", p), f"docker runs for {p}")

both = ["crates/vesper-protocol/src/lib.rs", "Cargo.toml", "Cargo.lock", "rust-toolchain.toml", ".cargo/config.toml", ".github/workflows/ci.yml"]
desktop = ["desktop/src/main.rs", "scripts/build-libvpx.sh", "scripts/check-desktop.sh", "scripts/fetch-twemoji.sh"]
for job, path, want in [
    *((job, p, True) for p in both for job in ("desktop", "docker")),
    *(("desktop", p, True) for p in desktop),
    ("docker", "vendor/str0m/src/lib.rs", True),
    ("desktop", "vendor/str0m/src/lib.rs", False),
    ("desktop", "docs/dev.md", False),
    ("docker", "docs/dev.md", False),
    ("desktop", "web/src/routes/Timeline.svelte", False),
    ("docker", "web/src/routes/Timeline.svelte", False),
    ("desktop", "web/package-lock.json", False),
    ("docker", "desktop/src/main.rs", False),
]:
    check(runs(job, path) == want, f"{job} {'runs' if want else 'does not run'} for {path}")
check(runs("desktop", "docs/dev.md", "push") and runs("docker", "docs/dev.md", "push"), "a push to main runs both")
sys.exit(1 if bad else 0)
PY
