"""CPU-only L2 recorded-evidence audit; no app, build, network or GPU execution."""
import hashlib
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EVIDENCE = Path(__file__).with_name("evidence") / "l2"


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def sources():
    paths = {ROOT / "Cargo.toml", ROOT / "Cargo.lock"}
    for directory in ("src", "crates", "test_app", "tests", "examples", ".cargo"):
        for path in (ROOT / directory).rglob("*"):
            relative = path.relative_to(ROOT)
            if (not path.is_file() or "target" in relative.parts or "__pycache__" in relative.parts
                    or relative.parts[:2] == ("tests", "prototypes")
                    or relative.parts[:3] == ("tests", "headless", "evidence")):
                continue
            if (path.suffix in (".rs", ".py", ".toml", ".json") or path.name == "Cargo.lock"
                    or relative.parts[:2] == ("test_app", "asset")):
                paths.add(path)
    return {str(path.relative_to(ROOT)): sha(path) for path in sorted(paths)}


def main():
    from PIL import Image
    data = json.loads((EVIDENCE / "recorded.json").read_text())
    assert data["schema"] == 1
    assert data["sources"] == sources(), "Source/test/tool/asset bytes differ from the recorded execution"
    assert sha(ROOT / "tests/headless/evidence/recorded.json") == "00b07617f3d7b80ab6372e82fe364d5546df3893a53ddd990844136bc3a6dc5d"
    for name, expected in data["frozen_baseline_files"].items():
        assert sha(ROOT / name) == expected, name
    cases = data["headless_cases"]
    assert len(cases) == 90 and len({case["id"] for case in cases}) == 90
    assert all(case["status"] == "Bestanden" for case in cases)
    assert not any("github_live" in case["id"] for case in cases)
    assert data["headless_scope_exit"] == 2, "Scoped success is not overall product acceptance"
    pixels = {}
    for name, record in data["images"].items():
        path = EVIDENCE / name
        assert sha(path) == record["sha256"], name
        with Image.open(path) as image:
            assert image.format == "PNG" and image.mode == "RGB" and image.size == (1440, 900), name
            pixels[name] = image.tobytes()
    assert pixels["a-initial.png"] == pixels["b-initial.png"]
    assert pixels["a-final.png"] == pixels["b-final.png"]
    assert pixels["a-initial.png"] != pixels["a-final.png"]
    assert pixels["example-notes-before.png"] != pixels["example-notes-after.png"]
    recording = data["roundtrip"]["recording"]
    assert recording[0] == {"type": "recording_started", "format_version": 2,
                             "clock": {"kind": "fixed", "seconds_per_tick": 0.016666667}}
    assert recording[-1] == {"type": "recording_ended", "outcome": "stopped", "recorded_commands": 8}
    commands = recording[1:-1]
    assert len(commands) == 8 and all(entry["outcome"]["status"] == "completed" for entry in commands)
    assert sum(entry["arguments"]["ticks"] for entry in commands if entry["command"] == "tick.warp.start") == 5
    assert data["roundtrip"]["different_owned_processes"] and data["roundtrip"]["durable_after_join"]
    assert data["sdk_group"]["joined"] and len(data["sdk_group"]["results"]) == 4
    assert data["performance"]["validated"] and len(data["performance"]["runs"]) == 3
    assert all(row["ticks"] == 600 for row in data["performance"]["runs"])
    assert data["performance"]["same_owner"] and not data["performance"]["monitor_presents"]
    assert all(case["validated"] and case["joined"] for case in data["direct_faults"])
    assert all(case["cleanup"]["physical_complete"] and not case["cleanup"]["forced"]
               and case["cleanup"]["returncode"] in (0, 1) for case in data["direct_faults"])
    for name, expected in data["negative_regressions"]["provider_join"]["carriers"].items():
        assert sha(EVIDENCE / name) == expected, name
    assert data["negative_regressions"]["provider_join"]["without_final_oracle_exit"] == 0
    assert data["negative_regressions"]["provider_join"]["single_exit"] == 101
    assert data["negative_regressions"]["provider_join"]["group_exit"] == 101
    assert {case["phase"] for case in data["direct_faults"]} == {"warp", "capture", "pause"}
    assert data["examples"]["server_joined"] and all(case["exit"] == 0 for case in data["examples"]["results"])
    native = data["native"]
    if data["acceptance_complete"]:
        assert native["passed"] == 99 and native["failed"] == 0 and native["not_executed"] == 0
        assert data["review"]["verdict"] == "APPROVE"
    else:
        assert data["status"] == "L2 in progress; not accepted"
    print(json.dumps({"status": "verified recorded evidence", "new_gpu_execution": False,
                      "l2_acceptance_complete": data["acceptance_complete"], "headless_cases": len(cases),
                      "native": {key: native[key] for key in ("passed", "failed", "not_executed")},
                      "images": len(pixels), "source_files": len(data["sources"])}, indent=2))


if __name__ == "__main__":
    main()
