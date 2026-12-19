"""Independent alternating launch series using two previously staged builds."""
from pathlib import Path
import json,hashlib,time,uuid,subprocess,statistics,sys
root=Path(__file__).resolve().parents[1]
tag=sys.argv[1]
assert tag.isalnum()
art=root/'artifacts'
old,new=[json.loads((art/(key+'-cache.json')).read_text(encoding='utf8')) for key in (tag+'Base',tag)]
assert old['media']==new['media']
media=Path(new['media'])
assert media.resolve().parent.parent==root/'target' and media.parent.name.startswith('cache-series-')
task=root/'target'/('recheck-owned-'+uuid.uuid4().hex)
task.mkdir()
runs=[]
for i in range(12):
    for version in (['base','new'] if i%2==0 else ['new','base']):
        record=old if version=='base' else new
        exe=Path(record['task'])/'application/media-browser.exe'
        assert exe.resolve().parents[2]==root/'target' and hashlib.sha256(exe.read_bytes()).hexdigest()==record['exe_sha256']
        data=task/(version+str(i))
        data.mkdir()
        for phase in ('cold','warm'):
            metrics=data/(phase+'.json')
            subprocess.run([exe,'--open',media,'--data-dir',data,'--instance-scope',task.name,'--load-metrics',metrics,'--quit-after','2150'],cwd=task,timeout=40,check=True)
            rows=json.loads(metrics.read_text(encoding='utf8'))['rows']
            assert all(not r['failures'] for r in rows)
            ready=next(r for r in rows if r['visible_cards']==16 and r['visible_clear_ready']>=16 and not r['visible_pending_geometry'] and r['scan_complete'])
            stats=rows[-1]['thumbnail_pipeline']
            first=next(r['elapsed_ms'] for r in rows if r['visible_ready'])
            runs.append(dict(version=version,phase=phase,i=i,first=first,clear=ready['elapsed_ms'],start=rows[0]['elapsed_ms'],from_first_callback=ready['elapsed_ms']-rows[0]['elapsed_ms'],worker_ms=stats['cache_hit_ms']+stats['decode_ms'],hits=stats['cache_hits'],decodes=stats['decodes']))
            result=dict(exe_sha256=new['exe_sha256'],baseline_sha256=old['exe_sha256'],task=str(task),runs=runs)
            for p in ['cold','warm']:
                for v in ['base','new']:
                    a=[r for r in runs if r['phase']==p and r['version']==v]
                    if a: result[p+'_'+v]={k:round(statistics.median(r[k] for r in a),3) for k in runs[0] if k not in ['version','phase','i']}
            (art/(tag+'-recheck.json')).write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
    print(i,flush=True)
print({k:v for k,v in result.items() if isinstance(v,dict)})

