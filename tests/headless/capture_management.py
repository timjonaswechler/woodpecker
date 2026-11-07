"""Actual management Stop while readback/PNG staging is held; real final joins."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import sys
import time
from tests import _artifacts
from tests._support import (app_profile, use_products, load_config, write_app_config, start_server,
    owned_process, wait_process_gone, file_snapshot)
from tests.headless.start_lifetime import Owner
sys.path.insert(0,str(Path(__file__).resolve().parents[2]/"examples"))
from performance import scene


def run_variant(phase):
    owner=Owner()
    try:
        server=start_server(owner,"l3-capture-management-"+phase)
        config=load_config(); config["launch"]["arguments"] += ["--woodpecker-diagnostics",
            "--woodpecker-process-probe","--woodpecker-capture-gate"]
        path=server.artifacts/"app.toml";write_app_config(path,config)
        session=server.cli("session","create","--config",str(path))["id"]
        until=time.monotonic()+15
        while True:
            detail=server.cli("session","inspect",session)
            assert detail["error"] is None,detail
            if detail["state"]=="SessionReady":break
            assert detail["state"]=="Starting" and time.monotonic()<until,detail
            time.sleep(0.01)
        root=Path(detail["artifact_dir"]);identity=owned_process(server,root)
        until=time.monotonic()+10
        for ticks in range(121):
            assert time.monotonic()<until,"Original <=120 ticks/10s scene readiness"
            load=server.read_resource(session,"test_app::level::LevelLoad")
            if load=="Ready":break
            assert load=="Loading" and ticks<120
            server.call(session,{"command":"tick.warp.start","arguments":{"ticks":1}})
        before=server.read_resource(session,"test_app::woodpecker::SimulationTicks")
        server.call(session,{"command":"screenshot.capture","arguments":{"path":"captures/healthy.png"}},timeout=35)
        scene(root/"captures/healthy.png")
        if phase=="symlink":
            (root/"captures/inside").mkdir()
            (root/"captures/alias").symlink_to("inside",target_is_directory=True)
            target="captures/alias/active.png";hold="staged"
        else:target="captures/active.png";hold=phase
        (root/"data/capture-gate.json").write_text(json.dumps({"path":target,"phase":hold}))
        pending=server.cli("session","submit",session,"--command",json.dumps({
            "command":"screenshot.capture","arguments":{"path":target}}))
        assert pending["kind"]=="pending"
        deadline=time.monotonic()+35
        while not (root/"data/capture-gate-observed.json").is_file():
            assert time.monotonic()<deadline,"Absolute original capture observer budget"
            time.sleep(0.002)
        observed=json.loads((root/"data/capture-gate-observed.json").read_text())
        assert observed["request_id"]==pending["request_id"] and observed["phase"]==hold
        # Management controls remain live even when the app's main readback
        # callback is held. It must drain this accepted capture, not replace it.
        server.cli("session","stop",session)
        assert server.cli("session","inspect",session)["state"]=="Stopping"
        (root/"data/capture-gate-release").write_bytes(b"release after management Stop\n")
        outcome=server.result(session,pending,timeout=max(0.001,deadline-time.monotonic()))
        assert outcome["kind"]=="completed" and outcome["output"]=={
            "path":target,"width":1440,"height":900,"overwritten":False},outcome
        until=time.monotonic()+10
        while True:
            detail=server.cli("session","inspect",session)
            assert detail["error"] is None,detail
            if detail["state"]=="Ended":break
            assert detail["state"]=="Stopping" and time.monotonic()<until,detail
            time.sleep(0.01)
        wait_process_gone(identity)
        assert json.loads((root/"simulation-ticks.json").read_text())==before,"No cleanup/repair ticks"
        scene(root/target)
        expected=file_snapshot(root/"captures")
        expected_names={".","healthy.png","active.png"} if phase!="symlink" else {
            ".","healthy.png","inside","inside/active.png","alias"}
        assert set(expected)==expected_names,expected.keys()
        if phase=="symlink":assert expected["alias"]==("symlink","inside")
        server.cli("server","stop");assert server.process.wait(timeout=5)==0
        owner.stack.close()
        assert file_snapshot(root/"captures")==expected,"Changed bytes/file set after actual server/app joins"
        events=[json.loads(line) for line in (root/"data/capture-events.jsonl").read_text().splitlines()]
        events=[event for event in events if event["request_id"]==pending["request_id"]]
        assert [event["phase"] for event in events]==["readback_queued","encoding","staged"]
        assert all(event["entity_bits"]==observed["entity_bits"] and event["target"]==observed["target"]
            and event["world"]==observed["world"] and event["path"]==target for event in events)
        return {"phase":phase,"validated":True,"joined":True,"pid":identity["pid"],"group":identity["group"],
            "artifacts":str(server.artifacts),"before_ticks":before,"outcome":outcome,"events":events,
            "files":{name:hashlib.sha256(entry[1]).hexdigest() for name,entry in expected.items() if entry[0]=="file"}}
    finally:owner.stack.close()


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED")=="1","Explicit real GPU permission required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    args.output.mkdir(parents=True)
    with use_products(_artifacts.load(args.products)),app_profile(headless=True):
        results=[run_variant(phase) for phase in ("readback_queued","staged","symlink")]
    (args.output/"result.json").write_text(json.dumps({"validated":True,"variants":results},indent=2)+"\n")
    print(json.dumps({"validated":True,"variants":results}))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--rendered",action="store_true")
    run(parser.parse_args())
