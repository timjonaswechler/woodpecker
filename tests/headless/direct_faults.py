"""Explicit P18 real-app GPU fault owner, outside the original case inventory.

No build, retry, replacement process, driver reset or native OS action. Requires
fresh scoped GPU permission, --rendered and an actual prepared build manifest.
"""
import argparse
import json
import os
from pathlib import Path
import sys
import time

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "examples"))
from direct_headless import CONFIG, Game, GameError, fingerprint, fresh_workspace
from performance import scene

TICKS = "test_app::woodpecker::SimulationTicks"
TIME = "bevy_time::time::Time<()>"


def finish_fault(game, primary):
    """Join the direct owner without mistaking the expected Fatal for cleanup success."""
    try:
        game.close()
    except GameError as error:
        if primary is None or error.code != primary:
            raise
    assert game.process.poll() is not None, "Direct child not joined"
    assert not game.reader.is_alive() and not game.writer.is_alive(), "Direct pipe owner not joined"
    journal = [json.loads(line) for line in (game.directory / "commands.jsonl").read_text().splitlines()]
    assert len([entry for entry in journal if "fatal" in entry]) == 1
    cleanup = [entry["cleanup"] for entry in journal if "cleanup" in entry]
    assert len(cleanup) == 1 and cleanup[0]["group_absent"], cleanup
    assert cleanup[0]["physical_complete"] and not cleanup[0]["forced"], f"Incomplete physical cleanup: {cleanup}"
    assert cleanup[0]["returncode"] in (0, 1), f"Unexpected app exit after render Fatal: {cleanup}"


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Fresh scoped GPU approval required"
    fresh_workspace(args.output)
    args.output.mkdir(parents=True)
    config = json.loads(CONFIG.read_text())
    config["arguments"] = ["--woodpecker-diagnostics", "--woodpecker-render-loss-gate"]
    configuration = args.output / "config.json"
    configuration.write_text(json.dumps(config, indent=2) + "\n")
    profile = args.output / "profile.json"
    profile.write_text(json.dumps(fingerprint(args.binary, configuration, products=args.products), indent=2) + "\n")
    game = Game(args.binary, args.output / "session", profile=profile, config=configuration)
    primary = None
    result = {"phase": args.phase, "validated": False}
    try:
        game.ready()
        deadline = time.monotonic() + 10
        for ticks in range(121):
            remaining = deadline - time.monotonic()
            assert remaining > 0, "Original 120-tick/10-s readiness budget"
            load = game.resource("test_app::level::LevelLoad", timeout=remaining)
            if load == "Ready":
                break
            assert load == "Loading" and ticks < 120, load
            game.warp(1, timeout=deadline - time.monotonic())
        before = {"ticks": game.resource(TICKS), "time": game.resource(TIME)}
        game.call("screenshot.capture", {"path": "healthy.png"}, timeout=45)
        scene(game.directory / "healthy.png")
        assert game.resource(TICKS) == before["ticks"]
        assert game.resource(TIME) == before["time"]
        (game.directory / "data/render-loss").write_text(args.phase)
        pending = None
        if args.phase == "warp":
            pending = game.send("tick.warp.start", {"ticks": 600,
                "pace": {"kind": "ticks_per_second", "target": 2.0}})
        elif args.phase == "capture":
            pending = game.send("screenshot.capture", {"path": "must-not-publish.png"})
        try:
            game.wait_terminal(timeout=10)
            raise AssertionError("Own real logical device loss must wake idle/direct waiters")
        except GameError as error:
            assert error.code in ("render_device_lost", "render_panicked"), str(error)
            primary = error.code
        if pending is not None:
            try:
                game.result(pending, timeout=1)
                raise AssertionError("Faulted accepted work must not silently complete")
            except GameError as error:
                assert error.code in (primary, "screenshot_failed"), str(error)
                result["request_error"] = {"code": error.code, "outcome": error.outcome}
        try:
            game.send("inspect.query", {})
            raise AssertionError("No command is allowed after Fatal")
        except GameError as error:
            assert error.code == primary
        observed = json.loads((game.directory / "data/render-loss-observed.json").read_text())
        assert observed["phase"] == args.phase
        assert observed["warp_running"] == (args.phase == "warp")
        assert observed["capture_pending"] == (args.phase == "capture")
        if args.phase != "warp":
            assert observed["elapsed"] == before["time"]["elapsed_secs_f64"]
        assert not (game.directory / "must-not-publish.png").exists()
        result.update(primary=primary, observed=observed, before=before, pid=game.pid)
    finally:
        finish_fault(game, primary)
    result.update(validated=True, joined=True)
    (args.output / "result.json").write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--products", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--phase", choices=("warp", "capture", "pause"), required=True)
    parser.add_argument("--rendered", action="store_true")
    run(parser.parse_args())
