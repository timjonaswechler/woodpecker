"""Explicit bounded windowless bootstrap checks, never a67-shot qualification.
Run only after an explicit offline build; no installs, hidden builds or retries.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import signal
import subprocess
import time

parser = argparse.ArgumentParser()
parser.add_argument("--binary", type=Path, required=True)
parser.add_argument("--output", type=Path, required=True)
parser.add_argument("--p19-binary", type=Path)
parser.add_argument("--native-binary", type=Path)
args = parser.parse_args()
binary = args.binary.resolve(strict=True)
output = args.output
if not output.is_absolute() or output.exists() or output.is_symlink():
    raise SystemExit("fresh absolute proof directory required")
output.mkdir()
receipts = []


def run(name, arguments, expected_exit, phase, error=None, overrides=None, creates_root=False, executable=None, fixture=None):
    case = output / name
    case.mkdir()
    export = case / "export"
    outside = case / "outside"
    if fixture:
        outside.mkdir()
        (outside / "sentinel").write_bytes(b"untouched")
        if fixture == "directory":
            export.mkdir()
            (export / "sentinel").write_bytes(b"untouched")
        elif fixture == "file":
            export.write_bytes(b"untouched")
        elif fixture == "symlink":
            export.symlink_to(outside, target_is_directory=True)
        elif fixture == "dangling":
            export.symlink_to(case / "does-not-exist", target_is_directory=True)
    command = [str(executable or binary), *[str(export) if value == "ROOT" else value for value in arguments]]
    env = os.environ.copy()
    env.update(overrides or {})
    start = time.monotonic()
    child = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, env=env, cwd=case, start_new_session=True)
    forced = False
    try:
        stdout, stderr = child.communicate(timeout=30)
    except subprocess.TimeoutExpired:
        forced = True
        # This is failed/unplanned cleanup, not an expected product timeout PASS.
        deadline = time.monotonic() + 10
        os.killpg(child.pid, signal.SIGKILL)
        stdout, stderr = child.communicate(timeout=max(0.001, deadline-time.monotonic()))
    (case / "stdout.log").write_bytes(stdout)
    (case / "stderr.log").write_bytes(stderr)
    try:
        os.killpg(child.pid, 0)
        absent = False
    except ProcessLookupError:
        absent = True
    receipt = {"name": name, "pid": child.pid, "exit": child.returncode, "forced": forced,
               "wait_joined": child.poll() is not None, "group_absent": absent,
               "seconds": time.monotonic()-start, "command": command}
    receipts.append(receipt)
    (output / "receipts.json").write_text(json.dumps(receipts, indent=2)+"\n")
    assert not forced and absent and child.returncode == expected_exit, receipt
    report = json.loads(stdout.decode("utf-8"))
    receipt["report"] = report
    assert report["phase"] == phase and report["export_status"] == "incomplete", report
    assert report["published_outputs"] == 0 and report["expected_outputs"] == 67
    if error:
        assert report["error"]["code"] == error, report
    if fixture:
        assert (outside / "sentinel").read_bytes() == b"untouched" and sorted(p.name for p in outside.iterdir()) == ["sentinel"]
        if fixture == "file":
            assert export.read_bytes() == b"untouched"
        elif fixture == "directory":
            assert (export / "sentinel").read_bytes() == b"untouched" and sorted(p.name for p in export.iterdir()) == ["sentinel"]
        else:
            assert export.is_symlink()
    else:
        assert export.exists() == creates_root
    if creates_root and not fixture:
        assert sorted(p.name for p in export.iterdir()) == ["tmp"]
        assert not list((export / "tmp").iterdir())
    if phase == "bootstrap_ready":
        admission = report["admission"]
        assert admission["adapter"] == "Apple M1 Pro" and admission["backend"] == "metal" and admission["device_type"] == "integrated_gpu"
        assert admission["actual_probe_allocated"] and not admission["surface_created"]
        assert report["window_owners"] == 0 and report["raw_handle_owners"] == 0 and report["updates"] == 1
        assert report["scene"] == {"exhibits": 13, "labels": 13, "pickups": 5, "ground": 1, "shadow_lights": 1, "tracked_handles": 79, "asset_pipeline_frame_readiness_claimed": False}
        assert all(c["msaa"] == 4 for c in report["cameras"])
        assert report["target"]["actual_app_gpu_image"] and report["target"]["width"] == 1440 and report["target"]["height"] == 900
        assert [c["order"] for c in report["cameras"]] == [0, 1, 2, 3, 4]
        assert [c["order"] for c in report["cameras"] if c["active"]] == [3, 4]
        assert report["cameras"][3]["viewport"] == [0, 0, 1440, 900]
    (output / "receipts.json").write_text(json.dumps(receipts, indent=2)+"\n")


try:
    run("positive", ["--zoo-headless-export", "ROOT"], 2, "bootstrap_ready", creates_root=True)
    if args.p19_binary:
        run("actual-same-class-mismatch", [], 2, "p19_counterprobe", executable=args.p19_binary.resolve(strict=True))
        assert receipts[-1]["report"]["same_class_wrong_name_rejected"] == "zoo_adapter_mismatch"
    run("missing-root", ["--zoo-headless-export"], 2, "rejected", "zoo_invalid_arguments")
    run("relative-root", ["--zoo-headless-export", "relative"], 2, "rejected", "zoo_invalid_root")
    for kind in ("file", "directory", "symlink", "dangling"):
        run("root-"+kind, ["--zoo-headless-export", "ROOT"], 2, "rejected", "zoo_invalid_root", fixture=kind)
    if args.native_binary:
        run("native-build-rejects-headless-before-plugins", ["--zoo-headless-export", "ROOT"], 2, "rejected", "zoo_invalid_build", executable=args.native_binary.resolve(strict=True))
    run("headless-build-rejects-native-before-plugins", ["--zoo-native-viewer"], 2, "rejected", "zoo_invalid_build")
    run("conflict", ["--zoo-headless-export", "ROOT", "--zoo-native-viewer"], 2, "rejected", "zoo_invalid_arguments")
    run("unknown-name", ["--zoo-headless-export", "ROOT", "--zoo-adapter", "no such Metal hardware adapter"], 1, "failed", "zoo_adapter_unavailable", creates_root=True)
    run("wrong-class", ["--zoo-headless-export", "ROOT", "--zoo-device-type", "discrete_gpu"], 1, "failed", "zoo_adapter_unavailable", creates_root=True)
    run("override", ["--zoo-headless-export", "ROOT"], 2, "rejected", "zoo_render_override", {"WGPU_ADAPTER_NAME": "wrong same-class adapter"}, creates_root=True)
finally:
    (output / "result.json").write_text(json.dumps({"binary_sha256": hashlib.sha256(binary.read_bytes()).hexdigest(), "receipts": receipts,
        "scope": "L4.2 bounded bootstrap ONLY; not67 outputs, not image qualification", "new_native_execution": False}, indent=2)+"\n")
print("bounded bootstrap checks passed; export remains incomplete")
