"""Portable-record admission controls, not new app/GPU evidence."""
import copy
import json
from tests.headless import audit_l3
from tests.runner_checks.headless_l3 import CpuOnly
from tests._support import ROOT


class L3EvidenceTest(CpuOnly):
    def record(self):
        return json.loads((ROOT / "tests/headless/evidence/l3/recorded.json").read_text())

    def without_native(self):
        # Explicit negative fixture: the real record may already contain a
        # qualified native run. Never depend on it remaining incomplete.
        data = self.record()
        data.update(acceptance_complete=False, status="L3 in progress; not accepted")
        data["native"].update(status="not executed", passed=0, failed=0, not_executed=99, visibility_assured=False)
        for row in data["native"]["cases"]:
            row["status"] = "Nicht ausgeführt"
        return data

    def test_incomplete_record_cannot_be_promoted_without_current_native_execution(self):
        data = self.without_native()
        self.assertFalse(audit_l3.validate_acceptance(data))
        forged = copy.deepcopy(data)
        forged["acceptance_complete"] = True
        with self.assertRaisesRegex(AssertionError, "native"):
            audit_l3.validate_acceptance(forged)

    def test_source_and_frozen_baseline_hashes_cannot_be_relabelled(self):
        data = self.record()
        data["sources"]["Cargo.toml"] = "0" * 64
        with self.assertRaisesRegex(AssertionError, "source"):
            audit_l3.validate_sources(data)
        data = self.record()
        first = next(iter(data["frozen_baseline_files"]))
        data["frozen_baseline_files"][first] = "0" * 64
        with self.assertRaisesRegex(AssertionError, "baseline"):
            audit_l3.validate_baseline(data)

    def test_archived_ignored_inputs_require_exact_bytes_without_runtime_fallback(self):
        import base64
        import hashlib
        from pathlib import Path
        import tempfile

        body = b"frozen historical input\n"
        checksum = hashlib.sha256(body).hexdigest()
        name = "tests/prototypes/headless-boundary-study/Cargo.lock"
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary) / "source"
            evidence = Path(temporary) / "evidence"
            root.mkdir()
            (evidence / "inputs").mkdir(parents=True)
            carrier = evidence / "inputs/frozen.b64"
            carrier.write_bytes(base64.b64encode(body) + b"\n")
            data = {"products": {"fixture": {"inputs": {name: checksum}}}, "recorded_local_inputs": {
                name: {"carrier": "inputs/frozen.b64", "sha256": checksum, "encoding": "base64"}}}
            audit_l3.validate_input_files(data, root, evidence)
            carrier.write_bytes(base64.b64encode(b"corrupt input\n") + b"\n")
            with self.assertRaises(AssertionError):
                audit_l3.validate_input_files(data, root, evidence)
            carrier.write_bytes(base64.b64encode(body) + b"\n")
            original = root / name
            original.parent.mkdir(parents=True)
            original.write_bytes(b"changed local source\n")
            with self.assertRaises(AssertionError):
                audit_l3.validate_input_files(data, root, evidence)
            original.unlink()
            original.symlink_to(carrier)
            with self.assertRaises(AssertionError):
                audit_l3.validate_input_files(data, root, evidence)
            original.unlink()
            for forbidden in ("src/lib.rs", "test_app/src/main.rs", "tests/prototypes/headless-render-lab/src/main.rs"):
                forged = {"products": {"fixture": {"inputs": {forbidden: checksum}}}, "recorded_local_inputs": {
                    forbidden: {"carrier": "inputs/frozen.b64", "sha256": checksum, "encoding": "base64"}}}
                with self.assertRaises(AssertionError):
                    audit_l3.validate_input_files(forged, root, evidence)
            carrier.unlink()
            with self.assertRaises(AssertionError):
                audit_l3.validate_input_files(data, root, evidence)

    def test_recorded_payload_integrity_does_not_create_a_new_execution(self):
        data = self.record()
        audit_l3.validate_payload(data)
        self.assertEqual(audit_l3.validate_acceptance(data), data["acceptance_complete"])

    def test_recorded_images_and_log_carriers_are_bound_to_actual_bytes(self):
        for field, pattern in (("images", "image"), ("carriers", "carrier")):
            with self.subTest(field=field):
                data = self.record()
                first = next(iter(data[field].values()))
                first["sha256"] = "0" * 64
                with self.assertRaisesRegex(AssertionError, pattern):
                    audit_l3.validate_payload(data)

    def test_pass_labels_cannot_hide_failed_originals_forced_cleanup_or_cross_session_identity(self):
        for variant in ("original", "forced", "identity", "lost-stream"):
            with self.subTest(variant=variant):
                data = self.record()
                if variant == "original":
                    data["headless"]["cases"][0]["status"] = "Fehlgeschlagen"
                elif variant == "forced":
                    data["lifecycle"]["cleanup"]["forced"] = True
                elif variant == "identity":
                    data["isolation"][0]["pids"][1] = data["isolation"][0]["pids"][0]
                else:
                    next(row for row in data["assets"] if row["loss"])["oracles"][0]["image_oracle"] = True
                with self.assertRaises(AssertionError):
                    audit_l3.validate_payload(data)

    def test_native_counts_do_not_replace_original_rows_or_final_acceptance_review(self):
        data = self.without_native()
        data["review"]["acceptance_verdict"] = "pending"
        data["acceptance_complete"] = True
        data["native"].update(status="Bestanden", passed=99, failed=0, not_executed=0, visibility_assured=True)
        with self.assertRaisesRegex(AssertionError, "native"):
            audit_l3.validate_acceptance(data)
        for row in data["native"]["cases"]:
            row["status"] = "Bestanden"
        with self.assertRaisesRegex(AssertionError, "review"):
            audit_l3.validate_acceptance(data)
        data["review"]["acceptance_verdict"] = "APPROVE"
        data.update(remaining=[], status="L3 accepted for qualified M1-Pro/Metal profile")
        data["native"]["exit"] = 1
        with self.assertRaisesRegex(AssertionError, "native"):
            audit_l3.validate_acceptance(data)
