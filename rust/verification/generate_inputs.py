"""Domain inputs for the original C# characterization adapter (never expected answers)."""
import itertools
import json
from pathlib import Path

root = Path(__file__).resolve().parents[2]
inputs = []
def add(op, **fields):
    inputs.append(dict(op=op, **fields))

paths = [None, '', ' ', '\t\r\n', '.', './', '././', 'a', 'Apps/Aurora/Aurora.xex',
         'a//b/./c', r'a\b\c', '..', '../escape', 'a/../b', '/rooted', r'\rooted',
         'C:/windows', 'z:relative', '0:name', 'é/😀.xex', '\u0085', '\u001c', '\u200b',
         'a\x00b', 'CON', 'con.txt', 'NUL.tar.gz', 'COM1', 'lpt9.txt', 'COM0',
         'folder/trailing.', 'folder/trailing ', 'bad:name.txt', 'a' * 255, 'a' * 256,
         '😀' * 127 + 'a', '😀' * 128, 'AUX.foo', '.hidden', '/']
for path in paths:
    add('normalize', path=path)
    add('fat_path', path=path)
for value in paths + ['a<>:"/\\|?*b', '  test  .  ', 'a' * 119 + '😀', '😀' * 60 + 'x',
                      'CON.', '..', '...', 'LPT1.ext', 'prn', 'éßıſ', '\u00a0value\u00a0']:
    add('sanitize', value=value)
    add('identifier', value=value)
for device, parts in itertools.product([None, '', 'Usb', 'Hdd1', 'Usb:', 'Usb_0', 'é', 'Usb-0'],
                                     [[], ['.'], ['Apps', 'Aurora', 'Aurora.xex'], ['../x'], ['/x'], ['a', '', '  ', 'b']]):
    add('xbox', device=device, parts=parts)
for value in [None, '', ' ', 'sha256:' + 'a' * 64, 'SHA256:' + 'Ab09' * 16,
              'sha512:' + 'a'*64, 'sha256:' + 'g'*64, 'a'*64, 'abc', '😀', 'sha256:' + 'a'*63]:
    add('digest', value=value)
    add('pinned', value=value, name='fixture')
for size in [-2**63, -1, 0, 512, 1024**3-1, 1024**3, 2**31*512-512, 2**31*512, 2**63-1]:
    add('disk_size', size=size)
for device, serial, size in itertools.product(['/dev/sdb', '/dev/sdc', 'relative'], [None, '', ' SER123 '], [-1, 2_000_000_000]):
    add('identity', device=device, model=' USB ', serial=serial, wwn=None, transport=' USB ', size=size)
for model in [None, '', ' ', 'İΣΑΣ', '😀', '\u001c']:
    add('identity', device='/dev/sdb', model=model, serial='SAFE', wwn=' W ', transport='USB', size=2_000_000_000)
for exploit, bootstrap, firmware, homebrew in itertools.product(range(-1, 5), range(-1, 4), [False, True], [False, True]):
    add('catalog', exploit=exploit, bootstrap=bootstrap, firmware=firmware, homebrew=homebrew)
for content in ['', '[Paths]\nDefault = old\n', '; comment\r\n[Paths]\r\n  Default = old\r\nOther = yes\r\n',
                '[Other]\rfoo=bar\r', '[paths]\n;Default = old\n#Default = old\nA=B',
                '[Paths]\n[Other]\nDefault=x', '[Paths]\r\nDefault=x\n[Other]\rX=1\r\n',
                '[Paths]\nDefault=x\nDefault=y', '[Paths]\n', 'é\n']:
    for encoding in ['utf-8', 'utf-8-sig', 'utf-16', 'utf-16-be', 'latin1']:
        data = content.encode(encoding)
        if encoding == 'utf-16-be': data = b'\xfe\xff' + data
        for default in [r'Usb:\Apps\Aurora\Aurora.xex', r'Usb:\😀.xex']:
            add('launch', bytes=list(data), default=default)
for data in [b'\xff', b'\xff\xfe\x00', b'\xfe\xff\xd8\x00', b'\xef\xbb\xbf\xff', b'\xc3\x28']:
    add('launch', bytes=list(data), default='Usb:\\test.xex')
valid = ['prepare', '--device', '/dev/sdb', '--fingerprint', 'a'*64,
         '--uid', '1000', '--gid', '1000', '--token', 'B'*32, '--workspace', '/workspace', '--cache', '/cache']
for args in [[], ['wipe'], ['prepare'], ['prepare', '--device'], valid,
             [*valid, '--force', 'true'], [*valid, '--device', '/dev/sdc'],
             [*valid, '--mount', '/run/badbuilder/1000/'+'B'*32],
             ['finalize', *valid[1:]], ['finalize', *valid[1:], '--mount', '/run/badbuilder/1000/'+'B'*32]]:
    add('helper', args=args)
for key in ['--device', '--fingerprint', '--uid', '--gid', '--token', '--workspace', '--cache']:
    for bad in ['', ' ', 'x', '0', '-1', '+1000', '4294967296', '/dev/sdb; touch /tmp/not-run']:
        args = valid[:]
        args[args.index(key)+1] = bad
        add('helper', args=args)
fixture = (root/'BadBuilder.Tests/LinuxDiskInventoryTests.cs').read_text()
lsblk = fixture.split('private const string LsblkJson =')[1].split('"""')[1]
findmnt = fixture.split('private const string FindmntJson =')[1].split('"""')[1]
for mounts, swaps in itertools.product([findmnt, '{"filesystems":[]}', '{"filesystems":[{"source":"unmapped-root","target":"/"}]}'],
                                     ['Filename Type Size Used Priority\n', 'Filename Type Size Used Priority\n/dev/sdb1 partition 1 0 -2\n']):
    add('inventory', lsblk=lsblk, findmnt=mounts, swaps=swaps, protected=['/workspace'])
for disks in ['{}', '{"blockdevices":[]}', '{"blockdevices":null}', '{"blockdevices":[{}]}', 'bad', '{"blockdevices":[{"name":"x","size":"bad","rm":true}]}']:
    add('inventory', lsblk=disks, findmnt='{"filesystems":[]}', swaps='', protected=[])
mount = '/run/badbuilder/1000/' + 'B'*32
for value in ['', ' ', mount + '/', mount + '/x', '/run/badbuilder/1001/' + 'B'*32, '/run/badbuilder/1000/' + 'b'*32,
              'run/badbuilder/1000/' + 'B'*32, '/run/badbuilder/1000/../1000/' + 'B'*32, '/run/badbuilder/1000/' + 'C'*32]:
    add('helper', args=['finalize', *valid[1:], '--mount', value])
    add('helper', args=[*valid, '--mount', value])
add('helper', args=['finalize', *valid[1:], '--mount', mount, '--mount', mount])
# FAT32 formatting on sparse images: DiscUtils' geometry and cluster-size boundaries, and earlier
# stick contents (the formatter keeps the boot code and reads its geometry from an old MBR or GPT).
def mbr(entries, code=b''):
    sector = bytearray(512)
    sector[:len(code)] = code
    for index, (status, sh, ss, sc, kind, eh, es, ec, lba, length) in enumerate(entries):
        at = 446 + 16 * index
        sector[at:at + 16] = bytes([status, sh, (ss & 0x3F) | ((sc >> 2) & 0xC0), sc & 0xFF, kind,
                                    eh, (es & 0x3F) | ((ec >> 2) & 0xC0), ec & 0xFF])
        sector[at + 8:at + 16] = lba.to_bytes(4, 'little') + length.to_bytes(4, 'little')
    sector[510:512] = b'\x55\xaa'
    return sector.hex()
GiB, MiB = 1024**3, 1024**2
for size in [0, -1, GiB - 1, GiB, GiB + 1, GiB + 512, 2016*MiB, 2017*MiB, 4032*MiB, 4032*MiB + 512, 4*GiB,
             8382535680, 8*GiB, 16*GiB, 32*GiB, 33822351360, 33822351360 + 512, 64*GiB, 136899993600,
             136899993600 + 512, 256*GiB, (2**31 - 1) * 512, 2**31 * 512, 2**63 - 1]:
    add('format', size=size)
gpt = mbr([(0, 0, 2, 0, 0xee, 255, 63, 1023, 1, 2**32 - 1)])
for size in [GiB, 64*GiB]:
    for seed, old, offset in [(7, None, None), (None, mbr([(0x80, 1, 1, 0, 0x0c, 254, 63, 1023, 2048, 2000000)], b'\x33\xc0'*100), None),
                              (None, mbr([(0, 1, 1, 0, 0x83, 15, 32, 100, 32, 100000)]), None),
                              (None, mbr([(0, 1, 1, 0, 0x83, 255, 63, 100, 63, 100000)]), None),
                              (None, mbr([(0, 1, 1, 0, 0x83, 1, 1, 1, 1, 10)]), None),
                              (None, mbr([(0, 0, 0, 0, 0, 0, 0, 0, 0, 0), (0, 1, 1, 0, 0x07, 254, 63, 1023, 63, 10)]), None),
                              (None, gpt, 512), (None, gpt, 4096), (None, gpt, None), (None, gpt, 100),
                              (3, mbr([(0x80, 1, 1, 0, 0x07, 254, 63, 1023, 2048, 100000)]), None)]:
        add('format', size=size, seed=seed, mbr=old, gpt=offset)
add('format', size=GiB, mbr='00'*511)
add('format', size=GiB, gpt=131072)
import sys
sys.path.insert(0, str(Path(__file__).resolve().parent))
import archive_inputs  # noqa: E402  (beside this file)
inputs.extend(archive_inputs.inputs())
import install_inputs  # noqa: E402  (beside this file)
inputs.extend(install_inputs.inputs())
import download_inputs  # noqa: E402  (beside this file)
inputs.extend(download_inputs.inputs())
# Environment the original reads: XDG_CACHE_HOME and HOME (cache root), PATH (commands),
# SUDO_UID and SUDO_GID (helper caller), and the staging folder guard under the temp folder.
for xdg in [None, '', '   ', 'relative/cache', '/abs/cache', '/abs/cache/', '/abs/../cache', ' /abs', '/abs/./x', '/é/cache']:
    for home in [None, '', '/home/user', '/home/user/', 'relhome', '/home/../root']:
        add('cache_root', xdg=xdg, home=home)
tools = [['bin/tool', '#!/bin/sh'], ['other/tool', '#!/bin/sh'], ['dir/tool', None], ['only/x', 'x']]
for name, path in [('tool', '<work>/bin'), ('tool', '<work>/other:<work>/bin'), ('tool', '<work>/dir:<work>/other'),
                   ('tool', '<work>/missing:<work>/bin'), ('tool', '<work>/bin/'), ('tool', ''), ('tool', None),
                   ('tool', ':<work>/bin'), ('tool', '<work>/bin::'), ('tool', '<work>/dir'), ('x', '<work>/bin:<work>/only'),
                   ('<work>/bin/tool', None), ('<work>/missing/tool', '<work>/bin'), ('missing', '<work>/bin')]:
    add('which', name=name, path=path, files=tools)
for text in [None, '', '1000', '01000', '+1000', '-1000', ' 1000', '1000 ', '1,000', '4294967295', '4294967296', '1e3', '١٠٠٠', '0']:
    for expected in [1000, 0, 4294967295]:
        add('sudo_id', text=text, expected=expected)
for name in ['BadBuilder-run-portoracle-a', 'BadBuilder-run-', 'badbuilder-run-portoracle-b', 'portoracle-other',
             'nested/BadBuilder-run-x', '../BadBuilder-run-portoracle-c', 'BadBuilder-run-portoracle-d/', '']:
    add('run_root', name=name)
# HTTP download through each app's own client, from a local server replaying raw responses.
def response(status='200 OK', body=b'archive bytes', length='auto', extra=''):
    head = f'HTTP/1.1 {status}\r\nConnection: close\r\n'
    if length == 'auto':
        head += f'Content-Length: {len(body)}\r\n'
    elif length is not None:
        head += f'Content-Length: {length}\r\n'
    return {'head': head + extra + '\r\n', 'body': body.hex()}
def chunked(body, size=4):
    data = b''.join(b'%x\r\n' % len(body[i:i + size]) + body[i:i + size] + b'\r\n' for i in range(0, len(body), size)) + b'0\r\n\r\n'
    return response(body=data, length=None, extra='Transfer-Encoding: chunked\r\n')
payload = bytes(range(256)) * 300
for name, responses, length, stale in [
        ('ok', [response(body=payload)], None, False),
        ('ok-empty', [response(body=b'')], None, False),
        ('stale-partial', [response(body=payload)], None, True),
        ('declared-longer', [response(body=payload, length=len(payload) + 10)], None, False),
        ('declared-shorter', [response(body=payload, length=len(payload) - 10)], None, False),
        ('no-length-close', [response(body=payload, length=None)], None, False),
        ('no-length-reference-matches', [response(body=payload, length=None)], len(payload), False),
        ('no-length-reference-differs', [response(body=payload, length=None)], len(payload) + 1, False),
        ('header-overrides-reference', [response(body=payload)], 5, False),
        ('chunked', [chunked(payload[:100])], None, False),
        ('chunked-reference-differs', [chunked(payload[:100])], 99, False),
        ('over-limit-header', [response(body=b'x', length=16 * 1024 ** 3 + 1)], None, False),
        ('limit-header-exact', [response(body=b'x', length=16 * 1024 ** 3)], None, False),
        ('over-limit-reference', [response(body=b'x', length=None)], 16 * 1024 ** 3 + 1, False),
        ('not-found', [response('404 Not Found', b'missing')], None, False),
        ('server-error', [response('500 Internal Server Error', b'')], None, True),
        ('redirect', [response('302 Found', b'', extra='Location: <base>/moved.zip\r\n'), response(body=payload)], None, False),
        ('redirect-relative', [response('301 Moved Permanently', b'', extra='Location: /other.zip\r\n'), response(body=b'other')], None, False),
        ('redirect-307', [response('307 Temporary Redirect', b'', extra='Location: <base>/t.zip\r\n'), response(body=b't')], None, False),
        ('redirect-chain-5', [response('302 Found', b'', extra=f'Location: <base>/r{i}\r\n') for i in range(5)] + [response(body=b'end')], None, False),
        ('redirect-chain-12', [response('302 Found', b'', extra=f'Location: <base>/r{i}\r\n') for i in range(12)] + [response(body=b'end')], None, False),
        ('redirect-no-location', [response('302 Found', b'')], None, False),
        ('gzip-encoded', [response(body=bytes.fromhex('1f8b08000000000000034b2c4acec82c4b0500d9ba5c1e07000000'), extra='Content-Encoding: gzip\r\n')], None, False),
        ('closed-without-response', [{'head': '', 'body': ''}], None, False),
        ('garbage-response', [{'head': 'NOT HTTP\r\n\r\n', 'body': ''}], None, False)]:
    add('fetch', path='/files/release.zip', responses=responses, length=length, stale=stale, case='fetch-' + name)
for invalid in [None, [], {}, {'op':'unknown'}, {'op':'normalize','path':123}, {'op':'launch','bytes':[256],'default':'x'}, {'op':'helper','args':[None]}, {'op':'archive','mode':'extract','id':'x','bytes':'','max_entries':-1,'max_bytes':0}, {'op':'archive','mode':'other','id':'x','bytes':'','max_entries':1,'max_bytes':1}, {'op':'archive','mode':'extract','id':'x','bytes':'abc','max_entries':1,'max_bytes':1}, {'op':'format','size':1073741824,'mbr':'00'}, {'op':'install','artifacts':[{'name':'x','operations':[],'layout':None,'files':[['../x','y']]}],'extra':[],'capacity':1,'execute':False}, {'op':'install','artifacts':[],'extra':[{'kind':9,'dest':'x'}],'capacity':1,'execute':False}, {'op':'catalog_install','exploit':0,'bootstrap':0,'firmware':False,'homebrew':False,'staging':{'a':[['/abs','x']]},'extra':[],'capacity':1,'execute':True}]:
    inputs.append(invalid)

output = root/'rust/verification/core-inputs.jsonl'
with output.open('w') as stream:
    for value in inputs:
        stream.write(json.dumps({'fn':'Execute','args':[json.dumps(value, ensure_ascii=False, separators=(',',':'))]}, ensure_ascii=False) + '\n')
print(f'Wrote {len(inputs)} original-behavior inputs to {output}')
