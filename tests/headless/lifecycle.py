"""Explicit real-app L3-LIFE proof; no builds, repair ticks or process replacement."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "examples"))
from direct_headless import CONFIG, Game, GameError, fingerprint, fresh_workspace
from performance import scene

SNAPSHOT = "test_app::diagnostics::lifecycle::Snapshot"
TICKS = "test_app::woodpecker::SimulationTicks"
REAL = "test_app::diagnostics::clock::RealSnapshot"
RENDER_FIELDS = {"render_startup", "render_frames"}


def simulation(value):
    return {key: item for key, item in value.items() if key not in RENDER_FIELDS}


def checkpoint(game, ticks, records):
    values = []
    for _ in range(4):
        value = game.resource(SNAPSHOT, timeout=10)
        assert value["startup"] == 1 and value["updates"] == ticks, value
        assert game.resource(TICKS, timeout=10) == {"ticks": ticks}
        for clock in ("real_nanos", "virtual_nanos", "default_nanos"):
            assert value[clock] == ticks * 16_666_667, value
        assert value["fixed"] == ticks * 16_666_667 // value["fixed_step_nanos"], value
        assert value["fixed_nanos"] == value["fixed"] * value["fixed_step_nanos"]
        assert value["fixed_nanos"] + value["fixed_overstep_nanos"] == value["virtual_nanos"]
        assert value["witness_changed"] == (ticks <= 1), value
        assert value["right_held_reads"] == value["right_press_reads"] == min(ticks, 1), value
        assert value["messages"] == value["removed"] == int(ticks >= 4), value
        assert value["changed"] == min(ticks, 2), value
        assert value["batch_app_removed"] == int(ticks >= 4), value
        assert value["batch_render_ids"] == ([value["witness_id"]] if ticks >= 4 else []), value
        if values:
            assert simulation(value) == simulation(values[0]), (values, value)
        values.append(value)
        time.sleep(0.05)  # Observation only; no application schedule/tick.
    if ticks == 0:
        assert values[-1]["render_startup"] == values[-1]["render_frames"] == 0
    else:
        assert values[-1]["render_startup"] == 1
        assert values[-1]["render_frames"] > values[0]["render_frames"], values
    records.append({"ticks": ticks, "idle": values, "real": game.resource(REAL, timeout=10)})
    return values[-1]


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Fresh scoped GPU approval required"
    fresh_workspace(args.output)
    args.output.mkdir(parents=True)
    config = json.loads(CONFIG.read_text())
    config["arguments"] = ["--woodpecker-diagnostics", "--woodpecker-lifecycle-probe", "--woodpecker-clock-snapshot"]
    configuration = args.output / "config.json"
    configuration.write_text(json.dumps(config, indent=2) + "\n")
    profile = args.output / "profile.json"
    profile.write_text(json.dumps(fingerprint(args.binary, configuration, products=args.products), indent=2) + "\n")
    game = Game(args.binary, args.output / "session", profile=profile, config=configuration)
    result = {"validated": False, "checkpoints": []}
    files = {}
    try:
        game.ready()
        zero = checkpoint(game, 0, result["checkpoints"])
        try:
            game.call("screenshot.capture", {"path": "must-not-publish.png"}, timeout=35)
            raise AssertionError("A genuinely nulltick app must reject capture before its first counted tick")
        except GameError as error:
            assert error.code == "render_initial_tick_required", str(error)
            result["nulltick_capture"] = {"code": error.code, "outcome": error.outcome}
        assert not (game.directory / "must-not-publish.png").exists()
        game.call("input.keyboard.press", {"key": "arrow_right"}, timeout=10)
        assert simulation(game.resource(SNAPSHOT, timeout=10)) == simulation(zero)
        game.warp(1, timeout=10)
        checkpoint(game, 1, result["checkpoints"])
        game.call("input.keyboard.release", {"key": "arrow_right"}, timeout=10)
        game.warp(3, timeout=10)
        checkpoint(game, 4, result["checkpoints"])
        game.warp(64, timeout=10)
        final = checkpoint(game, 68, result["checkpoints"])
        assert game.resource("test_app::level::LevelLoad", timeout=10) == "Ready", "No unrequested readiness repair ticks"
        pixels = None
        from PIL import Image
        for index in range(4):
            path = f"paused-{index}.png"
            captured = game.call("screenshot.capture", {"path": path}, timeout=45)
            assert (captured["width"], captured["height"]) == (1440, 900)
            image_path = game.directory / path
            scene(image_path)  # The unchanged three semantic Signalstation landmarks.
            with Image.open(image_path) as image:
                assert image.mode == "RGB" and image.size == (1440, 900)
                current = image.tobytes()
            if pixels is None:
                pixels = current
            assert current == pixels, "Paused physical RGB pixels changed"
            assert simulation(game.resource(SNAPSHOT, timeout=10)) == simulation(final)
            files[path] = image_path.read_bytes()
        result.update(pid=game.pid, requested_increments=[1, 3, 64])
    finally:
        game.close()  # The direct adapter retains its single total 10-second budget.
    journal = [json.loads(line) for line in (game.directory / "commands.jsonl").read_text().splitlines()]
    ready, = [entry["response"] for entry in journal if entry.get("response", {}).get("status") == "ready"]
    result["ready"] = ready
    cleanup, = [entry["cleanup"] for entry in journal if "cleanup" in entry]
    assert cleanup["complete"] and cleanup["physical_complete"] and not cleanup["forced"] and cleanup["group_absent"], cleanup
    assert game.process.returncode == 0 and not game.reader.is_alive() and not game.writer.is_alive()
    for name, data in files.items():
        path = game.directory / name
        assert not path.is_symlink() and path.read_bytes() == data, "Durable bytes changed after actual owner join"
    assert {path.name for path in game.directory.glob("*.png")} == set(files)
    result.update(validated=True, joined=True, cleanup=cleanup,
        files={name:hashlib.sha256(data).hexdigest() for name,data in files.items()})
    (args.output / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps({key:value for key,value in result.items() if key != "checkpoints"}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--products", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--rendered", action="store_true")
    run(parser.parse_args())
