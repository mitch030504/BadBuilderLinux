"""Download-stage inputs for the C# characterization adapter: offline only, never expected answers."""
import hashlib
import json


def sha(text):
    return hashlib.sha256(text.encode()).hexdigest().upper()


def manifest(path, approved, trusted=None, version='local', asset='a.zip', **extra):
    value = {'VersionTag': version, 'AssetName': asset, 'ArchivePath': path, 'TrustedSHA256': trusted,
             'ApprovedSHA256': approved, 'UpdatedAtUtc': '2026-01-01T00:00:00+00:00'}
    value.update(extra)
    return json.dumps({k: v for k, v in value.items() if v is not ...}, indent=2)


URL = 'https://127.0.0.1:9/files/release.zip'


def inputs():
    cases = []

    def release(name, releases, policy, tag=None):
        cases.append(dict(op='release', releases=releases, policy=policy, tag=tag, case=name))

    r = lambda tag, draft=False, pre=False, created='2024-01-01T00:00:00Z', published=None: \
        dict(tag=tag, draft=draft, prerelease=pre, created=created, published=published)
    sets = {
        'mixed': [r('v1', published='2024-01-02T00:00:00Z'), r('v2-beta', pre=True, published='2024-03-01T00:00:00Z'),
                  r('v3-draft', draft=True, published='2024-04-01T00:00:00Z'), r('v1.1', published='2024-02-01T00:00:00Z')],
        'ties': [r('first', published='2024-01-01T00:00:00Z'), r('second', published='2024-01-01T00:00:00Z')],
        'created-only': [r('old', created='2023-01-01T00:00:00Z'), r('new', created='2023-06-01T00:00:00Z')],
        'offsets': [r('plus', published='2024-01-01T02:00:00+02:00'), r('utc', published='2024-01-01T00:30:00Z')],
        'published-older-than-created': [r('a', created='2024-05-01T00:00:00Z', published='2024-01-01T00:00:00Z'),
                                         r('b', created='2024-02-01T00:00:00Z')],
        'only-drafts': [r('d', draft=True)],
        'only-prerelease': [r('p', pre=True)],
        'empty': [],
        'case-tags': [r('V1', published='2024-01-01T00:00:00Z'), r('v1', published='2024-01-02T00:00:00Z')],
    }
    for name, releases in sets.items():
        for policy in range(3):
            for tag in ([None, 'v1', 'V1', 'v2-beta', 'v3-draft', 'second'] if policy == 2 else [None]):
                release(f'release-{name}-{policy}-{tag}', releases, policy, tag)

    def asset(name, assets, pattern):
        cases.append(dict(op='asset', assets=assets, pattern=pattern, name='Artifact', case=name))

    names = ['XeUnshackle-BETA-1.2.zip', 'xeunshackle-beta-1.3.ZIP', 'FreeMyXe-1.0.zip', 'source.tar.gz', 'İstanbul.zip',
             'ıdx.zip', 'straße.zip', 'ΣΑΣ.zip', '😀.zip', 'a.b.c', '.zip', 'noext']
    for pattern in ['XeUnshackle-BETA-*.zip', 'xeunshackle-beta-1.2.zip', 'FreeMyXe-*.zip', '*.zip', '*', '', '?.zip', '??.zip',
                    '*.tar.gz', '*.gz', 'i*.zip', 'İ*.zip', 'I*.zip', 'STRASSE.zip', 'STRAßE.ZIP', 'σασ.zip', '**', '*.*', '*.',
                    'a?b?c', '[*].zip', 'noext*', '*-1.?.zip', 'XeUnshackle*1.2*', '*BETA*', 'Free*', '?????????-1.0.zip']:
        asset(f'asset-{pattern}', names, pattern)
    asset('asset-none', [], '*')
    asset('asset-one', ['only.zip'], '*')

    for actual, expected in [('A' * 64, None), ('A' * 64, 'a' * 64), ('A' * 64, 'B' * 64), ('abc', 'ABC'), ('abc', 'abcd'), ('', '')]:
        cases.append(dict(op='hash', name='Artifact', actual=actual, expected=expected, case=f'hash-{actual[:3]}-{expected}'))

    good = sha('archive')

    def cached(name, files, man=None, ident='artifact'):
        cases.append(dict(op='cached', id=ident, files=files, manifest=man, case=name))

    one = [['a.zip', 'archive']]
    cached('cached-none', [])
    cached('cached-one', one)
    cached('cached-two', one + [['b.zip', 'other']])
    cached('cached-json-and-partial', one + [['x.json', '{}'], ['y.partial', 'p'], ['Z.JSON', '{}'], ['w.PARTIAL', 'p']])
    cached('cached-directory-ignored', one + [['folder', None]])
    cached('cached-manifest-absolute', one + [['b.zip', 'other']], manifest('<work>/downloads/artifact/b.zip', good))
    cached('cached-manifest-relative', one + [['b.zip', 'other']], manifest('b.zip', good))
    cached('cached-manifest-missing-file', one, manifest('<work>/downloads/artifact/gone.zip', good))
    cached('cached-manifest-missing-file-two', one + [['b.zip', 'o']], manifest('<work>/downloads/artifact/gone.zip', good))
    cached('cached-manifest-bad-json', one + [['b.zip', 'o']], '{not json')
    cached('cached-manifest-bad-approved', one + [['b.zip', 'o']], manifest('b.zip', 'xyz'))
    cached('cached-manifest-bad-trusted', one + [['b.zip', 'o']], manifest('b.zip', good, trusted='nothex'))
    cached('cached-manifest-blank-tag', one + [['b.zip', 'o']], manifest('b.zip', good, version='  '))
    cached('cached-manifest-blank-path', one + [['b.zip', 'o']], manifest('   ', good))
    cached('cached-manifest-no-time', one + [['b.zip', 'o']], manifest('b.zip', good, UpdatedAtUtc=...))
    cached('cached-manifest-local-time', one + [['b.zip', 'o']], manifest('b.zip', good, UpdatedAtUtc='2026-01-01T00:00:00'))
    cached('cached-manifest-lowercase', one + [['b.zip', 'o']], json.dumps({'versiontag': 'v', 'assetname': 'a', 'archivepath': 'b.zip',
                                                                           'approvedsha256': good}))
    cached('cached-manifest-duplicate-key', one + [['b.zip', 'o']],
           '{"VersionTag":"v","AssetName":"a","ArchivePath":"x.zip","ArchivePath":"b.zip","ApprovedSHA256":"' + good + '","UpdatedAtUtc":"2026-01-01T00:00:00Z"}')
    cached('cached-manifest-extra-field', one + [['b.zip', 'o']], manifest('b.zip', good, Extra='x'))
    cached('cached-manifest-null-trusted', one + [['b.zip', 'o']], manifest('b.zip', good, trusted=None))
    cached('cached-bad-id', one, ident='../x')

    def download(name, artifacts, cache=None, manifests=None, locals_=None, approve=()):
        cases.append(dict(op='download', artifacts=artifacts, cache=cache or {}, manifests=manifests or {},
                          locals=locals_ or [], approve=list(approve), case=name))

    a = lambda local=None, url=None, sha256=None, ident='artifact': dict(id=ident, name='Artifact ' + ident, local=local, url=url, sha256=sha256)
    local = [['a.zip', 'archive']]
    local_path = '<work>/local/a.zip'
    download('local-approved', [a('a.zip')], locals_=local, approve=[True])
    download('local-declined', [a('a.zip')], locals_=local, approve=[False])
    download('local-trusted-manifest', [a('a.zip')], locals_=local, manifests={'artifact': manifest(local_path, good, trusted=good)})
    download('local-trusted-mismatch', [a('a.zip')], locals_=local, manifests={'artifact': manifest(local_path, good, trusted='B' * 64)})
    download('local-reuse', [a('a.zip')], locals_=local, manifests={'artifact': manifest(local_path, good)})
    download('local-reuse-lowercase-hash', [a('a.zip')], locals_=local, manifests={'artifact': manifest(local_path, good.lower())})
    download('local-changed-bytes', [a('a.zip')], locals_=local, manifests={'artifact': manifest(local_path, 'C' * 64)}, approve=[True])
    download('local-other-path', [a('a.zip')], locals_=local, manifests={'artifact': manifest('<work>/local/other.zip', good)}, approve=[True])
    download('local-missing-file', [a('gone.zip')], locals_=local, approve=[True])
    cache = {'artifact': [['a.zip', 'archive']]}
    download('cached-approved', [a()], cache=cache, approve=[True])
    download('cached-declined', [a()], cache=cache, approve=[False])
    download('cached-reuse', [a()], cache=cache, manifests={'artifact': manifest('<work>/downloads/artifact/a.zip', good)})
    download('cached-reuse-relative', [a()], cache=cache, manifests={'artifact': manifest('a.zip', good)})
    download('cached-trusted', [a()], cache=cache, manifests={'artifact': manifest('a.zip', 'D' * 64, trusted=good)})
    download('cached-no-time', [a()], cache=cache, manifests={'artifact': manifest('a.zip', good, UpdatedAtUtc=...)}, approve=[True])
    download('cached-local-time', [a()], cache=cache, manifests={'artifact': manifest('a.zip', good, UpdatedAtUtc='2026-01-01T00:00:00')},
             approve=[True])
    download('cached-blank-path', [a()], cache=cache, manifests={'artifact': manifest('  ', good)}, approve=[True])
    download('cached-bad-manifest', [a()], cache=cache, manifests={'artifact': '[]'}, approve=[True])
    download('two-artifacts', [a('a.zip', ident='first'), a(ident='second')], cache={'second': [['s.zip', 'second']]}, locals_=local,
             approve=[True, True])
    download('two-artifacts-second-declined', [a('a.zip', ident='first'), a(ident='second')], cache={'second': [['s.zip', 'second']]},
             locals_=local, approve=[True, False])
    download('bad-id', [a('a.zip', ident='../x')], locals_=local, approve=[True])
    release_zip = {'artifact': [['release.zip', 'archive']]}
    download('direct-pinned-present', [a(url=URL, sha256=good.lower())], cache=release_zip)
    download('direct-unpinned-reuse', [a(url=URL)], cache=release_zip,
             manifests={'artifact': manifest('release.zip', good, version='direct', asset='release.zip')})
    download('direct-unpinned-changed', [a(url=URL)], cache=release_zip,
             manifests={'artifact': manifest('release.zip', 'E' * 64, version='direct', asset='release.zip')}, approve=[True])
    download('direct-http-url-falls-back', [a(url='http://127.0.0.1:9/files/release.zip')], cache=release_zip, approve=[True])
    download('direct-bad-pin-falls-back', [a(url=URL, sha256='nothex')], cache=release_zip, approve=[True])
    download('direct-no-file-name-falls-back', [a(url='https://127.0.0.1:9/')], cache=release_zip, approve=[True])
    download('direct-pinned-mismatch-tries-download', [a(url=URL, sha256='F' * 64)], cache=release_zip)
    download('direct-local-override', [a('a.zip', url=URL, sha256=good)], locals_=local)
    download('direct-local-override-mismatch', [a('a.zip', url=URL, sha256='F' * 64)], locals_=local)
    return cases
