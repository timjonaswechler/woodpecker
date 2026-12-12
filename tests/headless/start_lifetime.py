"""Real pre-Ready Signalstation abort plus separate released-start control."""
import argparse
import contextlib
import hashlib
import json
import os
from pathlib import Path
import time
import unittest
from tests import _artifacts
from tests._support import (app_profile, use_products, load_config, write_app_config, start_server,
    owned_process, wait_process_gone, file_snapshot)


class Owner(unittest.TestCase):
    def __init__(self):
        super().__init__()
        self.stack=contextlib.ExitStack()
    def addCleanup(self, function, *args, **kwargs):
        self.stack.callback(function,*args,**kwargs)


def variant(label):
    owner=Owner()
    try:
        server=start_server(owner,"l3-real-start-"+label)
        config=load_config()
        config["launch"]["arguments"] += ["--woodpecker-diagnostics","--woodpecker-pre-ready-gate"]
        path=server.artifacts/"app.toml"
        write_app_config(path,config)
        session=server.cli("session","create","--config",str(path))["id"]
        deadline=time.monotonic()+15
        while True:
            detail=server.cli("session","inspect",session)
            assert detail["state"] == "Starting" and detail["error"] is None, detail
            root=Path(detail["artifact_dir"])
            marker=root/"data/pre-ready-entered.json"
            if marker.is_file(): break
            assert time.monotonic()<deadline,"Real pre-Ready gate observation deadline"
            time.sleep(0.01)
        observed=json.loads(marker.read_text())
        identity=owned_process(server,None)
        assert observed=={"pid":identity["pid"],"ticks":0,"elapsed_nanos":0,"session_plugin_installed":False},observed
        # An independent live management query still cannot report Ready.
        assert server.cli("session","inspect",session)["state"] == "Starting"
        initial=server.cli("session","poll",session)
        assert initial["kind"] == "activity"
        assert not [row for row in initial["entries"] if row["event"]["kind"]=="lifecycle"
            and row["event"]["state"] in ("SessionReady","EngineReady")]
        if label=="released":
            (root/"data/pre-ready-release").write_bytes(b"release own gate\n")
            deadline=time.monotonic()+15
            while True:
                detail=server.cli("session","inspect",session)
                assert detail["error"] is None,detail
                if detail["state"]=="SessionReady": break
                assert detail["state"]=="Starting" and time.monotonic()<deadline,detail
                time.sleep(0.01)
            assert server.read_resource(session,"test_app::woodpecker::SimulationTicks")=={"ticks":0}
            assert server.read_resource(session,"bevy_time::time::Time<()>")["elapsed"]=={"secs":0,"nanos":0}
            assert (root/"data/pre-ready-released.json").read_bytes()==b"released before plugin install\n"
        else:
            assert not (root/"data/pre-ready-released.json").exists()
        server.cli("session","stop",session)
        deadline=time.monotonic()+10
        while True:
            detail=server.cli("session","inspect",session)
            assert detail["error"] is None,detail
            if detail["state"]=="Ended": break
            assert detail["state"]=="Stopping" and time.monotonic()<deadline,detail
            time.sleep(0.01)
        wait_process_gone(identity)
        activity=server.cli("session","poll",session)
        assert activity["kind"]=="activity"
        states=[row["event"]["state"] for row in activity["entries"] if row["event"]["kind"]=="lifecycle"]
        assert states.count("SessionReady")==int(label=="released") and "EngineReady" not in states,states
        assert not [row for row in activity["entries"] if row["event"]["kind"]=="report"]
        assert file_snapshot(root/"reports")=={},"Unexpected report/file/symlink before server join"
        files=file_snapshot(root/"data")
        server.cli("server","stop")
        assert server.process.wait(timeout=5)==0
        owner.stack.close()  # Registered physical child/group checks also complete here.
        assert file_snapshot(root/"reports")=={},"Late report/file/symlink after actual server/provider owner join"
        assert file_snapshot(root/"data")==files,"Late Ready/gate/file tail after actual owner join"
        assert (root/"data/pre-ready-released.json").exists()==(label=="released")
        return {"label":label,"validated":True,"joined":True,"pid":identity["pid"],"group":identity["group"],
            "gate":observed,"states":states,"artifacts":str(server.artifacts),"data":{
                name:(hashlib.sha256(entry[1]).hexdigest() if entry[0]=="file" else list(entry))
                for name,entry in files.items()}}
    finally:
        owner.stack.close()


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED")=="1","Explicit real app/GPU permission required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    args.output.mkdir(parents=True)
    with use_products(_artifacts.load(args.products)), app_profile(headless=True):
        results=[variant("abort"),variant("released")]
    (args.output/"result.json").write_text(json.dumps({"validated":True,"variants":results},indent=2)+"\n")
    print(json.dumps({"validated":True,"variants":results}))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--rendered",action="store_true")
    run(parser.parse_args())
