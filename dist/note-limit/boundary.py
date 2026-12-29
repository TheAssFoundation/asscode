import json,subprocess,sys,os
exe,src,T,label=sys.argv[1:5]
cfg=json.load(open(src)); cfg.update(store=T+'/store-'+label,audit=T+'/run/audit-'+label+'.jsonl',**({'record':sys.argv[5]} if len(sys.argv)>5 else {}))
os.makedirs(cfg['store'],exist_ok=True)
p=T+'/run/cfg-'+label+'.json'; json.dump(cfg,open(p,'w'))
pr=subprocess.Popen([exe,'_mcp',p],stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.DEVNULL,text=True)
n=0
def rpc(method,params=None,notify=False):
    global n
    m=dict(jsonrpc='2.0',method=method)
    if params is not None: m['params']=params
    if not notify: n+=1; m['id']=n
    pr.stdin.write(json.dumps(m)+'\n'); pr.stdin.flush()
    if notify: return
    while True:
        r=json.loads(pr.stdout.readline())
        if r.get('id')==n: return r
rpc('initialize',dict(protocolVersion='2024-11-05',capabilities={},clientInfo=dict(name='limit-test',version='1')))
rpc('notifications/initialized',notify=True)
print(label, exe)
tl=rpc('tools/list'); names=[t['name'] for t in tl.get('result',{}).get('tools',[])]; print('  tools offered:',len(names),[x for x in names if 'rem' in x or 'recall' in x], json.dumps(tl)[:200] if not names else '')
for size in (1000,1001,1798,1799,1800,1801):
    note=('boundary test %d ' % size); note=note+('0123456789'*200)[:size-len(note)]; assert len(note)==size
    full=rpc('tools/call',dict(name='remember',arguments=dict(note=note)))
    if 'result' not in full: print('  rpc error:',json.dumps(full)[:300]); break
    r=full['result']
    print(f'  {size:5d} characters:', 'REFUSED' if r.get('isError') else 'accepted', '|', r['content'][0]['text'][:150].replace('\n',' '))
pr.stdin.close(); pr.wait(timeout=10)
