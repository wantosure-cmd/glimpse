"""Median of five paired launches, comparing only matching media."""
import json, statistics, sys, subprocess
from pathlib import Path
root=Path(__file__).resolve().parents[1]
tag=sys.argv[1]
assert tag.isalnum()
art=root/'artifacts'
def read(name):
    return json.loads((art/(name+'-cache.json')).read_text(encoding='utf8'))
base,new=read(tag+'Base'),read(tag)
assert base['media']==new['media'] and len(base['rows'])==len(new['rows'])==10
pixels=json.loads(subprocess.check_output([root/'target/cache_pixels.exe',base['task'],new['task']]))
def group(record,phase):
    rows=[r for r in record['rows'] if r['phase']==phase]
    assert len(rows)==5 and all(r['clear'] and r['cards']==rows[0]['cards'] for r in rows)
    return {key:round(statistics.median(r[key] for r in rows),3) for key in ('cards','png','size','total','peak','private','steady','first','clear')}
result=dict(pixels=pixels,scope='36 generated 1536x1024 JPEGs, 5 alternating pairs. Each launch is a new process, 25 ms sampling. Application cache cold/warm, OS cache uncontrolled. RSS in MiB (steady = seconds 3-4), private commit in MiB, times in ms, sizes in bytes.')
for phase in ('cold','warm'):
    a,b=group(base,phase),group(new,phase)
    assert a['cards']==b['cards']
    result[phase]=dict(before=a,after=b,percent={k:round(100*(b[k]/a[k]-1),2) for k in a})
result.update(before_sha256=base['exe_sha256'],exe_sha256=new['exe_sha256'])
(art/(tag+'-summary.json')).write_text(json.dumps(result,indent=2),encoding='utf8')
print(json.dumps(result))

