# Writes LICENSES.txt: python licenses/generate.py  (expects cargo in ~/.cargo/bin)
import json, os, re, subprocess, collections
os.chdir(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..'))
CARGO = os.path.expanduser('~/.cargo/bin/cargo.exe')
T = 'x86_64-pc-windows-msvc'
run = lambda *a: subprocess.run([CARGO, *a], capture_output=True, encoding='utf-8', check=True).stdout
read = lambda p: open(p, encoding='utf-8', errors='replace').read().replace('\r\n', '\n').strip('\n')
used = {tuple(l.split()[:2]) for l in run('tree', '-e', 'normal', '--target', T, '--prefix', 'none', '-f', '{p}').splitlines() if l.strip()}
EXTRA = {'clipboard-win': 'clipboard-win', 'profiling': 'profiling', 'windows-targets': 'windows-targets'}
EGUI = {'ecolor', 'eframe', 'egui', 'egui-winit', 'egui_glow', 'emath', 'epaint', 'epaint_default_fonts'}
texts, missing = collections.OrderedDict(), []
def add(name, path):
    texts.setdefault(re.sub(r'\s+', ' ', read(path)), [read(path), []])[1].append(name)
for p in sorted(json.loads(run('metadata', '--format-version', '1', '--filter-platform', T))['packages'], key=lambda p: p['name']):
    if (p['name'], 'v' + p['version']) not in used or p['name'] == 'nwu':
        continue
    lic = p['license'] or ''
    name = f"{p['name']} {p['version']} ({lic}) {p['repository'] or ''}".strip()
    if p['name'] in EGUI or p['name'] in EXTRA:
        add(name, f"licenses/extra/{'egui' if p['name'] in EGUI else EXTRA[p['name']]}.txt")
        continue
    root = os.path.dirname(p['manifest_path'])
    fs = [f for f in sorted(os.listdir(root)) if re.search(r'licen[sc]e|copying|notice|copyright', f, re.I) and os.path.isfile(os.path.join(root, f))]
    mit = [f for f in fs if 'mit' in f.lower()]
    if mit and 'MIT' in lic and ' AND ' not in lic:
        fs = mit + [f for f in fs if 'notice' in f.lower()]
    if not fs and 'Apache-2.0' in lic:
        add(name, 'licenses/extra/Apache-2.0.txt')
    elif not fs:
        missing.append(name)
    for f in fs:
        add(name, os.path.join(root, f))
fonts = next(os.path.dirname(p['manifest_path']) for p in json.loads(run('metadata', '--format-version', '1'))['packages'] if p['name'] == 'epaint_default_fonts') + '/fonts/'
L = '=' * 78
out = [read('licenses/header.txt')]
def sec(title, body): out.append(f'{L}\n{title}\n{L}\n\n{body}')
sec('ViGEmBus 1.21.442 (virtual Xbox controller driver, bundled unmodified)', read('vigembus/LICENSE'))
for n, f in [('Ubuntu-Light', 'UFL.txt'), ('Noto Emoji', 'OFL.txt'), ('Hack', 'Hack-Regular.txt'), ('emoji-icon-font', 'emoji-icon-font-mit-license.txt')]:
    sec('Font: ' + n, read(fonts + f))
sec('Rust standard library', 'Copyright (c) The Rust Project Contributors. Licensed under MIT OR Apache-2.0,\nhttps://github.com/rust-lang/rust. The Apache License 2.0 text is below.')
add('Rust standard library', 'licenses/extra/Apache-2.0.txt')
for body, names in texts.values():
    sec('\n'.join(names), body)
open('LICENSES.txt', 'w', encoding='utf-8-sig', newline='\r\n').write('\n\n'.join(out) + '\n')
print(len(used), 'libraries,', len(texts), 'distinct texts, missing:', missing)
