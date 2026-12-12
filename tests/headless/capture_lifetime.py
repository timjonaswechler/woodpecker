"""Actual correlated capture/readback/encoder/owner terminal combinations; no builds."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
from tests import _artifacts
from tests._support import ROOT, app_profile, use_products, load_config, write_app_config, force_owned_tree, file_snapshot
sys.path.insert(0,str(ROOT/"examples"))
from performance import scene

MODES=("capture-stop","capture-shutdown","capture-pending-drop","capture-drop",
    "capture-deadline","capture-fatal","capture-io","capture-queue")


def run(args):
    assert args.rendered and os.environ.get("WOODPECKER_TEST_RENDERED")=="1","Explicit real Metal permission required"
    assert args.output.is_absolute() and not args.output.exists() and not args.output.is_symlink()
    app=_artifacts.load(args.products); sdk=_artifacts.load(args.sdk_products)
    assert json.loads(args.products.read_text())["app_build"]=={"mode":"headless","features":["automation"]}
    assert json.loads(args.sdk_products.read_text())["probe_build"]["renderer_free"] is True
    args.output.mkdir(parents=True)
    with use_products({**app,**sdk}),app_profile(headless=True):
        config=args.output/"app.toml";write_app_config(config,load_config())
        command=[str(sdk["bin:headless-l3-sdk"]),str(config),str(args.output/"run"),args.mode]
        (args.output/"launch.json").write_text(json.dumps({"command":command,"manifests":{
            str(path):hashlib.sha256(path.read_bytes()).hexdigest() for path in (args.products,args.sdk_products)}},indent=2)+"\n")
        with (args.output/"stdout.log").open("wb") as stdout,(args.output/"stderr.log").open("wb") as stderr:
            process=subprocess.Popen(command,cwd=ROOT,stdout=stdout,stderr=stderr,start_new_session=True)
            try: code=process.wait(timeout=180)
            except subprocess.TimeoutExpired:
                forced=force_owned_tree(process)
                (args.output/"forced-failure.json").write_text(json.dumps(forced,indent=2)+"\n")
                raise AssertionError("Unconfirmed capture proof; forced own harness cleanup is failure")
        assert code==0,f"SDK capture probe failed with {code}; see {args.output}"
        try:os.killpg(process.pid,0)
        except ProcessLookupError:pass
        else:raise AssertionError("Unjoined SDK owner process group")
        result=json.loads((args.output/"run/sdk-result.json").read_text())
        assert result["validated"] and result["joined"] and result["mode"]==args.mode
        root=args.output/"run/session/captures"
        expected={"healthy.png","active.png"}
        if args.mode=="capture-queue":expected.add("queued.png")
        actual={path.name for path in root.iterdir()}
        if args.mode=="capture-drop":assert actual in ({"healthy.png"},expected),actual
        else:assert actual==expected,(actual,expected)
        files={}
        for path in root.iterdir():
            assert not path.is_symlink()
            if path.name=="active.png" and args.mode in ("capture-fatal","capture-deadline"):
                assert path.read_bytes()==b"owned previous final"
            elif path.name=="active.png" and args.mode=="capture-io":
                assert {p.name for p in path.iterdir()}=={"sentinel"}
                assert (path/"sentinel").read_bytes()==b"own directory sentinel"
            else:
                assert path.is_file();scene(path)
            if path.is_file():files[path.name]=hashlib.sha256(path.read_bytes()).hexdigest()
        staged=args.output/"run/staged-observed.png"
        if staged.exists():
            scene(staged)  # Witness copy from a real synced temp, NOT product publication.
            result["staged_witness_sha256"]=hashlib.sha256(staged.read_bytes()).hexdigest()
        final=file_snapshot(root)
        assert not any(name.endswith(".tmp") for name in final)
        result.update(final_owner_joined=True,files=files)
        (args.output/"result.json").write_text(json.dumps(result,indent=2)+"\n")
        print(json.dumps({key:value for key,value in result.items() if key not in ("capabilities","events","queued_events")}))


if __name__=="__main__":
    parser=argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--products",type=Path,required=True)
    parser.add_argument("--sdk-products",type=Path,required=True)
    parser.add_argument("--output",type=Path,required=True)
    parser.add_argument("--mode",choices=MODES,required=True)
    parser.add_argument("--rendered",action="store_true")
    run(parser.parse_args())
