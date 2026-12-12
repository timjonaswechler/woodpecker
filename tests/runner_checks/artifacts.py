"""Prepared products are reused through their manifest, never rebuilt by a test."""
import json
from pathlib import Path
import tempfile
import subprocess
import unittest
from unittest.mock import patch

from tests import _artifacts


class ArtifactsTest(unittest.TestCase):
    def test_macho_symbols_keep_the_deadline_and_never_publish_an_incomplete_bundle(self):
        # External-tool adapter contract, not a simulated performance proof.
        # Real classic/parallel timeouts and successful full links are retained separately.
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            binary = root / "test_app"
            binary.write_bytes(b"\xcf\xfa\xed\xfe" + b"technical Mach-O adapter fixture")
            binary.chmod(0o700)
            log = root / "build.log"
            log.write_text(json.dumps(dict(reason="compiler-artifact", executable=str(binary),
                target=dict(name="test_app", kind=["bin"]), profile=dict(test=False))) + "\n")
            manifest = root / "products.json"
            def symbols(command, **options):
                self.assertEqual(command[:5], ["dsymutil", "--linker", "parallel", "--num-threads", "2"])
                self.assertEqual(options["timeout"], 300)
                path = Path(command[-1]) / "Contents/Resources/DWARF/test_app"
                path.parent.mkdir(parents=True)
                path.write_bytes(b"technical symbols; no real debug-info qualification")
            with patch.object(_artifacts, "inputs", return_value={"fixture": "unchanged"}), \
                    patch.object(_artifacts.platform, "system", return_value="Darwin"), \
                    patch.object(_artifacts.subprocess, "run", side_effect=symbols):
                products = _artifacts.publish([("app-headless", log)], manifest, root=root)
            prepared = products["bin:test_app"]
            self.assertTrue(prepared.with_name("test_app.dSYM").is_dir())
            import shutil
            shutil.rmtree(prepared.with_name("test_app.dSYM"))
            manifest.unlink()
            def expired(command, **options):
                self.assertEqual(options["timeout"], 300)
                raise subprocess.TimeoutExpired(command, 300)
            with patch.object(_artifacts, "inputs", return_value={"fixture": "unchanged"}), \
                    patch.object(_artifacts.platform, "system", return_value="Darwin"), \
                    patch.object(_artifacts.subprocess, "run", side_effect=expired):
                with self.assertRaises(subprocess.TimeoutExpired):
                    _artifacts.publish([("app-headless", log)], manifest, root=root)
            self.assertFalse(manifest.exists())
            self.assertFalse(prepared.with_name("test_app.dSYM").exists())
            self.assertFalse(list(prepared.parent.glob(".symbols-*")))

    def test_prepared_manifest_reuses_the_same_file_and_rejects_changed_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            (root / "src").mkdir()
            source = root / "src/main.rs"
            source.write_text("fn main() {}")
            binary = root / "woodpecker"
            binary.write_text("#!/bin/sh\nexit 0\n")
            binary.chmod(0o700)
            log = root / "build.jsonl"
            log.write_text(json.dumps(dict(reason="compiler-artifact", executable=str(binary),
                target=dict(name="woodpecker", kind=["bin"]), profile=dict(test=False))) + "\n")
            manifest = root / "products.json"
            _artifacts.publish([("cli", log)], manifest, root=root)
            first = _artifacts.load(manifest, root=root)
            second = _artifacts.load(manifest, root=root)
            self.assertEqual(first["bin:woodpecker"], second["bin:woodpecker"])
            self.assertEqual(first["bin:woodpecker"].read_bytes(), binary.read_bytes())
            self.assertNotEqual(first["bin:woodpecker"], binary)
            prepared = first["bin:woodpecker"]
            prepared.write_text("changed product")
            with self.assertRaisesRegex(ValueError, "Missing or changed"):
                _artifacts.load(manifest, root=root)
            prepared.write_bytes(binary.read_bytes())
            source.write_text("fn main() { panic!(); }")
            with self.assertRaisesRegex(ValueError, "stale"):
                _artifacts.load(manifest, root=root)

    def test_publication_copies_only_required_roles_and_rejects_missing_ones(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            lines = []
            for name in ("woodpecker", "test_app"):
                binary = root / name
                binary.write_text("#!/bin/sh\nexit 0\n")
                binary.chmod(0o700)
                lines.append(json.dumps(dict(reason="compiler-artifact", executable=str(binary),
                    target=dict(name=name, kind=["bin"]), profile=dict(test=False))))
            log = root / "build.log"
            log.write_text("\n".join(lines) + "\n")
            manifest = root / "products.json"
            products = _artifacts.publish([("cli", log)], manifest, root=root, roles={"bin:woodpecker"})
            self.assertEqual(set(products), {"bin:woodpecker"})
            self.assertFalse(list((root / "target/test-products").rglob("test_app")))
            missing = root / "missing.json"
            with self.assertRaisesRegex(ValueError, "Missing prepared product roles"):
                _artifacts.publish([("cli", log)], missing, root=root, roles={"bin:unknown"})
            self.assertFalse(missing.exists())
