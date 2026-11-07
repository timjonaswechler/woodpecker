"""CPU-only direct-owner contracts. Peers are technical JSONL peers, not app images.

Run: python3 -m unittest tests.runner_checks.direct_headless -v
"""
from contextlib import contextmanager
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "examples"))


READY = {"status": "ready", "version": 3, "capabilities": {
    "screenshot": True, "offscreen": True, "fixed_clock": True,
    "headless": {"width": 1440, "height": 900, "scale_factor": 1.0},
    "render_profile": {"backend": "metal", "device_type": "integrated_gpu",
        "adapter": "Apple M1 Pro", "format": "rgba8_unorm_srgb", "width": 1440,
        "height": 900, "scale_factor": 1.0, "sample_count": 1, "ui": True}}}
FATAL = {"status": "render_failed", "error": {"code": "device_lost", "message": "primary GPU loss"}}


@contextmanager
def proof_directory():
    logs = ROOT / "target/headless-l2-proof/peers"
    logs.mkdir(parents=True, exist_ok=True)
    # Keep executable peers, pins, child stderr and complete wire journals.
    yield tempfile.mkdtemp(prefix="cpu-", dir=logs)


def peer(root, mode="echo", ready=None):
    executable = root / "peer"
    executable.write_text(f'''#!{sys.executable}
import json, os, sys, time
READY = {ready if ready is not None else READY!r}
FATAL = {FATAL!r}
MODE = {mode!r}
def emit(value):
    print(json.dumps(value), flush=True)
def typed_output(request, value=None):
    command, args = request["command"], request["arguments"]
    if command == "inspect.query":
        path = args["selector"]["type_path"]
        if path == "technical::Environment":
            value = {{key: val for key, val in os.environ.items() if key.startswith(("TMP", "TEMP", "WOODPECKER_", "WGPU_"))}}
        elif value is None:
            value = {{"ticks": 0}}
        return {{"items":[{{"kind":"resource","result":{{"kind":"value","type_path":path,"value":{{"status":"readable","value":value}}}}}}]}}
    if command == "tick.warp.start":
        return {{"requested_ticks":args["ticks"],"executed_ticks":args["ticks"],"outcome":"completed"}}
    if command == "tick.warp.stop":
        return {{"was_running":False}}
    if command == "screenshot.capture":
        return {{"path":args["path"],"width":1440,"height":900,"overwritten":False}}
    return None
if MODE == "before":
    emit(FATAL)
    emit({{"status": "render_failed", "error": {{"code": "secondary", "message": "must not replace primary"}}}})
    sys.exit(0)
if MODE == "duplicate_ready":
    print(json.dumps(READY).replace('"version": 3', '"version": 4, "version": 3'), flush=True)
    sys.exit(0)
emit(READY)
if MODE == "ready_only":
    sys.exit(0)
if MODE == "open_writer":
    time.sleep(0.25)
    emit(FATAL)
    time.sleep(0.1)
    sys.exit(0)
if MODE == "writer_loss":
    os.close(0)
    time.sleep(0.4)
    sys.exit(0)
if MODE in ("stalled", "fatal_stalled"):
    import signal
    signal.signal(signal.SIGTERM, signal.SIG_IGN)
    if MODE == "fatal_stalled":
        time.sleep(0.1)
        emit(FATAL)
    time.sleep(30)
    sys.exit(0)
if MODE in ("paused_fatal", "paused_fatal_exit1"):
    time.sleep(0.1)
    emit(FATAL)
    sys.exit(1 if MODE == "paused_fatal_exit1" else 0)
for line in sys.stdin:
    request = json.loads(line)
    with open(os.environ["WOODPECKER_SESSION_DIR"] + "/received.jsonl", "a") as log:
        log.write(line)
    command = request["command"]
    result = {{"status": "completed", "request_id": request["request_id"],
              "command": command, "output": typed_output(request)}}
    if command == "shutdown":
        emit(result)
        break
    if MODE == "echo":
        emit(result)
    elif MODE == "response_first":
        emit(result)
        emit(FATAL)
        break
    elif MODE == "fatal_first":
        emit(FATAL)
        emit(result)
        break
    elif MODE == "loss":
        break
    elif MODE == "reverse":
        other_line = sys.stdin.readline()
        other = json.loads(other_line)
        with open(os.environ["WOODPECKER_SESSION_DIR"] + "/received.jsonl", "a") as log:
            log.write(other_line)
        emit({{"status": "completed", "request_id": other["request_id"],
               "command": other["command"], "output": typed_output(other, "second")}})
        result["output"] = typed_output(request, "first")
        emit(result)
        MODE = "echo"
    elif MODE == "bad_output":
        result["output"] = {{"wrong": True}}
        emit(result)
        break
    elif MODE == "wrong_id":
        result["request_id"] += 20
        emit(result)
        break
    elif MODE == "wrong_command":
        result["command"] = "unrelated"
        emit(result)
        break
''')
    executable.chmod(0o700)
    return executable


def pinned(binary, config=None):
    """A named wire-contract preparation fixture, never a real app/build proof."""
    import direct_headless as direct
    sources = direct.tree_hashes([ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "src", ROOT / "crates",
                                 ROOT / "test_app/Cargo.toml", ROOT / "test_app/src"])
    assets = direct.tree_hashes([ROOT / "test_app/asset"])
    environment = {key: value for key, value in os.environ.items() if key.startswith("CARGO_PROFILE_")
        or key in {"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET", "RUSTC_WRAPPER",
                   "RUSTC_WORKSPACE_WRAPPER", "RUSTUP_TOOLCHAIN"}}
    products = Path(binary).parent / "wire-preparation.json"
    products.write_text(json.dumps({"version": 1, "root": str(ROOT.resolve()),
        "app_build": {"mode": "headless", "features": ["automation"]},
        "products": {"bin:test_app": {"path": str(binary), "sha256": direct.digest(binary)}},
        "inputs": {**sources, **assets, "environment": environment,
                   "toolchain": {"cargo": "CPU wire fixture; not built", "rustc": "CPU wire fixture; not built"},
                   "platform": "CPU wire contract; no app qualification"}}))
    return direct.fingerprint(binary, config or direct.CONFIG, products=products)


class DirectHeadlessTest(unittest.TestCase):
    def game(self, root, mode="echo", ready=None):
        import direct_headless as direct
        binary = peer(root, mode, ready)
        profile = root / "profile.json"
        profile.write_text(json.dumps(pinned(binary)))
        return direct.Game(binary, root / "workspace", profile=profile)

    def test_lifecycle_witness_arguments_are_explicit_and_diagnostic_only(self):
        import direct_headless as direct
        with tempfile.TemporaryDirectory() as temporary:
            path = Path(temporary) / "config.json"
            config = json.loads(direct.CONFIG.read_text())
            for witness in ("--woodpecker-lifecycle-probe", "--woodpecker-clock-snapshot"):
                config["arguments"] = ["--woodpecker-diagnostics", witness]
                path.write_text(json.dumps(config))
                self.assertEqual(direct.read_config(path)["arguments"], config["arguments"])
                config["arguments"] = [witness]
                path.write_text(json.dumps(config))
                with self.assertRaisesRegex(direct.AdmissionError, "Unqualified app arguments"):
                    direct.read_config(path)

    def test_input_pins_cannot_attest_an_unbuilt_or_stale_binary(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            binary = peer(Path(temporary).resolve())
            with self.assertRaisesRegex(direct.AdmissionError, "prepared build"):
                direct.fingerprint(binary)
            pins = pinned(binary)
            manifest = Path(pins["prepared_build"]["path"])
            value = json.loads(manifest.read_text())
            value["inputs"]["src/session/protocol.rs"] = "0" * 64
            manifest.write_text(json.dumps(value))
            with self.assertRaisesRegex(direct.AdmissionError, "sources/assets changed"):
                direct.fingerprint(binary, products=manifest)

    def test_wire_ready_and_child_environment_do_not_touch_parent(self):
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            foreign = root / "foreign"
            foreign.mkdir()
            sentinel = foreign / "sentinel"
            sentinel.write_bytes(b"foreign temporary data must survive")
            with patch.dict(os.environ, {"TMPDIR": str(foreign), "TEMP": str(foreign),
                    "TMP": str(foreign), "WOODPECKER_FOREIGN": "bad", "WGPU_ADAPTER_NAME": "bad"}):
                original = dict(os.environ)
                game = self.game(root)
                try:
                    game.ready()
                    output = game.resource("technical::Environment")
                    for key in ("TMP", "TEMP", "TMPDIR"):
                        self.assertEqual(output[key], str(root / "workspace/tmp"))
                    self.assertNotIn("WOODPECKER_FOREIGN", output)
                    self.assertNotIn("WGPU_ADAPTER_NAME", output)
                    self.assertEqual(output["WGPU_BACKEND"], "metal")
                    self.assertEqual(output["WOODPECKER_HEADLESS"], json.dumps(READY["capabilities"]["headless"]))
                    self.assertEqual(dict(os.environ), original)
                    for name in ("config", "data", "tmp"):
                        self.assertTrue((game.directory / name).is_dir())
                finally:
                    game.close()
                self.assertEqual(game.state, "Closed")
                self.assertEqual(sentinel.read_bytes(), b"foreign temporary data must survive")
                self.assertEqual(list(foreign.iterdir()), [sentinel])

    def test_render_failure_before_ready_is_primary_and_never_sends_cleanup_commands(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            game = self.game(root, "before")
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.ready()
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.send("probe", {})
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.close()
            self.assertFalse((game.directory / "received.jsonl").exists())
            self.assertEqual(game.state, "Closed")
            entries = [json.loads(line) for line in (game.directory / "commands.jsonl").read_text().splitlines()]
            self.assertEqual(len([entry for entry in entries if "fatal" in entry]), 1)

    def test_fatal_orders_during_warp_capture_and_paused_inspect_keep_terminal_results(self):
        import direct_headless as direct
        commands = (("tick.warp.start", {"ticks": 600}),
                    ("screenshot.capture", {"path": "not-an-app-image.png"}),
                    ("inspect.query", {"source": "resources", "selector": {
                        "kind": "type", "type_path": "test_app::woodpecker::SimulationTicks"},
                        "projection": {"kind": "value"}}))
        for command, arguments in commands:
            for mode in ("fatal_first", "response_first"):
                with self.subTest(command=command, mode=mode), proof_directory() as temporary:
                    game = self.game(Path(temporary).resolve(), mode)
                    game.ready()
                    first = game.send(command, arguments)
                    # All requests already submitted when Fatal arrives resolve exactly once.
                    try:
                        second = game.send("tick.warp.stop", {})
                    except direct.GameError:
                        second = None
                    if second is not None:
                        with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                            game.result(second, timeout=2)
                    if mode == "response_first":
                        known = game.result(first, timeout=2)
                        self.assertEqual(game.result(first, timeout=2), known)
                        if command == "tick.warp.start":
                            self.assertEqual(known, {"requested_ticks":600,"executed_ticks":600,"outcome":"completed"})
                        elif command == "screenshot.capture":
                            self.assertEqual(known, {"path":"not-an-app-image.png","width":1440,"height":900,"overwritten":False})
                        else:
                            self.assertEqual(known["items"][0]["result"]["value"], {"status":"readable","value":{"ticks":0}})
                    else:
                        for _ in range(2):
                            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                                game.result(first, timeout=2)
                    with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                        game.send("must.not.send", {})
                    with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                        game.close()
                    commands = [json.loads(line)["command"] for line in
                                (game.directory / "received.jsonl").read_text().splitlines()]
                    self.assertEqual(commands, [command])

    def test_async_fatal_during_idle_pause_needs_no_request_id_or_tick(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "paused_fatal")
            game.ready()
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.wait_terminal(timeout=2)
            self.assertEqual(game.state, "Terminal")
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.send("must.not.send", {})
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.close()
            self.assertFalse((game.directory / "received.jsonl").exists())

    def test_shared_ready_and_output_corpus_is_the_same_strict_product_contract(self):
        import re
        import direct_headless as direct
        from headless_protocol import valid_output
        contract = direct.read_contract()
        self.assertEqual(contract["ready"], READY)
        with self.assertRaises(UnicodeDecodeError):
            direct.decode_json(json.dumps(READY).encode("utf-16"))
        fixtures = (ROOT / "tests/rust/support/snapshot_fixtures.rs").read_text()
        literal = re.search(r'M1_METAL_HEADLESS_CAPABILITIES: &str = r#"(.*?)"#;', fixtures, re.S).group(1)
        self.assertEqual(json.loads(literal), READY["capabilities"])
        for case in contract["outputs"]:
            with self.subTest(case=case):
                self.assertEqual(valid_output(case["command"], case["arguments"], case["output"]), case["valid"])

    def test_malformed_completed_output_is_a_primary_protocol_error_not_a_keyerror(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "bad_output")
            try:
                game.ready()
                with self.assertRaisesRegex(direct.GameError, "protocol_failure"):
                    game.resource("test_app::woodpecker::SimulationTicks")
            finally:
                try:
                    game.close()
                except direct.GameError:
                    pass

    def test_duplicate_json_fields_do_not_bypass_the_strict_ready_codec(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "duplicate_ready")
            try:
                with self.assertRaisesRegex(direct.GameError, "protocol_failure"):
                    game.ready()
            finally:
                with self.assertRaises(direct.GameError):
                    game.close()

    def test_out_of_order_responses_stay_with_their_request(self):
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "reverse")
            try:
                game.ready()
                def query(path):
                    return {"source":"resources","selector":{"kind":"type","type_path":path},"projection":{"kind":"value"}}
                first = game.send("inspect.query", query("technical::First"))
                second = game.send("inspect.query", query("technical::Second"))
                def value(request):
                    return game.result(request, timeout=2)["items"][0]["result"]["value"]["value"]
                self.assertEqual(value(second), "second")
                self.assertEqual(value(first), "first")
                self.assertEqual(value(second), "second")
            finally:
                game.close()

    def test_strict_ready_rejects_missing_wrong_and_unrequested_metadata(self):
        import copy
        import direct_headless as direct
        variants = []
        for key in ("offscreen", "headless", "render_profile", "fixed_clock"):
            ready = copy.deepcopy(READY)
            del ready["capabilities"][key]
            variants.append(ready)
        for key, value in (("backend", "vulkan"), ("adapter", "unqualified"),
                           ("device_type", "other"), ("format", "rgba8_unorm"),
                           ("width", 900), ("sample_count", 4), ("ui", False)):
            ready = copy.deepcopy(READY)
            ready["capabilities"]["render_profile"][key] = value
            variants.append(ready)
        ready = copy.deepcopy(READY)
        ready["version"] = 4
        variants.append(ready)
        ready = copy.deepcopy(READY)
        ready["capabilities"]["headless"]["height"] = 901
        variants.append(ready)
        ready = copy.deepcopy(READY)
        ready["capabilities"]["surprise"] = True
        variants.append(ready)
        for section in ("headless", "render_profile"):
            ready = copy.deepcopy(READY)
            ready["capabilities"][section]["scale_factor"] = True
            variants.append(ready)
        for ready in variants:
            with self.subTest(ready=ready), proof_directory() as temporary:
                game = self.game(Path(temporary).resolve(), mode="ready_only", ready=ready)
                with self.assertRaisesRegex(direct.GameError, "protocol_failure"):
                    game.ready()
                with self.assertRaises(direct.GameError):
                    game.close()
                self.assertFalse((game.directory / "received.jsonl").exists())

    def test_transport_and_correlation_failures_are_not_parser_or_timeout_success(self):
        import direct_headless as direct
        for mode, expected in (("loss", "transport_lost"), ("wrong_id", "protocol_failure"),
                               ("wrong_command", "protocol_failure"), ("writer_loss", "writer_failed")):
            with self.subTest(mode=mode), proof_directory() as temporary:
                game = self.game(Path(temporary).resolve(), mode)
                game.ready()
                request = game.send("input.text.input", {"text": "x" * 200000})
                with self.assertRaises(direct.GameError) as raised:
                    game.result(request, timeout=2)
                self.assertEqual(raised.exception.code, expected)
                self.assertEqual(raised.exception.outcome, "unknown")
                with self.assertRaises(direct.GameError):
                    game.close()

    def test_open_writer_retains_unknown_delivery_and_primary_fatal(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "open_writer")
            game.ready()
            partial = game.send("input.text.input", {"text": "x" * 4000000})
            queued = game.send("never.written", {})
            with self.assertRaises(direct.GameError) as raised:
                game.result(partial, timeout=2)
            self.assertEqual((raised.exception.code, raised.exception.outcome), ("device_lost", "unknown"))
            with self.assertRaises(direct.GameError) as raised:
                game.result(queued, timeout=2)
            self.assertEqual((raised.exception.code, raised.exception.outcome), ("device_lost", "not_sent"))
            started = time.monotonic()
            with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                game.close()
            self.assertLess(time.monotonic() - started, 2)
            self.assertFalse(game.reader.is_alive())
            self.assertFalse(game.writer.is_alive())

    def test_fault_owner_rejects_forced_cleanup_even_with_the_expected_primary_fatal(self):
        import direct_headless as direct
        from tests.headless.direct_faults import finish_fault
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "fatal_stalled")
            game.ready()
            with self.assertRaises(direct.GameError) as fatal:
                game.wait_terminal(timeout=2)
            self.assertEqual(fatal.exception.code, "device_lost")
            with self.assertRaisesRegex(AssertionError, "cleanup"):
                finish_fault(game, "device_lost")
            self.assertEqual(game.process.returncode, -9)
            self.assertFalse(game.reader.is_alive())
            self.assertFalse(game.writer.is_alive())

    def test_fault_owner_accepts_unforced_physical_join_separately_from_expected_exit(self):
        import direct_headless as direct
        from tests.headless.direct_faults import finish_fault
        for mode, code in (("paused_fatal", 0), ("paused_fatal_exit1", 1)):
            with self.subTest(mode=mode), proof_directory() as temporary:
                game = self.game(Path(temporary).resolve(), mode)
                game.ready()
                with self.assertRaises(direct.GameError):
                    game.wait_terminal(timeout=2)
                finish_fault(game, "device_lost")
                entries = [json.loads(line) for line in (game.directory / "commands.jsonl").read_text().splitlines()]
                cleanup = [entry["cleanup"] for entry in entries if "cleanup" in entry][0]
                self.assertTrue(cleanup["physical_complete"])
                self.assertFalse(cleanup["forced"])
                self.assertEqual(cleanup["returncode"], code)
                self.assertEqual(cleanup["complete"], code == 0)

    def test_forced_own_group_cleanup_is_failure_with_one_total_budget(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            game = self.game(Path(temporary).resolve(), "stalled")
            game.ready()
            self.assertEqual(os.getpgid(game.process.pid), game.process.pid)
            self.assertEqual(os.getsid(game.process.pid), game.process.pid)
            self.assertNotEqual(os.getpgrp(), game.process.pid)
            started = time.monotonic()
            with self.assertRaises(direct.GameError):
                game.close()
            self.assertLess(time.monotonic() - started, 10.25)
            self.assertEqual(game.process.returncode, -9)  # Peer deliberately ignores SIGTERM.
            self.assertFalse(game.reader.is_alive())
            self.assertFalse(game.writer.is_alive())
            entries = [json.loads(line) for line in (game.directory / "commands.jsonl").read_text().splitlines()]
            cleanup = [entry["cleanup"] for entry in entries if "cleanup" in entry][0]
            self.assertFalse(cleanup["complete"])
            self.assertEqual(cleanup["budget_seconds"], 10)
            self.assertIn("forced own-group", " ".join(cleanup["errors"]))

    def test_documented_direct_and_example_output_paths_satisfy_absolute_admission(self):
        import re
        import shlex
        for name, heading in (("docs/performance.md", "## Headless-Metal direkt messen"),
                              ("tests/README.md", "### L2: Persistenz und lokale Einstiegspunkte")):
            section = (ROOT / name).read_text().split(heading, 1)[1].split("\n### ", 1)[0]
            arguments = re.findall(r'--output\s+("[^"\n]+"|[^\s\\]+)', section)
            self.assertTrue(arguments, name)
            for argument in arguments:
                path = shlex.split(argument)[0].replace("$PWD", str(ROOT))
                self.assertTrue(Path(path).is_absolute(), f"{name}: --output {argument}")

    def test_performance_selects_headless_before_any_native_or_process_action(self):
        import direct_headless as direct
        import performance
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            args = performance.arguments(["--headless", "--binary", str(root / "missing"),
                "--profile", str(root / "missing-profile"), "--output", str(root / "output")])
            self.assertEqual((args.ticks, args.repeats), (600, 3))
            with patch("subprocess.Popen", side_effect=AssertionError("OS/process path before admission")), \
                    patch.object(performance.NativeGame, "raise_window", side_effect=AssertionError("raise_window")):
                with self.assertRaises(direct.AdmissionError):
                    performance.run(args)
            self.assertFalse((root / "output").exists())
            with self.assertRaises(SystemExit):
                performance.arguments(["--native", "--headless", "--output", str(root / "out")])

    def test_headless_comparison_rejects_a_different_driver_platform_before_start(self):
        import performance
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            binary = peer(root)
            pins = pinned(binary)
            profile = root / "profile.json"
            profile.write_text(json.dumps(pins))
            reference = root / "reference"
            reference.mkdir()
            (reference / "result.json").write_text('{"validated":true}')
            (reference / "manifest.json").write_text(json.dumps({"mode":"headless", "profile":{
                "runtime_platform": {"system":"not-this-driver-platform"}}}))
            args = performance.arguments(["--headless", "--binary", str(binary), "--profile", str(profile),
                "--output", str(root / "measurement"), "--compare", str(reference / "result.json")])
            with patch("subprocess.Popen", side_effect=AssertionError("Comparison mismatch must not start an app")):
                with self.assertRaisesRegex(ValueError, "platform"):
                    performance.run(args)
            self.assertFalse((root / "measurement").exists())

    def test_headless_entry_rejects_all_native_os_paths_with_executable_peer(self):
        import direct_headless as direct
        import performance
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            binary = peer(root, "fatal_first")
            profile = root / "profile.json"
            profile.write_text(json.dumps(pinned(binary)))
            args = performance.arguments(["--headless", "--binary", str(binary),
                "--profile", str(profile), "--output", str(root / "measurement"), "--verify", "--capture"])
            spawn = subprocess.Popen
            def guard(command, *positional, **keywords):
                self.assertEqual(command[0], str(binary), f"Forbidden OS/focus/display/clipboard or replacement command: {command}")
                return spawn(command, *positional, **keywords)
            with patch("subprocess.Popen", side_effect=guard), \
                    patch("subprocess.run", side_effect=AssertionError("OS action")), \
                    patch.object(performance.NativeGame, "raise_window", side_effect=AssertionError("raise_window")):
                with self.assertRaisesRegex(direct.GameError, "primary GPU loss"):
                    performance.run(args)
            manifest = json.loads((args.output / "manifest.json").read_text())
            self.assertEqual(manifest["fps_axis"], "RenderFPS")
            self.assertFalse(manifest["monitor_presents"])
            self.assertFalse(manifest["raise_owned_window"])
            self.assertFalse((args.output / "result.json").exists())

    def test_cpu_and_noop_profiles_cannot_be_pinned_as_hardware_qualification(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            binary = peer(root)
            config = root / "unqualified.json"
            for key, value in (("device_type", "cpu"), ("backend", "noop")):
                settings = json.loads(direct.CONFIG.read_text())
                settings["render_profile"][key] = value
                config.write_text(json.dumps(settings))
                with self.subTest(key=key), patch("subprocess.Popen", side_effect=AssertionError("must not spawn")):
                    with self.assertRaises(direct.AdmissionError):
                        direct.fingerprint(binary, config)

    def test_invalid_workspace_and_every_fingerprint_axis_reject_without_spawn(self):
        import copy
        import direct_headless as direct
        with proof_directory() as temporary:
            root = Path(temporary).resolve()
            binary = peer(root)
            expected = pinned(binary)
            profile = root / "profile.json"
            for field in ("binary", "prepared_build", "runtime_platform", "source_sha256", "assets_sha256", "seed", "config", "render_profile", "render_profile_sha256"):
                wrong = copy.deepcopy(expected)
                wrong[field] = {}
                profile.write_text(json.dumps(wrong))
                with self.subTest(field=field), patch("subprocess.Popen", side_effect=AssertionError("must not spawn")):
                    with self.assertRaises(direct.AdmissionError):
                        direct.Game(binary, root / "new", profile=profile)
                    self.assertFalse((root / "new").exists())
            profile.write_text(json.dumps(expected))
            blocking = root / "file"
            blocking.write_text("foreign sentinel")
            alias = root / "alias"
            alias.symlink_to(root, target_is_directory=True)
            for workspace in (Path("relative"), root / "file/child", alias / "child"):
                with self.subTest(workspace=workspace), patch("subprocess.Popen", side_effect=AssertionError("must not spawn")):
                    with self.assertRaises(direct.AdmissionError):
                        direct.Game(binary, workspace, profile=profile)
            self.assertEqual(blocking.read_text(), "foreign sentinel")

    def test_standalone_examples_select_explicit_headless_config_without_suite_imports(self):
        import ast
        spec = importlib.util.spec_from_file_location("example_cli", ROOT / "examples/game_tests/_cli.py")
        cli = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cli)
        args = cli.arguments("example", ["--address", "127.0.0.1:4100", "--headless",
                                         "--products", "/owned/prepared-products.json"])
        self.assertEqual(args.products, Path("/owned/prepared-products.json"))
        self.assertEqual(args.config.name, "app-headless.toml")
        import tomllib
        config = tomllib.loads(args.config.read_text())
        self.assertEqual(config["launch"]["headless"], READY["capabilities"]["headless"])
        self.assertTrue(config["launch"]["no_default_features"])
        self.assertIn("executable", config["launch"])
        for name in ("movement", "feedback", "text", "replay"):
            source = (ROOT / f"examples/game_tests/{name}.py").read_text()
            tree = ast.parse(source)
            for node in ast.walk(tree):
                if isinstance(node, ast.ImportFrom):
                    self.assertFalse((node.module or "").startswith("tests"))
                if isinstance(node, ast.Import):
                    self.assertFalse(any(alias.name.startswith("tests") for alias in node.names))
            self.assertIn("str(game.config)", source)

    def test_admission_rejects_existing_workspace_and_changed_binary_before_spawn(self):
        import direct_headless as direct
        with proof_directory() as temporary:
            root = Path(temporary)
            binary = root / "peer"
            binary.write_text("#!/bin/sh\nexit 7\n")
            binary.chmod(0o700)
            config = ROOT / "examples/headless.json"
            profile = root / "profile.json"
            profile.write_text(json.dumps(pinned(binary, config)))
            workspace = root / "workspace"
            workspace.mkdir()
            with patch("subprocess.Popen", side_effect=AssertionError("must not spawn")):
                with self.assertRaises(direct.AdmissionError):
                    direct.Game(binary, workspace, profile=profile, config=config)
                binary.write_text("#!/bin/sh\nexit 8\n")
                with self.assertRaises(direct.AdmissionError):
                    direct.Game(binary, root / "new", profile=profile, config=config)
            self.assertFalse((root / "new").exists())


if __name__ == "__main__":
    unittest.main()
