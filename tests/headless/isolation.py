"""Actual two-SDK-Session L3 isolation/device-loss proof; no builds or replacement."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import subprocess
import sys

from tests import _artifacts
from tests._support import ROOT, app_profile, load_config, write_app_config, use_products, force_owned_tree

sys.path.insert(0, str(ROOT / "examples"))
from performance import scene


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Fresh scoped real GPU approval required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    sdk = json.loads(args.sdk_products.read_text())
    proof = sdk["probe_build"]
    assert {key:proof[key] for key in ("package", "example", "features", "renderer_free")} == {
        "package":"woodpecker_host", "example":"headless-l3-sdk", "features":["cli"], "renderer_free":True}
    programs = _artifacts.load(args.sdk_products)
    app = _artifacts.load(args.products)
    assert json.loads(args.products.read_text())["app_build"] == {"mode":"headless", "features":["automation"]}
    args.output.mkdir(parents=True)
    with use_products({**app, **programs}), app_profile(headless=True):
        config = args.output / "app.toml"
        write_app_config(config, load_config())
        command = [str(programs["bin:headless-l3-sdk"]), str(config), str(args.output / "run"), args.phase]
        (args.output / "launch.json").write_text(json.dumps({"command":command, "os":platform.system(),
            "kernel":platform.release(), "version":platform.version(),
            "products":{key:str(value) for key,value in {**app,**programs}.items()},
            "manifests":{str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in (args.products,args.sdk_products)}}, indent=2)+"\n")
        with (args.output / "stdout.log").open("wb") as stdout, (args.output / "stderr.log").open("wb") as stderr:
            process = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr, start_new_session=True)
            try:
                returncode = process.wait(timeout=180)
            except subprocess.TimeoutExpired:
                forced = force_owned_tree(process)
                (args.output / "forced-failure.json").write_text(json.dumps(forced,indent=2)+"\n")
                raise AssertionError("Unconfirmed SDK probe; forced own cleanup is FAILURE, never acceptance")
        assert returncode == 0, f"SDK probe failed with {returncode}; see {args.output}"
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("SDK owner process group still exists after actual wait")
        result = json.loads((args.output / "run/sdk-result.json").read_text())
        assert result["validated"] and result["joined"]
        files = {}
        for label, names in (("a", {"healthy.png"}),
                ("b", {"healthy.png", "after-a-loss.png", "after-own-input.png"})):
            root = args.output / "run" / label / "isolation"
            assert {path.name for path in root.iterdir()} == names, "Final file set or temporary tail differs"
            for path in root.iterdir():
                assert path.is_file() and not path.is_symlink()
                scene(path)  # Unchanged three semantic actual-Signalstation image landmarks.
                files[f"{label}/{path.name}"] = hashlib.sha256(path.read_bytes()).hexdigest()
        assert files["b/healthy.png"] == files["b/after-a-loss.png"]
        assert files["b/healthy.png"] != files["b/after-own-input.png"]
        result.update(final_owner_joined=True, png_sha256=files)
        (args.output / "result.json").write_text(json.dumps(result,indent=2)+"\n")
        print(json.dumps({key:value for key,value in result.items() if key not in ("a_history","b_history","b_history_before","events")}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products", type=Path, required=True)
    parser.add_argument("--sdk-products", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--phase", choices=("warp","capture","pause"), required=True)
    parser.add_argument("--rendered", action="store_true")
    run(parser.parse_args())
