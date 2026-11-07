"""CPU-only L3 runner/owner seams. Process and network calls are forbidden by default."""
import ast
import contextlib
import io
import json
import os
from pathlib import Path
import socket
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import Mock, patch

from tests import acceptance, _builds, _shared, _support


class CpuOnly(unittest.TestCase):
    def setUp(self):
        for module, name in ((subprocess, "Popen"), (subprocess, "run"),
                             (subprocess, "check_output"), (os, "system"),
                             (os, "kill"), (os, "killpg"), (os, "getpgid"), (os, "getpgrp"),
                             (socket, "socket")):
            self.enterContext(patch.object(module, name, side_effect=AssertionError(
                f"CPU runner check attempted forbidden {module.__name__}.{name}")))


class L3RunnerTest(CpuOnly):
    def plan(self, *flags, code=0):
        with patch.object(Path, "mkdir", side_effect=AssertionError("Planning wrote a directory")), \
                contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(acceptance.main(["--list", *flags]), code)
        return json.loads(output.getvalue())

    def test_l3_is_all_102_current_local_rows_without_widening_l1_l2_or_native(self):
        l3 = self.plan("--headless-l3")
        rows, _, _, errors = acceptance.inventory()
        self.assertEqual(errors, [])
        self.assertEqual(len(rows), 103)
        self.assertEqual(len(l3["selected"]), 102)
        self.assertEqual(set(l3["selected"]), {key for key, row in rows.items() if not row["external"]})
        self.assertEqual(l3["selection"], "headless-l3")
        self.assertFalse(l3["feature_matrix"])
        self.assertIn(acceptance.CONTROL, l3["selected"])
        self.assertEqual(len(self.plan("--headless-l2")["selected"]), 90)
        self.assertEqual(len(self.plan("--headless")["selected"]), 13)
        self.assertEqual(len(self.plan()["selected"]), 99)
        self.assertEqual(l3["builds"], self.plan("--headless-l2")["builds"])
        builds = {row["name"]: row["command"] for row in l3["builds"]}
        self.assertNotIn("test_app", builds["cli"])
        self.assertIn("--no-default-features", builds["app-headless"])
        self.assertNotEqual(builds["app-headless"][-1], builds["rust-tests"][-1])
        self.assertEqual(l3["sdk_session_group"], list(acceptance.SDK_GROUP))

    def test_l3_narrows_exact_ids_modules_categories_and_rejects_external_unknown_or_other_modes(self):
        self.assertEqual(list(self.plan("--headless-l3", "--test", acceptance.CONTROL)["selected"]),
                         [acceptance.CONTROL])
        module = "tests.session.input_isolation"
        narrowed = self.plan("--headless-l3", "--test", module)
        self.assertEqual([row["module"] for row in narrowed["selected"].values()], [module])
        self.assertEqual(len(self.plan("--headless-l3", "--category", "startup")["selected"]), 4)
        for flags in (("--test", "unknown.exact.id"), ("--test", acceptance.EXTERNAL),
                      ("--category", "providers"), ("--category", "unknown")):
            with self.subTest(flags=flags):
                self.assertTrue(self.plan("--headless-l3", *flags, code=1)["inventory_errors"])
        for other in ("--headless", "--headless-l2", "--pilot", "--non-graphical", "--negative-control",
                      "--external-github", "--feature-matrix"):
            with self.subTest(other=other), contextlib.redirect_stderr(io.StringIO()):
                with self.assertRaises(SystemExit) as error:
                    acceptance.main(["--headless-l3", other, "--list"])
                self.assertEqual(error.exception.code, 2)


class L3ExecutionTest(CpuOnly):
    def execute(self, cases, *, stop=None, game=None, mode="--headless-l3", flags=()):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "tests").mkdir()
            for name in ("app.toml", "settings.json"):
                (root / "tests" / name).write_bytes((_support.ROOT / "tests" / name).read_bytes())
            manifest = root / "products.json"
            manifest.write_text(json.dumps({"app_build": {"mode": "headless", "features": ["automation"]}}))
            rows, objects = {}, {}
            for module, case in cases:
                key = getattr(case, "_acceptance_id", case.id())
                rows[key] = dict(kind="control" if key == acceptance.CONTROL else "python", module=module,
                                 graphics=module != "tests.session.server_lifecycle", external=False,
                                 status="Nicht ausgeführt", seconds=None, artifacts=[])
                objects[key] = case
            with patch.object(acceptance, "ROOT", root), \
                    patch.object(acceptance, "inventory", return_value=(rows, objects, [], [])), \
                    patch.object(acceptance.tempfile, "mkdtemp", return_value=directory), \
                    patch.object(acceptance.shutil, "which", side_effect=lambda name: name), \
                    patch.object(acceptance.subprocess, "run", return_value=Mock(stdout="CPU metadata fixture")), \
                    patch.object(acceptance._artifacts, "inputs", return_value={"cpu": "no version probes"}), \
                    patch.object(acceptance._artifacts, "load", return_value={}), \
                    patch.object(acceptance._artifacts, "required", return_value=set()), \
                    patch.dict(os.environ, WOODPECKER_TEST_RENDERED="1"), \
                    contextlib.redirect_stdout(io.StringIO()):
                code = acceptance.main([mode, "--artifacts", str(manifest), "--rendered", *flags],
                                       shared_game=game, should_stop=stop)
            return code, json.loads((root / "summary.json").read_text())

    def test_successful_l3_is_exit_two_and_does_not_certify_native_external_or_global(self):
        seen = []
        class Probe(unittest.TestCase):
            def runTest(case):
                config = _support.app_configuration(_support.load_config())
                self.assertEqual(config["launch"]["headless"], _support.HEADLESS_GEOMETRY)
                self.assertTrue(config["launch"]["no_default_features"])
                seen.append("executed")
        code, report = self.execute([("tests.session.server_lifecycle", Probe())])
        self.assertEqual(seen, ["executed"])
        self.assertEqual(code, 2)
        self.assertEqual(report["selection_status"], "Bestanden")
        self.assertEqual(report["headless_l3_status"], "Bestanden")
        for axis in ("status", "native_local_status", "external_github", "all_features_status"):
            self.assertEqual(report[axis], "Unvollständig", axis)
        self.assertNotIn("headless", _support.app_configuration(_support.load_config())["launch"])

    def test_narrow_l3_success_does_not_certify_unexecuted_l3_originals(self):
        class Selected(unittest.TestCase):
            def runTest(case):
                pass
        class Unselected(unittest.TestCase):
            def runTest(case):
                self.fail("must not execute outside exact selection")
        first, last = Selected(), Unselected()
        code, report = self.execute([("tests.session.server_lifecycle", first),
                                     ("tests.session.unknown_session", last)], flags=["--test", first.id()])
        self.assertEqual(code, 2)
        self.assertEqual(report["selection_status"], "Bestanden")
        self.assertEqual(report["headless_l3_status"], "Unvollständig")

    def test_typed_control_skip_and_failure_stop_are_preserved(self):
        from tests.inspect.resource_value import ExpectationControlFailure
        class Control(unittest.TestCase):
            _acceptance_id = acceptance.CONTROL
            def runTest(case):
                raise ExpectationControlFailure("intentional original typed failure")
        code, report = self.execute([("tests.inspect.resource_value", Control())])
        self.assertEqual(code, 2)
        self.assertTrue(report["tests"][acceptance.CONTROL]["typed_control_confirmed"])
        for skipped in (False, True):
            visited = []
            class First(unittest.TestCase):
                def runTest(case):
                    visited.append("first")
                    if skipped:
                        case.skipTest("observation unavailable")
                    case.fail("real failure")
            class Last(unittest.TestCase):
                def runTest(case):
                    visited.append("must not start")
            first, last = First(), Last()
            code, report = self.execute([("tests.session.server_lifecycle", first),
                                         ("tests.session.unknown_session", last)])
            self.assertEqual(visited, ["first"])
            self.assertEqual(code, 2 if skipped else 1)
            self.assertEqual(report["tests"][first.id()]["status"], "Unvollständig" if skipped else "Fehlgeschlagen")
            self.assertEqual(report["tests"][last.id()]["status"], "Nicht ausgeführt")

    def test_input_rows_become_green_at_close_before_runner_advances_to_fresh_owners(self):
        visited = []
        class Game:
            headless = True
            failed = False
            def __init__(game):
                game.owners = []
            def close(game):
                for case in game.owners:
                    case.l2_join_pending = False
        game = Game()
        class Input(unittest.TestCase):
            def runTest(case):
                case.l2_join_pending = True
                case.shared_game.owners.append(case)
                visited.append("input")
        class Fresh(unittest.TestCase):
            def runTest(case):
                visited.append("fresh")
        with patch.object(_shared, "SharedGame", return_value=game):
            code, report = self.execute([("tests.keyboard.movement", Input()),
                                         ("tests.session.input_isolation", Fresh())])
        self.assertEqual(visited, ["input", "fresh"])
        self.assertEqual(code, 2)
        self.assertEqual(report["selection_status"], "Bestanden")

    def test_interrupted_input_group_closes_before_final_owner_rows_are_attributed(self):
        class Game:
            headless = True
            failed = False
            def __init__(game):
                game.owners = []
            def close(game):
                for case in game.owners:
                    case.l2_join_error = "late shared owner close failure"
                raise AssertionError("late shared owner close failure")
        game = Game()
        class First(unittest.TestCase):
            def runTest(case):
                case.shared_game.owners.append(case)
                case.l2_join_pending = True
        class Last(unittest.TestCase):
            def runTest(case):
                self.fail("must not start")
        # Runner owns this lifetime; inject its transport-free final close seam.
        with patch.object(_shared, "SharedGame", return_value=game):
            code, report = self.execute([("tests.keyboard.movement", First()),
                                         ("tests.text.unicode_input", Last())],
                                        stop=lambda: bool(game.owners))
        self.assertEqual(code, 1)
        first = next(row for row in report["tests"].values() if row["module"] == "tests.keyboard.movement")
        self.assertEqual(first["status"], "Fehlgeschlagen")
        self.assertIn("late shared owner", first["join_error"])


class StartupInvocationTest(CpuOnly):
    def test_wrapper_and_explicit_originals_really_enter_both_paths_without_extra_credit(self):
        from tests.headless.startup import HeadlessStartupTest
        from tests.startup import manual_startup, engine_startup, startup_failures
        entered = []
        def manual(case):
            entered.append("manual")
        def engine(case):
            entered.append("engine")
        def failures(case):
            entered.append("failures")
        owners = [(manual_startup.ManualStartupTest, "test_manual_startup_stays_at_zero_ticks_and_time", manual),
                  (engine_startup.EngineStartupTest, "test_engine_startup_reports_ticks_and_then_stays_idle", engine),
                  (startup_failures.StartupFailuresTest, "test_startup_prerequisites_and_budgets_fail_with_their_own_diagnostics", failures)]
        with contextlib.ExitStack() as scope:
            for cls, method, body in owners:
                scope.enter_context(patch.object(cls, method, body))
            before = sys.getprofile()
            wrapper = HeadlessStartupTest()
            with acceptance.startup_invocations() as wrapped:
                wrapper.test_original_startup_owners_keep_their_readiness_failure_and_tick_contracts()
            explicit = []
            for cls, method, _ in owners:
                with acceptance.startup_invocations() as calls:
                    getattr(cls(), method)()
                explicit += calls
            expected = [cls.__module__ + "." + cls.__name__ + "." + method for cls, method, _ in owners]
            self.assertEqual(wrapped, expected)
            self.assertEqual(explicit, expected)
            self.assertEqual(entered, ["manual", "engine", "failures"] * 2)
            self.assertIs(sys.getprofile(), before)
            with self.assertRaisesRegex(RuntimeError, "interrupted"):
                with acceptance.startup_invocations():
                    raise RuntimeError("interrupted")
            self.assertIs(sys.getprofile(), before)


class InputPeer:
    """A CPU transport/receipt fixture, not an application or image substitute."""
    def __init__(self, root):
        self.artifacts = root
        self.process = Mock(pid=9000)
        self.process.poll.return_value = None
        self.process.wait.return_value = 0
        self.address, self.ready, self.activity = "not-connected", {}, {}
        self.generation = 0
        self.owned_processes = []
        self.events = []
        self.position = 0
        self.mutations = []

    def record(self, *args, **kwargs):
        pass

    def cli(self, *args, **kwargs):
        if args[:2] == ("session", "create"):
            return {"id": "s"}
        if args[:2] == ("session", "inspect"):
            return {"state": "SessionReady", "error": None, "artifact_dir": str(self.artifacts)}
        if args[:2] == ("session", "poll"):
            entries = [{"cursor": {"session_id": "s", "position": index + self.position}, "event": event}
                       for index, event in enumerate(self.events, 1)]
            self.position += len(entries)
            self.events.clear()
            return {"kind": "activity", "cursor": {"session_id": "s", "position": self.position},
                    "entries": entries}
        if args == ("server", "stop"):
            return {}
        raise AssertionError(args)

    def read_resource(self, session, name):
        if name == "test_app::level::LevelLoad":
            return "Ready"
        if name == _shared.FIXTURE:
            return {"generation": self.generation, "pid": 8000}
        if name in (_shared.KEYS, _shared.MOUSE):
            return {"pressed": [], "just_pressed": [], "just_released": []}
        if name.endswith("AccumulatedMouseMotion"):
            return {"delta": [0.0, 0.0]}
        if name.endswith("AccumulatedMouseScroll"):
            return {"unit": "Line", "delta": [0.0, 0.0]}
        return {}

    def call(self, session, command, **kwargs):
        self.mutations.append(command)
        request = len(self.mutations)
        name = command["command"]
        output = {"requested_ticks": 3, "executed_ticks": 3, "outcome": "completed"} if name == "tick.warp.start" else None
        self.events += [{"kind": "pending", "command": name, "request_id": request},
                        {"kind": "completed", "command": name, "request_id": request, "output": output}]
        if command["command"] == "tick.warp.start":
            self.generation += 1
            return {"requested_ticks": 3, "executed_ticks": 3, "outcome": "completed"}
        return None


class SharedInputJoinTest(CpuOnly):
    @contextlib.contextmanager
    def fixture(self):
        with tempfile.TemporaryDirectory() as directory:
            peer = InputPeer(Path(directory))
            app = peer.artifacts / "test_app"
            app.touch()
            with _support._use_products({"bin:test_app": app}), \
                    patch.dict(os.environ, WOODPECKER_TEST_RENDERED="1"), \
                    patch.object(_shared, "start_server", return_value=peer), \
                    patch.object(_shared, "Server", return_value=peer), \
                    patch.object(_shared, "owned_process", return_value={"pid": 8000, "group": 8000}), \
                    patch.object(_shared.os, "kill"), \
                    patch.object(_shared, "pointer_states", return_value=[{"location": None, "buttons": {}}]), \
                    patch.object(_shared, "cameras", return_value=[]):
                yield _shared.SharedGame(headless=True), peer

    def run_owner(self, group, label, *, body=None, success=True):
        class Owner(unittest.TestCase):
            def runTest(case):
                _shared.game(case, label)
                if body:
                    body()

        case = Owner()
        case.shared_game = group
        row = {"status": "Nicht ausgeführt"}
        def result(*args):
            value = acceptance.RecordingResult(*args)
            value.row = row
            return value
        execution = unittest.TextTestRunner(stream=io.StringIO(), resultclass=result).run(case)
        self.assertEqual(execution.wasSuccessful(), success, execution.errors)
        return case, row

    def test_earlier_input_rows_are_pending_until_real_close_and_all_depend_on_its_join(self):
        for failure in (False, True):
            with self.subTest(failure=failure), self.fixture() as (group, peer):
                first, one = self.run_owner(group, "first")
                last, two = self.run_owner(group, "last")
                self.assertEqual([one["status"], two["status"]], ["Unvollständig"] * 2)
                self.assertEqual(peer.process.wait.call_count, 0)
                if failure:
                    group.owner.stack.callback(lambda: (_ for _ in ()).throw(AssertionError("real join failed")))
                    with self.assertRaisesRegex(AssertionError, "real join failed"):
                        group.close()
                else:
                    group.close()
                rows, cases = {"first": one, "last": two}, {"first": first, "last": last}
                _shared.finish_rows(rows, cases)
                self.assertEqual([one["status"], two["status"]],
                                 ["Fehlgeschlagen" if failure else "Bestanden"] * 2)
                self.assertEqual(first.shared_app_observation["joined"], not failure)
                self.assertEqual(last.shared_app_observation["joined"], not failure)
                with self.assertRaisesRegex(RuntimeError, "closed|contaminated|cleanup"):
                    group.acquire(unittest.TestCase(), "late")


class SharedInputBoundaryTest(SharedInputJoinTest):
    def test_other_admissible_orders_and_singles_use_the_same_preparation_without_repair_ticks(self):
        profiles = []
        for order in (("keyboard",), ("keyboard", "pointer", "text"), ("text", "pointer", "keyboard")):
            with self.subTest(order=order), self.fixture() as (group, peer):
                cases = [self.run_owner(group, label) for label in order]
                group.close()
                rows = {str(index): row for index, (_, row) in enumerate(cases)}
                _shared.finish_rows(rows, {str(index): case for index, (case, _) in enumerate(cases)})
                self.assertTrue(all(row["status"] == "Bestanden" for row in rows.values()))
                self.assertEqual([call["command"] for call in peer.mutations],
                                 ["input.keyboard.press", "tick.warp.start"] * len(order))
                self.assertTrue(all(call["arguments"] == {"ticks": 3} for call in peer.mutations
                                    if call["command"] == "tick.warp.start"))
                for case, _ in cases:
                    profile = json.loads(json.dumps(case.shared_app_observation["configuration"]))
                    profile["launch"].pop("executable")  # Temporary CPU fixture path is not a profile difference.
                    profiles.append(profile)
                self.assertEqual({case.shared_app_observation["app_pid"] for case, _ in cases}, {8000})
                self.assertEqual({case.shared_app_observation["session_id"] for case, _ in cases}, {"s"})
        self.assertTrue(all(profile == profiles[0] for profile in profiles))

    def test_initial_handoff_rejects_consumed_foreign_input_and_workspace_symlinks_before_f9(self):
        for kind in ("consumed-input", "workspace-symlink"):
            with self.subTest(kind=kind), self.fixture() as (group, peer):
                if kind == "consumed-input":
                    for request, command, output in ((600, "input.keyboard.press", None),
                                                     (601, "input.keyboard.release", None),
                                                     (602, "tick.warp.start", {"executed_ticks": 1})):
                        peer.events += [{"kind": "pending", "command": command, "request_id": request},
                                        {"kind": "completed", "command": command, "request_id": request, "output": output}]
                else:
                    settings = peer.artifacts / "workspace/config/settings.json"
                    settings.parent.mkdir(parents=True)
                    (peer.artifacts / "outside-settings").write_bytes(b"foreign settings")
                    settings.symlink_to(peer.artifacts / "outside-settings")
                with self.assertRaises(AssertionError):
                    group.acquire(unittest.TestCase(), "no-first-reset")
                self.assertEqual(peer.mutations, [], "Initial reset cannot hide foreign consumed input or write through links")
                with self.assertRaises(RuntimeError):
                    group.close()

    def test_byte_identical_workspace_parent_redirect_is_rejected_before_f9_without_reading_outside(self):
        import shutil
        with self.fixture() as (group, peer):
            workspace = peer.artifacts / "workspace"
            (workspace / "config").mkdir(parents=True)
            settings = workspace / "config/settings.json"
            settings.write_bytes(b"owned settings must not be redirected")
            first, _ = self.run_owner(group, "first")
            count = len(peer.mutations)
            outside = peer.artifacts / "outside-workspace"
            shutil.copytree(workspace, outside)
            workspace.rename(peer.artifacts / "original-workspace")
            workspace.symlink_to(outside, target_is_directory=True)
            reads = []
            original = Path.read_bytes
            def read(path):
                reads.append(path.resolve())
                return original(path)
            with patch.object(Path, "read_bytes", read):
                with self.assertRaisesRegex(AssertionError, "Files/symlinks|symlinks"):
                    group.acquire(unittest.TestCase(), "must-not-reset-outside")
            self.assertEqual(len(peer.mutations), count, "Parent redirect must be rejected before F9")
            self.assertNotIn(outside / "config/settings.json", reads, "Do not traverse a redirected workspace")
            with self.assertRaises(RuntimeError):
                group.close()
            self.assertTrue(hasattr(first, "l2_join_error"))
            self.assertEqual((outside / "config/settings.json").read_bytes(), b"owned settings must not be redirected")

    def test_late_file_tail_after_real_cleanup_seam_fails_every_input_owner(self):
        with self.fixture() as (group, peer):
            settings = peer.artifacts / "workspace/config/settings.json"
            settings.parent.mkdir(parents=True)
            settings.write_bytes(b"original fixture settings")
            first, one = self.run_owner(group, "first")
            last, two = self.run_owner(group, "last")
            group.owner.stack.callback(settings.write_bytes, b"late cleanup tail")
            with self.assertRaisesRegex(AssertionError, "after actual owner join"):
                group.close()
            _shared.finish_rows({"first": one, "last": two}, {"first": first, "last": last})
            self.assertEqual([one["status"], two["status"]], ["Fehlgeschlagen"] * 2)

    def test_unowned_work_files_and_symlinks_are_rejected_before_the_next_f9(self):
        variants = ("input", "pending", "pace", "recording", "replay", "report", "gap", "file", "symlink")
        for kind in variants:
            with self.subTest(kind=kind), self.fixture() as (group, peer):
                first, _ = self.run_owner(group, "first")
                count = len(peer.mutations)
                if kind in ("file", "symlink"):
                    reports = peer.artifacts / "reports"
                    if kind == "symlink":
                        target = peer.artifacts / "outside"
                        target.mkdir()
                        (target / "outside-sentinel").write_bytes(b"do not read through a report symlink")
                        reports.symlink_to(target, target_is_directory=True)
                    else:
                        reports.mkdir()
                        (reports / "late.md").write_text("unowned report")
                elif kind == "report":
                    peer.events.append({"kind": "report"})
                elif kind == "gap":
                    original = peer.cli
                    peer.cli = lambda *args, **kwargs: {"kind": "gap"} if args[:2] == ("session", "poll") else original(*args, **kwargs)
                else:
                    command = {"input": "input.keyboard.press", "pending": "tick.warp.start",
                               "pace": "tick.warp.set_pace", "recording": "recording.start",
                               "replay": "replay.start"}[kind]
                    peer.events.append({"kind": "pending", "command": command, "request_id": 800})
                reads = []
                original_read = Path.read_bytes
                def read(path):
                    reads.append(path.resolve())
                    return original_read(path)
                with patch.object(Path, "read_bytes", read):
                    with self.assertRaises((AssertionError, RuntimeError)):
                        group.acquire(unittest.TestCase(), "must-not-reset")
                if kind == "symlink":
                    self.assertNotIn((target / "outside-sentinel").resolve(), reads,
                                     "Boundary snapshots must not follow root directory symlinks")
                self.assertEqual(len(peer.mutations), count, "No F9 or repair tick may conceal contamination")
                self.assertTrue(group.failed)
                with self.assertRaises(RuntimeError):
                    group.close()
                self.assertTrue(hasattr(first, "l2_join_error"))

    def test_owned_queued_transitions_recording_replay_and_pace_cannot_be_handed_off(self):
        for command, output in (("input.keyboard.press", None), ("input.text.input", None),
                                ("input.pointer.move_to", None), ("recording.start", {}),
                                ("replay.start", None),
                                ("tick.warp.set_pace", {"pace": {"kind": "ticks_per_second", "ticks_per_second": 2}})):
            with self.subTest(command=command), self.fixture() as (group, peer):
                def contaminate():
                    peer.events.append({"kind": "pending", "command": command, "request_id": 700})
                    if command != "replay.start":
                        peer.events.append({"kind": "completed", "command": command, "request_id": 700, "output": output})
                case, row = self.run_owner(group, "contaminated", body=contaminate, success=False)
                self.assertEqual(row["status"], "Fehlgeschlagen")
                self.assertTrue(group.failed)
                with self.assertRaises(RuntimeError):
                    group.acquire(unittest.TestCase(), "no-replacement")
                with self.assertRaises(RuntimeError):
                    group.close()
                self.assertTrue(hasattr(case, "l2_join_error"))


class OriginalOwnerReceiptTest(CpuOnly):
    def test_sequential_pair_observation_excludes_only_already_owned_pids_without_new_app_flags(self):
        process = Mock(pid=100)
        process.poll.return_value = None
        server = Mock(process=process, owned_processes=[])
        snapshot = {100: (99, 100, "/owned/woodpecker"),
                    234: (100, 234, "/owned/test_app --settings-seed seed"),
                    235: (100, 235, "/owned/test_app --settings-seed seed")}
        with patch.object(_support, "_process_snapshot", return_value=snapshot), \
                patch.object(_support.subprocess, "run", return_value=Mock(returncode=0, stdout="100 /owned/test_app")), \
                patch.object(_support.os, "getpgid", side_effect=lambda pid: pid), \
                patch.object(_support.os, "getpgrp", return_value=7777):
            with self.assertRaisesRegex(AssertionError, "Expected one owned app"):
                _support.owned_process(server, None)
            server.owned_processes.append({"pid": 234, "group": 234})
            second = _support.owned_process(server, None, exclude=[server.owned_processes[0]])
            self.assertEqual(second, {"pid": 235, "group": 235})
            self.assertEqual(len(server.owned_processes), 2)
            with self.assertRaisesRegex(AssertionError, "registered|owned"):
                _support.owned_process(server, None, exclude=[{"pid": 999, "group": 999}])

    def test_concurrently_created_pair_can_be_observed_by_its_existing_distinct_launch_arguments(self):
        process = Mock(pid=100)
        process.poll.return_value = None
        server = Mock(process=process, owned_processes=[])
        snapshot = {100: (99, 100, "/owned/woodpecker"),
                    234: (100, 234, "/owned/test_app --window-position 640,400 --settings-seed seed"),
                    235: (100, 235, "/owned/test_app --window-position 800,500 --settings-seed seed")}
        with patch.object(_support, "_process_snapshot", return_value=snapshot), \
                patch.object(_support.subprocess, "run", return_value=Mock(returncode=0, stdout="100 /owned/test_app")), \
                patch.object(_support.os, "getpgid", side_effect=lambda pid: pid), \
                patch.object(_support.os, "getpgrp", return_value=7777):
            for pid, position in ((234, "640,400"), (235, "800,500")):
                self.assertEqual(_support.owned_process(server, None, arguments=["--window-position", position]),
                                 {"pid": pid, "group": pid})
            self.assertEqual(len(server.owned_processes), 2)
            with self.assertRaisesRegex(AssertionError, "Expected one owned app"):
                _support.owned_process(server, None, arguments=["--window-position", "0,0"])

    def test_final_file_receipt_requires_join_and_owned_absence_then_exact_bytes_set_and_links(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "output").mkdir()
            file = root / "output/frame"
            file.write_bytes(b"durable original bytes; not a synthetic image")
            link = root / "output/link"
            link.symlink_to("frame")
            expected = _support.file_snapshot(root / "output")
            process = Mock(returncode=None)
            server = Mock(process=process, owned_processes=[{"pid": 234, "group": 234}])
            with patch.object(_support, "wait_process_gone") as gone:
                with self.assertRaisesRegex(AssertionError, "join"):
                    _support.assert_final_files(self, server, {root / "output": expected})
                gone.assert_not_called()
                process.returncode = 0
                _support.assert_final_files(self, server, {root / "output": expected})
                gone.assert_called_once_with({"pid": 234, "group": 234})
                for mutation in ("bytes", "tail", "link"):
                    with self.subTest(mutation=mutation):
                        if mutation == "bytes":
                            file.write_bytes(b"late writer mutation")
                        elif mutation == "tail":
                            (root / "output/.writer.tmp").write_bytes(b"unjoined writer")
                        else:
                            link.unlink()
                            link.symlink_to("other")
                        with self.assertRaisesRegex(AssertionError, "after.*join"):
                            _support.assert_final_files(self, server, {root / "output": expected})
                        file.write_bytes(b"durable original bytes; not a synthetic image")
                        (root / "output/.writer.tmp").unlink(missing_ok=True)
                        link.unlink()
                        link.symlink_to("frame")
                with patch.object(_support, "wait_process_gone", side_effect=AssertionError("PID/group remains")):
                    with self.assertRaisesRegex(AssertionError, "PID/group remains"):
                        _support.assert_final_files(self, server, {root / "output": expected})


class StartLifetimeJoinTest(CpuOnly):
    def test_late_report_or_dangling_symlink_at_owner_cleanup_cannot_validate_pre_ready_abort(self):
        from tests.headless import start_lifetime
        for kind in ("report", "dangling-symlink"):
            with self.subTest(kind=kind), tempfile.TemporaryDirectory() as directory:
                root = Path(directory) / "session"
                (root / "data").mkdir(parents=True)
                (root / "data/pre-ready-entered.json").write_text(json.dumps({
                    "pid": 8000, "ticks": 0, "elapsed_nanos": 0, "session_plugin_installed": False}))
                owner = start_lifetime.Owner()
                server = Mock(artifacts=Path(directory))
                server.process.wait.return_value = 0
                stopped = False
                def cli(*args):
                    nonlocal stopped
                    if args[:2] == ("session", "create"):
                        return {"id": "s"}
                    if args[:2] == ("session", "inspect"):
                        return {"state": "Ended" if stopped else "Starting", "error": None, "artifact_dir": str(root)}
                    if args[:2] == ("session", "poll"):
                        return {"kind": "activity", "entries": []}
                    if args[:2] == ("session", "stop"):
                        stopped = True
                        return {}
                    if args == ("server", "stop"):
                        return {}
                    raise AssertionError(args)
                server.cli.side_effect = cli
                def late_report():
                    server.process.wait.assert_called_once_with(timeout=5)
                    if kind == "report":
                        (root / "reports").mkdir()
                        (root / "reports/late.md").write_bytes(b"late cleanup report")
                    else:
                        (root / "reports").symlink_to("missing-report-target", target_is_directory=True)
                owner.stack.callback(late_report)
                with patch.object(start_lifetime, "Owner", return_value=owner), \
                        patch.object(start_lifetime, "start_server", return_value=server), \
                        patch.object(start_lifetime, "owned_process", return_value={"pid": 8000, "group": 8000}), \
                        patch.object(start_lifetime, "wait_process_gone"), \
                        self.assertRaisesRegex(AssertionError, "report"):
                    start_lifetime.variant("abort")


class OriginalOwnerWiringTest(CpuOnly):
    def calls(self, relative):
        tree = ast.parse((_support.ROOT / relative).read_text())
        return sorted((node for node in ast.walk(tree) if isinstance(node, ast.Call)), key=lambda node: node.lineno)

    def test_original_image_owners_keep_their_oracles_then_use_post_wait_durable_receipts(self):
        for relative in ("tests/screenshot/capture.py", "tests/screenshot/overwrite.py", "tests/headless/basis.py"):
            with self.subTest(owner=relative):
                calls = self.calls(relative)
                waits = [call.lineno for call in calls if ast.unparse(call.func) == "server.process.wait"]
                final = [call.lineno for call in calls if ast.unparse(call.func) == "assert_final_files"]
                snapshots = [call.lineno for call in calls if ast.unparse(call.func) == "file_snapshot"]
                owned = [call.lineno for call in calls if ast.unparse(call.func) == "owned_process"]
                self.assertEqual(len(final), 1, "Original owner must exercise the tested final-file receipt")
                self.assertTrue(owned and snapshots)
                self.assertLess(max(snapshots), waits[-1])
                self.assertGreater(final[0], waits[-1], "Ended or worker results are not a final join")
                self.assertTrue(any(ast.unparse(call.func) == "Image.open" and call.lineno < waits[-1] for call in calls))

    def test_original_pairs_register_real_identities_and_require_absence_after_server_wait(self):
        for relative in ("tests/session/file_isolation.py", "tests/session/input_isolation.py",
                         "tests/session/request_correlation.py", "tests/replay/recording_roundtrip.py"):
            with self.subTest(owner=relative):
                calls = self.calls(relative)
                self.assertTrue(any(ast.unparse(call.func) == "owned_process" for call in calls))
                wait = next(call.lineno for call in calls if ast.unparse(call.func) == "server.process.wait")
                final = [call.lineno for call in calls if ast.unparse(call.func) == "wait_process_gone"]
                self.assertTrue(final, "Each original pair needs independent PID/group absence")
                self.assertGreater(min(final), wait)


if __name__ == "__main__":
    unittest.main()
