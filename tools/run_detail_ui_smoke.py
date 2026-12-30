"""Generated-only native checks for compact video footer, fullscreen, corners and sticky counts."""
from pathlib import Path
import argparse,hashlib,json,shutil,struct,subprocess,uuid,zlib
ROOT=Path(__file__).resolve().parents[1]
p=argparse.ArgumentParser();p.add_argument('--exe',type=Path,required=True);p.add_argument('--prefix',default='v0449-detail-ui');p.add_argument('--start-maximized',action='store_true');a=p.parse_args()
assert a.prefix.replace('-','').isalnum()
out=ROOT/'artifacts'/(a.prefix+'-raw.json');assert not out.exists(),'Keep previous evidence; use a new prefix'
task=ROOT/'target'/('detail-ui-owned-'+uuid.uuid4().hex)
media=task/'media';work=task/'work';media.mkdir(parents=True);work.mkdir()
def chunk(kind,data):return struct.pack('>I',len(data))+kind+data+struct.pack('>I',zlib.crc32(kind+data)&0xffffffff)
def png(path):
    path.write_bytes(b'\x89PNG\r\n\x1a\n'+chunk(b'IHDR',struct.pack('>IIBBBBB',400,600,8,2,0,0,0))+
        chunk(b'IDAT',zlib.compress((b'\0'+bytes((65,120,185))*400)*600))+chunk(b'IEND',b''))
png(media/'01-image.png');png(media/'04-image.png');(media/'album').mkdir()
for i in range(30):png(media/'album'/f'photo-{i:02}.png')
ffmpeg=ROOT/'vendor/runtime/ffmpeg.exe'
for name,size in [('02-landscape.mov','426x240'),('03-portrait.mov','240x426')]:
    subprocess.run([str(ffmpeg),'-v','error','-f','lavfi','-i',f'testsrc2=size={size}:rate=12',
        '-t','30','-c:v','mpeg4','-q:v','5','-pix_fmt','yuv420p','-an',str(media/name)],check=True,creationflags=subprocess.CREATE_NO_WINDOW)
def identity():return {str(f.relative_to(media)):hashlib.sha256(f.read_bytes()).hexdigest() for f in media.rglob('*') if f.is_file()}
before=identity();exe=a.exe.resolve(strict=True)
with (task/'stdout.log').open('wb') as stdout,(task/'stderr.log').open('wb') as stderr:
    proc=subprocess.Popen([str(exe),'--detail-ui-smoke',str(out),'--open',str(media),'--data-dir',str(task/'data')]+(['--detail-ui-start-maximized'] if a.start_maximized else []),
        cwd=work,stdout=stdout,stderr=stderr)
    code=proc.wait(timeout=75)
raw=json.loads(out.read_text(encoding='utf8'));assert code==0 and raw['checks_pass'],raw
rows={r['name']:r for r in raw['rows']}
compact=rows['detail-compact-footer'];layout=rows['layout-detail-compact-footer']
for name in ('detail-compact-footer','portrait-compact-footer','video-footer-scale200','video-footer-narrow'):
    row=rows[name];assert row['strip'][3]<=42.5
    assert row['thumbnails'] and all(70.5<=r[2]<=71.7 and 39.5<=r[3]<=40.5 for r in row['thumbnails'])
    assert row['thumbnail_images'] and all(item['rect'][3]>=37.5 for item in row['thumbnail_images'])
    # Compare painted covers, not hit rectangles. Selection must not move the click grid.
    selected = [item['rect'] for item in row['thumbnail_images'] if item['id'] == row['detail_id']]
    adjacent = [item['rect'] for item in row['thumbnail_images'] if item['id'] != row['detail_id']]
    assert len(selected) == 1 and adjacent, name
    assert selected[0][3] >= max(r[3] for r in adjacent) + 3.5, name
    assert row['transport'][3]<=20.5 and row['seek'][3]<=20.5
    assert row['transport'][1]+row['transport'][3]<=row['strip'][1]+0.1
    assert row['strip'][1]+row['strip'][3]<=row['screen'][1]+row['screen'][3]+0.5
    assert all(r[1]>=row['strip'][1] and r[1]+r[3]<=row['strip'][1]+row['strip'][3]+0.1 for r in row['thumbnails'])
assert rows['video-footer-thumbnail-click']['detail_id']!=rows['video-footer-narrow']['detail_id']
screen=compact['screen'];canvas=layout['detail_canvas']
assert screen[1]+screen[3]-canvas[1]-canvas[3]<=64.5
for name in ('detail-large-arrows','detail-corner-scale200'):
    assert all(r[2]>=64 and r[3]>=88 for r in rows[name]['detail_arrows'])
    screen=rows[name]['screen'];close=rows[name]['detail_close']
    visual=rows[name]['detail_close_visual'];assert visual is not None and abs(visual[2]-28)<0.1 and abs(visual[3]-28)<0.1
    assert visual[0]>=close[0] and visual[0]+visual[2]<=close[0]+close[2]+0.1
    assert abs(visual[0]+visual[2]/2-close[0]-close[2]/2)<0.1
    assert abs(close[0]+close[2]-screen[0]-screen[2])<0.1 and abs(close[1]-screen[1])<0.1
for name,aspect in [('video-fullscreen-landscape',426/240),('video-fullscreen-portrait',240/426)]:
    row=rows[name];canvas=rows['layout-'+name]['detail_canvas'];screen=row['screen']
    native=row['native_window'];assert native['window']==native['client']==native['monitor'],native
    assert native['hook_installed'],native
    assert native['style'] & 0x00C40000 == 0,native
    if a.start_maximized:
        work_rect=native['work'];assert native['transition_rects']
        assert all(r[2]-r[0]>=work_rect[2]-work_rect[0]-2 and r[3]-r[1]>=work_rect[3]-work_rect[1]-2 for r in native['transition_rects']),native
    assert native['exstyle'] & 0x00020201 == 0,native
    assert row['video_fullscreen'] and row['os_fullscreen'] is True and row['strip'] is None and row['transport'] is not None and row['seek'] is not None
    assert all(abs(a-b)<0.1 for a,b in zip(canvas,screen)),(canvas,screen)
    rect=row['video_region'];assert abs(rect[2]/rect[3]-aspect)<0.002,rect
assert rows['video-fullscreen-landscape']['fullscreen_button'] is None
assert not rows['video-fullscreen-landscape']['detail_arrows']
assert rows['video-restored-from-fullscreen']['detail_id']==compact['detail_id']
assert rows['video-fullscreen-landscape']['player_media']==compact['player_media']
assert rows['video-fullscreen-landscape']['time']>=compact['time']-0.2
for name in ('sticky-media-counts','sticky-counts-narrow','sticky-counts-scale200'):
    stats=rows[name]['sticky_stats'];assert (stats['images'],stats['videos'],stats['folders'])==(2,2,1),stats
    r=stats['rect'];s=rows[name]['screen'];assert r[0]>=s[0] and r[0]+r[2]<=s[0]+s[2]+0.1
# The portrait is fully visible and centred, with actual black pillars in the FBO.
row=rows['video-fullscreen-portrait'];picture=work/'artifacts/design-video-fullscreen-portrait.png'
data=picture.read_bytes();width,height=struct.unpack('>II',data[16:24]);scale=row['pixels_per_point']
pixels=subprocess.check_output([str(ffmpeg),'-v','error','-i',str(picture),'-f','rawvideo','-pix_fmt','rgb24','-'],creationflags=subprocess.CREATE_NO_WINDOW)
vx,vy,vw,vh=[v*scale for v in row['video_region']]
for x in (int(vx/2),int((vx+vw+width)/2)):
    y=int(vy+vh*0.65);color=pixels[(y*width+x)*3:][:3];assert max(color)<=4,(x,y,list(color))
assert before==identity()
result={'checks_pass':True,'exe_sha256':hashlib.sha256(exe.read_bytes()).hexdigest(),'work':str(work),'raw':str(out),
        'generated_media_unchanged':True,'source_files':len(before),'video_footer_points':64,'video_filmstrip_max_points':42,'video_thumbnail_points':[40*16/9,40], 'selected_cover_larger':True,'transport_max_points':20,
        'arrow_hit_points':[64,88],'corner_clicks_pass':True,'fullscreen_click_escape_f11_pass':True,
        'landscape_and_portrait_aspect_pass':True,'actual_portrait_black_pillars_pass':True,
        'sticky_counts_wide_narrow_ui_scale_200_pass':True,'scope':raw['scope']}
(ROOT/'artifacts'/(a.prefix+'-verification.json')).write_text(json.dumps(result,ensure_ascii=False,indent=2),encoding='utf8')
print(json.dumps(result,ensure_ascii=False,indent=2))
