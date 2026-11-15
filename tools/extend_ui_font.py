"""Offline subset extension from the already pinned full Chinese runtime font.

Developer-only dependency: fonttools. Does not download fonts or change the full font.
"""
from pathlib import Path
import hashlib, json
from fontTools import subset
from fontTools.ttLib import TTFont

ROOT=Path(__file__).resolve().parents[1]

def main():
    manifest=ROOT/'assets/font-manifest.json'
    record=json.loads(manifest.read_text(encoding='utf8'))
    full=ROOT/'vendor/runtime/Chinese-full.ttf'
    assert hashlib.sha256(full.read_bytes()).hexdigest()==record['full_sha256']
    charset=ROOT/'assets/ui-charset.txt'
    old=charset.read_text(encoding='utf8')
    catalog=json.loads((ROOT/'assets/i18n/zh-CN.json').read_text(encoding='utf8'))
    required=set(old)|{c for v in catalog['messages'].values() for c in v['text'] if '\u2e80'<=c<='\uffff'}
    if required<=set(old):
        print('UI font already covers the catalog');return
    font=TTFont(full)
    assert required<=set(map(chr,font.getBestCmap()))
    options=subset.Options();options.name_IDs=['*']
    tool=subset.Subsetter(options=options);tool.populate(text=''.join(sorted(required)))
    tool.subset(font)
    output=ROOT/'assets/ui-chinese.ttf';font.save(output)
    charset.write_text(''.join(chr(n) for n in sorted(font.getBestCmap())),encoding='utf8')
    record['output_sha256']=hashlib.sha256(output.read_bytes()).hexdigest()
    record['note']='Subset extended offline from the same pinned regular-weight full font; full font unchanged.'
    manifest.write_text(json.dumps(record,ensure_ascii=False,indent=2)+'\n',encoding='utf8')
    print(json.dumps(dict(added=''.join(sorted(required-set(old))),sha256=record['output_sha256'])))

if __name__=='__main__':main()
