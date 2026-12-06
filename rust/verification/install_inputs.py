"""Install-planning inputs for the C# characterization adapter: staged files and operations, never answers."""
import itertools

COPY_DIRECTORY, COPY_FILE, WRITE_FILE, RENAME_FILE = range(4)
GiB = 1024 ** 3


def op(kind, dest, source=None, contents=None, allowed=None, optional=None):
    value = {'kind': kind, 'dest': dest}
    if optional is not None:
        value['optional'] = optional
    if source is not None:
        value['source'] = source
    if contents is not None:
        value['contents'] = contents
    if allowed is not None:
        value['allowed'] = allowed
    return value


def extra(config='Exploit: x'):
    return [op(WRITE_FILE, 'name.txt', contents='USB Storage Device'),
            op(WRITE_FILE, 'info.txt', contents='This drive was created with BadBuilder by Pdawg.\n'
                                                 'https://github.com/Pdawg-bytes/BadBuilder\n\nConfiguration:\n' + config)]


# Staged archive contents per catalog artifact, shaped like the real releases.
STAGING = {
    'exploit-abadavatar': [['BadUpdatePayload/default.xex', 'avatar payload'], ['Content/0000000000000000/avatar.bin', 'a' * 300]],
    'exploit-abadavatar-1-3-beta': [['BadUpdatePayload/default.xex', 'beta payload'], ['Content/0000000000000000/beta.bin', 'b' * 200],
                                    ['Content/empty', None]],
    'exploit-badupdate': [['Rock Band Blitz/BadUpdatePayload/default.xex', 'rbb payload'], ['Rock Band Blitz/Content/save.dat', 's' * 500]],
    'bootstrap-xeunshackle': [['XeUnshackle-BETA/BadUpdatePayload/default.xex', 'xeunshackle'], ['XeUnshackle-BETA/Apps/Dash/dash.xex', 'dash'],
                              ['XeUnshackle-BETA/readme.txt', 'read me']],
    'bootstrap-freemyxe': [['FreeMyXe.xex', 'freemyxe'], ['notes.txt', 'n']],
    'bootstrap-xeunshackle-max': [['XeUnshackle-Max/BadUpdatePayload/default.xex', 'max'], ['XeUnshackle-Max/BadUpdatePayload/xke.bin', 'k' * 70],
                                  ['XeUnshackle-Max/launch.ini', '[Paths]\nDefault = Usb:\\Apps\\Aurora\\Aurora.xex\n'],
                                  ['XeUnshackle-Max/Plugins/network.xex', 'not installed']],
    'exploit-peerpressure': [['BadUpdatePayload/' + name, name] for name in [
        'default.xex', 'BadUpdateExploit-2ndStage.bin', 'BadUpdateExploit-3rdStage.bin', 'BadUpdateExploit-4thStage.bin',
        'BadUpdateExploit-Data.bin', 'SoftmodData.zip', 'bootanim.xex', 'update_data.bin', 'xke_update.bin',
        'SoftmodExtras/SoftmodExtras.ini', 'SoftmodExtras/Xell/boot.ini', 'SoftmodExtras/Xell/xell-2f.bin']] +
        [['Content/0000000000000000/5841122D/00000001/DaTArrest_Xbox360BadUpdate', 'd' * 9000]],
    'homebrew-aurora': [['Aurora.xex', 'aurora'], ['Skins/Default/skin.xzp', 'skin'], ['Data', None]],
    'homebrew-xexmenu': [['Apps/XeXMenu/default.xex', 'xexmenu']],
    'homebrew-simple360nandflasher': [['Simple 360 NAND Flasher/default.xex', 'flasher'], ['Simple 360 NAND Flasher/é ünïcode.txt', 'é']],
    'badupdate-gamedata': [['Content/0000000000000000/gamedata.bin', 'g' * 1000]],
    'dashboard-update': [['$SystemUpdate/su20076000_00000000', 'u' * 4000], ['$SystemUpdate/xboxupd.bin', 'x']],
}


def inputs():
    cases = []

    def install(name, artifacts, operations=None, capacity=GiB, execute=True, mount=None):
        case = dict(op='install', artifacts=artifacts, extra=operations if operations is not None else [],
                    capacity=capacity, execute=execute, case=name)
        if mount is not None:
            case['mount'] = mount
        cases.append(case)

    def catalog(name, exploit, bootstrap, firmware, homebrew, staging, operations=None, capacity=GiB, execute=True):
        cases.append(dict(op='catalog_install', exploit=exploit, bootstrap=bootstrap, firmware=firmware, homebrew=homebrew,
                          staging=staging, extra=operations if operations is not None else extra(), capacity=capacity,
                          execute=execute, case=name))

    for exploit, bootstrap, homebrew in itertools.product(range(4), range(3), [False, True]):
        catalog(f'catalog-{exploit}-{bootstrap}-{int(homebrew)}', exploit, bootstrap, False, homebrew, STAGING)
    catalog('catalog-firmware', 2, 0, True, False, STAGING)
    catalog('catalog-firmware-missing-layout', 2, 0, True, False, {})
    catalog('catalog-plan-only', 0, 1, False, True, STAGING, execute=False)
    catalog('catalog-tight-capacity', 0, 0, False, False, STAGING, capacity=16 * 1024 * 1024)
    catalog('catalog-no-extra', 1, 0, False, False, STAGING, operations=[])
    without_payload = dict(STAGING, **{'exploit-abadavatar': [['BadUpdatePayload/other.xex', 'x'], ['Content/a', 'a']]})
    catalog('catalog-xeunshackle-overwrite-missing', 0, 0, False, False, without_payload)
    catalog('catalog-freemyxe-overwrite-missing', 0, 1, False, False, without_payload)
    two_tops = dict(STAGING, **{'bootstrap-xeunshackle': STAGING['bootstrap-xeunshackle'] + [['Other/x.txt', 'x']]})
    catalog('catalog-xeunshackle-two-folders', 1, 0, False, False, two_tops)
    no_layout = dict(STAGING, **{'exploit-abadavatar-1-3-beta': [['BadUpdatePayload/default.xex', 'p']]})
    catalog('catalog-beta-missing-content', 1, 0, False, False, no_layout)
    clash = dict(STAGING, **{'homebrew-xexmenu': [['BadUpdatePayload/default.xex', 'clash']]})
    catalog('catalog-homebrew-collision', 0, 0, False, True, clash)
    case_clash = dict(STAGING, **{'homebrew-xexmenu': [['badupdatepayload/DEFAULT.XEX', 'clash']]})
    catalog('catalog-homebrew-case-collision', 0, 1, False, True, case_clash)
    catalog('catalog-bad-selection', 7, 0, False, False, STAGING)

    files = [['dir/a.txt', 'alpha'], ['dir/sub/b.txt', 'beta'], ['dir/empty', None], ['root.txt', 'root']]
    plain = {'name': 'Plain', 'layout': None, 'files': files}
    install('copy-directory-root', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')])])
    install('copy-directory-nested', [dict(plain, operations=[op(COPY_DIRECTORY, 'Apps/Tool', 'dir')])])
    install('copy-file', [dict(plain, operations=[op(COPY_FILE, 'Apps/root.bin', 'root.txt')])])
    install('copy-file-missing', [dict(plain, operations=[op(COPY_FILE, 'x.txt', 'missing.txt')])])
    install('copy-directory-missing', [dict(plain, operations=[op(COPY_DIRECTORY, 'x', 'missing')])])
    install('copy-file-is-directory', [dict(plain, operations=[op(COPY_FILE, 'x', 'dir')])])
    install('write-file', [dict(plain, operations=[op(WRITE_FILE, 'a/b/c.txt', contents='é ünïcode\n')])])
    install('write-file-empty', [dict(plain, operations=[op(WRITE_FILE, 'empty.txt', contents='')])])
    install('write-file-null', [dict(plain, operations=[op(WRITE_FILE, 'null.txt')])])
    install('rename', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.'), op(RENAME_FILE, 'renamed.txt', 'root.txt')])])
    install('rename-chain', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.'), op(RENAME_FILE, 'r1.txt', 'root.txt'),
                                                     op(RENAME_FILE, 'r2.txt', 'r1.txt')])])
    install('rename-missing', [dict(plain, operations=[op(RENAME_FILE, 'renamed.txt', 'nowhere.txt')])])
    install('rename-no-source', [dict(plain, operations=[op(RENAME_FILE, 'renamed.txt')])])
    install('rename-case', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.'), op(RENAME_FILE, 'ROOT2.txt', 'ROOT.TXT')])])
    install('rename-onto-allowed', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.'),
                                                            op(RENAME_FILE, 'dir/a.txt', 'root.txt', allowed=['dir/a.txt'])])])
    install('rename-onto-forbidden', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.'), op(RENAME_FILE, 'dir/a.txt', 'root.txt')])])
    install('collision-two-artifacts', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')]),
                                        dict(plain, name='Other', operations=[op(COPY_FILE, 'root.txt', 'root.txt')])])
    install('collision-case', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')]),
                               dict(plain, name='Other', operations=[op(WRITE_FILE, 'ROOT.TXT', contents='x')])])
    install('overwrite-allowed', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')]),
                                  dict(plain, name='Other', operations=[op(WRITE_FILE, 'root.txt', contents='new', allowed=['root.txt'])])])
    install('overwrite-allowed-unmatched', [dict(plain, operations=[op(WRITE_FILE, 'x.txt', contents='x', allowed=['y.txt'])])])
    install('overwrite-allowed-case', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')]),
                                       dict(plain, name='Other', operations=[op(WRITE_FILE, 'ROOT.txt', contents='new', allowed=['root.TXT'])])])
    install('extra-overwrites', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')])], operations=[op(WRITE_FILE, 'root.txt', contents='extra')])
    install('extra-rename', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')])], operations=[op(RENAME_FILE, 'moved.txt', 'root.txt')])
    install('extra-copy-without-staging', [dict(plain, operations=[op(COPY_DIRECTORY, '.', '.')])], operations=[op(COPY_FILE, 'x.txt', 'root.txt')])
    install('shape-file-and-directory', [dict(plain, operations=[op(COPY_DIRECTORY, 'x', 'dir'), op(WRITE_FILE, 'x', contents='f')])])
    install('shape-file-beneath-file', [dict(plain, operations=[op(WRITE_FILE, 'a', contents='1'), op(WRITE_FILE, 'a/b', contents='2')])])
    install('shape-case-beneath', [dict(plain, operations=[op(WRITE_FILE, 'A', contents='1'), op(WRITE_FILE, 'a/b', contents='2')])])
    install('no-operations', [dict(plain, operations=[])])
    install('no-artifacts', [], operations=extra())
    install('escape-source', [dict(plain, operations=[op(COPY_FILE, 'x', '../outside.txt')])])
    install('escape-dest', [dict(plain, operations=[op(WRITE_FILE, '../x', contents='x')])])
    install('dest-absolute', [dict(plain, operations=[op(WRITE_FILE, '/abs.txt', contents='x')])])
    install('dest-reserved', [dict(plain, operations=[op(WRITE_FILE, 'aux.txt', contents='x')])])
    install('dest-colon', [dict(plain, operations=[op(WRITE_FILE, 'a:b', contents='x')])])
    install('dest-backslash', [dict(plain, operations=[op(WRITE_FILE, 'a\\b.txt', contents='x')])])
    install('dest-dots', [dict(plain, operations=[op(WRITE_FILE, 'a/./b/../c.txt', contents='x')])])
    install('source-backslash', [dict(plain, operations=[op(COPY_FILE, 'x.txt', 'dir\\a.txt')])])
    install('source-dots', [dict(plain, operations=[op(COPY_FILE, 'x.txt', './dir/./a.txt')])])
    sub = {'name': 'Sub', 'layout': {'single': True}, 'files': [['Top/inner/x.txt', 'x'], ['Top/y.txt', 'y']]}
    install('subfolder', [dict(sub, operations=[op(COPY_DIRECTORY, '.', '<SUBFOLDER>/.')])])
    install('subfolder-file', [dict(sub, operations=[op(COPY_FILE, 'y.txt', '<subfolder>/y.txt')])])
    install('subfolder-two', [dict(sub, files=sub['files'] + [['Second/z.txt', 'z']], layout=None,
                                   operations=[op(COPY_DIRECTORY, '.', '<SUBFOLDER>')])])
    install('subfolder-none', [dict(sub, files=[['loose.txt', 'l']], layout=None, operations=[op(COPY_DIRECTORY, '.', '<SUBFOLDER>')])])
    install('layout-single-violated', [dict(sub, files=sub['files'] + [['Second/z.txt', 'z']], operations=[op(COPY_DIRECTORY, '.', '.')])])
    install('layout-required-missing', [dict(plain, layout={'required': ['dir', 'missing'], 'single': False}, operations=[op(COPY_DIRECTORY, '.', '.')])])
    install('layout-required-present', [dict(plain, layout={'required': ['dir/a.txt', 'dir/empty', '.'], 'single': False},
                                             operations=[op(COPY_DIRECTORY, '.', '.')])])
    install('layout-required-escape', [dict(plain, layout={'required': ['../x'], 'single': False}, operations=[op(COPY_DIRECTORY, '.', '.')])])
    big = {'name': 'Big', 'layout': None, 'files': [['big.bin', 'z' * 20000]], 'operations': [op(COPY_DIRECTORY, '.', '.')]}
    overhead = 16 * 1024 * 1024
    for name, capacity in [('capacity-exact', 20000 + overhead), ('capacity-short', 20000 + overhead - 1), ('capacity-zero', 0)]:
        install(name, [big], capacity=capacity)
    install('plan-only', [dict(plain, operations=[op(COPY_DIRECTORY, 'Apps/Tool', 'dir')])], execute=False)
    install('unicode-names', [{'name': 'Uni', 'layout': None, 'files': [['é/ü.txt', 'ü'], ['ß.txt', 'ß']],
                               'operations': [op(COPY_DIRECTORY, 'Ünï', '.')]}])
    install('long-dest', [dict(plain, operations=[op(WRITE_FILE, 'a' * 256, contents='x')])])
    # 2.5.0: optional overlays, shape checks, the FAT32 cluster estimate and the mount checks.
    first = {'name': 'First', 'layout': None, 'files': [['same.bin', 'first'], ['keep.txt', 'k']], 'operations': [op(COPY_DIRECTORY, '.', '.')]}
    second = {'name': 'Second', 'layout': None, 'files': [['same.bin', 'second!']]}
    install('optional-overlay-collides', [first, dict(second, operations=[op(COPY_DIRECTORY, '.', '.', optional=['SAME.bin'])])])
    install('optional-overlay-alone', [dict(second, operations=[op(COPY_DIRECTORY, '.', '.', optional=['same.bin'])])])
    install('optional-overlay-absent', [dict(second, operations=[op(COPY_DIRECTORY, '.', '.', optional=['other.bin', 'Third.bin'])])])
    install('optional-and-required', [first, dict(second, operations=[op(COPY_DIRECTORY, '.', '.', allowed=['same.bin'],
                                                                         optional=['Same.BIN'])])])
    install('optional-on-rename', [dict(second, operations=[op(COPY_DIRECTORY, '.', '.'),
                                                            op(RENAME_FILE, 'moved.bin', 'same.bin', optional=['moved.bin'])])])
    install('required-unmatched-order', [dict(second, operations=[op(COPY_DIRECTORY, '.', '.', allowed=['z.bin', 'A.bin', 'z.BIN'])])])
    install('file-beneath-file', [], operations=[op(WRITE_FILE, 'Apps/tool', contents='t'), op(WRITE_FILE, 'apps/TOOL/inner.txt', contents='i')])
    install('directory-beneath-file', [dict(plain, operations=[op(COPY_DIRECTORY, 'Apps/root.txt/sub', 'dir')])],
            operations=[op(WRITE_FILE, 'apps/ROOT.TXT', contents='r')])
    install('file-equals-directory', [dict(plain, operations=[op(COPY_DIRECTORY, 'Apps', 'dir')])], operations=[op(WRITE_FILE, 'APPS', contents='r')])
    names = {'name': 'Names', 'layout': None, 'operations': [op(COPY_DIRECTORY, 'Apps', '.')],
             'files': [[f'folder {index:02d} with a long name/file {index:03d} with an even longer name.txt', 'x' * (index * 397)]
                       for index in range(40)] + [['Empty Folder', None], ['a/b/c/d/e.txt', '']]}
    for capacity in [GiB, 4 * GiB, 64 * GiB, 2**31 * 512 - 512, 2**31 * 512]:
        install(f'cluster-estimate-{capacity}', [names], capacity=capacity, execute=False)
    for mount in ['mounted', 'unmounted', 'lost']:
        install(f'mount-{mount}', [first], mount=mount)
    return cases
