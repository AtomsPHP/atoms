"""Compute the CI cache key and whether this change needs source qualification."""
import hashlib
import os
from pathlib import Path
import runpy
import subprocess
import sys

recipe = Path(__file__).resolve().parent
os.chdir(recipe)
source = runpy.run_path(str(recipe / "source-bundle.py"))
files = [
    *source["RECIPE_FILES"], *source["SOURCE_RELEASE_FILES"], "../LICENSE-MIT",
    f"targets/{sys.argv[1]}/candidate.json", "ci-inputs.py", "ci-fetch-package.sh",
    "../../.github/workflows/php-wasm-build.yml",
]
digest = hashlib.sha256()
for name in sorted(files):
    digest.update(name.encode() + b"\0" + hashlib.sha256(Path(name).read_bytes()).digest())
print(f"digest={digest.hexdigest()}")

base = os.environ.get("COMPARE_FROM")
if base and base != "0" * 40:
    # Include the directory so a deleted Rust module counts even though the new
    # checkout's RECIPE_FILES no longer lists it.
    diff = subprocess.run(["git", "diff", "--quiet", base, "HEAD", "--", *files, "rust/bridge/src"])
    if diff.returncode not in (0, 1):
        sys.exit(diff.returncode)
    print(f"changed={'true' if diff.returncode else 'false'}")
