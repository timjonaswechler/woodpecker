"""One explicitly prepared application for compatible sequential cases; never lifecycle cases."""
import contextlib
import hashlib
import json
import os
from pathlib import Path
import time
import unittest

from tests._support import (Server, app_binary, app_configuration, file_snapshot, load_config,
                            owned_process, start_server, write_config)
from tests.pointer import MOUSE, TICKS, pointer_states

# Membership is explicit: only cases that accept the same engine/configuration and reset contract.
MODULES = frozenset({"tests.keyboard.movement", "tests.keyboard.single_action",
    "tests.keyboard.invalid_transitions", "tests.pointer.buttons", "tests.pointer.invalid_input",
    "tests.pointer.relative_motion", "tests.pointer.scroll", "tests.pointer.ui_click",
    "tests.text.unicode_input", "tests.text.input_limits"})
FIXTURE = "test_app::diagnostics::fixture::TestFixture"
KEYS = "bevy_input::button_input::ButtonInput<bevy_input::keyboard::KeyCode>"
BASELINE = ("test_app::player::Player", "test_app::player::camera::ViewState",
    "test_app::app::settings::Settings", "test_app::app::flow::GameFlow", "test_app::input::PointerCapture")


class _Owner(unittest.TestCase):
    def __init__(self):
        super().__init__()
        self.stack = contextlib.ExitStack()

    def addCleanup(self, function, *args, **kwargs):
        self.stack.callback(function, *args, **kwargs)


class SharedGame:
    def __init__(self, *, headless=False):
        self.headless = headless
        self.owner = _Owner()
        self.server = None
        self.session_id = None
        self.identity = None
        self.baseline = None
        self.failed = False
        self.cleanup_error = None
        self.cases = []
        self.owners = []
        self.active = None
        self.closed = False
        self.cursor = None
        self.pending = {}
        self.recording = False
        self.pace = {"kind": "as_fast_as_possible"}
        self.input_pending = False
        self.held_inputs = {}
        self.files = None

    def _files(self):
        return SessionGroup._files(self)

    def _boundary(self, test, *, fixture_reset=False, own_phase=False):
        previous = self.files
        if own_phase:
            self.files = None
        expected_commands = (["tick.warp.start"] * self.preparation_ticks
                             if not self.cases and self.active is None else None)
        current = SessionGroup._boundary(self, test, fixture_reset=fixture_reset, expected_commands=expected_commands)
        test.assertFalse(any(entry[0] == "symlink" for entry in current.values()),
                         "Input profile has no owned symlinks; refuse before reset")
        if own_phase and previous is not None:
            # Gameplay/text/F9 may persist settings, not add files or symlinks.
            settings = "workspace/config/settings.json"
            test.assertEqual(set(current), set(previous), "Input phase changed the file set")
            for path, content in previous.items():
                if path == settings:
                    test.assertEqual(current[path][0], "file", "Settings became a symlink")
                else:
                    test.assertEqual(current[path], content, f"Input phase changed {path}")
        self.files = current
        return current

    def configuration(self):
        """Same explicit preparation in both profiles; never modify tests/app.toml."""
        config = load_config()
        config["launch"]["executable"] = str(app_binary().resolve())
        config["launch"]["arguments"] += ["--woodpecker-diagnostics", "--woodpecker-process-probe", "--woodpecker-test-fixture"]
        # These cases test inputs/gameplay, not cold GPU startup. The dedicated
        # engine-startup case remains isolated and owns the EngineReady contract.
        config["startup"] = {"kind": "manual"}
        if self.headless:
            config["launch"]["no_default_features"] = True
            config["launch"]["headless"] = {"width": 1440, "height": 900, "scale_factor": 1.0}
        return config

    def _start(self):
        if os.environ.get("WOODPECKER_TEST_RENDERED") != "1":
            raise RuntimeError("Shared game needs scoped graphics approval: WOODPECKER_TEST_RENDERED=1")
        self.owner.assertTrue(app_binary().is_file(), "Prepare the automation app first")
        self.server = start_server(self.owner, "shared-game", activity_bytes=16 * 1024 * 1024)
        config = self.configuration()
        path = self.server.artifacts / "engine.toml"
        write_config(path, config)
        self.session_id = self.server.cli("session", "create", "--config", str(path))["id"]
        deadline = time.monotonic() + 30
        while True:
            detail = self.server.cli("session", "inspect", self.session_id)
            if detail["state"] == "SessionReady":
                break
            self.owner.assertIn(detail["state"], ("Starting", "SessionReady"), detail)
            self.owner.assertIsNone(detail["error"], detail)
            if time.monotonic() >= deadline:
                raise TimeoutError("Shared game SessionReady deadline")
            time.sleep(0.05)
        self.detail = detail
        self.prepared_configuration = config
        self.identity = owned_process(self.server, detail["artifact_dir"])
        deadline = time.monotonic() + 10
        for additional in range(121):
            load = self.server.read_resource(self.session_id, "test_app::level::LevelLoad")
            if load == "Ready":
                break
            if load != "Loading" or additional == 120 or time.monotonic() >= deadline:
                raise RuntimeError(f"Shared game not ready: {load}")
            self.server.call(self.session_id, {"command": "tick.warp.start", "arguments": {"ticks": 1}})
        self.preparation_ticks = additional
        self.server.record(["preparation", "shared-game-ready"], app_pid=self.identity["pid"],
                           additional_ticks=additional, session_id=self.session_id,
                           headless=self.headless, geometry=config["launch"].get("headless"))

    def acquire(self, test, label):
        if self.closed or self.failed or self.active is not None:
            raise RuntimeError("Shared game is closed, contaminated or still active; refusing another case")
        try:
            if self.server is None:
                self._start()
            test.assertEqual(self.configuration(), self.prepared_configuration, "Shared input profile changed")
            # Observe before F9: reset must never conceal queued/unowned work.
            self._boundary(test)
            self.active = test
            directory = self.server.artifacts / f"case-{len(self.cases):02}-{label}"
            directory.mkdir()
            server = Server(self.server.process, directory)
            server.address = self.server.address
            server.activity = self.server.activity
            server.ready = self.server.ready
            before = server.read_resource(self.session_id, FIXTURE)
            server.record(["preparation", "reset-start"], generation=before["generation"], app_pid=self.identity["pid"])
            server.call(self.session_id, {"command": "input.keyboard.press", "arguments": {"key": "f9"}})
            # Reset executes at the end of its tick; two ordinary ticks settle UI/physics.
            result = server.call(self.session_id, {"command": "tick.warp.start", "arguments": {"ticks": 3}})
            test.assertEqual(result, {"requested_ticks": 3, "executed_ticks": 3, "outcome": "completed"})
            after = server.read_resource(self.session_id, FIXTURE)
            test.assertEqual(after["generation"], before["generation"] + 1)
            test.assertEqual(after["pid"], self.identity["pid"])
            os.kill(self.identity["pid"], 0)
            empty = {"pressed": [], "just_pressed": [], "just_released": []}
            test.assertEqual(server.read_resource(self.session_id, KEYS), empty)
            test.assertEqual(server.read_resource(self.session_id, MOUSE), empty)
            test.assertEqual(server.read_resource(self.session_id, "bevy_input::mouse::AccumulatedMouseMotion"), {"delta": [0.0, 0.0]})
            test.assertEqual(server.read_resource(self.session_id, "bevy_input::mouse::AccumulatedMouseScroll"), {"unit": "Line", "delta": [0.0, 0.0]})
            pointers = pointer_states(server, self.session_id)
            test.assertTrue(pointers)
            test.assertTrue(all(pointer["location"] is None and not any(pointer["buttons"].values()) for pointer in pointers))
            baseline = {name: server.read_resource(self.session_id, name) for name in BASELINE}
            baseline["cameras"] = cameras(server, self.session_id)
            if self.baseline is None:
                self.baseline = baseline
            else:
                test.assertEqual(baseline, self.baseline, "Shared app reset did not restore its original baseline")
            self._boundary(test, fixture_reset=True, own_phase=True)
            row = dict(test=test.id(), app_pid=self.identity["pid"], process_group=self.identity["group"],
                       server_pid=self.server.process.pid, session_id=self.session_id, generation=after["generation"],
                       artifacts=str(directory), joined=False, cursor_start=self.cursor,
                       configuration=self.prepared_configuration,
                       configuration_sha256=hashlib.sha256(json.dumps(self.prepared_configuration, sort_keys=True).encode()).hexdigest(),
                       activity_bytes=16 * 1024 * 1024, headless=self.headless)
            self.cases.append(row)
            self.owners.append(test)
            self.active = test
            test.l2_join_pending = True
            test.addCleanup(self.release, test)
            test.shared_app_observation = row
            test.artifact_dirs = [str(directory), str(self.server.artifacts)]
            server.record(["preparation", "reset-complete"], **row)
            return server, self.session_id
        except BaseException:
            self.failed = True
            raise

    def release(self, test):
        if self.active is not test:
            raise RuntimeError("Original input owner does not own the active game")
        try:
            self._boundary(test, own_phase=True)
            test.shared_app_observation["cursor_end"] = self.cursor
            self.active = None
        except BaseException:
            self.failed = True
            raise

    def close(self):
        if self.closed:
            if self.cleanup_error is not None:
                raise RuntimeError(f"Previous shared app cleanup failed: {self.cleanup_error}")
            return
        self.closed = True
        try:
            try:
                if self.server is not None:
                    self.server.cli("server", "stop")
                    if self.server.process.wait(timeout=5) != 0:
                        raise AssertionError("Shared game server did not join successfully")
            finally:
                # Includes independent absence checks for the registered app PID/group.
                self.owner.stack.close()
            if self.failed or self.active is not None:
                raise RuntimeError("Shared input ownership was contaminated or not released")
            if self.files is not None and self._files() != self.files:
                raise AssertionError("Shared input files/symlinks changed after actual owner join")
            for test in self.owners:
                test.l2_join_pending = False
                test.shared_app_observation["joined"] = True
                self.server.record(["preparation", "owner-joined"], **test.shared_app_observation)
        except BaseException as error:
            self.failed = True
            self.cleanup_error = f"{type(error).__name__}: {error}"
            for test in self.owners:
                test.l2_join_error = self.cleanup_error
                test.shared_app_observation["joined"] = False
            raise


# Explicit admission, not a broad lifecycle pool. Original absolute-zero
# assertions force all zero phases before the single advancing owner.
LEASES = {
    "tests.inspect.entity_query": ("reflection", "zero"),
    "tests.inspect.reflection_values": ("reflection", "zero"),
    "tests.inspect.resource_metadata": ("reflection-metadata", "zero"),
    "tests.inspect.hierarchy_handles": ("reflection", "hierarchy"),
    "tests.cli.script_validation": ("validation", "zero"),
    "tests.replay.invalid_recording": ("validation", "zero"),
    "tests.repl.commands": ("live", "zero-to-live"),
    "tests.recording.barriers": ("live", "live"),
}


class SessionGroup:
    """A bounded original-owner fixture; no reset, replacement, retry or pretend join."""
    def __init__(self, profile):
        if profile not in {value[0] for value in LEASES.values()}:
            raise ValueError(f"Unknown app lease profile: {profile}")
        self.profile = profile
        self.owner = _Owner()
        self.server = None
        self.session_id = None
        self.identity = None
        self.configuration = None
        self.phase = "zero"
        self.active = None
        self.failed = False
        self.closed = False
        self.cleanup_error = None
        self.deferred = []
        self.terminal_actions = []
        self.cursor = None
        self.pending = {}
        self.recording = False
        self.pace = {"kind": "as_fast_as_possible"}
        self.input_pending = False
        self.held_inputs = {}
        self.files = None
        self.cases = []

    def _files(self):
        root = Path(self.detail["artifact_dir"])
        result = {}
        for name in ("recordings", "screenshots", "reports", "workspace"):
            for relative, entry in file_snapshot(root / name).items():
                path = name if relative == "." else name + "/" + relative
                result[path] = (["file", hashlib.sha256(entry[1]).hexdigest()] if entry[0] == "file"
                                else list(entry))
        return result

    def _boundary(self, test, *, zero=False, fixture_reset=False, expected_commands=None):
        mutating_commands = []
        server, session = self.server, self.session_id
        test.assertIsNone(server.process.poll(), "Lease server exited")
        test.assertEqual(owned_process(server, None), self.identity, "App process identity changed")
        args = ["session", "poll", session]
        if self.cursor is not None:
            args += ["--cursor", json.dumps(self.cursor)]
        activity = server.cli(*args)
        test.assertEqual(activity["kind"], "activity", "Lease gap is unknown; never retry")
        test.assertEqual(activity["cursor"]["session_id"], session)
        if self.cursor is not None:
            test.assertGreaterEqual(activity["cursor"]["position"], self.cursor["position"])
        for entry in activity["entries"]:
            test.assertEqual(entry["cursor"]["session_id"], session)
            event = entry["event"]
            kind = event["kind"]
            if kind == "pending":
                if self.active is None and self.cases and event["command"] != "inspect.query":
                    test.fail("Unowned mutating command between lease phases; queued input is not a world snapshot")
                test.assertNotIn(event["request_id"], self.pending, "Duplicate lease request")
                if event["command"] != "inspect.query":
                    mutating_commands.append(event["command"])
                self.pending[event["request_id"]] = event["command"]
            elif kind in ("completed", "rejected", "failed"):
                request = event["request_id"]
                test.assertEqual(self.pending.pop(request), event["command"], "Uncorrelated lease completion")
                if kind == "completed":
                    command = event["command"]
                    if command.startswith("input."):
                        self.input_pending = True
                        device, action = command.rsplit(".", 1)
                        if action in ("press", "release") and not (fixture_reset and command == "input.keyboard.press"):
                            self.held_inputs[device] = self.held_inputs.get(device, 0) + (1 if action == "press" else -1)
                            test.assertGreaterEqual(self.held_inputs[device], 0, "Unowned input transition")
                    elif command == "tick.warp.start" and event["output"]["executed_ticks"] > 0:
                        self.input_pending = False
                    if event["command"] == "recording.start":
                        self.recording = True
                    elif event["command"] == "recording.stop":
                        self.recording = False
                    elif event["command"] == "tick.warp.set_pace":
                        self.pace = event["output"]["pace"]
            elif kind == "report":
                test.fail("Unexpected report job in a report-free lease profile")
            elif kind == "lifecycle":
                test.assertIn(event["state"], ("Starting", "SessionReady"))
            elif kind == "event" and event["event"]["kind"] in ("recording_failed", "ended", "failure"):
                test.fail(f"Unexpected terminal/diagnostic event in lease: {event}")
        if fixture_reset:
            test.assertEqual(mutating_commands, ["input.keyboard.press", "tick.warp.start"],
                             "Only the original F9/three-tick preparation may reset fixture input")
        elif expected_commands is not None:
            test.assertEqual(mutating_commands, expected_commands, "Foreign work before initial input ownership")
        self.cursor = activity["cursor"]
        test.assertEqual(self.pending, {}, "Open work contaminates the next owner")
        test.assertFalse(self.recording, "Recording must end under its original owner")
        configuration = self.configuration() if callable(self.configuration) else self.configuration
        test.assertEqual(self.pace, configuration["tick"]["pace"], "Pace was not restored")
        test.assertFalse(self.input_pending, "Accepted input transitions/deltas remain unconsumed; no repair tick")
        test.assertFalse(any(self.held_inputs.values()), "Virtual holds remain despite an empty Bevy input snapshot")
        for path in (KEYS, MOUSE):
            test.assertEqual(server.read_resource(session, path)["pressed"], [], "Held input contaminates the next owner")
        if zero:
            test.assertEqual(server.read_resource(session, "test_app::woodpecker::SimulationTicks"), {"ticks": 0})
        files = self._files()
        if self.files is not None:
            test.assertEqual(files, self.files, "Files/symlinks changed outside their owner's phase")
        elif not self.cases:
            test.assertFalse([path for path, value in files.items()
                              if not path.startswith("workspace/") and value != ["directory"]],
                             "Fresh lease already contains case-owned files/symlinks")
        return files

    def acquire(self, test, label, *, profile):
        contract = LEASES.get(type(test).__module__)
        if self.closed or self.failed or self.active is not None:
            raise RuntimeError("App lease is closed, contaminated or still active; no replacement")
        if contract is None or contract[0] != profile or profile != self.profile:
            raise RuntimeError("Original owner does not match the requested lease profile")
        phase = contract[1]
        if phase in ("zero", "hierarchy", "zero-to-live") and self.phase != "zero":
            self.failed = True
            raise RuntimeError("Original zero-tick phase is no longer available")
        try:
            configuration = load_config()
            if profile in ("reflection", "reflection-metadata"):
                configuration["launch"]["arguments"][:0] = ["--woodpecker-diagnostics", "--woodpecker-reflection"]
            configuration = app_configuration(configuration)
            if self.server is None:
                # Preserve the metadata owner's 16 MiB and other owners' 4 MiB
                # default. Identical apps do not make different server limits equal.
                options = {"activity_bytes": 16 * 1024 * 1024} if profile == "reflection-metadata" else {}
                self.server = start_server(self.owner, "lease-" + profile, **options)
                path = self.server.artifacts / "app.toml"
                write_config(path, configuration)
                self.session_id = self.server.cli("session", "create", "--config", str(path))["id"]
                deadline = time.monotonic() + 30
                while True:
                    detail = self.server.cli("session", "inspect", self.session_id)
                    test.assertIsNone(detail["error"], detail)
                    if detail["state"] == "SessionReady":
                        break
                    test.assertEqual(detail["state"], "Starting", detail)
                    if time.monotonic() >= deadline:
                        test.fail("SessionReady deadline exceeded")
                    time.sleep(0.05)
                self.detail = detail
                self.identity = owned_process(self.server, None)
                self.configuration = configuration
            test.assertEqual(configuration, self.configuration, "App lease profile changed")
            self._boundary(test, zero=phase != "live")
            directory = self.server.artifacts / f"case-{len(self.cases):02}-{label}"
            directory.mkdir()
            view = Server(self.server.process, directory)
            view.address, view.activity, view.ready = self.server.address, self.server.activity, self.server.ready
            view.l2_group = self
            observation = dict(test=test.id(), profile=profile, phase=phase, app_pid=self.identity["pid"],
                server_pid=self.server.process.pid, session_id=self.session_id, artifacts=str(directory),
                configuration=self.configuration,
                configuration_sha256=hashlib.sha256(json.dumps(self.configuration, sort_keys=True).encode()).hexdigest(),
                activity_bytes=16 * 1024 * 1024 if profile == "reflection-metadata" else 4 * 1024 * 1024,
                headless="headless" in self.configuration["launch"], cursor_start=self.cursor, joined=False)
            self.cases.append(observation)
            test.shared_app_observation = observation
            test.artifact_dirs = [str(directory), str(self.server.artifacts)]
            view.record(["lease", "acquire"], **observation)
            self.active = test
            return view, self.session_id
        except BaseException:
            self.failed = True
            raise

    def release(self, test, assertions, before_join=None):
        if self.active is not test:
            raise RuntimeError("Original owner does not own the active lease")
        try:
            phase = LEASES[type(test).__module__][1]
            # The current owner is allowed to create its own files, not reset
            # previously-owned state. Final original file assertions run at join.
            previous = self.files
            self.files = None
            current = self._boundary(test, zero=phase == "zero")
            if previous is not None:
                test.assertEqual({path: current.get(path) for path in previous}, previous,
                                 "An owner changed another owner's files/symlinks")
            self.files = current
            if phase == "hierarchy":
                test.assertEqual(self.server.read_resource(self.session_id,
                    "test_app::woodpecker::SimulationTicks"), {"ticks": 2})
                self.phase = "hierarchy-complete"
            elif phase in ("zero-to-live", "live"):
                self.phase = "live"
            test.shared_app_observation["cursor_end"] = self.cursor
            test.l2_join_pending = True
            self.deferred.append((test, assertions))
            if before_join is not None:
                self.terminal_actions.append((test, before_join))
            self.active = None
        except BaseException:
            self.failed = True
            raise

    def close(self):
        if self.closed:
            if self.cleanup_error is not None:
                raise RuntimeError(f"Previous app lease cleanup failed: {self.cleanup_error}")
            return
        self.closed = True
        errors = []
        join_error = None
        if self.server is not None:
            for test, action in self.terminal_actions:
                try:
                    if self.failed:
                        raise RuntimeError("Original terminal phase not executed after contaminated/failed ownership")
                    self.active = test
                    self.server.record(["lease", "terminal-begin"], owner=test.id())
                    action()
                    test.shared_app_observation["terminal_phase_complete"] = True
                    self.server.record(["lease", "terminal-complete"], owner=test.id())
                except BaseException as error:
                    self.failed = True
                    test.l2_join_error = f"{type(error).__name__}: {error}"
                    errors.append(error)
                finally:
                    self.active = None
            try:
                self.server.cli("server", "stop")
                # This is the actual process wait. Owner callbacks retain their
                # own original wait(timeout=5) and all durable-file assertions.
                if self.server.process.wait(timeout=5) != 0:
                    raise AssertionError("Lease server did not join successfully")
                self.owner.stack.close()
            except BaseException as error:
                join_error = error
                errors.append(error)
                try:
                    self.owner.stack.close()
                except BaseException as cleanup:
                    errors.append(cleanup)
            for test, assertions in self.deferred:
                if hasattr(test, "l2_join_error"):
                    continue  # Its original terminal phase failed; never manufacture a PASS.
                try:
                    if join_error is not None:
                        raise RuntimeError(f"App owner/server join failed: {join_error}")
                    assertions()
                    test.l2_join_pending = False
                    test.shared_app_observation["joined"] = True
                    self.server.record(["lease", "owner-joined"], **test.shared_app_observation)
                except BaseException as error:
                    test.l2_join_error = f"{type(error).__name__}: {error}"
                    errors.append(error)
        if errors:
            self.failed = True
            self.cleanup_error = "; ".join(str(error) for error in errors)
            raise RuntimeError(self.cleanup_error)


def finish_rows(rows, objects):
    """A returned unittest method is not PASS until its actual owning join completes."""
    for key, test in objects.items():
        if hasattr(test, "l2_join_error"):
            rows[key].update(status="Fehlgeschlagen", join_error=test.l2_join_error)
        elif (rows[key].get("awaiting_join") and getattr(test, "l2_join_pending", None) is False
              and rows[key]["status"] == "Unvollständig"):
            rows[key].update(status="Bestanden", awaiting_join=False)


def app_session(test, label, *, profile):
    """The same original owner receives only its declared preparation, also alone."""
    group = getattr(test, "l2_group", None)
    if group is None:
        group = SessionGroup(profile)
        test.addCleanup(group.close)
    return group.acquire(test, label, profile=profile)


def finish_app(test, server, assertions, *, before_join=None):
    """Retain original terminal actions and post-join assertions under their owner.

    A deliberate no-tick recovery Press/Release belongs at final lifetime end,
    never before another owner's live phase or a fabricated reset tick.
    """
    group = server.l2_group
    group.release(test, assertions, before_join)
    if getattr(test, "l2_group", None) is None:
        group.close()


def cameras(server, session_id):
    """Observe actual camera poses/projections, not only the logical view mode."""
    return server.call(session_id, {"command": "inspect.query", "arguments": {
        "source": "entities", "entity": None, "with": ["bevy_camera::camera::Camera"], "without": [],
        "projection": {"kind": "components", "selection": {"kind": "listed", "type_paths": [
            "bevy_transform::components::transform::Transform", "bevy_camera::projection::Projection"]}}}})


def game(test, label):
    """Same case interface for a single standalone test and a runner-owned group."""
    shared = getattr(test, "shared_game", None)
    if shared is None:
        shared = SharedGame()
        test.addCleanup(shared.close)
    return shared.acquire(test, label)
