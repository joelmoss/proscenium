"""Measure staged graphs on Linux's own filesystem. Never execute bundled code."""
import hashlib
import json
import os
from pathlib import Path
from statistics import median
from subprocess import check_output


def run(command):
    ms, kib = check_output([root / 'measure', *command]).split()
    return float(ms), int(kib) / 1024


def measure(directory):
    os.chdir(directory)
    args = ['entry.js', '--bundle', '--target=esnext', '--minify', '--tree-shaking=true',
            '--format=iife', '--global-name=FlyrailBundle', '--sourcemap=external',
            '--outfile=esbuild.js', '--log-level=error']
    if Path('react/jsx-runtime').exists():
        args.extend(['--jsx=automatic', '--alias:react.js=./react.js',
                     '--alias:react/jsx-runtime=./react/jsx-runtime', '--loader:=js'])
    commands = {'esbuild': [str(root / 'esbuild'), *args]}
    for name in ['flyrail', 'baseline']:
        commands[name] = [str(root / name), 'bundle', 'entry.js', name + '.js']
    for command in commands.values():
        run(command)
    for suffix in ['.js', '.js.map']:
        def digest(name):
            with open(name + suffix, 'rb') as stream:
                return hashlib.file_digest(stream, 'sha256').digest()
        if digest('baseline') != digest('flyrail'):
            raise ValueError(f'Output changed: {suffix}')
    samples = {name: [] for name in commands}
    names = list(commands)
    for i in range(12):
        direction = -1 if i // 3 % 2 else 1
        for j in range(3):
            name = names[(i + j * direction) % 3]
            samples[name].append(run(commands[name]))
    results = {}
    for name, rows in samples.items():
        ms, rss = zip(*rows)
        results[name] = {'medianMs': median(ms), 'medianPeakMiB': median(rss), 'samples': rows}
    return results


if __name__ == '__main__':
    root = Path.cwd()
    print(json.dumps({path.name: measure(path) for path in sorted((root / 'graphs').iterdir())}))
