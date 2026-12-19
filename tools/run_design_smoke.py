"""Read-only native design check, in an isolated data directory and owned fixture."""
from pathlib import Path
import os, argparse, hashlib, json, shutil, subprocess, uuid, zlib, struct
ROOT = Path(__file__).resolve().parent.parent
p = argparse.ArgumentParser()
p.add_argument('--exe', type=Path, default=ROOT/'target/debug/media-browser.exe')
p.add_argument('--prefix', default='raycast-design')
p.add_argument('--cache-test', choices=('install','custom','fallback','profile','quota'))
p.add_argument('--cache-only', action='store_true', help='Run the shorter browser fixture for cache checks')
a = p.parse_args()
if a.cache_only:
    assert a.cache_test
assert a.prefix.replace('-', '').isalnum()
task = ROOT/'target'/('design-owned-'+uuid.uuid4().hex)
media = task/'media'
media.mkdir(parents=True)
work = task/'work'
work.mkdir()
# Public/synthetic test files only. Never screenshot a private photo collection.
public = ROOT/'dist/0.1.0-local-test-20261021-compact-sizing/verification/independent-source/public-heic.png'
video = ROOT/'test-media/test-h264-aac.mov'
# Source-only checkouts can create their own fixture; no older delivery is required.
if not public.is_file():
    public=task/'generated.png'
    def chunk(kind,data):
        return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)
    pixels=b''.join(b'\0'+b''.join(bytes((40+x*100//640,65+y*90//480,120)) for x in range(640)) for y in range(480))
    public.write_bytes(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',640,480,8,2,0,0,0))+chunk(b'IDAT',zlib.compress(pixels))+chunk(b'IEND',b''))
if not video.is_file():
    ffmpeg=next((f for f in (ROOT/'vendor/runtime/ffmpeg.exe',a.exe.resolve().parent/'runtime/ffmpeg.exe') if f.is_file()),None)
    assert ffmpeg is not None,'Restore the pinned runtime before running native diagnostics'
    video=task/'generated.mov'
    subprocess.run([str(ffmpeg),'-v','error','-f','lavfi','-i','testsrc2=size=640x360:rate=24','-f','lavfi','-i','sine=frequency=440','-t','3','-c:v','mpeg4','-c:a','aac',str(video)],check=True,creationflags=subprocess.CREATE_NO_WINDOW)
for folder in ('', 'Travel', 'Travel/Coast', 'Studio'):
    d = media/folder
    d.mkdir(exist_ok=True, parents=True)
    shutil.copyfile(public, d/('01 - '+'长文件名'*12+'.png' if not folder else '01-photo.png'))
    shutil.copyfile(video, d/'02-video.mov')
def hashes():
    return {str(f.relative_to(media)):hashlib.sha256(f.read_bytes()).hexdigest() for f in media.rglob('*') if f.is_file()}
if a.cache_only:
    (media/'图集 2').mkdir()
    shutil.copyfile(public, media/'图集 2'/'photo.png')
before=hashes()
exe=a.exe.resolve(strict=True)
env=None
data_args=['--data-dir',str(task/'data')]
if a.cache_test:
    from run_video_switch_smoke import stage_application
    exe,_,_,_=stage_application(exe,task)
    local=task/'local'
    legacy=local/'LargeScreenMediaBrowser'
    legacy.mkdir(parents=True)
    old=legacy/'favorites.json'
    old.write_bytes(b'{"paths":[]}')
    profile=local/'Glimpse'
    profile.mkdir()
    env={**os.environ,'LOCALAPPDATA':str(local)}
    data_args=[]
    parent=exe.parent
    if a.cache_test in ('custom','fallback'):
        chosen=task/'自选 目录'
        if a.cache_test=='custom':
            chosen.mkdir()
            parent=chosen
        (profile/'cache-location.json').write_text(json.dumps(dict(parent=str(chosen))),encoding='utf8')
    if a.cache_test=='profile':
        conflict=exe.parent/'GlimpseCache'
        conflict.mkdir()
        (conflict/'keep').write_bytes(b'keep')
        parent=profile
    cache=parent/'GlimpseCache'
    if a.cache_test=='quota':
        assert cache.parent==task/'application' and not cache.exists()
        (profile/'cache-location.json').write_text(json.dumps(dict(limit_mib=128)),encoding='utf8')
        thumb=cache/'thumbnails'
        thumb.mkdir(parents=True)
        (cache/'.glimpse-cache').write_bytes(b'Glimpse cache v1\n')
        protected=thumb/'private.png'
        protected.write_bytes(b'keep sample intact')
        for i in range(17):
            f=thumb/(f'{i:064x}.png')
            with f.open('xb') as out:
                out.truncate(8*1024*1024)
            os.utime(f,(1000000000+i,1000000000+i))
            f.with_suffix('.json').write_bytes(b'{}')
        (legacy/'thumbnails').mkdir()
        shutil.copyfile(public,legacy/'thumbnails'/('a'*64+'.png'))
        (legacy/'thumbnails'/('a'*64+'.json')).write_text('{"width":640,"height":480}',encoding='ascii')
out=ROOT/'artifacts'/(a.prefix+'-raw.json')
mode=['--browser-smoke'] if a.cache_only else ['--design-smoke',str(out)]
with (task/'stdout.log').open('wb') as stdout, (task/'stderr.log').open('wb') as stderr:
    proc=subprocess.Popen([str(exe),*mode,'--open',str(media),*data_args,'--instance-scope',task.name],cwd=work,env=env,stdout=stdout,stderr=stderr)
    code=proc.wait(timeout=110)
if a.cache_only:
    raw=json.loads((work/'artifacts/p2-browser-smoke.json').read_text(encoding='utf8'))
    raw['checks_pass']=raw['decoded']>0 and raw['preview_failures']==0 and len(raw['steps'])==7 and raw['steps'][0]['media']==9
    out.write_text(json.dumps(raw,ensure_ascii=False,indent=2),encoding='utf8')
else:
    raw=json.loads(out.read_text(encoding='utf-8'))
pixel_checks = {}
if not a.cache_only and raw['checks_pass']:
    rows={r['name']:r for r in raw['rows']}
    ffmpeg=next((f for f in (ROOT/'vendor/runtime/ffmpeg.exe',exe.parent/'runtime/ffmpeg.exe') if f.is_file()),None)
    colors={}
    for name in ('video-restored','video-right-90','video-left-270'):
        row=rows[name];png=work/'artifacts'/('design-'+name+'.png')
        w,h=struct.unpack('>II',png.read_bytes()[16:24])
        data=subprocess.check_output([str(ffmpeg),'-v','error','-i',str(png),'-f','rawvideo','-pix_fmt','rgb24','-'],creationflags=subprocess.CREATE_NO_WINDOW)
        x,y,rw,rh=[v*row['pixels_per_point'] for v in row['video_region']]
        samples=[]
        for rx,ry in ((.25,.25),(.75,.25),(.25,.75),(.75,.75)):
            patches=[data[(int(y+(ry+dy/1000)*rh)*w+int(x+(rx+dx/1000)*rw))*3:][:3] for dy in range(-15,16,3) for dx in range(-15,16,3)]
            samples.append([sum(p[k] for p in patches)/len(patches) for k in range(3)])
        colors[name]=samples
    for name,order in [('video-right-90',[2,0,3,1]),('video-left-270',[1,3,0,2])]:
        delta=max(abs(a-b) for sample,index in zip(colors[name],order) for a,b in zip(sample,colors['video-restored'][index]))
        pixel_checks[name]=dict(max_channel_difference=delta,passed=delta<25)
    assert all(r['passed'] for r in pixel_checks.values()),pixel_checks
result=dict(checks_pass=code==0 and raw['checks_pass'] and before==hashes(),exit_code=code,exe_sha256=hashlib.sha256(exe.read_bytes()).hexdigest(),work=str(work),raw=str(out),sources_unchanged=before==hashes(),scope=raw['scope'],rotation_pixels=pixel_checks)
if a.cache_test:
    assert old.read_bytes()==b'{"paths":[]}' and (profile/'favorites.json').is_file()
    assert (cache/'index.sqlite').stat().st_size>0 and (cache/'.glimpse-cache').is_file()
    assert list(task.rglob('index.sqlite'))==[cache/'index.sqlite']
    if a.cache_test=='profile':
        assert (conflict/'keep').read_bytes()==b'keep'
    count=len(list((cache/'thumbnails').rglob('*.png')))
    assert count>0
    if a.cache_test=='quota':
        assert protected.read_bytes()==b'keep sample intact'
        assert not (thumb/('0'*64+'.png')).exists() and not (thumb/('0'*64+'.json')).exists()
        assert (thumb/(f'{16:064x}.png')).exists()
        remaining=sum(p.stat().st_size for p in thumb.glob('*.png') if len(p.stem)==64)
        assert 0<remaining<=128*1024*1024
        result.update(limit_mib=128,seed_mib=136,after_bytes=remaining,unrelated_preserved=True,oldest_removed=True)
    result.update(cache_test=a.cache_test,cache=str(cache),png_count=count)
(ROOT/'artifacts'/(a.prefix+'-verification.json')).write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf-8')
print(json.dumps(result,ensure_ascii=False,indent=2))
assert result['checks_pass'],raw
