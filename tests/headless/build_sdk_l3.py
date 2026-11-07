"""Explicit parent-owned offline preparation of the renderer-free L3 SDK probe."""
import argparse
import json
import os
from pathlib import Path
import subprocess
from tests import _artifacts
from tests._support import ROOT


def run(output):
    assert not output.exists() and not output.is_symlink()
    assert os.environ.get("CARGO_NET_OFFLINE") == "true", "Explicit offline build required"
    output.mkdir(parents=True)
    before = _artifacts.inputs(ROOT)
    command = ["cargo", "build", "--offline", "--locked", "-p", "woodpecker_host", "--features", "cli",
        "--example", "headless-l3-sdk", "--target-dir", str(ROOT / "target/headless-host"), "--message-format=json"]
    with (output / "build.jsonl").open("wb") as stdout, (output / "build.stderr").open("wb") as stderr:
        subprocess.run(command, cwd=ROOT, check=True, stdout=stdout, stderr=stderr, timeout=900)
    manifest = output / "products.json"
    _artifacts.publish([("sdk-l3", output / "build.jsonl")], manifest, root=ROOT,
        expected_inputs=before, roles={"bin:headless-l3-sdk"})
    value = json.loads(manifest.read_text())
    value["probe_build"] = {"package": "woodpecker_host", "example": "headless-l3-sdk", "features": ["cli"],
        "renderer_free": True, "command": command}
    staging = manifest.with_suffix(".preparing")
    staging.write_text(json.dumps(value, indent=2) + "\n")
    staging.replace(manifest)
    print(manifest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, required=True)
    run(parser.parse_args().output)
