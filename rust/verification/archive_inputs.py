"""Archive inputs for the C# characterization adapter: built here, deterministic, never expected answers."""
import gzip
import io
import subprocess
import tarfile
import tempfile
import zipfile
import zlib
from pathlib import Path

LIMIT = 1 << 40


def zip_bytes(entries, compression=zipfile.ZIP_DEFLATED):
    """entries: (name, data | None for a directory, unix mode or None)."""
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, 'w', compression) as archive:
        for name, data, mode in entries:
            info = zipfile.ZipInfo(name, date_time=(2020, 1, 1, 0, 0, 0))
            info.compress_type = compression
            if mode is not None:
                info.create_system = 3
                info.external_attr = mode << 16
            archive.writestr(info, b'' if data is None else data)
    return buffer.getvalue()


def tar_bytes(entries):
    """entries: (name, kind, data or link target)."""
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode='w', format=tarfile.GNU_FORMAT) as archive:
        for name, kind, payload in entries:
            info = tarfile.TarInfo(name)
            info.mtime = 0
            if kind == 'file':
                info.size = len(payload)
                archive.addfile(info, io.BytesIO(payload))
                continue
            info.type = {'dir': tarfile.DIRTYPE, 'symlink': tarfile.SYMTYPE, 'link': tarfile.LNKTYPE,
                         'fifo': tarfile.FIFOTYPE}[kind]
            if kind in ('symlink', 'link'):
                info.linkname = payload
            archive.addfile(info)
    return buffer.getvalue()


def gzip_bytes(data, name):
    buffer = io.BytesIO()
    with gzip.GzipFile(filename=name, mode='wb', fileobj=buffer, mtime=0) as stream:
        stream.write(data)
    return buffer.getvalue()


def seven_bytes(entries, level=5):
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder, 'in')
        root.mkdir()
        names = []
        for name, data in entries:
            path = root / name
            if data is None:
                path.mkdir(parents=True, exist_ok=True)
            else:
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_bytes(data)
            names.append(name)
        out = Path(folder, 'out.7z')
        subprocess.run(['7z', 'a', '-t7z', f'-mx={level}', '-mtm=off', '-mtc=off', '-mta=off', str(out), *names],
                       cwd=root, check=True, capture_output=True)
        return out.read_bytes()


def seven_symlink_bytes():
    with tempfile.TemporaryDirectory() as folder:
        root = Path(folder, 'in')
        root.mkdir()
        Path(root, 'target.txt').write_bytes(b'target')
        Path(root, 'link').symlink_to('target.txt')
        out = Path(folder, 'out.7z')
        subprocess.run(['7z', 'a', '-t7z', '-snl', '-mtm=off', '-mtc=off', '-mta=off', str(out), 'link', 'target.txt'],
                       cwd=root, check=True, capture_output=True)
        return out.read_bytes()


def vint(value):
    out = bytearray()
    while True:
        byte = value & 0x7F
        value >>= 7
        out.append(byte | (0x80 if value else 0))
        if not value:
            return bytes(out)


def rar_block(kind, flags, body, extra=b'', data=None):
    fields = vint(kind) + vint(flags | (0x01 if extra else 0) | (0x02 if data is not None else 0))
    if extra:
        fields += vint(len(extra))
    if data is not None:
        fields += vint(len(data))
    fields += body + extra
    header = vint(len(fields)) + fields
    return zlib.crc32(header).to_bytes(4, 'little') + header + (data or b'')


def rar_bytes(entries):
    """A RAR 5 archive of stored entries: (name, data | None for a directory, symlink target or None)."""
    out = b'Rar!\x1a\x07\x01\x00' + rar_block(1, 0, vint(0))
    for name, data, link in entries:
        directory = data is None
        payload = b'' if directory else data
        flags = (0x01 if directory else 0) | (0x04 if not directory else 0)
        body = vint(flags) + vint(len(payload)) + vint(0o40755 if directory else (0o120777 if link else 0o100644))
        if not directory:
            body += zlib.crc32(payload).to_bytes(4, 'little')
        encoded = name.encode()
        body += vint(0) + vint(1) + vint(len(encoded)) + encoded
        extra = b''
        if link:
            target = link.encode()
            record = vint(5) + vint(1) + vint(0) + vint(len(target)) + target
            extra = vint(len(record)) + record
        out += rar_block(2, 0, body, extra, None if directory else payload)
    return out + rar_block(5, 0, vint(0))


def check_rar(data):
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder, 'check.rar')
        path.write_bytes(data)
        result = subprocess.run(['unrar', 't', str(path)], capture_output=True, text=True)
        if 'All OK' not in result.stdout:
            raise SystemExit(f'Generated RAR failed unrar t:\n{result.stdout}{result.stderr}')
    return data


def corrupt_zip_crc(data):
    data = bytearray(data)
    data[14] ^= 0xFF
    central = data.rfind(b'PK\x01\x02')
    data[central + 16] ^= 0xFF
    return bytes(data)


def inputs():
    xex = b'XEX2' + bytes(range(64))
    cases = []

    def extract(data, name, *, mode='extract', ident='test-artifact', entries=100_000, limit=LIMIT):
        cases.append(dict(op='archive', mode=mode, id=ident, bytes=data.hex(), max_entries=entries, max_bytes=limit, case=name))

    basic = [('Apps/', None, None), ('Apps/Aurora/', None, None), ('Apps/Aurora/Aurora.xex', xex, None),
             ('Apps/Aurora/data.bin', b'data' * 100, None), ('readme.txt', b'hello', None)]
    zips = {
        'basic': zip_bytes(basic),
        'stored': zip_bytes(basic, zipfile.ZIP_STORED),
        'bzip2': zip_bytes(basic, zipfile.ZIP_BZIP2),
        'lzma': zip_bytes(basic, zipfile.ZIP_LZMA),
        'root-xex': zip_bytes([('default.xex', xex, None), ('Content/x.bin', b'x', None)]),
        'many-xex': zip_bytes([('b.xex', xex, None), ('A.XEX', xex, None), ('sub/c.xex', xex, None), ('sub/D.Xex', xex, None)]),
        'no-xex': zip_bytes([('a.txt', b'a', None)]),
        'duplicate': zip_bytes([('a.txt', b'1', None), ('a.txt', b'2', None)]),
        'case-collision': zip_bytes([('A.txt', b'1', None), ('a.txt', b'2', None)]),
        'traversal': zip_bytes([('../evil.txt', b'x', None)]),
        'inner-traversal': zip_bytes([('a/../../evil.txt', b'x', None)]),
        'harmless-dots': zip_bytes([('a/./b/../c.txt', b'x', None)]),
        'absolute': zip_bytes([('/abs.txt', b'x', None)]),
        'backslash': zip_bytes([('dir\\file.txt', b'x', None)]),
        'drive': zip_bytes([('C:/x.txt', b'x', None)]),
        'file-then-dir': zip_bytes([('a', b'file', None), ('a/b', b'x', None)]),
        'dir-then-file': zip_bytes([('a/b', b'x', None), ('a', b'file', None)]),
        'reserved': zip_bytes([('con.txt', b'x', None)]),
        'reserved-dir': zip_bytes([('aux/x.txt', b'x', None)]),
        'colon': zip_bytes([('a:b.txt', b'x', None)]),
        'question': zip_bytes([('q?.txt', b'x', None)]),
        'trailing-dot': zip_bytes([('x.', b'x', None)]),
        'trailing-space': zip_bytes([('y ', b'x', None)]),
        'dot-entries': zip_bytes([('./', None, None), ('./x.txt', b'x', None)]),
        'empty': zip_bytes([]),
        'empty-file': zip_bytes([('empty.bin', b'', None)]),
        'unicode': zip_bytes([('é/😀.xex', xex, None), ('ß.txt', b'x', None)]),
        'long-name': zip_bytes([('a' * 256 + '.txt', b'x', None)]),
        'max-name': zip_bytes([('a' * 251 + '.txt', b'x', None)]),
        'symlink': zip_bytes([('link', b'/etc/passwd', 0o120777), ('file.txt', b'x', 0o100644)]),
        'bad-crc': corrupt_zip_crc(zip_bytes([('a.txt', b'payload' * 10, None)])),
        'bad-crc-stored': corrupt_zip_crc(zip_bytes([('a.txt', b'payload' * 10, None)], zipfile.ZIP_STORED)),
    }
    whole = zips['basic']
    zips['truncated'] = whole[:len(whole) // 2]
    zips['dot-duplicates'] = zip_bytes([('./', None, None), ('./', None, None), ('x.txt', b'x', None)])
    deflated = bytearray(zip_bytes([('a.txt', bytes(range(256)) * 8, None)]))
    data_at = 30 + len('a.txt')
    for offset in range(data_at + 2, data_at + 12):
        deflated[offset] ^= 0xA5
    zips['bad-deflate'] = bytes(deflated)
    method = bytearray(zip_bytes([('a.txt', b'payload', None)], zipfile.ZIP_STORED))
    method[8] = 99
    method[method.rfind(b'PK\x01\x02') + 10] = 99
    zips['unknown-method'] = bytes(method)
    zips['no-central'] = whole[:whole.rfind(b'PK\x01\x02')]
    for name, data in zips.items():
        extract(data, 'zip-' + name)
    for name in ['basic', 'root-xex', 'many-xex', 'no-xex', 'unicode', 'traversal', 'truncated', 'duplicate']:
        extract(zips[name], 'zip-entries-' + name, mode='entries')
        extract(zips[name], 'zip-entries-root-' + name, mode='entries_root')
    extract(zips['basic'], 'zip-twice', mode='twice')
    extract(zips['basic'], 'zip-entry-limit', entries=2)
    extract(zips['basic'], 'zip-entry-limit-exact', entries=5)
    extract(zips['basic'], 'zip-byte-limit', limit=468)
    extract(zips['basic'], 'zip-byte-limit-exact', limit=469)
    extract(zips['basic'], 'zip-byte-limit-zero', limit=0)
    for ident in ['', '../x', 'a/b', 'CON', 'a b', 'é']:
        extract(zips['basic'], 'zip-id-' + ident, ident=ident)

    tars = {
        'basic': tar_bytes([('Apps', 'dir', None), ('Apps/Aurora.xex', 'file', xex), ('notes.txt', 'file', b'n' * 700)]),
        'symlink': tar_bytes([('link', 'symlink', '/etc/passwd')]),
        'hardlink': tar_bytes([('a.txt', 'file', b'a'), ('b.txt', 'link', 'a.txt')]),
        'fifo': tar_bytes([('pipe', 'fifo', None)]),
        'traversal': tar_bytes([('../evil.txt', 'file', b'x')]),
        'long-name': tar_bytes([('d' * 120 + '/f.xex', 'file', xex)]),
        'unicode': tar_bytes([('é😀.xex', 'file', xex)]),
        'empty': tar_bytes([]),
        'dir-only': tar_bytes([('only', 'dir', None)]),
        'case-collision': tar_bytes([('A.txt', 'file', b'1'), ('a.txt', 'file', b'2')]),
    }
    tars['truncated'] = tars['basic'][:700]
    tars['truncated-data'] = tars['basic'][:1024 + 600]
    tars['char-device'] = tar_bytes([('dev', 'fifo', None)]).replace(b'6', b'3', 0)
    import bz2
    import lzma
    tars['bzip2-tar'] = bz2.compress(tars['basic'])
    tars['xz-tar'] = lzma.compress(tars['basic'])
    tars['bzip2-file'] = bz2.compress(b'plain data')
    tars['xz-file'] = lzma.compress(b'plain data')
    for name, data in tars.items():
        extract(data, 'tar-' + name)
    extract(tars['basic'], 'tar-entries', mode='entries')

    gz = {
        'named': gzip_bytes(xex, 'payload.xex'),
        'unnamed': gzip_bytes(xex, ''),
        'named-dir': gzip_bytes(b'x', 'dir/inner.txt'),
        'traversal': gzip_bytes(b'x', '../evil.txt'),
        'compressed-tar': gzip_bytes(tars['basic'], 'basic.tar'),
        'unicode': gzip_bytes(b'x', 'é.txt'),
        'empty': gzip_bytes(b'', 'empty.bin'),
    }
    good = gz['named']
    gz['bad-crc'] = good[:-8] + bytes([good[-8] ^ 0xFF]) + good[-7:]
    gz['bad-size'] = good[:-4] + (len(xex) + 1).to_bytes(4, 'little')
    gz['truncated'] = good[:len(good) - 6]
    for name, data in gz.items():
        extract(data, 'gzip-' + name)
    extract(gz['named'], 'gzip-entries', mode='entries')

    sevens = {
        'basic': seven_bytes([('Apps', None), ('Apps/Aurora.xex', xex), ('Apps/data.bin', b'd' * 4000)]),
        'stored': seven_bytes([('Apps/Aurora.xex', xex), ('readme.txt', b'hello')], level=0),
        'unicode': seven_bytes([('é/😀.xex', xex)]),
        'empty-file': seven_bytes([('empty.bin', b''), ('x.txt', b'x')]),
        'many-xex': seven_bytes([('b.xex', xex), ('A.XEX', xex), ('sub/c.xex', xex)]),
        'case-collision': seven_bytes([('dir/A.txt', b'1'), ('Dir2/a.txt', b'2')]),
    }
    sevens['truncated'] = sevens['basic'][:len(sevens['basic']) // 2]
    sevens['symlink'] = seven_symlink_bytes()
    stored = bytearray(sevens['stored'])
    stored[40] ^= 0xFF
    sevens['bad-stored-data'] = bytes(stored)
    sevens['header-crc'] = sevens['basic'][:8] + bytes([sevens['basic'][8] ^ 0xFF]) + sevens['basic'][9:]
    sevens['bad-data'] = sevens['basic'][:40] + bytes(b ^ 0x5A for b in sevens['basic'][40:60]) + sevens['basic'][60:]
    for name, data in sevens.items():
        extract(data, '7z-' + name)
    extract(sevens['many-xex'], '7z-entries', mode='entries')
    extract(sevens['basic'], '7z-byte-limit', limit=100)

    rars = {
        'basic': check_rar(rar_bytes([('Apps', None, None), ('Apps/Aurora.xex', xex, None), ('readme.txt', b'hello', None)])),
        'unicode': check_rar(rar_bytes([('é😀.xex', xex, None)])),
        'traversal': rar_bytes([('../evil.txt', b'x', None)]),
        'symlink': check_rar(rar_bytes([('link', b'', '/etc/passwd'), ('file.txt', b'x', None)])),
        'case-collision': check_rar(rar_bytes([('A.txt', b'1', None), ('a.txt', b'2', None)])),
        'reserved': check_rar(rar_bytes([('nul.txt', b'x', None)])),
        'many-xex': check_rar(rar_bytes([('b.xex', xex, None), ('A.XEX', xex, None)])),
    }
    good = rars['basic']
    rars['bad-crc'] = good[:-12] + bytes([good[-12] ^ 0xFF]) + good[-11:]
    rars['truncated'] = good[:len(good) // 2]
    rars['bad-header-crc'] = good[:8] + bytes([good[8] ^ 0xFF]) + good[9:]
    rars['signature-and-garbage'] = b'Rar!\x1a\x07\x01\x00' + bytes(range(40))
    for name, data in rars.items():
        extract(data, 'rar-' + name)
    extract(rars['many-xex'], 'rar-entries', mode='entries')

    for name, data in {'garbage': bytes(range(256)) * 4, 'zero-length': b'', 'text': b'not an archive\n',
                       'pk-only': b'PK', 'rar-signature-only': b'Rar!\x1a\x07\x01\x00',
                       '7z-signature-only': b"7z\xbc\xaf\x27\x1c"}.items():
        extract(data, 'unknown-' + name)
        extract(data, 'unknown-entries-' + name, mode='entries')
    return cases
