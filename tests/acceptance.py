"""Run the existing acceptance cases with Cargo/unittest; subsets never certify the whole suite."""
import argparse
import contextlib
from datetime import datetime, timezone
import importlib
import hashlib
import json
import os
from pathlib import Path
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import time
import tomllib
import unittest
import uuid

from tests._support import ROOT, app_configuration, app_profile, force_owned_tree, load_config, use_products, write_config
from tests import _artifacts, _audits, _compiler_cache, _shared
from tests._builds import (ABORT_TARGET, app_build, commands, executables, rust_build,
                           rust_source_tests, validate_app_build, validate_rust_build)

PILOT_MODULES = (
    "tests.session.server_lifecycle", "tests.session.session_lifecycle",
    "tests.session.session_isolation", "tests.session.unknown_session",
    "tests.session.invalid_session_id", "tests.session.invalid_launch_config",
    "tests.session.launch_failure", "tests.inspect.resource_value", "tests.startup.manual_startup",
    "tests.tick.exact_ticks", "tests.startup.engine_startup", "tests.keyboard.movement",
    "tests.screenshot.capture", "tests.replay.recording_roundtrip",
    "tests.reports.tracing_report", "tests.reports.panic_exit",
)
# Safety classification only, never scenario definitions. Unknown cases default to graphical.
NON_GRAPHICAL = frozenset({
    "tests.session.server_lifecycle", "tests.session.unknown_session",
    "tests.session.invalid_session_id", "tests.session.invalid_launch_config",
    "tests.session.launch_failure", "tests.startup.invalid_config", "tests.session.local_access",
    "tests.session.protocol_faults", "tests.replay.blocked", "tests.cli.config_errors",
    "tests.cli.command_errors", "tests.cli.script_unknown", "tests.reports.invalid_marker",
    "tests.reports.before_ready", "tests.shutdown.starting", "tests.reports.panic_abort",
})
EXTERNAL = "tests.providers.github_live"
CONTROL = "control::3.18"
# L2.md's 52 Python originals; Rust (10), control (1), internal (14), and L1 (13)
# are selected separately. No discovery-by-category expansion into L3 or providers.
L2_MODULES = frozenset("""
    cli.command_errors cli.config_errors cli.script_pipeline cli.script_unknown cli.script_validation
    inspect.entity_query inspect.hierarchy_handles inspect.reflection_values inspect.resource_metadata inspect.resource_value
    recording.barriers recording.file_contract recording.io_failure
    repl.commands repl.disconnect repl.terminal
    replay.blocked replay.exclusivity replay.invalid_recording replay.recording_roundtrip replay.stop
    reports.before_ready reports.caught_panic reports.invalid_marker reports.panic_abort reports.panic_exit
    reports.process_exit reports.slow_provider reports.tracing_config reports.tracing_report
    session.activity_gap session.disconnect session.invalid_launch_config session.invalid_session_id
    session.launch_failure session.local_access session.protocol_faults session.request_correlation
    session.server_lifecycle session.session_binding session.session_lifecycle session.unknown_session session.file_isolation
    tick.application_clock tick.exact_ticks tick.set_pace tick.stop_warp tick.warp_errors
    screenshot.before_first_tick screenshot.capture screenshot.invalid_path screenshot.overwrite
""".split())
L2_MODULES = frozenset("tests." + name for name in L2_MODULES)


SDK_GROUP = ("rust::report_signature", "rust::pending_drop", "rust::history", "rust::local_provider")
SDK_PROFILE = "sdk-l2-metal-m1"
SDK_CAPABILITIES = {
    "screenshot": True, "offscreen": True, "headless": {"width": 1440, "height": 900, "scale_factor": 1.0},
    "render_profile": {"backend": "metal", "device_type": "integrated_gpu", "adapter": "Apple M1 Pro",
                       "format": "rgba8_unorm_srgb", "width": 1440, "height": 900, "scale_factor": 1.0,
                       "sample_count": 1, "ui": True}, "fixed_clock": True}


def verdict(statuses, *, missing=False):
    statuses = list(statuses)
    if "Fehlgeschlagen" in statuses:
        return "Fehlgeschlagen"
    if missing or not statuses or any(status != "Bestanden" for status in statuses):
        return "Unvollständig"
    return "Bestanden"


def cases_in(suite):
    for item in suite:
        if isinstance(item, unittest.TestSuite):
            yield from cases_in(item)
        else:
            yield item


def inventory():
    loader = unittest.TestLoader()
    cases = [case for case in cases_in(loader.discover(str(ROOT / "tests"), pattern="*.py", top_level_dir=str(ROOT)))
             if not case.__class__.__module__.startswith("tests.runner_checks.")]
    errors = list(loader.errors)
    rows, objects, modules = {}, {}, {}
    for case in cases:
        module = case.__class__.__module__
        modules[module] = modules.get(module, 0) + 1
        objects[case.id()] = case
        rows[case.id()] = dict(kind="python", module=module, graphics=module not in NON_GRAPHICAL,
                               external=module == EXTERNAL, status="Nicht ausgeführt", seconds=None, artifacts=[])
    if (modules.get(EXTERNAL) != 1 or modules.get("tests.headless.basis") != 1
            or not NON_GRAPHICAL.issubset(modules) or not set(PILOT_MODULES).issubset(modules)
            or not _shared.MODULES.issubset(modules)):
        errors.append("Missing mandatory external, windowless, pilot or L1 input/basis module.")
    if len(cases) != 78:
        errors.append(f"Expected 78 Python cases, discovered {len(cases)}; reconcile coverage before execution.")
    if any(count != 1 for count in modules.values()):
        errors.append("Exactly one Python test per module is required.")
    manifest = tomllib.loads((ROOT / "Cargo.toml").read_text())
    targets = manifest.get("test", [])
    if len(targets) != 1 or targets[0]["name"] != "contracts":
        errors.append("Expected one shared public Rust contract target.")
    suite = ROOT / "tests/rust/contracts.rs"
    targets = [dict(name=name, path="tests/rust/" + path) for path, name in
               re.findall(r'#\[path = "([^"]+)"\]\s*mod (\w+);', suite.read_text())]
    if len(targets) != 10:
        errors.append("Expected ten isolated public Rust contract cases.")
    for target in targets:
        path = ROOT / target["path"]
        names = rust_source_tests(path) if path.is_file() else []
        if len(names) != 1:
            errors.append(f"{path}: expected one real Rust test, found {names}")
        key = "rust::" + target["name"]
        rows[key] = dict(kind="rust", target="contracts", case=target["name"], source=target["path"],
                         function=names[0] if names else "", graphics=target["name"] != "handle_encoding",
                         external=False, status="Nicht ausgeführt", seconds=None, artifacts=[])
    internal = []
    for path in sorted((ROOT / "src").rglob("test_*.rs")):
        names = rust_source_tests(path)
        if not names:
            continue  # test_support.rs is a helper, not a zero-test target.
        if len(names) != 1:
            errors.append(f"{path}: expected one internal test")
        internal += names
        rows["internal::" + names[0]] = dict(kind="internal", function=names[0],
            source=str(path.relative_to(ROOT)), graphics=False, external=False,
            status="Nicht ausgeführt", seconds=None, artifacts=[])
    if len(internal) != 14:
        errors.append("Expected fourteen internal Rust tests.")
    resource = next((case for case in cases if case.__class__.__module__ == "tests.inspect.resource_value"), None)
    if resource:
        control = type(resource)(resource._testMethodName)
        control.wrong_expected_player_name = "3.18 intentionally wrong player name"
        control._acceptance_id = CONTROL
        objects[CONTROL] = control
        rows[CONTROL] = dict(kind="control", module="tests.inspect.resource_value", graphics=True,
                             external=False, status="Nicht ausgeführt", seconds=None, artifacts=[])
    else:
        errors.append("Missing real resource test for mandatory control 3.18.")
    return rows, objects, [target["name"] for target in targets], errors


@contextlib.contextmanager
def startup_invocations(*, enabled=True):
    """Observe entry into the three unchanged bodies, including the L1 wrapper path.

    These are invocation provenance only, never additional inventory credit or joins.
    """
    calls = []
    if not enabled:
        yield calls
        return
    from tests.startup import manual_startup, engine_startup, startup_failures
    owners = (manual_startup.ManualStartupTest, engine_startup.EngineStartupTest, startup_failures.StartupFailuresTest)
    codes = {getattr(cls, name).__code__: f"{cls.__module__}.{cls.__name__}.{name}"
             for cls in owners for name in vars(cls) if name.startswith("test_")}
    previous = sys.getprofile()
    def observe(frame, event, argument):
        if event == "call" and frame.f_code in codes:
            calls.append(codes[frame.f_code])
        if previous is not None:
            previous(frame, event, argument)
    sys.setprofile(observe)
    try:
        yield calls
    finally:
        sys.setprofile(previous)


class RecordingResult(unittest.TextTestResult):
    def startTest(self, test):
        super().startTest(test)
        self.started_at = time.monotonic()
        self.succeeded = False
        self.failure_types = []

    def addSuccess(self, test):
        self.succeeded = True
        super().addSuccess(test)

    def addFailure(self, test, error):
        self.failure_types.append(error[0])
        super().addFailure(test, error)

    def stopTest(self, test):
        status = "Fehlgeschlagen" if self.failures or self.errors or self.unexpectedSuccesses else (
            "Bestanden" if self.succeeded and not (self.skipped or self.expectedFailures) else "Unvollständig")
        if status == "Bestanden" and getattr(test, "l2_join_pending", False):
            status = "Unvollständig"
            self.row["awaiting_join"] = True
        self.row.update(status=status, seconds=round(time.monotonic() - self.started_at, 6),
                        artifacts=getattr(test, "artifact_dirs", []))
        super().stopTest(test)


def logged(command, path, *, timeout=900, env=None):
    with Path(path).open("w", encoding="utf-8") as stream:
        process = subprocess.Popen(command, cwd=ROOT, stdout=stream, stderr=subprocess.STDOUT,
                                   start_new_session=True, env=env)
        forced = False
        try:
            code = process.wait(timeout=timeout)
        finally:
            if process.poll() is None:
                forced = True
                force_owned_tree(process)
            Path(str(path) + ".process.json").write_text(json.dumps({
                "pid": process.pid, "returncode": process.returncode, "forced": forced}) + "\n")
    return code


def run_sdk_group(rows, members, path, environment):
    """Attribute the same original bodies only after their one worker and SDK owner join."""
    started = time.monotonic()
    proof_path = path.with_suffix(".sdk-group.json")
    token = uuid.uuid4().hex
    for owner in members:
        rows[owner].update(status="Unvollständig", awaiting_join=True, log=str(path), artifacts=[])
    try:
        if (list(members) != [owner for owner in SDK_GROUP if owner in members] or len(members) < 2
                or environment.get("WOODPECKER_TEST_HEADLESS") != "1" or proof_path.exists()):
            raise ValueError("Invalid SDK group admission or existing proof")
        executables = {rows[owner]["executable"] for owner in members}
        if len(executables) != 1:
            raise ValueError("SDK originals must share their compiled contracts binary")
        inputs = {name: Path(environment[variable]) for name, variable in (
            ("config_sha256", "WOODPECKER_TEST_APP_CONFIG"), ("binary_sha256", "WOODPECKER_TEST_APP"))}
        hashes = {name: hashlib.sha256(file.read_bytes()).hexdigest() for name, file in inputs.items()}
        entry = rows[members[0]]
        env = {**environment, "WOODPECKER_SDK_GROUP": json.dumps(members),
               "WOODPECKER_SDK_GROUP_RESULT": str(proof_path.resolve()), "WOODPECKER_SDK_GROUP_TOKEN": token}
        code = logged([entry["executable"], "--exact", entry["rust_name"], "--nocapture", "--test-threads=1"],
                      path, timeout=1800, env=env)
        output = path.read_text()
        receipt = json.loads(Path(str(path) + ".process.json").read_text())
        if (code != 0 or receipt.get("returncode") != 0 or receipt.get("forced") is not False
                or not re.search(r"^test result: ok\. 1 passed; 0 failed; 0 ignored;", output, re.M)):
            raise ValueError("SDK group worker failed or did not join normally")
        proof = json.loads(proof_path.read_text())
        if (type(proof.get("schema")) is not int or proof["schema"] != 1
                or proof.get("token") != token or proof.get("selected") != list(members)
                or proof.get("joined") is not True or proof.get("harness_pid") != receipt.get("pid")):
            raise ValueError("Missing, stale, partial or unjoined SDK group proof")
        for name in ("harness_pid", "worker_pid", "app_pid", "process_group"):
            if type(proof.get(name)) is not int or proof[name] <= 0:
                raise ValueError(f"Invalid SDK identity: {name}")
        if len({proof[name] for name in ("harness_pid", "worker_pid", "app_pid")}) != 3:
            raise ValueError("SDK owner/process identities must be distinct")
        if json.dumps(proof.get("capabilities"), sort_keys=True) != json.dumps(SDK_CAPABILITIES, sort_keys=True):
            raise ValueError("SDK group has no exact M1/Metal capabilities acknowledgement")
        profile = proof["profile"]
        if (profile.get("name") != SDK_PROFILE or not isinstance(proof.get("artifact_dir"), str)
                or not Path(proof["artifact_dir"]).is_absolute()):
            raise ValueError("Unqualified SDK profile/workspace")
        for name, file in inputs.items():
            if profile.get(name) != hashes[name] or hashlib.sha256(file.read_bytes()).hexdigest() != hashes[name]:
                raise ValueError(f"SDK group profile changed: {name}")
        for name in ("inputs_sha256", "environment_sha256"):
            if not isinstance(profile.get(name), str) or not re.fullmatch(r"[0-9a-f]{64}", profile[name]):
                raise ValueError(f"Missing SDK source/assets/environment identity: {name}")
        configuration = tomllib.loads(inputs["config_sha256"].read_text())
        launch = dict(configuration["launch"])
        launch.update(manifest_path=str(ROOT / launch["manifest_path"]), executable=str(inputs["binary_sha256"]),
                      arguments=[*launch["arguments"], "--woodpecker-diagnostics", "--woodpecker-process-probe"])
        for name, expected in {"launch": launch, **{section: configuration[section]
                for section in ("tick", "startup", "report")}}.items():
            if json.dumps(profile.get(name), sort_keys=True) != json.dumps(expected, sort_keys=True):
                raise ValueError(f"SDK proof has incompatible {name} configuration")
        results = proof["results"]
        if not isinstance(results, list) or [result.get("owner") for result in results] != list(members):
            raise ValueError("SDK proof must name every selected original exactly once, in execution order")
        for result in results:
            if (result.get("body_executed") is not True or result.get("joined") is not True
                    or result.get("app_pid") != proof["app_pid"] or result.get("artifact_dir") != proof["artifact_dir"]
                    or not isinstance(result.get("artifacts"), list)
                    or not all(isinstance(item, str) for item in result["artifacts"])):
                raise ValueError("SDK original body or final owner/process/thread join is unconfirmed")
        # Validate the complete atomic proof before making ANY earlier body green.
        for result in results:
            rows[result["owner"]].update(status="Bestanden", awaiting_join=False, sdk_session=result,
                sdk_group_proof=str(proof_path), artifacts=result["artifacts"])
    except Exception as error:
        for owner in members:
            rows[owner].update(status="Fehlgeschlagen", awaiting_join=False,
                               sdk_group_error=f"{type(error).__name__}: {error}")
    finally:
        for owner in members:
            rows[owner]["seconds"] = round(time.monotonic() - started, 6)


def dispatch_sdk_member(rows, members, key, path, environment):
    if key not in members:
        raise ValueError(f"Not a selected SDK original: {key}")
    row = rows[key]
    if key == members[0]:
        run_sdk_group(rows, members, path, environment)
    elif not (row.get("sdk_session", {}).get("owner") == key
              and row["sdk_session"].get("joined") is True and row["status"] == "Bestanden"):
        raise RuntimeError(f"SDK original has no joined proof: {key}")
    # Subsequent rows are attributed executions, never skips or re-runs.


def main(argv=None, *, shared_game=None, should_stop=None):
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    for flag in ("non-graphical", "pilot", "negative-control", "external-github", "headless"):
        group.add_argument("--" + flag, action="store_true",
                           **({"help": "scoped L1 headless input/basis run; requires GPU approval"} if flag == "headless" else {}))
    group.add_argument("--test", action="append", dest="tests", metavar="ID",
                       help="select an exact inventory ID or Python test module; repeatable")
    group.add_argument("--category", action="append", dest="categories", metavar="NAME",
                       help="select a Python category, rust, or internal; repeatable")
    parser.add_argument("--headless-l2", action="store_true",
                        help="explicit L2 originals plus internal/L1 regressions; --test/--category can narrow this scope")
    parser.add_argument("--headless-l3", action="store_true",
                        help="all current local originals/control; --test/--category can narrow this scoped run")
    parser.add_argument("--list", action="store_true", help="planning only; no processes, builds or tests")
    parser.add_argument("--build-only", action="store_true", help="prepare products and write an executable manifest")
    parser.add_argument("--artifacts", type=Path, metavar="MANIFEST", help="reuse prepared executables; never build")
    parser.add_argument("--compact", action="store_true", help="checkpoint compiler outputs after --build-only; 5 GB idle budget")
    parser.add_argument("--feature-matrix", action="store_true",
                        help="also check all library feature variants and the normal app; automatic for full-local")
    parser.add_argument("--rendered", action="store_true", help="technical confirmation after fresh scoped graphics approval")
    args = parser.parse_args(argv)
    if args.build_only and args.artifacts:
        parser.error("--build-only and --artifacts are mutually exclusive")
    if args.compact and not args.build_only:
        parser.error("--compact requires --build-only")
    if args.headless_l2 and any((args.headless, args.non_graphical, args.pilot, args.negative_control, args.external_github)):
        parser.error("--headless-l2 cannot be combined with another execution mode")
    if args.headless_l3 and any((args.headless, args.headless_l2, args.non_graphical, args.pilot,
                                 args.negative_control, args.external_github)):
        parser.error("--headless-l3 cannot be combined with another execution mode")
    extended_headless = args.headless_l2 or args.headless_l3
    headless = args.headless or extended_headless
    if headless and args.feature_matrix:
        parser.error("Headless scopes are not a full native feature-matrix audit")
    rows, objects, _, errors = inventory()
    selection = "non-graphical" if args.non_graphical else "pilot" if args.pilot else (
        "negative-control" if args.negative_control else "external-github" if args.external_github else
        "headless-l3" if args.headless_l3 else "headless-l2" if args.headless_l2 else "headless-l1" if args.headless else "tests" if args.tests else "categories" if args.categories else "full-local")
    def category(row):
        return row["module"].split(".")[1] if row["kind"] in ("python", "control") else row["kind"]
    for value in args.tests or []:
        matches = [row for key, row in rows.items() if value in (key, row.get("module"))]
        if not matches:
            errors.append(f"Unknown test: {value}")
        elif args.headless_l3 and not any(not row["external"] for row in matches):
            errors.append(f"Test is outside the explicit local L3 scope: {value}")
        elif args.headless_l2 and not any(not row["external"] and (row["kind"] in ("rust", "internal", "control")
                or row.get("module") in L2_MODULES | _shared.MODULES or row.get("module", "").startswith("tests.headless."))
                for row in matches):
            errors.append(f"Test is outside the explicit L2 scope: {value}")
    for value in args.categories or []:
        if value not in {category(row) for row in rows.values()}:
            errors.append(f"Unknown category: {value}")
    def headless_only(row):
        return row.get("module", "").startswith("tests.headless.")
    if not headless and (any(headless_only(row) and (key in (args.tests or []) or row.get("module") in (args.tests or []))
                                 for key, row in rows.items()) or "headless" in (args.categories or [])):
        errors.append("Headless-only owners require the explicit --headless L1 mode.")
    def selected(key, row):
        if extended_headless:
            included = (not row["external"] and (args.headless_l3 or row["kind"] in ("rust", "internal", "control")
                or row.get("module") in L2_MODULES | _shared.MODULES or headless_only(row)))
            if args.tests:
                return included and (key in args.tests or (row["kind"] != "control" and row.get("module") in args.tests))
            if args.categories:
                return included and row["kind"] != "control" and category(row) in args.categories
            return included
        if args.headless:
            return row.get("module") in _shared.MODULES or headless_only(row)
        if headless_only(row):
            return False
        if args.tests:
            return (key in args.tests or (row["kind"] != "control" and row.get("module") in args.tests)) and not row["external"]
        if args.categories:
            return category(row) in args.categories and row["kind"] != "control" and not row["external"]
        if args.negative_control:
            return key == CONTROL
        if args.external_github:
            return row["external"]
        if args.pilot:
            return row["kind"] == "python" and row["module"] in PILOT_MODULES
        return not row["external"] and (not args.non_graphical or not row["graphics"])
    keys = [key for key, row in rows.items() if selected(key, row)]
    # Keep compatible games together so the warm process ends before isolated cases.
    keys.sort(key=lambda key: (rows[key]["graphics"],
                               rows[key].get("module") not in _shared.MODULES,
                               _shared.LEASES.get(rows[key].get("module"), ("~", ""))[0].removesuffix("-metadata"),
                               {"zero": 0, "hierarchy": 1, "zero-to-live": 0, "live": 1}.get(
                                   _shared.LEASES.get(rows[key].get("module"), ("", ""))[1], 0),
                               rows[key]["kind"] in ("python", "control"),
                               rows[key].get("module") == "tests.cli.command_errors", key))
    sdk_members = [key for key in SDK_GROUP if key in keys] if extended_headless else []
    if len(sdk_members) < 2:
        sdk_members = []
    if sdk_members:
        # One original entry owns the worker; the remaining selected bodies run in it.
        first = min(keys.index(key) for key in sdk_members)
        keys = [key for key in keys if key not in sdk_members]
        keys[first:first] = sdk_members
    if not keys and not errors:
        errors.append("Selection contains no runnable tests; external GitHub cases require --external-github")
    feature_matrix = args.feature_matrix or selection == "full-local"
    build_commands = [] if args.artifacts else commands([rows[key] for key in keys], feature_matrix=feature_matrix,
                                                       headless=headless, headless_l2=args.headless_l2, headless_l3=args.headless_l3)
    if args.list:
        print(json.dumps({"action": "planning only; not acceptance", "selection": selection,
                          "selected": {key: rows[key] for key in keys}, "inventory_errors": errors,
                          "feature_matrix": feature_matrix, "sdk_session_group": sdk_members,
                          "prepared_manifest": str(args.artifacts) if args.artifacts else None,
                          "shared_application": [key for key in keys if rows[key].get("module") in _shared.MODULES],
                          "application_leases": {key: dict(zip(("profile", "phase"), _shared.LEASES[rows[key]["module"]]))
                              for key in keys if rows[key].get("module") in _shared.LEASES},
                          "builds": [dict(name=name, command=command) for name, command in build_commands]}, indent=2))
        return 1 if errors else 0
    started = time.monotonic()
    (ROOT / "target/test-runs").mkdir(parents=True, exist_ok=True)
    artifacts = Path(tempfile.mkdtemp(prefix="acceptance-", dir=ROOT / "target/test-runs"))
    report = dict(started_at=datetime.now(timezone.utc).isoformat(), selection=selection,
                  scope=("L3 local headless scope; not native, external, global or DIRECT acceptance" if args.headless_l3 else
                         "L2 headless scope; not full-suite or DIRECT acceptance" if args.headless_l2 else
                         "L1 headless subset; not full-suite acceptance" if args.headless else
                         "Native local cases plus control 3.18; headless and real GitHub separate"), artifacts=str(artifacts),
                  metadata={"python": platform.python_version()}, feature_matrix=feature_matrix, builds=[], tests=rows,
                  preflight=[], errors=errors, selected=keys, sdk_session_group=sdk_members)
    preflight = report["preflight"]
    if os.name != "posix":
        preflight.append("Unix process supervision required.")
    for tool in ("cargo", "rustc", "git"):
        if not shutil.which(tool):
            preflight.append(f"Missing tool: {tool}")
    if not args.build_only and any(rows[key]["graphics"] for key in keys):
        if not args.rendered or os.environ.get("WOODPECKER_TEST_RENDERED") != "1":
            preflight.append("Fresh scoped graphics approval required, then --rendered and WOODPECKER_TEST_RENDERED=1. Flags alone grant no permission.")
        if any(rows[key].get("module") in ("tests.screenshot.capture", "tests.screenshot.overwrite", "tests.headless.basis") for key in keys):
            try:
                importlib.import_module("PIL.Image")
            except ImportError:
                preflight.append("Pillow required for rendered PNG cases.")
    if args.external_github and not args.build_only:
        repo = os.environ.get("WOODPECKER_TEST_GITHUB_REPO", "")
        if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo) or os.environ.get("WOODPECKER_TEST_GITHUB_CLEANUP") != "close":
            preflight.append("Separate approval for named GitHub test repository, one issue and closing it required; set repository/cleanup guards afterward.")
    old_target = os.environ.get("CARGO_TARGET_DIR")
    product_scope = contextlib.ExitStack()
    audit_scope = contextlib.ExitStack()
    owns_game = shared_game is None
    if shared_game is not None and shared_game.headless != headless:
        preflight.append("Shared application profile does not match the requested runner mode.")
    shared_game = shared_game or _shared.SharedGame(headless=headless)
    shared_remaining = {key for key in keys if rows[key].get("module") in _shared.MODULES}
    report["shared_application"] = []
    lease_groups = {profile: _shared.SessionGroup(profile) for profile in
                    {_shared.LEASES[rows[key]["module"]][0] for key in keys if rows[key].get("module") in _shared.LEASES}}
    lease_remaining = {profile: {key for key in keys if
        _shared.LEASES.get(rows[key].get("module"), (None,))[0] == profile} for profile in lease_groups}
    restored_for_fixture = False
    try:
        if not preflight and not errors:
            os.environ["CARGO_TARGET_DIR"] = str(ROOT / "target")
            if not args.artifacts and _compiler_cache.packed(ROOT):
                _compiler_cache.restore(ROOT)
            for name, command in (("commit", ["git", "rev-parse", "HEAD"]),
                                  ("dirty", ["git", "status", "--porcelain=v1"]),
                                  ("cargo", ["cargo", "--version"]), ("rustc", ["rustc", "--version"])):
                output = subprocess.run(command, cwd=ROOT, capture_output=True, text=True, check=True, timeout=15).stdout.strip()
                report["metadata"][name] = bool(output) if name == "dirty" else output
            report["metadata"]["app_config"] = tomllib.loads((ROOT / "tests/app.toml").read_text())
            report["metadata"]["settings_seed"] = json.loads((ROOT / "tests/settings.json").read_text())
            binaries = {}
            environment = {**os.environ, "CARGO_TARGET_DIR": str(ROOT / "target")}
            for variable in ("WOODPECKER_TEST_HEADLESS", "WOODPECKER_TEST_APP_CONFIG", "WOODPECKER_CONTRACT_WORKER",
                             "WOODPECKER_SDK_GROUP", "WOODPECKER_SDK_GROUP_RESULT", "WOODPECKER_SDK_GROUP_TOKEN",
                             "WOODPECKER_SDK_GROUP_HARNESS_PID"):
                environment.pop(variable, None)
            products = {}
            build_logs = []
            build_inputs = _artifacts.inputs(root=ROOT) if args.build_only or headless or feature_matrix else None
            cached_audits = _audits.load(ROOT, build_inputs) if feature_matrix else {}
            audit_builds = {}
            audit_target = None
            if args.artifacts:
                products = _artifacts.load(args.artifacts, root=ROOT)
                missing = _artifacts.required(rows[key] for key in keys) - products.keys()
                if missing:
                    raise ValueError(f"Prepared manifest is missing products: {sorted(missing)}")
                manifest_data = json.loads(args.artifacts.read_text())
                if "bin:test_app" in _artifacts.required(rows[key] for key in keys):
                    validate_app_build(manifest_data.get("app_build"), headless=headless)
                if extended_headless:
                    validate_rust_build(manifest_data.get("rust_build"), _artifacts.required(rows[key] for key in keys))
                if feature_matrix and not manifest_data.get("feature_matrix"):
                    raise ValueError("Prepared manifest does not prove the requested feature matrix")
                report["products_manifest"] = str(args.artifacts.resolve())
                report["builds"].append(dict(name="prepared-artifacts", status="Bestanden", compiled=False))
                binaries = {(role.split(":")[1], tuple(role.split(":")[2].split(","))): str(path)
                            for role, path in products.items() if role.startswith("test:")}
            for index, (name, command) in enumerate(build_commands):
                if "--message-format=json" not in command:
                    command = [*command, "--message-format=json"]
                path = artifacts / f"build-{index:02}-{name}.log"
                row = dict(name=name, command=command, log=str(path), status="Fehlgeschlagen")
                report["builds"].append(row)
                is_audit = name.startswith("library-") or name == "app-normal"
                cached = cached_audits.get(name)
                if is_audit and cached and cached["command"] == command:
                    row.update(status="Bestanden", compiled=False, log=cached["log"], reused_audit=True)
                    audit_builds[name] = cached
                    build_logs.append((name, Path(cached["log"])))
                    continue
                if is_audit and audit_target is None:
                    audit_target = audit_scope.enter_context(_audits.workspace(ROOT))
                build_environment = ({**environment, "CARGO_TARGET_DIR": str(ABORT_TARGET),
                                      "CARGO_PROFILE_DEV_PANIC": "abort"} if name == "app-abort" else
                                     {**environment, "CARGO_TARGET_DIR": audit_target} if is_audit else environment)
                code = logged(command, path, env=build_environment, timeout=1800 if name in ("app-abort", "app-normal") else 900)
                if code:
                    raise RuntimeError(f"Build {name} exited {code}: {path}")
                row["status"] = "Bestanden"
                if name == "rust-tests":
                    binaries = executables(path)
                build_logs.append((name, path))
                if is_audit:
                    audit_builds[name] = dict(command=command, log=str(path))
            if feature_matrix and not args.artifacts:
                _audits.publish(ROOT, build_inputs, audit_builds)
            audit_scope.close()
            if (args.build_only or headless) and not args.artifacts:
                manifest = artifacts / "products.json"
                roles = _artifacts.required(rows[key] for key in keys)
                proof = app_build(build_logs, headless=headless) if "bin:test_app" in roles else None
                rust_proof = rust_build(build_logs, roles) if extended_headless and any(role.startswith("test:") for role in roles) else None
                products = _artifacts.publish(build_logs, manifest, root=ROOT, feature_matrix=feature_matrix,
                                             expected_inputs=build_inputs, roles=roles)
                if proof is not None or rust_proof is not None:
                    data = json.loads(manifest.read_text())
                    if proof is not None:
                        data["app_build"] = proof
                    if rust_proof is not None:
                        data["rust_build"] = rust_proof
                    temporary = manifest.with_suffix(".preparing")
                    temporary.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
                    temporary.replace(manifest)
                report["products_manifest"] = str(manifest)
            product_scope.enter_context(use_products(products))
            product_scope.enter_context(app_profile(headless=extended_headless))
            if extended_headless:
                sdk_config = artifacts / "sdk-headless.toml"
                write_config(sdk_config, app_configuration(load_config()))
                environment.update(WOODPECKER_TEST_HEADLESS="1", WOODPECKER_TEST_APP_CONFIG=str(sdk_config.resolve()))
            environment.update({key: value for key, value in os.environ.items() if key in
                                ("WOODPECKER_TEST_APP", "WOODPECKER_TEST_ABORT_APP")})
            # Enumerate only selected test binaries; absent, unselected targets are not required.
            if any(rows[key]["kind"] == "internal" for key in keys):
                lib = binaries[("woodpecker", ("lib",))]
                output = subprocess.run([lib, "--list"], capture_output=True, text=True, check=True, timeout=15).stdout
                lib_names = re.findall(r"^(.+): test$", output, re.M)
                expected_internal = sorted(row["function"] for row in rows.values() if row["kind"] == "internal")
                if sorted(name.rsplit("::", 1)[-1] for name in lib_names) != expected_internal:
                    raise RuntimeError(f"Compiled internal tests differ: {lib_names}")
            for key in keys:
                row = rows[key]
                if row["kind"] == "internal":
                    matches = [name for name in lib_names if name.endswith("::" + row["function"])]
                    if len(matches) != 1:
                        raise RuntimeError(f"No unique compiled test for {key}")
                    row["executable"], row["rust_name"] = lib, matches[0]
                elif row["kind"] == "rust":
                    binary = binaries[(row["target"], ("test",))]
                    output = subprocess.run([binary, "--list"], capture_output=True, text=True, check=True, timeout=15).stdout
                    names = re.findall(r"^(.+): test$", output, re.M)
                    expected = sorted(f"{item['case']}::{item['function']}" for item in rows.values()
                                      if item["kind"] == "rust") if row.get("case") else [row["function"]]
                    if sorted(names) != expected:
                        raise RuntimeError(f"Compiled target {key} must have exactly its declared tests: {names}")
                    row["executable"] = binary
                    row["rust_name"] = f"{row['case']}::{row['function']}" if row.get("case") else names[0]
            if not args.build_only:
                unittest.installHandler()
                try:
                    for index, key in enumerate(keys):
                        if should_stop is not None and should_stop():
                            preflight.append("Client disconnected; no further cases started.")
                            break
                        row = rows[key]
                        if (row.get("case") == "report_snapshot" or row.get("module") == "tests.recording.io_failure"):
                            if _compiler_cache.packed(ROOT):
                                _compiler_cache.restore(ROOT)
                                restored_for_fixture = True
                        if row["kind"] in ("python", "control"):
                            case = objects[key]
                            lease_profile = _shared.LEASES.get(row.get("module"), (None,))[0]
                            if lease_profile is not None:
                                case.l2_group = lease_groups[lease_profile]
                            if key in shared_remaining:
                                case.shared_game = shared_game
                            def make_result(*arguments):
                                result = RecordingResult(*arguments)
                                result.row = row
                                return result
                            with (artifacts / "unittest.log").open("a") as stream:
                                with contextlib.redirect_stdout(stream), contextlib.redirect_stderr(stream):
                                    # The typed negative control intentionally fails once.
                                    # Do not confuse that failfast stop with a real interrupt.
                                    with startup_invocations(enabled=row.get("module", "").startswith("tests.startup.")
                                            or row.get("module") == "tests.headless.startup") as invocations:
                                        result = unittest.TextTestRunner(stream=stream, verbosity=2, failfast=key != CONTROL,
                                            resultclass=make_result).run(unittest.TestSuite([case]))
                                    if invocations:
                                        row["startup_invocations"] = invocations
                            if hasattr(case, "shared_app_observation"):
                                row["application"] = case.shared_app_observation
                                report["shared_application"].append(row["application"])
                            if key in shared_remaining:
                                shared_remaining.remove(key)
                                if not shared_remaining and owns_game:
                                    try:
                                        shared_game.close()
                                    finally:
                                        _shared.finish_rows(rows, objects)
                            if lease_profile is not None:
                                lease_remaining[lease_profile].remove(key)
                                if not lease_remaining[lease_profile]:
                                    try:
                                        lease_groups[lease_profile].close()
                                    finally:
                                        _shared.finish_rows(rows, objects)
                            if key == CONTROL:
                                from tests.inspect.resource_value import ExpectationControlFailure
                                confirmed = (result.testsRun == 1 and len(result.failures) == 1 and
                                    not (result.errors or result.skipped or result.expectedFailures or result.unexpectedSuccesses)
                                    and result.failure_types == [ExpectationControlFailure])
                                row["typed_control_confirmed"] = confirmed
                                row["status"] = "Bestanden" if confirmed else "Fehlgeschlagen"
                        elif key in sdk_members:
                            dispatch_sdk_member(rows, sdk_members, key, artifacts / f"rust-{index:02}.log", environment)
                        else:
                            path = artifacts / f"rust-{index:02}.log"
                            begin = time.monotonic()
                            code = logged([row["executable"], "--exact", row["rust_name"], "--nocapture", "--test-threads=1"],
                                          path, timeout=1800, env=environment)
                            text = path.read_text()
                            row.update(status="Bestanden" if code == 0 and "1 passed; 0 failed; 0 ignored" in text else "Fehlgeschlagen",
                                       seconds=round(time.monotonic() - begin, 6), log=str(path),
                                       artifacts=re.findall(r"Artefakte: (.+)", text))
                        if (row["kind"] in ("python", "control") and result.shouldStop
                                and (row["status"] == "Bestanden" or row.get("awaiting_join"))):
                            preflight.append("Interrupted after active test cleanup.")
                            break
                        awaiting_join = (row["kind"] in ("python", "control") and row.get("awaiting_join")
                                         and getattr(objects[key], "l2_join_pending", False)
                                         and not (result.errors or result.failures or result.skipped or result.expectedFailures))
                        if row["status"] != "Bestanden" and not awaiting_join:
                            if row.get("module") in _shared.MODULES:
                                shared_game.failed = True
                            break  # Never start another game after failure/unsafe cleanup/skip.
                finally:
                    unittest.removeHandler()
    except KeyboardInterrupt:
        preflight.append("Interrupted; no automatic retry.")
    except Exception as error:
        errors.append(f"{type(error).__name__}: {error}")
    finally:
        for key in keys:
            if key in objects:
                try:
                    if not objects[key].doCleanups():
                        raise RuntimeError("Registered cleanup failed")
                except BaseException as error:
                    rows[key]["status"] = "Fehlgeschlagen"
                    errors.append(f"Cleanup {key}: {error}")
    for profile, lease_group in lease_groups.items():
        try:
            lease_group.close()
        except BaseException as error:
            errors.append(f"App lease {profile} cleanup: {type(error).__name__}: {error}")
    _shared.finish_rows(rows, objects)
    if owns_game:
        try:
            shared_game.close()
        except BaseException as error:
            errors.append(f"Shared application cleanup: {type(error).__name__}: {error}")
    _shared.finish_rows(rows, objects)
    audit_scope.close()
    product_scope.close()
    if old_target is None:
        os.environ.pop("CARGO_TARGET_DIR", None)
    else:
        os.environ["CARGO_TARGET_DIR"] = old_target
    if (args.compact or restored_for_fixture) and not errors and not preflight and report.get("products_manifest"):
        try:
            preparation = artifacts / "preparation.json"
            preparation.write_text(json.dumps(report, ensure_ascii=False) + "\n")
            if args.compact and selection == "full-local":
                from tests import _cargo_cache
                _cargo_cache.sweep(preparation, apply=True, root=ROOT)
            _compiler_cache.compact(ROOT, Path(report["products_manifest"]))
            report["compiler_cache"] = "lossless idle checkpoint"
            if args.compact:
                kib = int(subprocess.check_output(["du", "-sk", str(ROOT / "target")], text=True).split()[0])
                report["target_bytes"] = kib * 1024
                if kib * 1024 > 5_000_000_000:
                    raise RuntimeError(f"Idle target exceeds 5 GB: {kib * 1024 / 1e9:.3f} GB")
        except Exception as error:
            errors.append(f"Compiler checkpoint: {type(error).__name__}: {error}")
    local_keys = [key for key, row in rows.items() if not row["external"] and (headless or not headless_only(row))]
    local = [rows[key]["status"] for key in local_keys]
    report["selection_status"] = verdict(rows[key]["status"] for key in keys)
    report["external_github"] = verdict(row["status"] for row in rows.values() if row["external"])
    report["status"] = verdict([*local, *[row["status"] for row in report["builds"]],
                                 *(["Fehlgeschlagen"] if errors else [])],
                                missing=bool(preflight or args.build_only or headless or not report["builds"]))
    report["headless_status"] = report["selection_status"] if headless else "Unvollständig"
    report["headless_l3_status"] = verdict([*local, *[row["status"] for row in report["builds"]],
        *(["Fehlgeschlagen"] if errors else [])], missing=bool(preflight or args.build_only or not report["builds"])) if args.headless_l3 else "Unvollständig"
    report["native_local_status"] = report["status"] if not headless else "Unvollständig"
    report["all_features_status"] = verdict([report["status"], report["external_github"], report["headless_status"]])
    # An external-only failure still exits 1, even with unexecuted local cases.
    report["exit_status"] = verdict([report["status"], report["selection_status"]])
    report["missing_local_evidence"] = [key for key in local_keys if rows[key]["status"] != "Bestanden"]
    report["features"] = {}
    for key, row in rows.items():
        feature = row.get("module", row.get("source", "rust")).split(".")[1] if row["kind"] in ("python", "control") else row["kind"]
        report["features"].setdefault(feature, []).append(key)
    report["features"] = {feature: {
        "tests": names, "status": verdict(rows[name]["status"] for name in names),
        "artifacts": [path for name in names for path in rows[name]["artifacts"]],
    } for feature, names in report["features"].items()}
    report["seconds"] = round(time.monotonic() - started, 6)
    path = artifacts / "summary.json"
    path.write_text(json.dumps(report, indent=2, ensure_ascii=False) + "\n")
    print(f"Auswahl {selection}: {report['selection_status']}; lokale Gesamtabnahme: {report['status']}; GitHub: {report['external_github']}")
    print(f"Artefakte: {path}")
    if report.get("products_manifest"):
        print(f"Produkte: {report['products_manifest']}")
    for message in [*preflight, *errors]:
        print(message)
    return {"Bestanden": 0, "Fehlgeschlagen": 1, "Unvollständig": 2}[report["exit_status"]]


if __name__ == "__main__":
    sys.exit(main())
