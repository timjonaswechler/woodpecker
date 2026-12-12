#!/usr/bin/env python3
"""Current negative-only CLI/P19 regression. Never invoke the canonical positive67 plan."""
import argparse,hashlib,json,os,signal,subprocess
from pathlib import Path

def sha(p):return hashlib.sha256(Path(p).read_bytes()).hexdigest()
def main(binary,native,p19,output,binding,native_binding):
    output=Path(output).resolve();output.mkdir(parents=True,exist_ok=False)
    source=json.loads(Path(binding).read_bytes());nb=json.loads(Path(native_binding).read_bytes())
    assert sha(binary)==source['binaries']['test_zoo']['sha256']
    assert sha(native)==nb['binaries']['test_zoo']['sha256']
    assert sha(p19)==source['binaries']['zoo_p19_probe']['sha256']
    for name,v in source['source'].items():assert sha(Path.cwd()/name)==v['sha256'],name
    existing=output/'existing';existing.mkdir();(existing/'sentinel').write_bytes(b'keep existing')
    (output/'link').symlink_to(existing,target_is_directory=True)
    cases=[
      ('default-headless-build',binary,[],2,'zoo_invalid_build',{}),
      ('unknown',binary,['--bad-zoo'],2,'zoo_invalid_arguments',{}),
      ('missing-root',binary,['--zoo-headless-export'],2,'zoo_invalid_arguments',{}),
      ('conflict',binary,['--zoo-native-viewer','--zoo-headless-export',str(output/'conflict')],2,'zoo_invalid_arguments',{}),
      ('relative',binary,['--zoo-headless-export','relative'],2,'zoo_invalid_root',{}),
      ('existing',binary,['--zoo-headless-export',str(existing)],2,'zoo_invalid_root',{}),
      ('symlink',binary,['--zoo-headless-export',str(output/'link')],2,'zoo_invalid_root',{}),
      ('unknown-adapter',binary,['--zoo-headless-export',str(output/'unknown-adapter'),'--zoo-adapter','not an installed adapter'],1,'zoo_adapter_unavailable',{}),
      ('wrong-class',binary,['--zoo-headless-export',str(output/'wrong-class'),'--zoo-device-type','discrete_gpu'],1,'zoo_adapter_unavailable',{}),
      ('override',binary,['--zoo-headless-export',str(output/'override')],2,'zoo_render_override',{'WGPU_ADAPTER_NAME':'not the requested name'}),
      ('native-reject',native,['--zoo-headless-export',str(output/'native-reject')],2,'zoo_invalid_build',{}),
      ('actual-same-class-p19',p19,[],2,None,{})]
    results={}
    for name,exe,args,code,error,overrides in cases:
        cmd=[str(Path(exe).resolve()),*args]
        (output/(name+'-before.json')).write_text(json.dumps({'command':cmd,'binary':sha(exe),'binding':sha(binding),'test':sha(__file__),'overrides':overrides},indent=2)+'\n')
        p=subprocess.Popen(cmd,stdout=subprocess.PIPE,stderr=subprocess.PIPE,env={**os.environ,**overrides},start_new_session=True)
        forced=False
        try:out,err=p.communicate(timeout=40)
        except subprocess.TimeoutExpired:
            forced=True;os.killpg(p.pid,signal.SIGKILL);out,err=p.communicate(timeout=5)
        (output/(name+'-stdout.log')).write_bytes(out);(output/(name+'-stderr.log')).write_bytes(err)
        docs=[json.loads(x)for x in out.splitlines()if x.startswith(b'{')];report=docs[-1]if docs else {}
        actual=(report.get('error')or{}).get('code')
        try:os.killpg(p.pid,0);group_absent=False
        except ProcessLookupError:group_absent=True
        passed=p.returncode==code and actual==error and not forced and group_absent
        if name=='actual-same-class-p19':passed=passed and report.get('same_class_wrong_name_rejected')=='zoo_adapter_mismatch'
        if any(x.get('zoo_control')=='stage'for x in docs):passed=False
        results[name]={'passed':passed,'exit':p.returncode,'report':report,'waited':True,'group_absent':group_absent,'forced':forced}
    assert (existing/'sentinel').read_bytes()==b'keep existing'
    (output/'results.json').write_text(json.dumps(results,indent=2)+'\n')
    print(json.dumps({k:v['passed']for k,v in results.items()}))
    return 0 if all(v['passed']for v in results.values())else 1
if __name__=='__main__':
    p=argparse.ArgumentParser()
    for key in ['binary','native','p19','output','binding','native-binding']:p.add_argument('--'+key,required=True)
    a=p.parse_args();raise SystemExit(main(a.binary,a.native,a.p19,a.output,a.binding,a.native_binding))
