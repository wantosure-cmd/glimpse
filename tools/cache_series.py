"""Paired cold/warm native runs on a shared generated fixture. OS cache uncontrolled."""
from pathlib import Path
import hashlib, json, subprocess, sys, time, uuid, statistics, psutil
from run_video_switch_smoke import stage_application
root=Path(__file__).resolve().parents[1]
tag=sys.argv[1]
assert tag.isalnum()
task=root/'target'/('cache-series-'+uuid.uuid4().hex)
task.mkdir()
exe,_,_,_=stage_application(Path(sys.argv[2]).resolve(strict=True),task)
media=task/'media'
if len(sys.argv)>3:
    media=Path(json.loads((root/'artifacts'/(sys.argv[3]+'-cache.json')).read_text(encoding='utf8'))['media'])
    assert media.resolve().parent.parent==root/'target' and media.parent.name.startswith('cache-series-')
else:
    media.mkdir()
    subprocess.run([root/'vendor/runtime/ffmpeg.exe','-v','error','-f','lavfi','-i','testsrc2=size=1536x1024:rate=12,noise=alls=10:allf=t+u:all_seed=151','-frames:v','36','-q:v','2',media/'%03d.jpg'],check=True,creationflags=subprocess.CREATE_NO_WINDOW)
assert len(list(media.glob('*.jpg')))==36
def stream(tag,task,exe):
    result=dict(exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),task=str(task),media=str(media),rows=[])
    for i in range(5):
        data=task/str(i)
        data.mkdir()
        for phase in ('cold','warm'):
            metrics=data/(phase+'.json')
            proc=subprocess.Popen([exe,'--open',media,'--data-dir',data,'--instance-scope',task.name,'--load-metrics',metrics,'--quit-after','4500'],cwd=task)
            p=psutil.Process(proc.pid)
            start=time.monotonic()
            samples=[]
            while proc.poll() is None:
                try:
                    m=p.memory_info()
                    samples.append((time.monotonic()-start,m.rss,m.private))
                except psutil.NoSuchProcess: break
                assert time.monotonic()-start<45
                time.sleep(.025)
            assert proc.wait()==0
            raw=json.loads(metrics.read_text(encoding='utf8'))['rows']
            assert raw and all(r['failures']==0 for r in raw)
            thumbs=list((data/'thumbnails').glob('*.png'))
            first=lambda fn:next((r['elapsed_ms'] for r in raw if fn(r)),None)
            row=dict(phase=phase,run=i,first=first(lambda r:r['visible_ready']>0),clear=first(lambda r:r['visible_cards']>0 and r['visible_clear_ready']>=r['visible_cards'] and r['visible_pending_geometry']==0 and r['scan_complete']),cards=raw[-1]['visible_cards'],peak=max(s[1] for s in samples)/2**20,steady=statistics.median(s[1] for s in samples if 3<=s[0]<=4)/2**20,private=max(s[2] for s in samples)/2**20,png=len(thumbs),size=sum(f.stat().st_size for f in thumbs),total=sum(f.stat().st_size for f in data.rglob('*') if f.is_file() and (f.parent.name=='thumbnails' or f.name.startswith('index.sqlite'))))
            result['rows'].append(row)
            print(row,flush=True)
            (root/'artifacts'/(tag+'-cache.json')).write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
    

        yield
runs=[stream(tag,task,exe)]
if len(sys.argv)>4:
    comparison=root/'target'/('cache-series-'+uuid.uuid4().hex)
    comparison.mkdir()
    other,_,_,_=stage_application(Path(sys.argv[4]).resolve(strict=True),comparison)
    runs.append(stream(tag+'Base',comparison,other))
for i in range(5):
    for series in runs[::1 if i%2==0 else -1]:
        next(series)
