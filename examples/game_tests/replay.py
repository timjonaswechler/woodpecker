"""Record five movement ticks in A, stop A, replay in fresh B, compare the result."""
import hashlib
import json
from pathlib import Path
import shutil
import time

from _cli import LEVEL, PLAYER, SEED, SETTINGS, TICKS, TIME, Run, arguments


def main():
    args = arguments(__doc__)
    with Run(args, "replay") as game:
        source = game.own(game.cli("session", "create", "--config", str(game.config))["id"])
        source_detail = game.wait_engine(source)
        startup_ticks = game.resource(source, TICKS)["ticks"]

        deadline = time.monotonic() + 10
        for extra_ticks in range(121):
            load = game.resource(source, LEVEL)
            if load == "Ready":
                break
            assert load == "Loading", load
            if extra_ticks == 120 or time.monotonic() >= deadline:
                raise TimeoutError("Level A not ready within 120 explicit ticks / 10 s")
            assert game.call(source, "tick.warp.start", {"ticks": 1}) == {
                "requested_ticks": 1, "executed_ticks": 1, "outcome": "completed",
            }
        game.note(preparation={"session": source, "engine_ticks": startup_ticks, "level_ticks": extra_ticks})

        seed = json.loads(SEED.read_text(encoding="utf-8"))
        assert game.resource(source, SETTINGS) == seed
        initial = game.resource(source, PLAYER)["position"]
        before = game.resource(source, TICKS)["ticks"]
        before_time = game.resource(source, TIME)["elapsed_secs_f64"]
        if game.headless:
            source_initial_image = game.capture(source, "images/initial.png")
        recording = "recordings/walk.jsonl"
        assert game.call(source, "recording.start", {"path": recording}) == {"path": recording}
        # Exactly four recorded commands; no session-local entity handles.
        assert game.call(source, "input.keyboard.press", {"key": "arrow_right"}) is None
        assert game.call(source, "tick.warp.start", {"ticks": 4}) == {
            "requested_ticks": 4, "executed_ticks": 4, "outcome": "completed",
        }
        assert game.call(source, "input.keyboard.release", {"key": "arrow_right"}) is None
        assert game.call(source, "tick.warp.start", {"ticks": 1}) == {
            "requested_ticks": 1, "executed_ticks": 1, "outcome": "completed",
        }
        assert game.call(source, "recording.stop", {}) == {
            "path": recording, "recorded_commands": 4,
        }
        expected_position = game.resource(source, PLAYER)["position"]
        expected_delta = game.resource(source, TICKS)["ticks"] - before
        assert expected_delta == 5
        assert expected_position[0] > initial[0], "The recording must not be a no-op"
        assert abs(expected_position[1] - initial[1]) <= 1e-6, expected_position
        source_time_delta = game.resource(source, TIME)["elapsed_secs_f64"] - before_time
        assert abs(source_time_delta - 5 * 0.016666667) < 1e-9
        if game.headless:
            source_image = game.capture(source, "images/final.png")
        source_file = Path(source_detail["artifact_dir"]) / recording
        game.stop(source)  # Confirm Ended BEFORE starting B: never two live windows.

        target = game.own(game.cli("session", "create", "--config", str(game.config))["id"])
        assert target != source
        target_detail = game.wait_engine(target)
        startup_ticks = game.resource(target, TICKS)["ticks"]

        deadline = time.monotonic() + 10
        for extra_ticks in range(121):
            load = game.resource(target, LEVEL)
            if load == "Ready":
                break
            assert load == "Loading", load
            if extra_ticks == 120 or time.monotonic() >= deadline:
                raise TimeoutError("Level B not ready within 120 explicit ticks / 10 s")
            assert game.call(target, "tick.warp.start", {"ticks": 1}) == {
                "requested_ticks": 1, "executed_ticks": 1, "outcome": "completed",
            }
        game.note(preparation={"session": target, "engine_ticks": startup_ticks, "level_ticks": extra_ticks})

        assert game.resource(target, SETTINGS) == seed
        assert game.resource(target, PLAYER)["position"] == initial, "Replay needs the same starting state"
        target_before = game.resource(target, TICKS)["ticks"]
        target_time = game.resource(target, TIME)["elapsed_secs_f64"]
        if game.headless:
            target_initial_image = game.capture(target, "images/initial.png")
        # Copy only our closed recording, between roots returned by public session inspect.
        # Exclusive creation prevents accidental overwrite; leave both copies as artifacts.
        target_file = Path(target_detail["artifact_dir"]) / recording
        target_file.parent.mkdir(parents=True, exist_ok=True)
        with source_file.open("rb") as recorded, target_file.open("xb") as copied:
            shutil.copyfileobj(recorded, copied)
        game.note(copy={"source": str(source_file), "target": str(target_file)})

        # This waits for the correlated terminal result using ONLY Activity polls.
        # Do not issue Inspect, ticks or other external game commands during Replay.
        assert game.call(target, "replay.start", {"path": recording}) == {
            "outcome": {"kind": "completed"},
        }
        assert game.resource(target, PLAYER)["position"] == expected_position
        assert game.resource(target, TICKS)["ticks"] - target_before == expected_delta
        assert abs(game.resource(target, TIME)["elapsed_secs_f64"] - target_time - source_time_delta) < 1e-9
        if game.headless:
            target_image = game.capture(target, "images/final.png")
        game.note(observation={"final_position": expected_position, "tick_delta": expected_delta})
        game.stop(target)
        # Durable files are checked after BOTH actual owner lifetimes have ended.
        assert source_file.read_bytes() == target_file.read_bytes()
        entries = [json.loads(line) for line in source_file.read_text(encoding="utf-8").splitlines()]
        assert entries[0] == {"type": "recording_started", "format_version": 2,
                              "clock": {"kind": "fixed", "seconds_per_tick": 0.016666667}}
        assert entries[-1] == {"type": "recording_ended", "outcome": "stopped", "recorded_commands": 4}
        commands = entries[1:-1]
        assert [entry["command"] for entry in commands] == [
            "input.keyboard.press", "tick.warp.start", "input.keyboard.release", "tick.warp.start"]
        assert all(entry["type"] == "command" and entry["outcome"]["status"] == "completed" for entry in commands)
        if game.headless:
            from PIL import Image
            def rgb(path):
                with Image.open(path) as image:
                    assert image.format == "PNG" and image.size == (1440, 900) and image.mode == "RGB"
                    return image.tobytes()
            assert rgb(source_initial_image) == rgb(target_initial_image), "Fresh B must show A's original scene"
            assert rgb(source_image) == rgb(target_image), "Fresh replay must reproduce A's rendered scene"
            assert rgb(source_initial_image) != rgb(source_image), "Recorded movement must visibly affect the scene"
        game.note(durable_recording={"sha256": hashlib.sha256(source_file.read_bytes()).hexdigest(),
                                      "recorded_commands": 4, "fresh_target": target})
    print("PASS: fresh B matched A's final position and five-tick delta; both owned sessions ended.")


if __name__ == "__main__":
    main()
