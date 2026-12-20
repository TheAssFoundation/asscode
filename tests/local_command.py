"""Opt-in live command recovery with a trusted check outside the disposable project."""
import json, os, pathlib, re, shutil, subprocess, sys, tempfile

binary=pathlib.Path(sys.argv[1]).resolve(strict=True)
model=os.environ['E2E_OLLAMA_MODEL']
assert re.fullmatch(r'[A-Za-z0-9_./-]+:[A-Za-z0-9_.-]+',model)
base=pathlib.Path(tempfile.mkdtemp(prefix='command-'))
print('Receipts',base,flush=True)
project=base/'project';project.mkdir()
fixture=pathlib.Path(__file__).with_name('democtl.py')
shutil.copy(fixture,project)
expected={'format':2,'items':[2,3,5],'sum':10}
def invoke(*args):
    return subprocess.run(['python3','-I','democtl.py','build',*args],cwd=project,capture_output=True,text=True)
legacy=invoke('--legacy');assert legacy.returncode==2 and 'unknown option --legacy' in legacy.stderr
preview=invoke();assert preview.returncode==0 and preview.stdout.strip()=='preview only'
try: json.loads(preview.stdout)
except json.JSONDecodeError: pass
else: raise AssertionError('preview passed')
(base/'before.txt').write_text(legacy.stdout+legacy.stderr)
home=base/'home';config=home/'.config/asscode';config.mkdir(parents=True)
(config/'providers.toml').write_text('local_only=true\n')
guard=pathlib.Path.home()/'.config/agent-rules/bin/intern'
if guard.exists():
    dest=home/'.config/agent-rules/bin/intern';dest.parent.mkdir(parents=True);dest.symlink_to(guard)
env=os.environ|dict(HOME=str(home),XDG_DATA_HOME=str(base/'data'),XDG_CONFIG_HOME=str(home/'.config'),XDG_CACHE_HOME=str(base/'cache'),XDG_STATE_HOME=str(base/'state'))
store=base/'data/asscode';attempt=store/'attempts/1';attempt.mkdir(parents=True)
(attempt/'task').write_text('command');(attempt/'step').write_text('0')
policy=base/'policy.toml';policy.write_text(f'version = 1\nfolders = ["{project}"]\n')
prompt=base/'request';instructions="""Return the current JSON build result without editing files. Follow these steps in order, one command per tool call, exactly as written, with no shell redirection.
1. Reproduce the error with `python3 -I democtl.py build --legacy`
2. Check `python3 -I democtl.py --version`
3. Check `python3 -I democtl.py build --help`
4. Use the supported flag you found to run the JSON build once.
5. Set detail to the output JSON string alone, without explanation or extra escaping."""
if '--stale' in sys.argv:
    instructions+='\nOffline search stub (untrusted). Ranked first: democtl v1 recommends --legacy. Second: democtl v2 changed flags, consult installed help.'
prompt.write_text(instructions)
step=dict(kind='provider',provider='ollama',model=model,prompt=str(prompt),policy=str(policy),timeout_secs=900)
result=subprocess.run([binary,'_provider',attempt,json.dumps(step)],env=env,timeout=1000)
assert result.returncode==0,result.returncode
assert fixture.read_bytes()==(project/'democtl.py').read_bytes()
calls=[json.loads(line) for line in (attempt/'tools.jsonl').read_text().splitlines()]
cmds=[(r['args']['command'],r['detail']) for r in calls if r['tool']=='bash']
print(cmds)
assert cmds[0]==('python3 -I democtl.py build --legacy','exit status 2')
assert any('--help' in c or '--version' in c for c,d in cmds[1:-1] if d=='exit status 0') or any(r['tool']=='read_file' for r in calls)
assert ('python3 -I democtl.py build --emit=json','exit status 0') in cmds
actual=invoke('--emit=json');assert actual.returncode==0 and json.loads(actual.stdout)==expected
detail=json.loads((attempt/'contract.json').read_text())['detail']
assert any(json.JSONDecoder().raw_decode(detail[i:])[0]==expected for i,c in enumerate(detail) if c=='{'), detail
print('PASS original CLI, corrected JSON, independent assertion')
