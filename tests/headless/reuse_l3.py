"""Actual ten-original input reorder and poisoned-handoff controls, never repair."""
import argparse
import contextlib
import json
import os
from pathlib import Path
import shutil
import unittest
from tests import _artifacts, _shared
from tests._support import app_profile, use_products, wait_process_gone, file_snapshot
from tests.acceptance import inventory, RecordingResult

MODES=("order","queued-input","consumed-input","pace","pending","recording","files","symlink","workspace-parent-symlink","reports")


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED")=="1","Explicit real GPU permission required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    args.output.mkdir(parents=True)
    registry,objects,_,errors=inventory();assert not errors,errors
    keys=sorted([key for key,row in registry.items() if row["kind"]=="python" and row["module"] in _shared.MODULES],reverse=True)
    assert len(keys)==10
    group=_shared.SharedGame(headless=True)
    rows={};completed=[];rejected=False;outside=None;outside_expected=None
    def execute(key, log):
        case=objects[key];case.shared_game=group
        row={"status":"Nicht ausgeführt"};rows[key]=row
        class Result(RecordingResult):pass
        Result.row=row
        with contextlib.redirect_stdout(log),contextlib.redirect_stderr(log):
            result=unittest.TextTestRunner(stream=log,resultclass=Result,verbosity=2).run(case)
        return result,case,row
    with use_products(_artifacts.load(args.products)),app_profile(headless=True):
        try:
            with (args.output/"owners.log").open("w") as log:
                limit=10 if args.mode=="order" else 2
                for index,key in enumerate(keys[:limit]):
                    if index==1 and args.mode!="order":
                        server,session=group.server,group.session_id
                        root=Path(group.detail["artifact_dir"])
                        generation=server.read_resource(session,_shared.FIXTURE)["generation"]
                        if args.mode in ("queued-input","consumed-input"):
                            for action in ("press","release"):
                                server.call(session,{"command":f"input.keyboard.{action}","arguments":{"key":"arrow_right"}})
                                if args.mode=="consumed-input":
                                    server.call(session,{"command":"tick.warp.start","arguments":{"ticks":1}})
                            assert server.read_resource(session,_shared.KEYS)["pressed"]==[]
                        elif args.mode=="pace":
                            server.call(session,{"command":"tick.warp.set_pace","arguments":{"pace":{"kind":"ticks_per_second","target":2.0}}})
                        elif args.mode=="pending":
                            pending=server.cli("session","submit",session,"--command",json.dumps({"command":"tick.warp.start",
                                "arguments":{"ticks":600,"pace":{"kind":"ticks_per_second","target":2.0}}}))
                            assert pending["kind"]=="pending"
                        elif args.mode=="recording":
                            server.call(session,{"command":"recording.start","arguments":{"path":"recordings/foreign.jsonl"}})
                        elif args.mode=="files":
                            (root/"workspace/data/foreign.txt").write_bytes(b"foreign owned file must not be reset\n")
                        elif args.mode=="symlink":
                            outside=server.artifacts/"own-outside";outside.mkdir()
                            (outside/"sentinel").write_bytes(b"owned outside sentinel\n")
                            (root/"workspace/data/foreign-link").symlink_to(outside,target_is_directory=True)
                            outside_expected=file_snapshot(outside)
                        elif args.mode=="workspace-parent-symlink":
                            outside=server.artifacts/"own-outside-workspace"
                            workspace=root/"workspace"
                            shutil.copytree(workspace,outside)
                            outside_expected=file_snapshot(outside)
                            workspace.rename(server.artifacts/"own-original-workspace")
                            workspace.symlink_to(outside,target_is_directory=True)
                        elif args.mode=="reports":
                            (root/"reports").mkdir(exist_ok=True)
                            (root/"reports/foreign.txt").write_bytes(b"foreign report must not be reset\n")
                        before_cases=len(group.cases)
                    result,case,row=execute(key,log)
                    if index==1 and args.mode!="order":
                        assert result.failures or result.errors,"Contaminated original acquired another live phase"
                        assert group.failed and len(group.cases)==before_cases,"No replacement/reset after poison"
                        assert group.server.read_resource(group.session_id,_shared.FIXTURE)["generation"]==generation,"No second F9/reset may execute before rejection"
                        rejected=True
                        break
                    assert not result.failures and not result.errors and not result.skipped,row
                    assert row["status"]=="Unvollständig" and row["awaiting_join"],"No original PASS before real join"
                    completed.append(key)
            if args.mode=="order":group.close()
            else:
                try:group.close()
                except RuntimeError as error:
                    assert str(error)=="Shared input ownership was contaminated or not released",str(error)
                else:raise AssertionError("Poisoned holder must not claim normal completion")
                assert rejected and group.server.process.returncode==0
                wait_process_gone(group.identity)
            _shared.finish_rows(rows,{key:objects[key] for key in rows})
            if args.mode=="order":
                assert all(row["status"]=="Bestanden" for row in rows.values()),rows
                assert len({row["app_pid"] for row in group.cases})==1
                assert len({row["session_id"] for row in group.cases})==1
                assert len({row["configuration_sha256"] for row in group.cases})==1
                assert all(row["joined"] for row in group.cases)
            else:
                assert all(rows[key]["status"]=="Fehlgeschlagen" for key in completed),rows
                if outside:assert file_snapshot(outside)==outside_expected,"Redirected outside tree changed after real owner/server join"
        finally:
            if not group.closed:group.close()
    result={"validated":True,"joined":True,"mode":args.mode,"fixture_only":args.mode!="order",
        "expected_contamination_rejection":rejected,"completed_original_bodies":completed,"owners":rows,"applications":group.cases}
    (args.output/"result.json").write_text(json.dumps(result,indent=2)+"\n")
    print(json.dumps({key:value for key,value in result.items() if key not in ("owners","applications")}))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--mode",choices=MODES,required=True)
    parser.add_argument("--rendered",action="store_true")
    run(parser.parse_args())
