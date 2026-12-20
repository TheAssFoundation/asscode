"""Exercise the compiled worker against a counting loopback fixture. No live CLI or model."""
import concurrent.futures, http.server, json, os, pathlib, re, subprocess, sys, tempfile, threading

binary = pathlib.Path(sys.argv[1] if len(sys.argv)>1 else 'target/debug/asscode').resolve(strict=True)
tag = 'test:4b'
row = dict(name=tag,model=tag,digest='a'*64)
mode = 'ok'
sends = []
arrived=threading.Event()
resume=threading.Event()

class Fixture(http.server.BaseHTTPRequestHandler):
    def log_message(self,*args): pass
    def serve(self):
        if self.headers.get('Host') != f'127.0.0.1:{self.server.server_port}' or self.headers.get('Origin'):
            return self.send_error(403)
        data = json.loads(self.rfile.read(int(self.headers.get('Content-Length','0'))) or b'{}')
        current = row.copy()
        if mode == 'changed' and sends: current['digest']='b'*64
        if mode == 'remote': current['remote_model']='cloud'
        response = {'/api/version':dict(version='fixture'),'/api/status':dict(cloud=dict(disabled=mode!='cloud')),
            '/api/tags':dict(models=[current]*(2 if mode=='duplicate' else 1)),
            '/api/show':dict(capabilities=['completion'])}.get(self.path)
        if self.path in ['/api/generate','/api/chat']:
            sends.append(self.path)
            assert data['model']==tag+':local' and not data['truncate'] and not data['shift']
            if mode=='killed':
                arrived.set();resume.wait(15);return
            if mode=='lost': return
            response = dict(done=True,done_reason='stop',model=tag)
            if self.path=='/api/generate':
                marker = re.search(r'([a-f0-9]{16})$',data['prompt']).group(1)
                response['response']=json.dumps(dict(action='answer',answer=marker))
            else:
                response['message']=dict(content=json.dumps(dict(status='done',detail='synthetic')))
            response.update({'cut':dict(done=False),'wrong':dict(model='other'),'limit':dict(done_reason='length'),
                'error':dict(error='synthetic failure'),'empty':dict(message=dict(content=''))}.get(mode,{}))
        if response is None: return self.send_error(404)
        payload=json.dumps(response).encode()+b'\n'
        self.send_response(302 if mode=='redirect' else 200)
        self.send_header('Content-Length',str(len(payload))); self.end_headers(); self.wfile.write(payload)
    do_POST=do_GET=serve

with tempfile.TemporaryDirectory() as root, http.server.HTTPServer(('127.0.0.1',0),Fixture) as server:
    threading.Thread(target=server.serve_forever,daemon=True).start()
    home=pathlib.Path(root);cfg=home/'.config/asscode';cfg.mkdir(parents=True)
    (cfg/'providers.toml').write_text(f'local_only=true\nollama_url="http://127.0.0.1:{server.server_port}"\n')
    env=dict(HOME=root,PATH='/usr/bin',XDG_DATA_HOME=root+'/data')
    def run(*args):return subprocess.run([binary,*args],capture_output=True,env=env,timeout=30)
    for mode in ['ok','redirect','cloud','duplicate','remote','wrong','cut','error','limit','changed']:
        sends.clear();result=run('local-check',tag,'--test')
        assert (result.returncode==0)==(mode=='ok'),(mode,result.stderr)
        assert len(sends)==int(mode not in ['redirect','cloud','duplicate','remote']),mode
    mode='ok';sends.clear();assert run('local-check',tag).returncode==0 and not sends
    prompt=home/'task.txt';prompt.write_text('Answer once')
    step=json.dumps(dict(kind='provider',provider='ollama',model='one|'+tag,prompt=str(prompt),timeout_secs=60,reviewer='claude'))
    def worker(i):
        attempt=home/mode/'attempts'/str(i);attempt.mkdir(parents=True)
        (attempt/'task').write_text('single');(attempt/'step').write_text('0')
        return run('_provider',attempt,step).returncode
    for mode in ['ok','cut','wrong','lost','limit','error','empty','changed','cloud']:
        sends.clear()
        with concurrent.futures.ThreadPoolExecutor(3) as pool: outcomes=list(pool.map(worker,range(3)))
        assert worker(4)!=0
        assert sends==(['/api/chat'] if mode!='cloud' else []),(mode,sends,outcomes)
        assert outcomes.count(0)==int(mode=='ok'),(mode,outcomes)
        assert len(list((home/mode).glob('attempts/*/local-1.complete.json')))==int(mode=='ok')
        assert not list((home/mode).glob('attempts/*/reviewing'))
    mode='killed';sends.clear()
    attempt=home/mode/'attempts/0';attempt.mkdir(parents=True)
    (attempt/'task').write_text('single');(attempt/'step').write_text('0')
    with subprocess.Popen([binary,'_provider',attempt,step],env=env) as child:
        try:
            assert arrived.wait(10)
            child.terminate();assert child.wait(timeout=5)<0
        finally:resume.set()
    assert worker(1)!=0 and sends==['/api/chat']
    assert not list(attempt.glob('*.complete.json'))
    guard=home/'.config/agent-rules/bin/intern';guard.parent.mkdir(parents=True)
    guard.write_text('#!/bin/sh\necho attempted >> "$HOME/guard.log"\nexit 3\n');guard.chmod(0o700)
    mode='busy';sends.clear()
    assert worker(1)!=0 and not (home/'guard.log').exists()
    # Admission on the fixed guard origin gets a separate test. No guarded call may use this alternate port.
    assert not sends
    helper=pathlib.Path(__file__).resolve().parents[1]/'usage-meter/package/contents/helper/usage_meter_helper.py'
    state=json.loads(subprocess.check_output([sys.executable,helper,'--once','--no-gpu','--live-limits'],env=env,timeout=10))
    assert not state['live_limits'] and not state['ai']['tools']
    server.shutdown()
    print('PASS 10 schema cases, metadata only and 9 worker races with restart, killed worker, guard origin and local meter')

if '--desktop' in sys.argv:
    with tempfile.TemporaryDirectory() as temp:
        home=pathlib.Path(temp);cfg=home/'.config/asscode';cfg.mkdir(parents=True)
        (cfg/'providers.toml').write_text('local_only=true\n')
        for name in ['codex','claude']:
            stub=home/name
            stub.write_text('#!/bin/sh\necho attempted >> "$HOME/contact"\nexit 1\n')
            stub.chmod(0o700)
        env=dict(HOME=temp,PATH=temp+':/usr/bin',XDG_CONFIG_HOME=str(home/'.config'),XDG_DATA_HOME=temp+'/data',
                 DISPLAY=os.environ['DISPLAY'],XAUTHORITY=os.environ['XAUTHORITY'],GTK_A11Y='none',GSK_RENDERER='cairo',
                 GSETTINGS_BACKEND='memory',ASSCODE_DESKTOP_NO_AUTOSTART='1')
        shot=home/'preview.png'
        subprocess.run([binary.with_name('asscode-desktop'),'--store',home/'store','--preview',shot],env=env,check=True,timeout=30)
        assert shot.stat().st_size>0 and not (home/'contact').exists()
        print('PASS local-only GTK startup without hosted login calls')
