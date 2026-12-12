"""CPU-only L2 runner seams; no Cargo, application or GPU execution."""
import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

from tests import acceptance, _builds, _shared, _support


class L2RunnerTest(unittest.TestCase):
    def plan(self, *flags):
        with patch.object(acceptance.subprocess, "run") as run, \
                patch.object(acceptance.subprocess, "Popen") as popen, \
                patch.object(Path, "mkdir") as mkdir, contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(acceptance.main(["--headless-l2", "--list", *flags]), 0)
        run.assert_not_called()
        popen.assert_not_called()
        mkdir.assert_not_called()
        return json.loads(output.getvalue())

    def test_l2_selects_63_originals_14_internal_and_13_l1_without_external_provider(self):
        plan = self.plan()
        self.assertEqual(plan["selection"], "headless-l2")
        rows = plan["selected"]
        self.assertEqual(len(rows), 90)
        self.assertIn("control::3.18", rows)
        self.assertEqual(sum(row["kind"] == "rust" for row in rows.values()), 10)
        self.assertEqual(sum(row["kind"] == "internal" for row in rows.values()), 14)
        self.assertFalse(any(row["external"] for row in rows.values()))
        self.assertFalse(plan["feature_matrix"])
        metadata = next(key for key in rows if ".resource_metadata." in key)
        hierarchy = next(key for key in rows if ".hierarchy_handles." in key)
        self.assertEqual(plan["application_leases"][metadata], {"profile": "reflection-metadata", "phase": "zero"})
        self.assertLess(list(rows).index(metadata), list(rows).index(hierarchy))
        builds = {row["name"]: row["command"] for row in plan["builds"]}
        self.assertEqual(set(builds), {"cli", "app-headless", "app-abort", "rust-tests"})
        self.assertNotIn("test_app", builds["cli"])
        contracts = builds["rust-tests"]
        self.assertNotIn("test_app/automation", " ".join(contracts))
        self.assertIn("--lib", contracts)
        self.assertEqual(contracts[contracts.index("--test") + 1], "contracts")
        self.assertNotEqual(builds["app-headless"][builds["app-headless"].index("--target-dir") + 1],
                            contracts[contracts.index("--target-dir") + 1])

    def test_headless_config_adapts_only_the_standard_app_and_restores_native_default(self):
        original = _support.load_config()
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "config.toml"
            with _support.app_profile(headless=True):
                _support.write_app_config(path, original)
                app = _support.load_config(path)
                self.assertTrue(app["launch"]["no_default_features"])
                self.assertEqual(app["launch"]["headless"], {"width": 1440, "height": 900, "scale_factor": 1.0})
                self.assertEqual(app["tick"], original["tick"])
                self.assertEqual(app["startup"], original["startup"])
                self.assertEqual(app["launch"]["arguments"], original["launch"]["arguments"])
                for overrides in ({"executable": "/usr/bin/python3"},
                                  {"manifest_path": "tests/fixtures/abort/Cargo.toml", "package": "woodpecker_abort_fixture"},
                                  {"manifest_path": "target/peer/Cargo.toml", "features": []}):
                    peer = _support.load_config()
                    peer["launch"].update(overrides)
                    _support.write_app_config(path, peer)
                    self.assertEqual(_support.load_config(path), peer)
            _support.write_app_config(path, original)
            self.assertNotIn("headless", _support.load_config(path)["launch"])
            self.assertNotIn("headless", original["launch"])

    def test_reflection_leases_are_zero_tick_then_two_ticks_and_wait_for_real_join(self):
        from tests.inspect.entity_query import EntityQueryTest
        from tests.inspect.hierarchy_handles import HierarchyHandlesTest
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            process = Mock(pid=4321)
            process.poll.return_value = None
            server = _support.Server(process, root)
            server.address = "not-connected"
            detail = {"id": "s", "state": "SessionReady", "error": None, "artifact_dir": str(root)}
            ticks = [0]
            def cli(*args, **kwargs):
                if args[:2] == ("session", "create"):
                    return {"id": "s"}
                if args[:2] == ("session", "inspect"):
                    return detail
                if args[:2] == ("session", "poll"):
                    return {"kind": "activity", "cursor": {"session_id": "s", "position": 0}, "entries": []}
                if args == ("server", "stop"):
                    return {"state": "Stopping"}
                raise AssertionError(args)
            server.cli = Mock(side_effect=cli)
            def resource(session, path):
                if path.endswith("SimulationTicks"):
                    return {"ticks": ticks[0]}
                return {"pressed": [], "just_pressed": [], "just_released": []}
            server.read_resource = Mock(side_effect=resource)
            group = _shared.SessionGroup("reflection")
            first, last = EntityQueryTest(), HierarchyHandlesTest()
            first.l2_group = last.l2_group = group
            joined, terminal = [], []
            with patch.object(_shared, "start_server", return_value=server) as start, \
                    patch.object(_shared, "owned_process", return_value={"pid": 1234, "group": 1234}), \
                    patch.object(_shared.os, "kill"):
                one, session = _shared.app_session(first, "query", profile="reflection")
                _shared.finish_app(first, one, lambda: joined.append((first.id(), process.wait(timeout=5))),
                                   before_join=lambda: terminal.append("first"))
                self.assertEqual(joined, [])
                self.assertTrue(first.l2_join_pending)
                self.assertEqual(process.wait.call_count, 0, "No synthetic wait result")
                two, same = _shared.app_session(last, "hierarchy", profile="reflection")
                self.assertEqual(session, same)
                self.assertIs(one.process, two.process)
                ticks[0] = 2
                _shared.finish_app(last, two, lambda: joined.append((last.id(), process.wait(timeout=5))),
                                   before_join=lambda: terminal.append("last"))
                self.assertEqual(joined, [])
                self.assertEqual(terminal, [], "Original terminal actions cannot contaminate a following live phase")
                process.wait.return_value = 0
                group.close()
                self.assertEqual(len(joined), 2)
                self.assertEqual(terminal, ["first", "last"])
                self.assertFalse(first.l2_join_pending)
                self.assertFalse(last.l2_join_pending)
                self.assertEqual(start.call_count, 1)
                self.assertNotIn("activity_bytes", start.call_args.kwargs, "Preserve the original 4 MiB default")
                with self.assertRaisesRegex(RuntimeError, "closed|phase"):
                    _shared.app_session(first, "late-query", profile="reflection")

    def test_shared_case_success_is_incomplete_until_join_and_late_error_belongs_to_owner(self):
        class Owner(unittest.TestCase):
            def runTest(self):
                self.l2_join_pending = True
        case = Owner()
        row = {"status": "Nicht ausgeführt"}
        def result(*args):
            value = acceptance.RecordingResult(*args)
            value.row = row
            return value
        unittest.TextTestRunner(stream=io.StringIO(), resultclass=result).run(case)
        self.assertEqual(row["status"], "Unvollständig")
        case.l2_join_error = "late footer mismatch"
        _shared.finish_rows({"case": row}, {"case": case})
        self.assertEqual(row["status"], "Fehlgeschlagen")
        self.assertIn("late footer mismatch", row["join_error"])

    def test_prepared_l2_contracts_require_actual_isolated_cargo_variant_evidence(self):
        required = {"test:contracts:test", "test:woodpecker:lib"}
        with self.assertRaisesRegex(ValueError, "contract variant"):
            _builds.validate_rust_build(None, required)
        with tempfile.TemporaryDirectory() as directory:
            log = Path(directory) / "contracts.jsonl"
            artifacts = [dict(reason="compiler-artifact", executable=str(_builds.HEADLESS_CONTRACT_TARGET / "debug/deps" / target),
                target=dict(name=target, kind=[kind]), profile=dict(test=True),
                # Actual Cargo closure: cli enables client and server.
                features=["cli", "client", "offscreen", "screenshot", "server", "ui"])
                for target, kind in (("contracts", "test"), ("woodpecker", "lib"))]
            log.write_text("\n".join(map(json.dumps, artifacts)))
            proof = _builds.rust_build([("rust-tests", log)], required)
            _builds.validate_rust_build(proof, required)
            artifacts[0]["executable"] = "/native/debug/deps/contracts"
            log.write_text("\n".join(map(json.dumps, artifacts)))
            with self.assertRaisesRegex(ValueError, "isolated"):
                _builds.rust_build([("rust-tests", log)], required)
            artifacts[0]["executable"] = str(_builds.HEADLESS_CONTRACT_TARGET / "debug/deps/contracts")
            artifacts[0]["features"].append("default")
            log.write_text("\n".join(map(json.dumps, artifacts)))
            with self.assertRaisesRegex(ValueError, "contract variant"):
                _builds.rust_build([("rust-tests", log)], required)

    def test_contamination_blocks_the_next_original_owner_without_reset_or_replacement(self):
        from tests.inspect.entity_query import EntityQueryTest
        from tests.inspect.reflection_values import ReflectionValuesTest
        for leak in ("input", "queued-input", "pending", "recording", "pace", "file", "symlink", "gap", "profile"):
            with self.subTest(leak=leak), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                process = Mock(pid=4321)
                process.poll.return_value = None
                process.wait.return_value = 0
                server = _support.Server(process, root)
                activity = {"kind": "activity", "cursor": {"session_id": "s", "position": 0}, "entries": []}
                def cli(*args, **kwargs):
                    if args[:2] == ("session", "create"):
                        return {"id": "s"}
                    if args[:2] == ("session", "inspect"):
                        return {"state": "SessionReady", "error": None, "artifact_dir": str(root)}
                    if args[:2] == ("session", "poll"):
                        return activity
                    return {"state": "Stopping"}
                server.cli = Mock(side_effect=cli)
                held = []
                server.read_resource = Mock(side_effect=lambda session, path:
                    {"ticks": 0} if path.endswith("SimulationTicks") else {"pressed": held})
                group = _shared.SessionGroup("reflection")
                first, next_owner = EntityQueryTest(), ReflectionValuesTest()
                first.l2_group = next_owner.l2_group = group
                with patch.object(_shared, "start_server", return_value=server) as start, \
                        patch.object(_shared, "owned_process", return_value={"pid": 1234, "group": 1234}):
                    view, _ = _shared.app_session(first, "first", profile="reflection")
                    _shared.finish_app(first, view, lambda: None)
                    if leak == "input":
                        held.append("KeyW")
                    elif leak in ("pending", "recording", "pace", "queued-input"):
                        command = {"pending": "tick.warp.start", "recording": "recording.start",
                                   "pace": "tick.warp.set_pace", "queued-input": "input.keyboard.press"}[leak]
                        events = [{"kind": "pending", "request_id": 1, "command": command}]
                        if leak != "pending":
                            events.append({"kind": "completed", "request_id": 1, "command": command,
                                "output": {"pace": {"kind": "ticks_per_second", "target": 2.0}}})
                        activity["entries"] = [{"cursor": {"session_id": "s", "position": index + 1}, "event": event}
                                               for index, event in enumerate(events)]
                        activity["cursor"]["position"] = len(events)
                    elif leak in ("file", "symlink"):
                        (root / "recordings").mkdir()
                        if leak == "file":
                            (root / "recordings/leaked.jsonl").write_text("sentinel")
                        else:
                            (root / "recordings/leaked.jsonl").symlink_to("missing.jsonl")
                    elif leak == "gap":
                        activity["kind"] = "gap"
                    elif leak == "profile":
                        group.configuration["tick"]["clock"]["seconds_per_tick"] = 0.5
                    with self.assertRaises((AssertionError, RuntimeError)):
                        _shared.app_session(next_owner, "next", profile="reflection")
                    with self.assertRaisesRegex(RuntimeError, "contaminated"):
                        _shared.app_session(next_owner, "retry", profile="reflection")
                    self.assertEqual(start.call_count, 1)
                    group.close()

    def test_grouped_runner_waits_for_owner_assertions_and_reports_late_failure_without_retry(self):
        for late_failure in (False, True):
            with self.subTest(late_failure=late_failure), tempfile.TemporaryDirectory() as directory:
                root = Path(directory)
                process = Mock(pid=4321)
                process.poll.return_value = None
                process.wait.return_value = 0
                server = _support.Server(process, root)
                detail = {"state": "SessionReady", "error": None, "artifact_dir": str(root)}
                def cli(*args, **kwargs):
                    if args[:2] == ("session", "create"):
                        return {"id": "s"}
                    if args[:2] == ("session", "inspect"):
                        return detail
                    if args[:2] == ("session", "poll"):
                        return {"kind": "activity", "cursor": {"session_id": "s", "position": 0}, "entries": []}
                    return {"state": "Stopping"}
                server.cli = Mock(side_effect=cli)
                server.read_resource = Mock(side_effect=lambda session, path:
                    {"ticks": 0} if path.endswith("SimulationTicks") else {"pressed": []})
                visited = []
                rows, objects = {}, {}
                def original(case):
                    visited.append(case.label)
                    if case.label == "second":
                        self.assertEqual(rows["first"]["status"], "Unvollständig")
                        process.wait.assert_not_called()
                    view, _ = _shared.app_session(case, case.label, profile="reflection")
                    def after_join():
                        self.assertEqual(process.wait(timeout=5), 0)
                        if case.label == "first" and late_failure:
                            case.fail("late durable footer mismatch")
                    _shared.finish_app(case, view, after_join)
                for label, module in (("first", "tests.inspect.entity_query"), ("second", "tests.inspect.reflection_values")):
                    owner = type("Owner", (unittest.TestCase,), {"__module__": module, "runTest": original})()
                    owner.label = label
                    objects[label] = owner
                    rows[label] = dict(kind="python", module=module, graphics=True, external=False,
                                       status="Nicht ausgeführt", artifacts=[])
                manifest = root / "products.json"
                manifest.write_text(json.dumps({"app_build": {"mode": "headless", "features": ["automation"]}}))
                with patch.dict(acceptance.os.environ, {"WOODPECKER_TEST_RENDERED": "1"}), \
                        patch.object(acceptance, "inventory", return_value=(rows, objects, [], [])), \
                        patch.object(acceptance.tempfile, "mkdtemp", return_value=directory), \
                        patch.object(acceptance.shutil, "which", side_effect=lambda name: name), \
                        patch.object(acceptance.subprocess, "run", return_value=Mock(stdout="version")), \
                        patch.object(acceptance.subprocess, "Popen") as popen, \
                        patch.object(acceptance, "logged") as logged, \
                        patch.object(acceptance._artifacts, "load", return_value={"bin:test_app": root / "app", "bin:woodpecker": root / "cli"}), \
                        patch.object(_shared, "start_server", return_value=server) as start, \
                        patch.object(_shared, "owned_process", return_value={"pid": 1234, "group": 1234}), \
                        contextlib.redirect_stdout(io.StringIO()):
                    self.assertEqual(acceptance.main(["--headless-l2", "--rendered", "--artifacts", str(manifest)]),
                                     1 if late_failure else 2)
                report = json.loads((root / "summary.json").read_text())
                self.assertEqual(visited, ["first", "second"])
                self.assertEqual(report["selection_status"], "Fehlgeschlagen" if late_failure else "Bestanden")
                self.assertEqual(rows["first"]["status"], "Fehlgeschlagen" if late_failure else "Bestanden")
                self.assertEqual(rows["second"]["status"], "Bestanden")
                if late_failure:
                    self.assertIn("late durable footer mismatch", rows["first"]["join_error"])
                self.assertEqual(start.call_count, 1)
                logged.assert_not_called()
                popen.assert_not_called()

    def test_probe_free_owner_identity_is_unique_and_never_adopts_a_foreign_app(self):
        process = Mock(pid=100)
        process.poll.return_value = None
        snapshot = ("100 99 100 Mon Nov 4 00:00:00 2026 /owned/woodpecker\n"
                    "234 100 234 Mon Nov 4 00:00:01 2026 /owned/test_app --settings-seed seed\n"
                    "999 1 999 Mon Nov 4 00:00:02 2026 /foreign/test_app\n")
        server = Mock(process=process, owned_processes=[])
        replies = [Mock(stdout=snapshot), Mock(returncode=0, stdout="100 /owned/test_app --settings-seed seed")]
        with patch.object(_support.subprocess, "run", side_effect=replies), \
                patch.object(_support.os, "getpgid", side_effect=[234, 100]), \
                patch.object(_support.os, "getpgrp", return_value=99):
            self.assertEqual(_support.owned_process(server, None), {"pid": 234, "group": 234})
        self.assertEqual(server.owned_processes, [{"pid": 234, "group": 234}])
        ambiguous = snapshot + "235 100 235 Mon Nov 4 00:00:03 2026 /other/test_app\n"
        with patch.object(_support.subprocess, "run", return_value=Mock(stdout=ambiguous)), \
                patch.object(_support.os, "getpgid") as group:
            with self.assertRaisesRegex(AssertionError, "Expected one owned app"):
                _support.owned_process(server, None)
            group.assert_not_called()

    def test_l2_single_owner_keeps_original_function_and_lease_phase_without_predecessors(self):
        plan = self.plan("--test", "tests.inspect.hierarchy_handles")
        self.assertEqual(len(plan["selected"]), 1)
        key = next(iter(plan["selected"]))
        self.assertEqual(key, "tests.inspect.hierarchy_handles.HierarchyHandlesTest."
                         "test_hierarchy_depth_children_order_and_replaced_handles_are_not_retargeted")
        self.assertEqual(plan["application_leases"][key], {"profile": "reflection", "phase": "hierarchy"})
        self.assertEqual(set(row["name"] for row in plan["builds"]), {"cli", "app-headless"})
        with self.assertRaisesRegex(ValueError, "requested headless"):
            _builds.validate_app_build({"mode": "headless", "features": ["automation"], "render_profile": {"unknown": True}}, headless=True)


if __name__ == "__main__":
    unittest.main()
