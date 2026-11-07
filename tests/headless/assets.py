"""Actual Signalstation asset streams/long-Warp/idle-pixel counterproof, no builds."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys

from tests import _artifacts
from tests._support import ROOT, app_profile, load_config, write_app_config, use_products, force_owned_tree
sys.path.insert(0, str(ROOT / "examples"))
from performance import scene

ROI = (200, 200, 1400, 800)
HUD = (40, 30, 180, 80)


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Explicit real GPU permission required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    assert not args.loss or args.kind == "material", "Only the declared material-loss counterproof"
    sdk = json.loads(args.sdk_products.read_text())
    assert sdk["probe_build"]["renderer_free"] is True
    programs = _artifacts.load(args.sdk_products)
    app = _artifacts.load(args.products)
    assert json.loads(args.products.read_text())["app_build"] == {"mode":"headless", "features":["automation"]}
    args.output.mkdir(parents=True)
    with use_products({**app, **programs}), app_profile(headless=True):
        config = args.output / "app.toml"
        write_app_config(config, load_config())
        command = [str(programs["bin:headless-l3-sdk"]), str(config), str(args.output / "run"),
            "asset-loss" if args.loss else "assets" if args.kind == "material" else f"assets-{args.kind}"]
        (args.output / "launch.json").write_text(json.dumps({"command":command,
            "manifests":{str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in (args.products,args.sdk_products)}},indent=2)+"\n")
        with (args.output / "stdout.log").open("wb") as stdout, (args.output / "stderr.log").open("wb") as stderr:
            process = subprocess.Popen(command, cwd=ROOT, stdout=stdout, stderr=stderr, start_new_session=True)
            try:
                returncode = process.wait(timeout=600)
            except subprocess.TimeoutExpired:
                forced = force_owned_tree(process)
                (args.output / "forced-failure.json").write_text(json.dumps(forced,indent=2)+"\n")
                raise AssertionError("Unconfirmed SDK asset probe; forced harness cleanup is failure")
        assert returncode == 0, f"SDK asset probe failed ({returncode}); see {args.output}"
        try:
            os.killpg(process.pid, 0)
        except ProcessLookupError:
            pass
        else:
            raise AssertionError("SDK owner group remains after its actual wait")
        result = json.loads((args.output / "run/sdk-result.json").read_text())
        assert result["validated"] and result["joined"] and result["loss"] == args.loss
        directory = args.output / "run/session/assets"
        scene(directory / "baseline.png")
        from PIL import Image
        with Image.open(directory / "baseline.png") as image:
            assert image.mode == "RGB" and image.size == (1440, 900)
            baseline = list(image.crop(ROI).getdata())
            hud = image.crop(HUD).tobytes()
        oracles = []
        expected_files = {"baseline.png"}
        for observation in result["observations"]:
            generation = observation["generation"]
            name = f"changed-{generation}.png"
            expected_files.add(name)
            with Image.open(directory / name) as image:
                assert image.mode == "RGB" and image.size == (1440, 900)
                current = list(image.crop(ROI).getdata())
                assert image.crop(HUD).tobytes() == hud, "Unrelated HUD pixels changed"
            changed = new_magenta = new_green = 0
            for a, b in zip(baseline, current):
                difference = max(abs(x-y) for x,y in zip(a,b)) >= 20
                changed += difference
                is_magenta = lambda c: c[0] >= c[1]+30 and c[2] >= c[1]+30
                new_magenta += difference and is_magenta(b) and not is_magenta(a)
                is_green = lambda c: c[1] >= c[0]+30 and c[1] >= c[2]+30
                new_green += difference and is_green(b) and not is_green(a)
            image_oracle = changed >= 64 and (args.kind == "mesh" or
                (new_green >= 64 if args.kind == "shader" else new_magenta >= 64))
            # Evaluate both independent oracles, including when the deliberate
            # lost event stream passes the unchanged clock/tick checks.
            oracles.append({"generation":generation,"roi":ROI,"changed_pixels":changed,
                "new_magenta_pixels":new_magenta,"new_green_pixels":new_green,"image_oracle":image_oracle,
                "reader_oracle":observation["reader_oracle"]})
            for index in range(4):
                idle = f"idle-{generation}-{index}.png"
                expected_files.add(idle)
                assert (directory / idle).read_bytes() == (directory / name).read_bytes()
        assert {path.name for path in directory.iterdir()} == expected_files, "Final files/temporary tails differ"
        assert all(path.is_file() and not path.is_symlink() for path in directory.iterdir())
        for oracle in oracles:
            assert oracle["image_oracle"] == (not args.loss), oracle
            assert oracle["reader_oracle"] == (not args.loss), oracle
        streams = result["before"]["streams"]
        assert len(streams) == 6 and all(stream["registered"] for stream in streams)
        buffers, = [stream for stream in streams if stream["name"].endswith("::ShaderBuffer")]
        assert buffers["assets"] == 0, "Unexpected live ShaderBuffer requires a genuine consumed-source proof"
        assert result["before"]["live_gizmo_vertices"] > 0, "The actual player-circle source must remain present"
        for observation in result["observations"]:
            assert observation["snapshot"]["live_gizmo_vertices"] == result["before"]["live_gizmo_vertices"]
            for stream in observation["snapshot"]["streams"]:
                assert stream["app"] == stream["render"] or (args.loss and stream["name"].endswith("::StandardMaterial")), stream
        result.update(final_owner_joined=True, oracles=oracles,
            files={path.name:hashlib.sha256(path.read_bytes()).hexdigest() for path in directory.iterdir()})
        (args.output / "result.json").write_text(json.dumps(result,indent=2)+"\n")
        print(json.dumps({"validated":True,"joined":True,"loss":args.loss,"oracles":oracles,
            "inventory": [{"name":s["name"],"assets":s["assets"]} for s in streams]}))


if __name__ == "__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products",type=Path,required=True)
    parser.add_argument("--sdk-products",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--kind",choices=("material","mesh","image","shader","gizmo"),default="material")
    parser.add_argument("--loss",action="store_true")
    parser.add_argument("--rendered",action="store_true")
    run(parser.parse_args())
