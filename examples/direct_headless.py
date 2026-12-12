"""Strict direct headless admission and JSONL owner; no builds or native OS actions."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import queue
import select
import signal
import subprocess
import threading
import time

from headless_protocol import valid_output

ROOT = Path(__file__).resolve().parents[1]
CONFIG = Path(__file__).with_name("headless.json")
CONTRACT = Path(__file__).with_name("headless_contract.json")
GEOMETRY = {"width": 1440, "height": 900, "scale_factor": 1.0}
RENDER_KEYS = {"backend", "device_type", "adapter", "format", "width", "height",
               "scale_factor", "sample_count", "ui"}


class AdmissionError(ValueError):
    pass


def digest(path):
    path = Path(path)
    if path.is_symlink() or not path.is_file():
        raise AdmissionError(f"Expected a regular, non-symlink file: {path}")
    return hashlib.sha256(path.read_bytes()).hexdigest()


def decode_json(value):
    if isinstance(value, bytes):
        value = value.decode("utf-8")
    def fields(pairs):
        result = {}
        for key, item in pairs:
            if key in result:
                raise ValueError(f"Duplicate JSON field: {key}")
            result[key] = item
        return result

    def invalid_constant(value):
        raise ValueError(f"Non-finite JSON constant: {value}")

    return json.loads(value, object_pairs_hook=fields, parse_constant=invalid_constant)


def json_digest(value):
    return hashlib.sha256(json.dumps(value, sort_keys=True, separators=(",", ":"), allow_nan=False).encode()).hexdigest()


def qualified_geometry(value):
    return (isinstance(value, dict) and set(value) == set(GEOMETRY)
            and value == GEOMETRY
            and all(type(value[key]) is int for key in ("width", "height"))
            and type(value["scale_factor"]) in (int, float))


def read_contract():
    value = decode_json(CONTRACT.read_text())
    if (not object_contract(value) or value["schema"] != 1
            or value["ready"].get("status") != "ready" or value["ready"].get("version") != 3):
        raise AdmissionError("Unknown shared headless protocol contract")
    return value


def object_contract(value):
    return (isinstance(value, dict) and set(value) == {"schema", "ready", "outputs"}
            and type(value["schema"]) is int and isinstance(value["ready"], dict)
            and isinstance(value["outputs"], list))


def read_config(path):
    try:
        value = decode_json(Path(path).read_text())
        if set(value) != {"schema", "headless", "clock", "startup", "pace", "seed",
                          "arguments", "render_profile"} or type(value["schema"]) is not int or value["schema"] != 1:
            raise AdmissionError("Unknown headless configuration schema")
        if (not qualified_geometry(value["headless"])
                or value["clock"] != {"kind": "fixed", "seconds_per_tick": 0.016666667}
                or value["startup"] != {"kind": "manual"}
                or value["pace"] != {"kind": "as_fast_as_possible"}):
            raise AdmissionError("Direct measurements require the qualified geometry/fixed/manual profile")
        render = value["render_profile"]
        if render != read_contract()["ready"]["capabilities"]["render_profile"]:
            raise AdmissionError("Render profile differs from the shared qualified contract")
        if (set(render) != RENDER_KEYS or render["backend"] != "metal"
                or render["device_type"] not in {"integrated_gpu", "discrete_gpu", "virtual_gpu", "other"}
                or not isinstance(render["adapter"], str) or not render["adapter"].strip()
                or render["format"] != "rgba8_unorm_srgb"
                or not qualified_geometry({key: render[key] for key in GEOMETRY})
                or type(render["sample_count"]) is not int or render["sample_count"] != 1
                or render["ui"] is not True):
            raise AdmissionError("Invalid explicit render/device profile")
        if (not isinstance(value["arguments"], list)
                or any(arg not in {"--performance-overlay", "--performance-log", "--woodpecker-diagnostics",
                               "--woodpecker-render-loss-gate", "--woodpecker-lifecycle-probe",
                               "--woodpecker-clock-snapshot"} for arg in value["arguments"])
                or (set(value["arguments"]) & {"--woodpecker-render-loss-gate",
                        "--woodpecker-lifecycle-probe", "--woodpecker-clock-snapshot"}
                    and "--woodpecker-diagnostics" not in value["arguments"])
                or not isinstance(value["seed"], str)):
            raise AdmissionError("Unqualified app arguments or seed")
        seed = ROOT / value["seed"]
        seed.resolve().relative_to(ROOT)
        digest(seed)
        decode_json(seed.read_text())
        return value
    except (OSError, TypeError, KeyError, json.JSONDecodeError, ValueError) as error:
        if isinstance(error, AdmissionError):
            raise
        raise AdmissionError(f"Invalid headless config {path}: {error}") from error


def tree_hashes(paths):
    files = []
    for path in paths:
        if path.is_symlink():
            raise AdmissionError(f"Symlink in fingerprint input: {path}")
        files.extend(sorted(path.rglob("*")) if path.is_dir() else [path])
    if any(path.is_symlink() for path in files):
        raise AdmissionError("Symlink in fingerprint tree")
    return {str(path.relative_to(ROOT)): digest(path) for path in files if not path.is_dir()}


def prepared_build(binary, products, sources, assets):
    """Bind pins to an explicit local Cargo preparation, never mint build proof.

    The producer owns the trusted local manifest. It captures inputs before and
    after compilation/publication; changing source then regenerating pins cannot
    attach an old binary to the new source. No build/toolchain process runs here.
    """
    if products is None:
        raise AdmissionError("An actual prepared build products manifest is required; input pins are not build proof")
    path = Path(products).absolute()
    try:
        value = decode_json(path.read_text())
        product = value["products"]["bin:test_app"]
        if (value["version"] != 1 or value["root"] != str(ROOT.resolve())
                or value["app_build"] != {"mode": "headless", "features": ["automation"]}
                or set(product) != {"path", "sha256"}
                or digest(product["path"]) != product["sha256"]
                or digest(binary) != product["sha256"]):
            raise AdmissionError("Prepared build does not prove this isolated headless binary")
        compiled = {key: checksum for key, checksum in sources.items()
                    if key.endswith(".rs") or Path(key).name in {"Cargo.toml", "Cargo.lock", "build.rs"}}
        if any(value["inputs"].get(key) != checksum for key, checksum in {**compiled, **assets}.items()):
            raise AdmissionError("Prepared build sources/assets changed; re-prepare before pinning, no replacement")
        environment = {key: val for key, val in os.environ.items() if key.startswith("CARGO_PROFILE_")
            or key in {"RUSTFLAGS", "CARGO_ENCODED_RUSTFLAGS", "CARGO_BUILD_TARGET",
                       "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "RUSTUP_TOOLCHAIN"}}
        if value["inputs"]["environment"] != environment:
            raise AdmissionError("Prepared build compiler profile/environment changed")
        for key, checksum in value["inputs"].items():
            if key.startswith("config:") and digest(key[len("config:"):]) != checksum:
                raise AdmissionError("Prepared build Cargo configuration changed")
        return {"path": str(path), "sha256": digest(path), "app_build": value["app_build"],
                "toolchain": value["inputs"]["toolchain"], "platform": value["inputs"]["platform"],
                "environment": environment}
    except (OSError, TypeError, KeyError, ValueError) as error:
        if isinstance(error, AdmissionError):
            raise
        raise AdmissionError(f"Invalid prepared build manifest: {error}") from error


def fingerprint(binary, config=CONFIG, *, products=None):
    """Pin build-bound inputs; hardware is independently acknowledged at Ready."""
    binary, config = Path(binary).absolute(), Path(config).absolute()
    settings = read_config(config)
    if not os.access(binary, os.X_OK):
        raise AdmissionError(f"Prepared binary is not executable: {binary}")
    sources = tree_hashes([ROOT / "Cargo.toml", ROOT / "Cargo.lock", ROOT / "src", ROOT / "crates",
                          ROOT / "test_app/Cargo.toml", ROOT / "test_app/src", Path(__file__),
                          ROOT / "examples/performance.py", ROOT / "examples/headless_protocol.py", CONTRACT])
    assets = tree_hashes([ROOT / "test_app/asset"])
    build = prepared_build(binary, products, sources, assets)
    return {
        "schema": 1,
        "binary": {"path": str(binary), "sha256": digest(binary)},
        "prepared_build": build,
        # Apple Metal ships with this OS/kernel; these are OS-version queries,
        # never display/focus/system_profiler queries or a monitor-present claim.
        "runtime_platform": {"system": platform.system(), "machine": platform.machine(),
                             "release": platform.release(), "macos": platform.mac_ver()[0]},
        "source_sha256": sources,
        "assets_sha256": assets,
        "config": {"path": str(config), "sha256": digest(config)},
        "seed": {"path": str(ROOT / settings["seed"]), "sha256": digest(ROOT / settings["seed"])},
        "render_profile": settings["render_profile"],
        "render_profile_sha256": json_digest(settings["render_profile"]),
    }


def fresh_workspace(directory):
    directory = Path(directory)
    if not directory.is_absolute() or ".." in directory.parts:
        raise AdmissionError("Workspace must be a new absolute path without '..'")
    if directory.exists() or directory.is_symlink():
        raise AdmissionError(f"Workspace already exists: {directory}")
    for parent in directory.parents:
        if parent.is_symlink() or (parent.exists() and not parent.is_dir()):
            raise AdmissionError(f"Invalid workspace parent: {parent}")
    return directory


def admit(binary, directory, profile, config=CONFIG):
    directory = fresh_workspace(directory)
    try:
        expected = decode_json(Path(profile).read_text())
        if (not isinstance(expected, dict) or not isinstance(expected.get("prepared_build"), dict)
                or not isinstance(expected["prepared_build"].get("path"), str)):
            raise AdmissionError("Malformed build-bound input profile")
        actual = fingerprint(binary, config, products=expected["prepared_build"]["path"])
        if json.dumps(expected, sort_keys=True) != json.dumps(actual, sort_keys=True):
            raise AdmissionError("Prepared binary/source/assets/config/seed/profile fingerprint mismatch; no replacement")
    except (OSError, ValueError) as error:
        if isinstance(error, AdmissionError):
            raise
        raise AdmissionError(f"Cannot read pinned profile: {error}") from error
    return directory, actual, read_config(config)


class GameError(RuntimeError):
    def __init__(self, code, message, *, request_id=None, outcome=None):
        super().__init__(f"{code}: {message}" + (f" (request {request_id}: {outcome})" if request_id else ""))
        self.code, self.message = code, message
        self.request_id, self.outcome = request_id, outcome


class Game:
    """One process, one reader, one writer; terminal outcomes are immutable.

    A queued request is not sent; a partially written request is unknown, never
    retried. A fully written request can fail technically without a product result.
    The first fatal diagnosis owns all still-open work and all subsequent calls.
    """
    CLEANUP_SECONDS = 10.0

    def __init__(self, binary, directory, *, profile, config=CONFIG):
        self.directory, self.profile, self.config = admit(binary, directory, profile, config)
        self.contract = read_contract()
        self.directory.mkdir(parents=True, exist_ok=False)
        for name in ("config", "data", "tmp"):
            (self.directory / name).mkdir()
        seed = self.directory / "config/seed.json"
        seed.write_bytes((ROOT / self.config["seed"]).read_bytes())
        self.condition = threading.Condition(threading.RLock())
        self.state, self.fatal = "Starting", None
        self.requests, self.next_id = {}, 0
        self.outgoing = queue.Queue()
        self.stop_io = threading.Event()
        self.stop_writes = threading.Event()
        self.closed = False
        self.errors = (self.directory / "game.stderr.log").open("w")
        self.journal = (self.directory / "commands.jsonl").open("w")
        environment = {key: value for key, value in os.environ.items()
                       if not key.startswith(("WOODPECKER_", "WGPU_"))}
        environment.update({key: str(self.directory / "tmp") for key in ("TMP", "TEMP", "TMPDIR")})
        environment.update({
            "WOODPECKER_SESSION_DIR": str(self.directory),
            "WOODPECKER_ARTIFACT_DIR": str(self.directory),
            "WOODPECKER_HEADLESS": json.dumps(self.config["headless"]),
            "WOODPECKER_TICK_CLOCK": json.dumps(self.config["clock"]),
            "WOODPECKER_TICK_PACE": json.dumps(self.config["pace"]),
            "WOODPECKER_STARTUP": json.dumps(self.config["startup"]),
            "WGPU_BACKEND": "metal",
        })
        command = [str(Path(binary).absolute()), "--settings-seed", str(seed), *self.config["arguments"]]
        self.note(launch=command, profile=self.profile, raise_owned_window=False,
                  target_descriptor=self.config["render_profile"], child_environment={
                      key: environment[key] for key in environment
                      if key.startswith(("WOODPECKER_", "WGPU_")) or key in ("TMP", "TEMP", "TMPDIR")})
        try:
            self.process = subprocess.Popen(command, cwd=ROOT, env=environment, stdin=subprocess.PIPE,
                stdout=subprocess.PIPE, stderr=self.errors, bufsize=0, start_new_session=True)
        except BaseException:
            self.errors.close()
            self.journal.close()
            raise
        self.pid = self.process.pid
        os.set_blocking(self.process.stdin.fileno(), False)
        os.set_blocking(self.process.stdout.fileno(), False)
        self.reader = threading.Thread(target=self._read, name=f"headless-reader-{self.pid}", daemon=True)
        self.writer = threading.Thread(target=self._write, name=f"headless-writer-{self.pid}", daemon=True)
        self.reader.start()
        self.writer.start()

    def note(self, **value):
        with self.condition:
            self.journal.write(json.dumps({"at": time.monotonic(), "owner_pid": getattr(self, "pid", None), **value}) + "\n")
            self.journal.flush()

    def _fail(self, code, message):
        with self.condition:
            if self.fatal is None:
                self.fatal = GameError(code, message)
                self.state = "Terminal"
                for request_id, request in self.requests.items():
                    if request["result"] is None:
                        delivery = request["delivery"]
                        outcome = {"queued": "not_sent", "writing": "unknown", "written": "failed"}[delivery]
                        if delivery == "written" and code in {"transport_lost", "writer_failed", "command_timeout", "protocol_failure"}:
                            outcome = "unknown"
                        request["result"] = GameError(code, message, request_id=request_id, outcome=outcome)
                self.note(fatal={"code": code, "message": message})
            self.condition.notify_all()

    def _dispatch(self, message):
        with self.condition:
            self.note(response=message)
            if not isinstance(message, dict):
                raise ValueError("Message must be an object")
            status = message.get("status")
            if status == "render_failed":
                if set(message) != {"status", "error"}:
                    raise ValueError("Invalid RenderFailed envelope")
                error = self._diagnostic(message["error"])
                self._fail(error["code"], error["message"])
                return
            # No late response may replace the failure already assigned to open work.
            if self.fatal is not None:
                return
            if status == "ready":
                required = self.contract["ready"]
                if self.state != "Starting" or message != required:
                    raise ValueError("Ready must exactly acknowledge protocol 3, fixed clock, offscreen, headless and actual render_profile")
                caps = message["capabilities"]
                if (type(message["version"]) is not int
                        or any(caps[key] is not True for key in ("screenshot", "offscreen", "fixed_clock"))
                        or caps["render_profile"]["ui"] is not True
                        or type(caps["render_profile"]["sample_count"]) is not int
                        or not qualified_geometry(caps["headless"])
                        or not qualified_geometry({key: caps["render_profile"][key] for key in GEOMETRY})):
                    raise ValueError("Invalid Ready field types")
                self.render_profile = caps["render_profile"]
                self.render_profile_sha256 = json_digest(self.render_profile)
                self.state = "Ready"
                self.condition.notify_all()
                return
            if self.state != "Ready":
                raise ValueError("Correlated response outside Ready")
            if status not in ("completed", "rejected", "protocol_error"):
                raise ValueError(f"Unexpected message variant: {status!r}")
            keys = {"status", "request_id", "error"} if status == "protocol_error" else {
                "status", "request_id", "command", "output" if status == "completed" else "error"}
            if set(message) != keys or type(message.get("request_id")) is not int:
                raise ValueError("Malformed correlated response")
            request = self.requests.get(message["request_id"])
            if (request is None or request["result"] is not None
                    or (status != "protocol_error" and message["command"] != request["command"])):
                raise ValueError("Unknown, duplicate or mismatched response correlation")
            if status != "completed":
                self._diagnostic(message["error"])
            elif not valid_output(request["command"], request["arguments"], message["output"]):
                raise ValueError("Malformed completed output for " + request["command"])
            request["result"] = message
            if status == "completed" and request["command"] == "shutdown":
                self.state = "Terminal"
            self.condition.notify_all()

    @staticmethod
    def _diagnostic(error):
        if (not isinstance(error, dict) or set(error) != {"code", "message"}
                or not all(isinstance(error[key], str) and error[key] for key in error)):
            raise ValueError("Invalid diagnostic")
        return error

    def _read(self):
        buffer = b""
        try:
            fd = self.process.stdout.fileno()
            while not self.stop_io.is_set():
                if not select.select([fd], [], [], 0.05)[0]:
                    continue
                chunk = os.read(fd, 65536)
                if not chunk:
                    if buffer:
                        raise ValueError("Unterminated JSONL response")
                    with self.condition:
                        if self.state != "Terminal":
                            self._fail("transport_lost", "Game stdout closed without completed shutdown")
                    return
                buffer += chunk
                if len(buffer) > 8 * 1024 * 1024:
                    raise ValueError("Oversize JSONL response")
                while b"\n" in buffer:
                    line, buffer = buffer.split(b"\n", 1)
                    self._dispatch(decode_json(line))
        except BaseException as error:
            self._fail("protocol_failure", str(error))

    def _write(self):
        try:
            fd = self.process.stdin.fileno()
            while not self.stop_writes.is_set():
                try:
                    item = self.outgoing.get(timeout=0.05)
                except queue.Empty:
                    continue
                request_id, payload = item
                offset = 0
                while offset < len(payload):
                    if self.stop_writes.is_set():
                        return
                    if not select.select([], [fd], [], 0.05)[1]:
                        continue
                    with self.condition:
                        if self.fatal is not None:
                            break
                        request = self.requests[request_id]
                        request["delivery"] = "writing"
                        try:
                            count = os.write(fd, payload[offset:])
                        except BlockingIOError:
                            continue
                        offset += count
                        if offset == len(payload):
                            request["delivery"] = "written"
        except BaseException as error:
            self._fail("writer_failed", str(error))

    def ready(self):
        with self.condition:
            deadline = time.monotonic() + 60
            while self.state == "Starting":
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    self._fail("ready_timeout", "Ready did not arrive within 60 s")
                    break
                self.condition.wait(remaining)
            if self.fatal:
                raise self.fatal
            if self.state != "Ready":
                raise GameError("not_ready", self.state)

    def wait_terminal(self, *, timeout=10):
        """Observe an asynchronous terminal without sending a command or tick."""
        with self.condition:
            deadline = time.monotonic() + timeout
            while self.state not in ("Terminal", "Closed"):
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise GameError("terminal_timeout", "No terminal observed within the caller budget")
                self.condition.wait(remaining)
            if self.fatal:
                raise self.fatal
            return self.state

    def send(self, command, arguments):
        payload = {"command": command, "arguments": arguments}
        with self.condition:
            if self.fatal:
                raise self.fatal
            if self.state != "Ready" or self.closed:
                raise GameError("not_ready", self.state)
            # Serialize before registration; invalid local values never enter the wire.
            encoded = json.dumps(payload, allow_nan=False)
            self.next_id += 1
            request_id = self.next_id
            self.requests[request_id] = {"command": command, "arguments": decode_json(encoded)["arguments"],
                                         "delivery": "queued", "result": None}
            self.note(request_id=request_id, **payload)
            encoded = '{"request_id":' + str(request_id) + ',' + encoded[1:] + '\n'
            self.outgoing.put((request_id, encoded.encode()))
            return request_id

    def result(self, request_id, timeout=120, optional=False):
        with self.condition:
            if request_id not in self.requests:
                raise GameError("unknown_request", str(request_id))
            request = self.requests[request_id]
            deadline = time.monotonic() + timeout
            while request["result"] is None:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    self._fail("command_timeout", f"Outcome unconfirmed for request {request_id}; no retry")
                    break
                self.condition.wait(remaining)
            result = request["result"]
            if isinstance(result, GameError):
                raise result
            if optional and result["status"] == "rejected" and result["error"]["code"] == "unknown_type_path":
                return None
            if result["status"] != "completed":
                error = result["error"]
                raise GameError(error["code"], error["message"], request_id=request_id, outcome="rejected")
            return result["output"]

    def call(self, command, arguments, *, timeout=120):
        return self.result(self.send(command, arguments), timeout=timeout)

    def resource(self, name, optional=False, *, timeout=120):
        request = self.send("inspect.query", {"source": "resources",
            "selector": {"kind": "type", "type_path": name}, "projection": {"kind": "value"}})
        output = self.result(request, optional=optional, timeout=timeout)
        if output is None:
            return None
        items = output["items"]
        if (len(items) != 1 or items[0]["kind"] != "resource"
                or items[0]["result"]["kind"] != "value"
                or items[0]["result"]["type_path"] != name):
            self._fail("protocol_failure", "Inspect did not match the requested scalar resource")
            raise self.fatal
        value = items[0]["result"]["value"]
        if optional and value["status"] != "readable":
            return None
        if value["status"] != "readable":
            raise GameError("inspect_unavailable", value["reason"], request_id=request)
        return value["value"]

    def warp(self, ticks, pace=None, *, timeout=120):
        arguments = {"ticks": ticks}
        if pace is not None:
            arguments["pace"] = pace
        result = self.call("tick.warp.start", arguments, timeout=timeout)
        assert result == dict(requested_ticks=ticks, executed_ticks=ticks, outcome="completed"), result

    def _owned_group(self):
        # An unreaped Popen child cannot have its PID reused. It was started as
        # a new session leader; verify both session and group before signalling.
        return (self.process.pid == self.pid and self.process.poll() is None
                and os.getpgid(self.pid) == self.pid and os.getsid(self.pid) == self.pid)

    def close(self):
        if self.closed:
            if self.fatal:
                raise self.fatal
            return
        deadline = time.monotonic() + self.CLEANUP_SECONDS
        graceful_deadline = deadline - 0.5
        failures = []
        forced = False
        try:
            with self.condition:
                usable = self.state == "Ready" and self.fatal is None
            if usable:
                try:
                    for command in ("tick.warp.stop", "shutdown"):
                        self.call(command, {}, timeout=max(0.001, graceful_deadline - time.monotonic()))
                except BaseException as error:
                    failures.append(str(error))
            self.stop_writes.set()
            self.writer.join(timeout=max(0, min(0.1, deadline - time.monotonic())))
            if self.writer.is_alive():
                failures.append("Writer did not stop within cleanup budget")
            else:
                self.process.stdin.close()
            try:
                self.process.wait(timeout=max(0, graceful_deadline - time.monotonic()))
            except subprocess.TimeoutExpired:
                forced = True
                failures.append("Cleanup required forced own-group termination")
                for sig, reserve in ((signal.SIGTERM, 0.2), (signal.SIGKILL, 0.0)):
                    try:
                        if self._owned_group():
                            os.killpg(self.pid, sig)
                            self.process.wait(timeout=max(0, deadline - reserve - time.monotonic()))
                    except (OSError, subprocess.TimeoutExpired) as error:
                        failures.append(str(error))
            # Natural EOF proves the complete pipe was drained, not just that
            # the leader exited. A descendant retaining stdout is a failure.
            self.writer.join(timeout=max(0, min(0.1, deadline - time.monotonic())))
            self.reader.join(timeout=max(0, deadline - time.monotonic() - 0.1))
            if self.reader.is_alive():
                failures.append("Reader did not reach EOF within cleanup budget")
            self.stop_io.set()
            for worker in (self.writer, self.reader):
                worker.join(timeout=max(0, deadline - time.monotonic()))
                if worker.is_alive():
                    failures.append(f"Unjoined {worker.name}")
            group_absent = False
            try:
                os.killpg(self.pid, 0)  # Existence query only; never signal a reused group.
            except ProcessLookupError:
                group_absent = True
            except PermissionError:
                pass
            if not group_absent:
                failures.append("Owned process group disappearance unconfirmed")
            with self.condition:
                if any(request["result"] is None for request in self.requests.values()):
                    failures.append("Open work at owner close")
                    self._fail("cleanup_incomplete", "Open work at owner close")
                physical_complete = not failures
                if self.process.returncode != 0:
                    failures.append(f"Child exit status: {self.process.returncode}")
                if failures:
                    self._fail("cleanup_failed", "; ".join(failures))
                self.note(cleanup={"complete": not failures, "errors": failures,
                    "physical_complete": physical_complete, "forced": forced,
                    "budget_seconds": self.CLEANUP_SECONDS, "returncode": self.process.returncode,
                    "group_absent": group_absent})
        finally:
            self.stop_io.set()
            self.stop_writes.set()
            if not self.writer.is_alive():
                self.process.stdin.close()
            if not self.reader.is_alive():
                self.process.stdout.close()
            with self.condition:
                self.state, self.closed = "Closed", True
                self.errors.close()
                if not self.reader.is_alive() and not self.writer.is_alive():
                    self.journal.close()
                self.condition.notify_all()
        if self.fatal:
            raise self.fatal


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--binary", type=Path, required=True)
    parser.add_argument("--config", type=Path, default=CONFIG)
    parser.add_argument("--products", type=Path, required=True,
                        help="Actual isolated headless prepared-products manifest; no implicit build")
    parser.add_argument("--write-profile", type=Path, required=True,
                        help="Exclusively create build-bound input pins; never a runtime/hardware qualification")
    args = parser.parse_args()
    value = fingerprint(args.binary, args.config, products=args.products)
    with args.write_profile.open("x") as output:
        json.dump(value, output, indent=2)
        output.write("\n")
