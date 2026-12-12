"""CPU-only portable L3 evidence audit; never executes a process or GPU work."""
import base64
import hashlib
import json
from pathlib import Path
from tests.headless.audit_l2 import ROOT, sha, sources as common_sources

EVIDENCE = Path(__file__).with_name("evidence") / "l3"


def sources():
    result = common_sources()
    # Existing workspace feature checks compile Zoo sources, not its graphics.
    # Recording those bytes does not claim L4 runtime qualification.
    for path in (ROOT / "test_zoo").rglob("*"):
        if path.is_file() and path.suffix in (".rs", ".toml") and "target" not in path.relative_to(ROOT).parts:
            result[str(path.relative_to(ROOT))] = sha(path)
    return dict(sorted(result.items()))


def validate_input_files(data, root=ROOT, evidence=EVIDENCE):
    """Keep all prepared hashes; only absent ignored historical inputs have carriers."""
    historical = {"headless-boundary-study", "headless-publication-study", "headless-render-proof"}
    for product in data["products"].values():
        for name, checksum in product["inputs"].items():
            if not (isinstance(checksum, str) and len(checksum) == 64 and all(c in "0123456789abcdef" for c in checksum)) or name.startswith("config:"):
                continue
            path = regular(root, name, allow_missing=True)
            if path.exists():
                assert sha(path) == checksum, f"compiled source/asset changed: {name}"
                continue
            parts = Path(name).parts
            assert len(parts) >= 4 and parts[:2] == ("tests", "prototypes") and parts[2] in historical, f"Missing required compiled source/asset: {name}"
            assert Path(name).suffix == ".rs" or parts[-1] in ("Cargo.toml", "Cargo.lock"), "Unsupported historical input"
            record = data.get("recorded_local_inputs", {}).get(name)
            assert record and record["encoding"] == "base64" and record["sha256"] == checksum, f"Missing exact historical input carrier: {name}"
            try:
                raw = base64.b64decode(regular(evidence, record["carrier"]).read_bytes().strip(), validate=True)
            except ValueError as error:
                raise AssertionError(f"Invalid historical input encoding: {name}") from error
            assert hashlib.sha256(raw).hexdigest() == checksum, f"Historical input bytes changed: {name}"


def validate_sources(data):
    assert data["sources"] == sources(), "source/test/tool/asset inventory changed"
    for name, expected in data["documents"].items():
        assert sha(regular(ROOT, name)) == expected, f"recorded documentation changed: {name}"
    assert data["compiled_inputs"] == data["products"]["headless"]["inputs"], "source compiled input record differs"
    validate_input_files(data)
    assert data["products"]["headless"]["app_build"] == {"mode": "headless", "features": ["automation"]}
    assert data["products"]["sdk"]["probe_build"]["renderer_free"] is True
    assert data["products"]["native_build_only"]["feature_matrix"] is True


def validate_baseline(data):
    for name, expected in data["frozen_baseline_files"].items():
        assert sha(regular(ROOT, name)) == expected, f"frozen baseline changed: {name}"
    assert sha(ROOT / "tests/headless/evidence/recorded.json") == "00b07617f3d7b80ab6372e82fe364d5546df3893a53ddd990844136bc3a6dc5d", "L1 baseline manifest changed"
    assert sha(ROOT / "tests/headless/evidence/l2/recorded.json") == "17b89003273869c00b87ea36d08a39c3252162910de548e0f300bc07fffb3804", "L2 baseline manifest changed"


def regular(base, name, *, allow_missing=False):
    relative = Path(name)
    assert not relative.is_absolute() and ".." not in relative.parts, "Nonportable carrier path"
    path = base
    assert not base.is_symlink(), "Symlinked evidence root"
    for part in relative.parts:
        path = path / part
        assert not path.is_symlink(), "Symlinked evidence path"
    if not allow_missing or path.exists():
        assert path.is_file(), f"Missing evidence file: {name}"
    return path


def validate_payload(data, evidence=None):
    """Verify self-contained recorded carriers, images and behavioral receipts."""
    from PIL import Image
    evidence = EVIDENCE if evidence is None else Path(evidence)
    assert data["schema"] == 1 and data["scope"] == "L3"
    encoded = json.dumps(data)
    assert not any(marker in encoded for marker in ("/Users/", "node:delegated-task", "thread:delegated-task", "t3-thread://")), "Nonportable private path or orchestration identifier"
    profile = data["profile"]
    assert {key: profile[key] for key in ("hardware", "backend", "physical_size", "scale_factor", "msaa", "tonemapping", "pipelined", "pipeline_compilation")} == {"hardware": "Apple M1 Pro", "backend": "metal", "physical_size": [1440, 900], "scale_factor": 1.0, "msaa": 4, "tonemapping": "AcesFitted", "pipelined": False, "pipeline_compilation": "asynchronous"}
    for name, record in data["carriers"].items():
        path = regular(evidence, name)
        assert sha(path) == record["sha256"], f"carrier bytes changed: {name}"
        assert not any(marker in path.read_text() for marker in ("/Users/", "node:delegated-task", "thread:delegated-task", "t3-thread://")), f"Nonportable carrier: {name}"
    for name, record in data["images"].items():
        path = regular(evidence, name)
        assert sha(path) == record["sha256"], f"image bytes changed: {name}"
        assert name == "images/" + record["sha256"] + ".png", "image pool identity differs"
        with Image.open(path) as image:
            assert image.format == "PNG" and image.mode == "RGB" and list(image.size) == record["size"], f"image descriptor differs: {name}"
            assert image.size in ((1440, 900), (65, 49)), "image is outside the separately declared Signalstation/SDK profiles"
        assert record["bindings"], "image has no recorded owner"
    for scope, expected_count in (("headless", 102), ("native", 99)):
        record = data[scope]
        summary = json.loads(regular(evidence, record["summary_carrier"]).read_text())
        assert len(summary["selected"]) == expected_count and summary["selection_status"] == "Bestanden"
        observed = {key: summary["tests"][key]["status"] for key in summary["selected"]}
        assert observed == {row["id"]: row["status"] for row in record["cases"]}, "Original case receipts differ from the actual run summary"
        if scope == "native":
            assert data["carriers"][record["summary_carrier"]]["raw_sha256"] == record["summary_sha256"]
    local = {row["id"] for row in data["registry"] if not row["external"]}
    assert len(data["registry"]) == 103 and len(local) == 102
    cases = data["headless"]["cases"]
    assert len(cases) == 102 and {row["id"] for row in cases} == local
    assert all(row["status"] == "Bestanden" for row in cases), "Failed original hidden by scope status"
    assert data["headless"]["exit"] == 2 and data["headless"]["status"] == "Bestanden"
    assert all(row["joined"] for row in data["headless"]["shared_applications"])
    sdk = data["headless"]["sdk_group"]
    assert sdk["joined"] and len(sdk["results"]) == 4
    assert len({sdk[key] for key in ("app_pid", "harness_pid", "worker_pid")}) == 3
    assert data["singles"]["validated"] and data["singles"]["completed"] == len(data["singles"]["runs"]) == 22
    assert all(row["exit_status"] == 2 and row["row"]["status"] == "Bestanden" for row in data["singles"]["runs"])
    assert len({row["key"] for row in data["singles"]["runs"]}) == 22

    life = data["lifecycle"]
    assert life["validated"] and life["joined"] and life["requested_increments"] == [1, 3, 64]
    assert life["ready"]["version"] == 3
    capabilities(life["ready"]["capabilities"])
    cleanup(life["cleanup"], (0,))
    assert life["nulltick_capture"] == {"code": "render_initial_tick_required", "outcome": "rejected"}
    assert [row["ticks"] for row in life["checkpoints"]] == [0, 1, 4, 68]
    for checkpoint in life["checkpoints"]:
        ticks = checkpoint["ticks"]
        assert len(checkpoint["idle"]) == 4
        assert round(checkpoint["real"]["elapsed"] * 1_000_000_000) == ticks * 16_666_667
        previous = None
        for value in checkpoint["idle"]:
            assert value["startup"] == 1 and value["updates"] == ticks
            assert all(value[key] == ticks * 16_666_667 for key in ("real_nanos", "virtual_nanos", "default_nanos"))
            assert value["fixed"] == ticks * 16_666_667 // value["fixed_step_nanos"]
            assert value["fixed_nanos"] + value["fixed_overstep_nanos"] == value["virtual_nanos"]
            assert value["right_held_reads"] == value["right_press_reads"] == min(ticks, 1)
            assert value["batch_app_removed"] == int(ticks >= 4)
            assert value["batch_render_ids"] == ([value["witness_id"]] if ticks >= 4 else [])
            state = {key: item for key, item in value.items() if key not in ("render_startup", "render_frames")}
            assert previous is None or state == previous, "Idle frames changed Main state/readers"
            previous = state
    assert len(life["files"]) == 4 and len(set(life["files"].values())) == 1

    assert {row["phase"] for row in data["isolation"]} == {"warp", "capture", "pause"}
    for row in data["isolation"]:
        assert row["validated"] and row["joined"] and row["final_owner_joined"]
        assert len(set(row["pids"])) == len(set(row["groups"])) == 2, "Cross-session identity collision"
        assert all(type(pid) is int and pid > 0 for pid in row["pids"] + row["groups"])
        assert row["collision"] == 1 and row["primary"] == "render_panicked"
        for cap in row["capabilities"]:
            capabilities(cap)
        pictures = row["png_sha256"]
        assert pictures["b/healthy.png"] == pictures["b/after-a-loss.png"]
        assert pictures["b/healthy.png"] != pictures["b/after-own-input.png"]
    assert {row["label"] for row in data["startup"]["variants"]} == {"abort", "released"}
    for row in data["startup"]["variants"]:
        assert row["validated"] and row["joined"]
        assert row["gate"]["ticks"] == row["gate"]["elapsed_nanos"] == 0
        assert row["gate"]["session_plugin_installed"] is False
        assert row["states"].count("SessionReady") == int(row["label"] == "released")
        assert "EngineReady" not in row["states"]
    assert {row["mode"] for row in data["captures"]} == {"capture-" + name for name in
        ("stop", "shutdown", "pending-drop", "drop", "deadline", "fatal", "io", "queue")}
    for row in data["captures"]:
        assert row["validated"] and row["joined"] and row["final_owner_joined"]
        assert row["observed"]["request_id"] == row["request_id"]
        outcome, mode = row["capture_outcome"], row["mode"]
        if mode in ("capture-deadline", "capture-io", "capture-fatal"):
            assert outcome["kind"] == "failed"
            assert outcome["code"] == ("render_panicked" if mode == "capture-fatal" else "screenshot_failed")
        elif mode == "capture-drop":
            assert outcome["result_unavailable"] is True and outcome["not_cancellation"] is True
        elif mode == "capture-pending-drop":
            assert outcome["kind"] == "abandoned_completed" and outcome["not_cancellation"] is True
        else:
            assert outcome["kind"] == "completed"
        if mode == "capture-queue":
            assert row["queued_events"][0]["entity_bits"] != row["observed"]["entity_bits"]
    assert {row["phase"] for row in data["management"]["variants"]} == {"readback_queued", "staged", "symlink"}
    assert all(row["validated"] and row["joined"] and row["outcome"]["kind"] == "completed" for row in data["management"]["variants"])

    assert len(data["assets"]) == 6
    assert {row["asset_kind"] for row in data["assets"] if not row["loss"]} == {"material", "mesh", "image", "shader", "gizmo"}
    for row in data["assets"]:
        assert row["validated"] and row["joined"] and row["final_owner_joined"]
        assert row["before"]["live_gizmo_vertices"] > 0
        assert len(row["before"]["streams"]) == 6 and all(stream["registered"] for stream in row["before"]["streams"])
        buffers = [stream for stream in row["before"]["streams"] if stream["name"].endswith("::ShaderBuffer")]
        assert len(buffers) == 1 and buffers[0]["assets"] == 0
        assert [obs["generation"] for obs in row["observations"]] == ([64] if row["loss"] else [64, 576])
        baseline = image_rgb(evidence, row["images"]["baseline.png"])
        for observation, oracle in zip(row["observations"], row["oracles"], strict=True):
            generation = observation["generation"]
            assert oracle["roi"] == [200, 200, 1400, 800], "Predeclared asset ROI changed"
            current = image_rgb(evidence, row["images"][f"changed-{generation}.png"])
            assert baseline.crop((40, 30, 180, 80)).tobytes() == current.crop((40, 30, 180, 80)).tobytes()
            measured = asset_pixels(baseline, current)
            assert measured == (oracle["changed_pixels"], oracle["new_magenta_pixels"], oracle["new_green_pixels"])
            changed, magenta, green = measured
            visible = changed >= 64 and (row["asset_kind"] == "mesh" or (green >= 64 if row["asset_kind"] == "shader" else magenta >= 64))
            assert oracle["image_oracle"] == visible == (not row["loss"]), "Lost-stream image oracle changed"
            assert oracle["reader_oracle"] == observation["reader_oracle"] == (not row["loss"])
            snapshot = observation["snapshot"]
            assert snapshot["app_version"] == generation
            assert snapshot["render_version"] == (0 if row["loss"] else generation)
            assert snapshot["live_gizmo_vertices"] == row["before"]["live_gizmo_vertices"]
            for stream in snapshot["streams"]:
                assert stream["app"] == stream["render"] or (row["loss"] and stream["name"].endswith("::StandardMaterial"))
            for index in range(4):
                assert row["images"][f"idle-{generation}-{index}.png"] == row["images"][f"changed-{generation}.png"]
        assert all(data["images"][row["images"][name]]["sha256"] == checksum for name, checksum in row["files"].items())

    for row in data["reuse"]:
        assert row["validated"] and row["joined"]
        if row["fixture_only"]:
            assert row["expected_contamination_rejection"]
            assert all(owner["status"] == "Fehlgeschlagen" for owner in row["owners"].values())
        else:
            assert len(row["applications"]) == 10 and all(owner["status"] == "Bestanden" for owner in row["owners"].values())
            assert len({owner["app_pid"] for owner in row["applications"]}) == 1
    assert all(row["validated"] and row["joined"] for row in data["reflection_reuse"])
    assert {row["phase"] for row in data["direct_faults"]} == {"warp", "capture", "pause"}
    for row in data["direct_faults"]:
        assert row["validated"] and row["joined"] and row["primary"] == "render_panicked"
        cleanup(row["cleanup"], (0, 1))
    assert data["performance"]["validated"] and data["performance"]["same_owner"] and not data["performance"]["monitor_presents"]
    assert len(data["performance"]["runs"]) == 3 and all(row["ticks"] == 600 for row in data["performance"]["runs"])
    assert data["examples"]["server_joined"] and len(data["examples"]["results"]) == 4
    assert all(row["exit"] == 0 for row in data["examples"]["results"])
    recording = data["roundtrip"]["recording"]
    assert recording[0]["type"] == "recording_started" and recording[-1] == {"type": "recording_ended", "outcome": "stopped", "recorded_commands": 8}
    assert len(recording[1:-1]) == 8 and sum(row["arguments"]["ticks"] for row in recording[1:-1] if row["command"] == "tick.warp.start") == 5
    pictures = data["roundtrip"]["images"]
    assert pictures["A"] == pictures["B"] and pictures["A"]["initial.png"] != pictures["A"]["final.png"]
    fixture = data["offscreen_sdk"]
    assert len(fixture["processes"]) == 8 and all(row["exit_code"] == 0 and row["reaped"] and not row["timeout"] for row in fixture["processes"])
    assert fixture["effects"]["exit_code"] == 0
    assert data["symbolized_panics"]["validated"] and data["symbolized_panics"]["real_app_panic_runs"] == 5
    assert all(row["validated"] and row["symbolized_source_frames"] for row in data["symbolized_panics"]["runs"])
    provider = data["negative_regressions"]["current_provider_postjoin"]
    assert provider["validated_counterprobe"] and {row["mode"] for row in provider["runs"]} == {"single", "group"}
    assert all(row["exit"] == 101 and row["joined_harness"] and row["group_absent"] and row["original_pass_credit"] is False and row["oracle"] == "post-join outside file set" for row in provider["runs"])
    assert data["native"]["feature_matrix"] and len(data["native"]["builds"]) == 13
    assert all(row["status"] == "Bestanden" for row in data["native"]["builds"])


def capabilities(cap):
    assert cap["screenshot"] is True and cap["offscreen"] is True
    assert cap["headless"] == {"width": 1440, "height": 900, "scale_factor": 1.0}
    assert cap["render_profile"] == {"backend": "metal", "device_type": "integrated_gpu", "adapter": "Apple M1 Pro", "format": "rgba8_unorm_srgb", "width": 1440, "height": 900, "scale_factor": 1.0, "sample_count": 1, "ui": True}


def cleanup(value, exits):
    assert value["complete"] and value["physical_complete"] and value["group_absent"]
    assert value["forced"] is False and value["errors"] == [] and value["returncode"] in exits
    assert value["budget_seconds"] == 10, "DIRECT has one total10s budget"


def image_rgb(evidence, name):
    from PIL import Image
    with Image.open(regular(evidence, name)) as image:
        return image.copy()


def asset_pixels(before, after):
    changed = magenta = green = 0
    for a, b in zip(before.crop((200, 200, 1400, 800)).getdata(), after.crop((200, 200, 1400, 800)).getdata(), strict=True):
        different = max(abs(x - y) for x, y in zip(a, b)) >= 20
        changed += different
        magenta += different and b[0] >= b[1] + 30 and b[2] >= b[1] + 30 and not (a[0] >= a[1] + 30 and a[2] >= a[1] + 30)
        green += different and b[1] >= b[0] + 30 and b[1] >= b[2] + 30 and not (a[1] >= a[0] + 30 and a[1] >= a[2] + 30)
    return changed, magenta, green


def validate_acceptance(data):
    """Separate recorded integrity from the complete L3 acceptance claim."""
    assert type(data["acceptance_complete"]) is bool
    native = data["native"]
    cases = native["cases"]
    assert len(cases) == 99 and len({row["id"] for row in cases}) == 99, "native original rows missing/duplicated"
    expected_native = {row["id"] for row in data["registry"] if not row["external"] and not row["id"].startswith("tests.headless.")}
    assert {row["id"] for row in cases} == expected_native, "native rows do not match the original local selection"
    for name, status in (("passed", "Bestanden"), ("failed", "Fehlgeschlagen"), ("not_executed", "Nicht ausgeführt")):
        assert type(native[name]) is int and native[name] == sum(row["status"] == status for row in cases), "native counts differ from original rows"
    if data["acceptance_complete"]:
        assert native["status"] == "Bestanden" and native["passed"] == 99 and native["failed"] == native["not_executed"] == 0, "native current execution is incomplete"
        assert native["exit"] == 0 and native["visibility_qualification"]["observed_exit"] == 0, "native execution did not finish successfully"
        assert native["summary_sha256"] == native["visibility_qualification"]["summary_sha256"], "native receipt identifies a different run"
        assert native["visibility_assured"] is True, "native run requires fresh human visibility assurance"
        assert data["review"]["acceptance_verdict"] == "APPROVE" and not data["review"]["open_code_findings"], "final acceptance review is incomplete"
        assert not data["remaining"], "necessary L3 acceptance work remains"
        assert data["status"] == "L3 accepted for qualified M1-Pro/Metal profile", "acceptance status differs from claim"
    else:
        assert data["status"] == "L3 in progress; not accepted"
    return data["acceptance_complete"]


def main(argv=None):
    import argparse
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--integrity-only", action="store_true", help="Check recorded bytes/oracles only; never certify missing L3 acceptance")
    args = parser.parse_args(argv)
    data = json.loads((EVIDENCE / "recorded.json").read_text())
    complete = validate_acceptance(data)
    validate_sources(data)
    validate_baseline(data)
    validate_payload(data)
    print(json.dumps({"status": "verified recorded integrity", "new_gpu_execution": False,
        "acceptance_complete": complete, "integrity_only": args.integrity_only,
        "headless_originals": len(data["headless"]["cases"]), "native_passed": data["native"]["passed"],
        "native_not_executed": data["native"]["not_executed"], "images": len(data["images"]),
        "source_files": len(data["sources"])}, indent=2))
    return 0 if complete or args.integrity_only else 2


if __name__ == "__main__":
    raise SystemExit(main())
