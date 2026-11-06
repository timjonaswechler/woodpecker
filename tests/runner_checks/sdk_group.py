"""CPU-only SDK group planning/attribution seams; never launch Cargo or an app."""
import contextlib
import copy
import hashlib
import io
import json
import re
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

from tests import acceptance


OWNERS = ["rust::report_signature", "rust::pending_drop", "rust::history", "rust::local_provider"]
CAPABILITIES = {
    "screenshot": True, "offscreen": True, "headless": {"width": 1440, "height": 900, "scale_factor": 1.0},
    "render_profile": {"backend": "metal", "device_type": "integrated_gpu", "adapter": "Apple M1 Pro",
                       "format": "rgba8_unorm_srgb", "width": 1440, "height": 900, "scale_factor": 1.0,
                       "sample_count": 1, "ui": True}, "fixed_clock": True}



class SDKGroupTest(unittest.TestCase):
    def plan(self, *flags):
        with patch.object(acceptance.subprocess, "run") as run, \
                patch.object(acceptance.subprocess, "Popen") as popen, \
                patch.object(Path, "mkdir") as mkdir, contextlib.redirect_stdout(io.StringIO()) as output:
            self.assertEqual(acceptance.main(["--list", *flags]), 0)
        run.assert_not_called()
        popen.assert_not_called()
        mkdir.assert_not_called()
        return json.loads(output.getvalue())

    def test_l2_shares_only_selected_compatible_originals_in_contract_order(self):
        plan = self.plan("--headless-l2")
        self.assertEqual(len(plan["selected"]), 90)
        self.assertEqual(plan["sdk_session_group"], OWNERS)
        selected = list(plan["selected"])
        self.assertEqual([key for key in selected if key in OWNERS], OWNERS)
        for owner in OWNERS:
            single = self.plan("--headless-l2", "--test", owner)
            self.assertEqual(list(single["selected"]), [owner])
            self.assertEqual(single["sdk_session_group"], [])
        partial = self.plan("--headless-l2", "--test", OWNERS[3], "--test", OWNERS[2])
        self.assertEqual(list(partial["selected"]), OWNERS[2:])
        self.assertEqual(partial["sdk_session_group"], OWNERS[2:])
        native = self.plan("--category", "rust")
        self.assertEqual(native["sdk_session_group"], [])

    def test_original_inventory_and_explicit_sdk_handoff_contract(self):
        rows, _, _, errors = acceptance.inventory()
        self.assertEqual(errors, [])
        self.assertEqual(sum(row["kind"] == "rust" for row in rows.values()), 10)
        for owner in OWNERS:
            source = (acceptance.ROOT / rows[owner]["source"]).read_text()
            self.assertIn("support::sdk_config(", source)
            self.assertIn("support::sdk_start(", source)
            self.assertIn("support::sdk_finish(", source)
            self.assertEqual(source.count("#[test]"), 1)
        history = (acceptance.ROOT / "tests/rust/test_history.rs").read_text()
        self.assertIn('let prior_history = support::sdk_history_prefix();', history)
        self.assertIn('assert_eq!(session.history().len(), prior_history);', history)
        pending = (acceptance.ROOT / "tests/rust/test_pending_drop.rs").read_text()
        self.assertIn('matches!(session.shutdown(),Err(Error::ShutdownBlocked { ref code, .. }) if code=="shutdown_commands_pending")', pending)
        self.assertIn('assert_eq!(support::progress(&root, 12), 12);', pending)
        self.assertIn('assert_eq!(before.as_array().unwrap().len(), 2);', pending)

    def test_snapshot_uses_owned_headless_build_and_independent_literal_fixtures(self):
        fixture = (acceptance.ROOT / "tests/rust/support/snapshot_fixtures.rs").read_text()
        literals = dict(re.findall(r'pub const (\w+): &str =\s*r#"(.*?)"#;', fixture, re.S))
        self.assertEqual(json.loads(literals["NATIVE_CAPABILITIES"]), {"screenshot": True, "fixed_clock": True})
        self.assertEqual(json.loads(literals["M1_METAL_HEADLESS_CAPABILITIES"]), {
            "screenshot": True, "offscreen": True, "headless": {"width": 1440, "height": 900, "scale_factor": 1.0},
            "render_profile": {"backend": "metal", "device_type": "integrated_gpu", "adapter": "Apple M1 Pro",
                               "format": "rgba8_unorm_srgb", "width": 1440, "height": 900, "scale_factor": 1.0,
                               "sample_count": 1, "ui": True}, "fixed_clock": True})
        snapshot = (acceptance.ROOT / "tests/rust/test_report_snapshot.rs").read_text()
        self.assertIn('args(if headless { vec!["--no-default-features"] } else { vec![] })', " ".join(snapshot.split()))
        self.assertIn('config.launch.executable = None;', snapshot)
        self.assertIn('toml::Value::String("0.56.1".into())', snapshot)
        self.assertIn('M1_METAL_HEADLESS_CAPABILITIES', snapshot)
        self.assertIn('M1_METAL_HEADLESS_APPLICATION_FIELDS', snapshot)
        self.assertIn('assert_eq!(support::json(&report), original);', snapshot)
        self.assertIn('assert_eq!(report.to_markdown(), markdown);', snapshot)

    def run_group(self, mutate=lambda proof: None, *, code=0, forced=False, missing=False):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary, config = root / "app", root / "app.toml"
            binary.write_bytes(b"CPU fixture; never executable")
            configuration = acceptance.load_config()
            configuration["launch"].update(no_default_features=True, headless=CAPABILITIES["headless"])
            acceptance.write_config(config, configuration)
            launch = copy.deepcopy(configuration["launch"])
            launch.update(manifest_path=str(acceptance.ROOT / launch["manifest_path"]), executable=str(binary),
                          arguments=[*launch["arguments"], "--woodpecker-diagnostics", "--woodpecker-process-probe"])
            rows = {owner: dict(executable="/cpu/contracts", rust_name=owner[6:] + "::" + owner[6:] + "_contract",
                                status="Nicht ausgeführt", artifacts=[]) for owner in OWNERS}
            environment = {"WOODPECKER_TEST_HEADLESS": "1", "WOODPECKER_TEST_APP": str(binary),
                           "WOODPECKER_TEST_APP_CONFIG": str(config)}

            def worker(command, path, *, timeout, env):
                self.assertEqual(command, ["/cpu/contracts", "--exact", "report_signature::report_signature_contract",
                                           "--nocapture", "--test-threads=1"])
                self.assertEqual(json.loads(env["WOODPECKER_SDK_GROUP"]), OWNERS)
                path.write_text("test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 9 filtered out\n")
                Path(str(path) + ".process.json").write_text(json.dumps({"pid": 71, "returncode": code, "forced": forced}))
                proof = dict(schema=1, token=env["WOODPECKER_SDK_GROUP_TOKEN"], selected=OWNERS, joined=True,
                             harness_pid=71, worker_pid=72, app_pid=73, process_group=73, artifact_dir="/cpu/session",
                             capabilities=copy.deepcopy(CAPABILITIES),
                             profile=dict(name="sdk-l2-metal-m1", config_sha256=hashlib.sha256(config.read_bytes()).hexdigest(),
                                          binary_sha256=hashlib.sha256(binary.read_bytes()).hexdigest(),
                                          inputs_sha256="1" * 64, environment_sha256="2" * 64,
                                          launch=copy.deepcopy(launch), tick=copy.deepcopy(configuration["tick"]),
                                          startup=copy.deepcopy(configuration["startup"]), report=copy.deepcopy(configuration["report"])),
                             results=[dict(owner=owner, body_executed=True, joined=True, app_pid=73,
                                           artifact_dir="/cpu/session", artifacts=["/cpu/" + owner[6:]]) for owner in OWNERS])
                mutate(proof)
                if not missing:
                    Path(env["WOODPECKER_SDK_GROUP_RESULT"]).write_text(json.dumps(proof))
                return code

            with patch.object(acceptance, "logged", side_effect=worker) as process:
                for owner in OWNERS:
                    acceptance.dispatch_sdk_member(rows, OWNERS, owner, root / "group.log", environment)
                    if rows[owner]["status"] != "Bestanden":
                        break
            self.assertEqual(process.call_count, 1)
            return copy.deepcopy(rows)

    def test_no_later_row_can_be_a_green_skip_without_its_exact_owner_proof(self):
        rows = {owner: dict(status="Bestanden", sdk_session={"owner": OWNERS[0], "joined": True}) for owner in OWNERS}
        with patch.object(acceptance.subprocess, "Popen") as popen:
            with self.assertRaisesRegex(RuntimeError, "no joined proof"):
                acceptance.dispatch_sdk_member(rows, OWNERS, OWNERS[1], Path("/cpu/unused.log"), {})
            rows[OWNERS[1]]["sdk_session"] = {"owner": OWNERS[1], "joined": False}
            with self.assertRaisesRegex(RuntimeError, "no joined proof"):
                acceptance.dispatch_sdk_member(rows, OWNERS, OWNERS[1], Path("/cpu/unused.log"), {})
        popen.assert_not_called()

    def test_group_pass_requires_each_body_and_actual_joined_proof(self):
        rows = self.run_group()
        self.assertEqual([row["status"] for row in rows.values()], ["Bestanden"] * 4)
        for owner, row in rows.items():
            self.assertEqual(row["sdk_session"]["owner"], owner)
            self.assertIs(row["sdk_session"]["joined"], True)
            self.assertEqual(row["artifacts"], ["/cpu/" + owner[6:]])

    def test_missing_misattributed_partial_or_unjoined_proof_never_passes_earlier_owners(self):
        mutations = [lambda proof: proof.update(joined=False),
                     lambda proof: proof.update(token="stale"),
                     lambda proof: proof.update(selected=OWNERS[:-1]),
                     lambda proof: proof["results"].pop(),
                     lambda proof: proof["results"][1].update(owner=OWNERS[0]),
                     lambda proof: proof["results"][2].update(body_executed=False),
                     lambda proof: proof["results"][3].update(joined=False),
                     lambda proof: proof["results"][0].update(app_pid=999),
                     lambda proof: proof.update(harness_pid=999),
                     lambda proof: proof.pop("capabilities"),
                     lambda proof: proof["capabilities"].update(extra=True),
                     lambda proof: proof["capabilities"]["render_profile"].update(adapter="wrong GPU"),
                     lambda proof: proof["capabilities"].update(screenshot=1),
                     lambda proof: proof["profile"].update(config_sha256="0" * 64),
                     lambda proof: proof["profile"].update(binary_sha256="0" * 64),
                     lambda proof: proof["profile"].pop("inputs_sha256"),
                     lambda proof: proof["profile"].update(environment_sha256="not a digest"),
                     lambda proof: proof["profile"]["launch"]["arguments"].append("--woodpecker-report-action"),
                     lambda proof: proof["profile"]["launch"].update(no_default_features=False),
                     lambda proof: proof["profile"].update(tick={"clock": {"kind": "application"}}),
                     lambda proof: proof["profile"]["report"].update(provider={"kind": "github"})]
        for mutation in mutations:
            with self.subTest(mutation=mutation):
                rows = self.run_group(mutation)
                self.assertEqual([row["status"] for row in rows.values()], ["Fehlgeschlagen"] * 4)
        for options in [dict(missing=True), dict(code=1), dict(forced=True)]:
            with self.subTest(options=options):
                self.assertTrue(all(row["status"] == "Fehlgeschlagen" for row in self.run_group(**options).values()))


if __name__ == "__main__":
    unittest.main()
