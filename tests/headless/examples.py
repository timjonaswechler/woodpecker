"""Run all four standalone headless examples against one owned local server.

No build, external provider, retry, replacement app or native OS action.
Final file hashes are sampled only after actual server/owner join.
"""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import unittest

from tests import _artifacts
from tests._support import ROOT, start_server, use_products
from tests.acceptance import logged


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Fresh scoped GPU permission required"
    assert args.output.is_absolute() and not args.output.exists()
    products = _artifacts.load(args.products)
    args.output.mkdir(parents=True)
    owner = unittest.TestCase()
    results = []
    try:
        with use_products(products):
            server = start_server(owner, "l2-examples")
            for name in ("movement", "feedback", "text", "replay"):
                path = ROOT / f"examples/game_tests/{name}.py"
                command = [sys.executable, "-B", str(path), "--address", server.address,
                           "--headless", "--products", str(args.products)]
                log = args.output / f"{name}.log"
                code = logged(command, log, env={**os.environ, "CARGO_NET_OFFLINE": "true"}, timeout=180)
                results.append({"name": name, "command": command, "exit": code, "log": str(log),
                                "source_sha256": hashlib.sha256(path.read_bytes()).hexdigest()})
                assert code == 0, (name, code, log)  # No next example after failure.
            server.cli("server", "stop")
            assert server.process.wait(timeout=5) == 0
            files = {str(path.relative_to(server.artifacts)): hashlib.sha256(path.read_bytes()).hexdigest()
                     for path in sorted((server.artifacts / "sessions").rglob("*"))
                     if path.is_file() and not path.is_symlink()}
    finally:
        assert owner.doCleanups(), "Registered own-server cleanup failed"
    data = {"validated": True, "results": results, "server_joined": True,
            "server_pid": server.process.pid, "server_artifacts": str(server.artifacts),
            "final_files_after_join": files}
    (args.output / "result.json").write_text(json.dumps(data, indent=2) + "\n")
    print(json.dumps({"examples": len(results), "validated": True, "server_joined": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--rendered", action="store_true")
    run(parser.parse_args())
