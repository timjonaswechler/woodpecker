"""Explicit real-app P15 original-owner order/contamination proof; no builds/retries."""
import argparse
import contextlib
import io
import json
import os
from pathlib import Path
import unittest

from tests import _artifacts, _shared
from tests._support import app_profile, use_products
from tests.acceptance import RecordingResult
from tests.inspect import entity_query, reflection_values, hierarchy_handles


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED") == "1", "Fresh scoped GPU permission required"
    assert not args.output.exists()
    args.output.mkdir(parents=True)
    group = _shared.SessionGroup("reflection")
    if args.mode == "owned-input":
        # Fixture-contract negative control, not an executed original owner.
        case = entity_query.EntityQueryTest("test_filters_and_all_listed_projections_exclude_resource_entities_and_preserve_world")
        case.l2_group = group
        rejected = False
        try:
            with use_products(_artifacts.load(args.products)), app_profile(headless=True):
                view, session = _shared.app_session(case, "owned-input-control", profile="reflection")
                for action in ("press", "release"):
                    view.call(session, {"command": f"input.keyboard.{action}", "arguments": {"key": "arrow_right"}})
                assert view.read_resource(session, _shared.KEYS)["pressed"] == []
                assert view.read_resource(session, "test_app::woodpecker::SimulationTicks") == {"ticks": 0}
                try:
                    _shared.finish_app(case, view, lambda: None)
                except AssertionError as error:
                    assert "unconsumed" in str(error), str(error)
                    rejected = True
                assert rejected and group.failed, "Owned queued edges must block release even when held state is empty"
                try:
                    _shared.app_session(case, "must-not-replace", profile="reflection")
                    raise AssertionError("A poisoned owner must not be replaced")
                except RuntimeError as error:
                    assert "contaminated" in str(error)
        finally:
            group.close()
        data = {"mode": args.mode, "validated": True, "joined": True,
                "fixture_only": True, "original_bodies": 0,
                "expected_contamination_rejection": rejected, "applications": group.cases}
        (args.output / "result.json").write_text(json.dumps(data, indent=2) + "\n")
        print(json.dumps({key: value for key, value in data.items() if key != "applications"}))
        return
    cases = [reflection_values.ReflectionValuesTest("test_reflection_shapes_and_unavailable_reasons_are_lossless_and_explicit"),
             entity_query.EntityQueryTest("test_filters_and_all_listed_projections_exclude_resource_entities_and_preserve_world")]
    if args.mode == "order":
        cases.append(hierarchy_handles.HierarchyHandlesTest("test_hierarchy_depth_children_order_and_replaced_handles_are_not_retargeted"))
    rows, objects = {}, {}
    rejected = False
    try:
        with use_products(_artifacts.load(args.products)), app_profile(headless=True):
            for index, case in enumerate(cases):
                case.l2_group = group
                row = {"status": "Nicht ausgeführt"}
                rows[case.id()], objects[case.id()] = row, case
                class Result(RecordingResult):
                    pass
                Result.row = row
                with (args.output / "owners.log").open("a") as log, contextlib.redirect_stdout(log), contextlib.redirect_stderr(log):
                    result = unittest.TextTestRunner(stream=log, resultclass=Result, verbosity=2).run(case)
                if args.mode == "queued-input" and index == 1:
                    rejected = bool(result.failures or result.errors)
                    assert rejected, "A queued input crossed the real lease without a tick or contamination rejection"
                    assert group.failed and len(group.cases) == 1, "Contaminated app must not be adopted/replaced"
                    break
                assert not (result.failures or result.errors or result.skipped), row
                assert row["status"] == "Unvollständig" and row["awaiting_join"], "No PASS before real join"
                if args.mode == "queued-input" and index == 0:
                    # Accepted but not applied: Bevy ButtonInput still looks empty.
                    # The next owner must detect the transport-level contamination.
                    group.server.call(group.session_id, {"command": "input.keyboard.press",
                                                        "arguments": {"key": "arrow_right"}})
            group.close()
            _shared.finish_rows(rows, objects)
    finally:
        group.close()
    if args.mode == "order":
        assert all(row["status"] == "Bestanden" for row in rows.values()), rows
        assert len({entry["app_pid"] for entry in group.cases}) == 1
        assert all(entry["joined"] for entry in group.cases)
    else:
        assert rejected
    data = {"mode": args.mode, "validated": True, "joined": True,
            "expected_contamination_rejection": rejected, "owners": rows,
            "applications": group.cases}
    (args.output / "result.json").write_text(json.dumps(data, indent=2) + "\n")
    print(json.dumps({"mode": args.mode, "validated": True, "original_bodies": len(group.cases), "joined": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--mode", choices=("order", "queued-input", "owned-input"), required=True)
    parser.add_argument("--rendered", action="store_true")
    run(parser.parse_args())
