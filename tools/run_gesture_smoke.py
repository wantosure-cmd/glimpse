"""Native gesture/volume regression with generated-only media and isolated preferences."""
from pathlib import Path
import argparse, hashlib, json, struct, subprocess, uuid, zlib
from run_video_switch_smoke import stage_application

ROOT = Path(__file__).resolve().parents[1]

def chunk(kind, data):
    return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)

def main():
    p=argparse.ArgumentParser(description=__doc__)
    p.add_argument('--exe',type=Path,required=True)
    a=p.parse_args()
    task=ROOT/'target'/('gesture-owned-'+uuid.uuid4().hex)
    media=task/'media';media.mkdir(parents=True)
    staged,_,_,_=stage_application(a.exe.resolve(strict=True),task)
    png=(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',400,600,8,2,0,0,0))+
         chunk(b'IDAT',zlib.compress((b'\0'+bytes((60,125,190))*400)*600))+chunk(b'IEND',b''))
    for folder in ['a-images','b-empty','c-video','d-images']:
        (media/folder).mkdir()
    for folder in ['a-images','d-images']:
        for i in range(6): (media/folder/f'{i:02}.png').write_bytes(png)
    subprocess.run([str(ROOT/'vendor/runtime/ffmpeg.exe'),'-v','error','-f','lavfi','-i',
        'testsrc2=size=426x240:rate=12','-t','60','-c:v','mpeg4','-q:v','5','-an',str(media/'c-video/clip.mp4')],
        check=True,creationflags=subprocess.CREATE_NO_WINDOW)
    identity=lambda:{str(f.relative_to(media)):hashlib.sha256(f.read_bytes()).hexdigest() for f in media.rglob('*') if f.is_file()}
    before=identity();raw=task/'raw.json'
    with (task/'stdout.log').open('wb') as out,(task/'stderr.log').open('wb') as err:
        proc=subprocess.Popen([str(staged),'--gesture-smoke',str(raw),'--open',str(media),
            '--data-dir',str(task/'data')],cwd=task,stdout=out,stderr=err)
        code=proc.wait(timeout=80)
    result=json.loads(raw.read_text(encoding='utf8'))
    result.update(exe_sha256=hashlib.sha256(staged.read_bytes()).hexdigest(),task=str(task),exit_code=code,
                  generated_media_unchanged=before==identity())
    report=ROOT/'artifacts'/(task.name+'-verification.json')
    report.write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
    assert code==0 and result['checks_pass'] and result['generated_media_unchanged'],result
    assert all('松开执行' not in (r.get('hint') or '') for r in result['rows'])
    config=json.loads((task/'data/settings.json').read_text(encoding='utf8'))
    assert config['gestures']['enabled'] and config['gestures']['detail']==['Maximize','Back','None','Previous'] and config['gestures']['distance']==88. and config['gestures']['videos_only']
    restarted=subprocess.run([str(staged),'--quit-after','2','--data-dir',str(task/'data'),
        '--instance-scope',task.name+'-restart','--open',str(media)],cwd=task,capture_output=True,timeout=20)
    assert restarted.returncode==0,restarted.stderr.decode('utf8',errors='replace')
    restored=json.loads((task/'data/settings.json').read_text(encoding='utf8'))
    assert restored['gestures']==config['gestures']
    result['settings_restart_pass']=True
    report.write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
    print(json.dumps(dict(checks_pass=True,report=str(report),staged_exe=str(staged),settings_restart_pass=True),ensure_ascii=False))

if __name__=='__main__': main()
