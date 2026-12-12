#!/usr/bin/env python3
"""Bound small production-plan checks; no full plan, native start or pixel scoring."""
import argparse,hashlib,json,os,signal,subprocess,time
from pathlib import Path

def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def execute(binary,binding,output,case="positive",shots=None):
    shots=shots or [20,23]
    names_by_plan={(20,23):["05-scanner-front.png","05-scanner-used.png"],(23,20):["05-scanner-used.png","05-scanner-front.png"],(50,65,66):["11-cell-assembly-front.png","overview-ready.png","overview-used.png"]}
    expected_names=names_by_plan[tuple(shots)]
    output=Path(output).resolve();output.mkdir(parents=True,exist_ok=False)
    root=output/"export"; sentinel=output/"outside-sentinel";sentinel.write_bytes(b"outside unchanged\n")
    manifest=json.loads(Path(binding).read_text())
    for n,v in manifest["source"].items():assert sha(Path.cwd()/n)==v["sha256"],f"input drift {n}"
    assert sha(binary)==manifest["binaries"]["zoo_shots_probe"]["sha256"]
    command=[str(Path(binary).resolve()),"--zoo-headless-export",str(root),"--shots",",".join(map(str,shots))]
    if case!="positive":command+=["--fault",case]
    before={"render_environment":{k:{"sha256":hashlib.sha256(v.encode()).hexdigest(),"nonempty":bool(v)} for k,v in os.environ.items() if k.startswith("WGPU_")},"binary":sha(binary),"binding":str(Path(binding).resolve()),"binding_sha256":sha(binding),"command":command,"started_monotonic_ns":time.monotonic_ns(),"test_source":sha(__file__)}
    (output/"before.json").write_text(json.dumps(before,indent=2)+"\n")
    p=subprocess.Popen(command,stdout=subprocess.PIPE,stderr=subprocess.PIPE,start_new_session=True)
    forced=False
    try:out,err=p.communicate(timeout=75)
    except subprocess.TimeoutExpired as e:
        forced=True
        partial=e.output or b""
        for line in partial.splitlines():
            try:
                v=json.loads(line)
                if v.get("zoo_control")=="worker_spawned":os.killpg(v["data"]["pid"],signal.SIGKILL)
            except (ValueError,ProcessLookupError):pass
        os.killpg(p.pid,signal.SIGKILL);out,err=p.communicate(timeout=5)
    (output/"stdout.log").write_bytes(out);(output/"stderr.log").write_bytes(err)
    reports=[json.loads(line) for line in out.splitlines() if line.startswith(b'{"') and b'"zoo_result":true' in line]
    report=reports[-1] if reports else {}
    errors=[]
    try:os.killpg(p.pid,0);supervisor_group_absent=False
    except ProcessLookupError:supervisor_group_absent=True
    if not supervisor_group_absent:errors.append("supervisor process group remains after wait")
    if forced:errors.append("outer observer forced process")
    if sentinel.read_bytes()!=b"outside unchanged\n":errors.append("outside sentinel changed")
    outer=report.get("outer",{})
    if not all(outer.get(k) for k in ["process_joined","pipes_joined","group_absent"]):errors.append("physical joins absent")
    if case=="positive":
        if p.returncode!=2 or report.get("published_outputs")!=len(shots) or report.get("export_status")!="partial":errors.append("production partial result missing")
        if sorted(x.name for x in root.iterdir())!=sorted(expected_names+["export.json","tmp"]):errors.append("exact production output set missing")
        if not outer.get("postjoin",{}).get("valid"):errors.append("postjoin validation missing")
        if outer.get("forced"):errors.append("positive run forced")
    if not outer.get("forced") and outer.get("cleanup_deadline_ns") and outer.get("joined_ns",0)>outer["cleanup_deadline_ns"]:errors.append("physical join exceeded shared10s deadline")
    if case=="positive" or case in ["image-delay","font-delay","shader-delay","pbr-delay"]:
        accepted=report.get("accepted",[])
        if len(accepted)!=len(shots):errors.append("accepted records missing")
        runs={r.get("token",{}).get("run") for r in accepted};worlds={r.get("token",{}).get("world") for r in accepted}
        if len(runs)!=1 or len(worlds)!=1:errors.append("run/world changed inside production plan")
        for i,r in enumerate(accepted):
            token=r.get("token",{});proof=r.get("frame")or{};frames=proof.get("prepared_iterations",[])
            if token.get("shot",{}).get("index")!=shots[i] or r.get("ack",{}).get("filename")!=expected_names[i]:errors.append("shot/file acknowledgment mismatch")
            if len(frames)!=2 or frames[1]!=frames[0]+1:errors.append("not two consecutive prepared render iterations")
            for key in ["copy_after_all_views_and_submit","gpu_completed","mapped_scope_ended","unmapped"]:
                if proof.get(key) is not True:errors.append(f"physical frame proof missing {key}")
            if not 0<=r.get("published_ns",0)-r.get("origin_ns",0)<30_000_000_000:errors.append("publication not timely on original clock")
            if not token.get("prepared_assets") or not token.get("target_gpu"):errors.append("physical GPU versions missing")
        if report.get("cleanup",{}).get("process_join")!="external":errors.append("app claimed its future process join")
        if not all(report.get("cleanup",{}).get(k) for k in ["writer_joined","readback_scopes_ended","app_dropped"]):errors.append("owned physical cleanup incomplete")
        meta=json.loads((root/"export.json").read_bytes())
        if meta.get("accepted")!=accepted or meta.get("expected_outputs")!=67:errors.append("manifest records inconsistent")
    if case!="positive":
        expected={
          "stale":("zoo_capture_correlation",1),"foreign":("zoo_capture_correlation",0),"duplicate":("zoo_capture_correlation",0),
          "state":("zoo_state_mismatch",0),"viewport":("zoo_camera_mismatch",0),"target":("zoo_target_mismatch",0),"allocation":("zoo_target_mismatch",0),
          "image-delay":(None,2),"font-delay":(None,2),"shader-delay":(None,2),
          "image-missing":("zoo_asset_failed",0),"font-missing":("zoo_asset_failed",0),"shader-error":("zoo_pipeline_failed",0),"pbr-delay":(None,2),"pbr-permanent":("zoo_capture_timeout",0),"pbr-error":("zoo_pipeline_failed",0),
          "blocked-stage":("zoo_cancelled",0),"tmp-swap":("zoo_publication_io",0),"root-swap":("zoo_publication_io",0),"destination":("zoo_publication_io",0),"path":("zoo_capture_correlation",0),"stage-io":("zoo_publication_io",0),"encode":("zoo_encode_failed",0),
          "late":("zoo_capture_timeout",0),"cancel-staged":("zoo_cancelled",0),"device-map":("zoo_device_lost",0),"device-staged":("zoo_device_lost",0),
          "fatal-after-publish":("zoo_cancelled",1),"render-panic":("zoo_render_panicked",0),"writer-panic":("zoo_writer_panicked",0),"blocked-tail":(None,2),"cancel-readback":("zoo_cancelled",0),"signal-int":("zoo_cancelled",0),"signal-term":("zoo_cancelled",0)}
        code,count=expected[case]
        actual=(report.get("error") or {}).get("code")
        if actual!=code:errors.append(f"primary {actual}, expected {code}")
        if report.get("published_outputs")!=count:errors.append(f"published count {report.get('published_outputs')}, expected {count}")
        if case in ["blocked-tail","blocked-stage"]:
            if p.returncode!=1 or not outer.get("forced"):errors.append("blocked TLS was not a forced failure")
        else:
            wanted=2 if code is None else (143 if case=="signal-term" else 130) if code=="zoo_cancelled" else 1
            if p.returncode!=wanted:errors.append(f"exit {p.returncode}, expected {wanted}")
            if outer.get("forced"):errors.append("unexpected forced cleanup")
        if case in ["tmp-swap","root-swap"]:
            expected=b"foreign tmp" if case=="tmp-swap" else b"foreign root"
            if (root/"tmp/sentinel").read_bytes()!=expected:errors.append("substituted tree sentinel changed")
            if not report.get("cleanup",{}).get("error") or not outer.get("error"):errors.append("identity swap cleanup was not rejected")
        elif root.exists() and list((root/"tmp").iterdir()):errors.append("postjoin temp leak")
        if case=="blocked-stage" and not outer.get("postjoin",{}).get("own_stages_removed_after_forced_join"):errors.append("owned forced stage was not identity-cleaned after join")
        if case=="destination" and (root/"05-scanner-front.png").read_bytes()!=b"foreign sentinel":errors.append("foreign destination changed")
        if code is None and case!="blocked-tail":
            if report.get("export_status")!="partial" or not outer.get("postjoin",{}).get("valid"):errors.append("delayed production plan incomplete")
    lines=[json.loads(line) for line in out.splitlines() if line.startswith(b'{"')]
    closing=next((i for i,v in enumerate(lines) if v.get("zoo_control")=="closing"),None)
    if closing is not None and any(v.get("zoo_control")=="shot_started" for v in lines[closing+1:]):errors.append("new generation after terminal")
    fixture_files={str(f.relative_to(output)):{"bytes":f.stat().st_size,"sha256":sha(f)} for f in output.rglob("*") if f.is_file() and f.name not in ["stdout.log","stderr.log","before.json"]}
    record={"supervisor_group_absent":supervisor_group_absent,"postjoin_fixture_files":fixture_files,"exit":p.returncode,"pid":p.pid,"waited":p.returncode is not None,"observer_forced":forced,"report":report,"errors":errors,"passed":not errors}
    (output/"result.json").write_text(json.dumps(record,indent=2)+"\n")
    return record

if __name__=="__main__":
    a=argparse.ArgumentParser();a.add_argument("--binary",required=True);a.add_argument("--binding",required=True);a.add_argument("--output",required=True);a.add_argument("--case",default="positive");a.add_argument("--shots",default="20,23");v=a.parse_args()
    r=execute(v.binary,v.binding,v.output,v.case,[int(s) for s in v.shots.split(",")]);print(json.dumps({"passed":r["passed"],"exit":r["exit"],"errors":r["errors"]}));raise SystemExit(0 if r["passed"] else 1)
