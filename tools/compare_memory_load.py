"""Alternate two local portable builds. Read only generated fixtures; isolate each cache."""
from pathlib import Path
import hashlib, json, subprocess, time, uuid, sys, shutil
import psutil
root = Path(__file__).resolve().parents[1]
base = root/'target'/('comparison-'+uuid.uuid4().hex)
base.mkdir()
report = root/'artifacts'/('comparison-'+base.name[-10:]+'.json')
print(report, flush=True)
def digest(f):
    return hashlib.sha256(f.read_bytes()).hexdigest()
def run(folder, count, pair, version, phase, ms):
    exe = root/'dist'/version/'media-browser-portable/media-browser.exe'
    assert digest(exe)==json.loads((exe.parents[1]/'delivery.json').read_text(encoding='utf8'))['exe_sha256']
    directory = base/f'{folder.name}-{pair}-{version}'
    work = directory/phase
    work.mkdir(parents=True)
    metrics = work/'load.json'
    args = [str(exe),'--open',str(folder),'--data-dir',str(directory/'data'),
            '--instance-scope',uuid.uuid4().hex,'--load-metrics',str(metrics),
            '--load-metrics-transitions','--quit-after',str(ms)]
    start=time.monotonic()
    with (work/'log').open('wb') as log:
        proc=subprocess.Popen(args,cwd=work,stdout=log,stderr=subprocess.STDOUT)
        app=psutil.Process(proc.pid)
        samples=[]
        while proc.poll() is None:
            try:
                m=app.memory_info()
                samples.append([round((time.monotonic()-start)*1000),m.peak_wset,m.private,m.rss])
            except psutil.NoSuchProcess:
                break
            if time.monotonic()-start>30: raise TimeoutError(proc.pid)
            time.sleep(.02)
        assert proc.wait(timeout=5)==0,work
    (work/'memory.json').write_text(json.dumps(samples))
    data=json.loads(metrics.read_text(encoding='utf8'))
    assert data['version']==version and all(r['failures']==0 for r in data['rows'])
    steps=data['transitions']
    final=steps[-1]
    n=final['visible_cards']
    def first(test):
        return next((round(x['elapsed_ms'],2) for x in steps if test(x)),None)
    def visible(x):
        return (x['media']==count and n>0 and x['visible_ids']==final['visible_ids']
                and x['visible_pending_geometry']==0 and x['visible_clear_ready']==n)
    def complete(x):
        return x['scan_complete'] and visible(x)
    row=dict(folder=folder.name,version=version,pair=pair,phase=phase,cards=n,
             first_ms=first(lambda x:x['visible_ready']>0),visible_ms=first(visible),clear_ms=first(complete),
             peak_mib=round(max(s[1] for s in samples)/2**20,2),
             private_peak_mib=round(max(s[2] for s in samples)/2**20,2),
             cache_hits=data['rows'][-1]['cache_hits'],metrics=str(metrics),sha256=digest(exe))
    print(list(row.values())[:-2],flush=True)
    return row
png=base/'png48'
png.mkdir()
src=png/'01.png'
subprocess.run([str(root/'vendor/runtime/ffmpeg.exe'),'-v','error','-f','lavfi','-i','testsrc2=size=2560x1440','-frames:v','1',str(src)],check=True,creationflags=subprocess.CREATE_NO_WINDOW)
for i in range(2,49):shutil.copyfile(src,png/f'{i:02}.png')
mixed=root/'target/perf-media-5000'
assert (mixed/'.media-browser-fixture').is_file()
rows=[]
for folder,count in [(png,48),(mixed,5000)]:
    for pair in range(int(sys.argv[1])):
        versions=sys.argv[2:4] or ['0.4.68','0.4.70']
        assert len(versions)==2 and all(len(v.split('.'))==3 and all(x.isdigit() for x in v.split('.')) for v in versions)
        if pair%2:versions.reverse()
        for version in versions:
            for phase,ms in [('cold',4800),('warm',3500)]:
                row=run(folder,count,pair,version,phase,ms)
                rows.append(row)
                report.write_text(json.dumps(rows,indent=2))
                assert row['clear_ms'] and (phase=='cold' or row['cache_hits']),row
