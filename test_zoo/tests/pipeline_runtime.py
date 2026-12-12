#!/usr/bin/env python3
"""Actual C2 GPU runs, independently assert the fixed original Scanner phase recipe."""
import argparse,collections,json
from pathlib import Path
import production_runtime

def short(v):return v.rsplit('::',1)[-1]
def multiset(v):return collections.Counter(json.dumps(x,sort_keys=True)for x in v)
def check_recipe(record):
    token=record['token'];recipe=token['prepared_assets']['graphics_recipe'];views=recipe['views'];proofs=record['frame']['graphics_iterations']
    assert len(proofs)==2 and [p['iteration']for p in proofs]==record['frame']['prepared_iterations']
    # Original cameras: Orbit3, UI4, four directional cascades, UI subviews(1).
    assert sorted((v.get('order'),v['kind'])for v in views if 'order'in v)==[(3,'pbr'),(4,'ui')]
    shadow=[v for v in views if v['kind']=='shadow'];assert len(shadow)==4
    assert {int(v['view_key'].split('subview_index: ')[1].split(' ')[0])for v in shadow}=={0,1,2,3}
    assert sorted(v['parent_order']for v in views if v['kind']=='ui_subview')==[3,4]
    pbr=next(v['view_key']for v in views if v.get('order')==3)
    ui=next(v['view_key']for v in views if v.get('parent_order')==4)
    assert {short(x)for v in views if v.get('order')==3 for x in v['phases']}=={'Opaque3d','AlphaMask3d','Transparent3d','Transmissive3d'}
    batches=recipe['batches'];sorted_draws=recipe['sorted_dispatches'];pipelines=recipe['pipelines']
    opaque=[b for b in batches if short(b['phase'])=='Opaque3d'];shadows=[b for b in batches if short(b['phase'])=='Shadow']
    assert len(opaque)==2 and {b['view_key']for b in opaque}=={pbr}
    assert len({b['pipeline']for b in opaque})==2
    assert sorted('VERTEX_UVS_A'in pipelines[b['pipeline']]['vertex_defs']for b in opaque)==[False,True]
    assert all('TONEMAP_IN_SHADER'in pipelines[b['pipeline']]['fragment_defs']and 'TONEMAP_METHOD_ACES_FITTED'in pipelines[b['pipeline']]['fragment_defs']for b in opaque)
    assert len(shadows)==2 and len({b['pipeline']for b in shadows})==2
    assert len({b['view_key']for b in shadows})==1
    assert sorted('VERTEX_UVS_A'in pipelines[b['pipeline']]['vertex_defs']for b in shadows)==[False,True]
    assert not any(short(b['phase'])=='AlphaMask3d'for b in batches)
    assert collections.Counter(short(s['phase'])for s in sorted_draws)=={'Transparent3d':1,'TransparentUi':2}
    assert {s['view_key']for s in sorted_draws if short(s['phase'])=='TransparentUi'}=={ui}
    assert {b['pipeline']for b in batches}|{s['pipeline']for s in sorted_draws}==set(pipelines)
    for m in recipe['visible_members']:
        if m['batch_key'] is not None:assert any(all(m[k]==b[k]for k in ['view_key','phase','batch_key','pipeline'])for b in batches)
    for p in proofs:
        assert p['recipe']==recipe
        a=p['attempts'];s=p['successes'];assert multiset(a)==multiset(s)
        for b in batches:
            actual=[x for x in a if all(x[k]==b[k]for k in ['view_key','phase','batch_key','pipeline','draw_function'])]
            assert len(actual)==b['dispatches']
        # Render-only UI entity slots may recycle, but their actual invocation
        # identity must match its success in EACH iteration, never across frames.
        expected=collections.Counter(json.dumps(x,sort_keys=True)for x in sorted_draws)
        actual=[]
        for x in a:
            if short(x['phase'])in ['Transparent3d','TransparentUi']:
                v=dict(x);v.pop('render_entity');actual.append(v)
        assert multiset(actual)==expected
    return recipe

def execute(binary,binding,output,case):
    before=Path(output).parent/(Path(output).name+'-pipeline-before.json');before.parent.mkdir(parents=True,exist_ok=True)
    before.write_text(json.dumps({'test_source':production_runtime.sha(__file__),'production_test_source':production_runtime.sha(production_runtime.__file__),'binding_sha256':production_runtime.sha(binding),'case':case,'output':str(output)},indent=2)+'\n')
    r=production_runtime.execute(binary,binding,output,case)
    errors=list(r['errors']);trace=[json.loads(l)for l in (Path(output)/'stdout.log').read_text().splitlines()if l.startswith('{')]
    try:
        for a in r['report'].get('accepted',[]):check_recipe(a)
        pending=[(i,v['data'])for i,v in enumerate(trace)if v.get('zoo_control')=='pbr_pending']
        if case.startswith('pbr-'):
            assert pending and any('ShaderNotLoaded'in p['state']for _,p in pending)
            armed=next(v['data']for v in trace if v.get('zoo_control')=='pbr_armed');held=armed['held']
            assert 'VERTEX_UVS'not in armed['shader_defs']
            for _,p in pending:
                assert not p['bound']and not p['copied']
                marks=p['other_original_draws'];assert all(any(short(x['phase'])==name for x in marks)for name in ['Opaque3d','Shadow','Transparent3d','ui'])
                assert not any(x['pipeline']==held for x in marks)
                assert any('VERTEX_UVS_A'in x.get('shader_defs','')for x in marks if short(x['phase'])=='Opaque3d')
            released=next((i for i,v in enumerate(trace)if v.get('zoo_control')=='pbr_released'),None)
            events=[i for i,v in enumerate(trace)if v.get('zoo_control')in ['frame_prepared','readback','published']]
            if case=='pbr-delay':
                assert released is not None and all(i>released for i in events)
                prepared=next(i for i,v in enumerate(trace)if v.get('zoo_control')=='pbr_prepared')
                assert prepared>released
                first=r['report']['accepted'][0];g=check_recipe(first)
                assert held in g['pipelines']and any(b['pipeline']==held and short(b['phase'])=='Opaque3d'for b in g['batches'])
                assert first['frame']['prepared_iterations'][0]>=trace[prepared]['data']['iteration']
            elif case=='pbr-error':assert released is not None and not events and not r['report']['accepted']
            else:assert released is None and not events and not r['report']['accepted']
        o=r['report']['outer'];assert o['joined_ns']<=o['cleanup_deadline_ns']
    except (AssertionError,KeyError,StopIteration,TypeError)as e:
        import traceback
        errors.append('complete graphics/actual-pipeline assertion: '+traceback.format_exc())
    r['errors']=errors;r['passed']=not errors
    (Path(output)/'pipeline-result.json').write_text(json.dumps(r,indent=2)+'\n')
    return r
if __name__=='__main__':
    a=argparse.ArgumentParser()
    for key in ['binary','binding','output']:a.add_argument('--'+key,required=True)
    a.add_argument('--case',default='pbr-delay');v=a.parse_args();r=execute(v.binary,v.binding,v.output,v.case)
    print(json.dumps({'passed':r['passed'],'exit':r['exit'],'errors':r['errors']}));raise SystemExit(0 if r['passed']else 1)
