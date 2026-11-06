import hashlib,json,os,subprocess
from pathlib import Path
root=Path.cwd();base=root/'target/headless-l2-proof';deps={}
for line in (base/'116-provider-probe-deps.jsonl').read_text().splitlines():
 d=json.loads(line)
 if d.get('reason')=='compiler-artifact':
  for p in d['filenames']:
   if p.endswith('.rlib'):deps[d['target']['name']]=p
needed=['woodpecker','serde_json','sha2','toml','serde','libc'];assert set(needed)<=deps.keys()
command=['rustc','--edition=2024','--test','--crate-name','provider_join_probe',str(base/'provider_join_probe.rs'),'-L','dependency='+str(root/'target/debug/deps'),'-o',str(base/'provider-join-probe')]
for name in needed:command+=['--extern',name+'='+deps[name]]
environment=dict(os.environ,CARGO_MANIFEST_DIR=str(root),CARGO_PKG_VERSION='0.1.0')
with (base/'provider-probe-compile-latest.log').open('w') as log:subprocess.run(command,check=True,env=environment,stdout=log,stderr=subprocess.STDOUT)
(base/'provider-probe-build.json').write_text(json.dumps({'command':command,'compile_environment':{'CARGO_MANIFEST_DIR':'<repo>','CARGO_PKG_VERSION':'0.1.0'},'original_owner_sha256':hashlib.sha256((root/'tests/rust/test_local_provider.rs').read_bytes()).hexdigest(),'binary_sha256':hashlib.sha256((base/'provider-join-probe').read_bytes()).hexdigest()},indent=2)+'\n')
