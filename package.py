"""Builds the release zip: python package.py [output folder]
Strips local folder paths from the exe, regenerates LICENSES.txt and writes dist/NWU-<version>.zip"""
import json, os, re, subprocess, sys, zipfile
os.chdir(os.path.dirname(os.path.abspath(__file__)))
home = os.path.expanduser('~')
flags = []
# rustc uses the last matching prefix, so the most general one comes first
for a, b in [(home, 'home'), (os.getcwd(), 'nwu'), (os.path.join(home, '.cargo', 'registry', 'src'), 'deps')]:
    flags += ['--remap-path-prefix', f'{a}={b}']
subprocess.run([os.path.join(home, '.cargo', 'bin', 'cargo.exe'), 'build', '--release', '--config',
                'target.x86_64-pc-windows-msvc.rustflags=' + json.dumps(flags)], check=True)
subprocess.run([sys.executable, 'licenses/generate.py'], check=True)
exe = open('target/release/nwu.exe', 'rb').read()
if os.path.basename(home).lower().encode() in exe.lower():
    sys.exit('The exe still contains the user folder name, not packaging it.')
version = re.search(r'^version = "(.+)"', open('Cargo.toml', encoding='utf-8').read(), re.M)[1]
out = sys.argv[1] if len(sys.argv) > 1 else 'dist'
os.makedirs(out, exist_ok=True)
with zipfile.ZipFile(f'{out}/NWU-{version}.zip', 'w', zipfile.ZIP_DEFLATED) as z:
    z.writestr('NWU.exe', exe)
    z.write('LICENSE')
    z.write('LICENSES.txt')
print(f'{out}/NWU-{version}.zip')
