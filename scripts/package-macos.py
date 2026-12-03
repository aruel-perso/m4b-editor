#!/usr/bin/env python3
"""Build native ARM64 app + drag-to-Applications DMG, with corresponding sources."""
import argparse
import os
import platform
import plistlib
import shutil
import subprocess
import tempfile
from pathlib import Path
from release_common import archive, ROOT, VERSION, SOURCES, verify_media, copy_source, copy_media_sources, copy_runtime_media, runtime_media_layout, runtime_media_manifest, copy_licenses, checksums, license_sidecar
from importlib.util import spec_from_file_location, module_from_spec

def load(name):
    spec = spec_from_file_location(name, ROOT/f'scripts/{name}.py')
    module = module_from_spec(spec); spec.loader.exec_module(module)
    return module

def install_app_icon(resources, info):
    icon = 'app.icns'
    shutil.copy2(ROOT/'packaging/icons'/icon, resources/icon)
    info['CFBundleIconFile'] = icon

def install_media_compatibility_links(binaries):
    for name in ('ffmpeg', 'ffprobe'):
        (binaries/name).symlink_to(Path('bin')/name)

def main():
    p = argparse.ArgumentParser(description=__doc__)
    p.add_argument('--legacy', action='store_true', help='Build exact old helper bundle and asset names')
    p.add_argument('--out',type=Path,default=ROOT/f'dist/release-{VERSION}')
    p.add_argument('--scratch',type=Path,default=Path(os.environ.get('TMPDIR','/root/.hermes/cache/scratch')))
    a = p.parse_args()
    if platform.system() != 'Darwin' or platform.machine() != 'arm64': p.error('Native macOS ARM64 required')
    os.environ['MACOSX_DEPLOYMENT_TARGET'] = '11.0'
    subprocess.run(['cargo','build','--locked','--release','--target','aarch64-apple-darwin','-p','m4b-editor-desktop','-p','m4b-editor-cli'],cwd=ROOT,check=True)
    media = ROOT/'vendor/macos-media'; verify_media(media,'macos-aarch64')
    a.out.mkdir(parents=True,exist_ok=True); a.scratch.mkdir(parents=True,exist_ok=True)
    output = a.out.resolve(); name = f'M4B-Editor-{VERSION}-macos-aarch64'
    if a.legacy: name = f'm4b-Craft-{VERSION}-macos-aarch64'
    with tempfile.TemporaryDirectory(prefix='m4b-macos-',dir=a.scratch) as temporary:
        stage = Path(temporary)/'disk'; stage.mkdir()
        app = stage/'M4B Editor.app'; contents = app/'Contents'
        binaries = contents/'MacOS'; binaries.mkdir(parents=True)
        resources = contents/'Resources'; resources.mkdir()
        for src,dest in [('m4b-editor','m4b-editor'),('m4b-editor-cli','m4b-editor-cli')]:
            shutil.copy2(ROOT/'target/aarch64-apple-darwin/release'/src,binaries/dest)
        copy_runtime_media(media, binaries, 'macos-aarch64')
        for binary in (path for path in binaries.rglob("*") if path.is_file()):
            binary.chmod(0o755); load('verify-macos').verify(binary)
        info = dict(CFBundleName='M4B Editor',CFBundleDisplayName='M4B Editor',CFBundleExecutable='m4b-editor',
            CFBundleIdentifier='org.m4bcraft.desktop',CFBundlePackageType='APPL',
            CFBundleShortVersionString=VERSION.split('-')[0],CFBundleVersion=VERSION.split('-')[0],
            LSMinimumSystemVersion='11.0',NSHighResolutionCapable=True,
            CFBundleDocumentTypes=[dict(CFBundleTypeName='M4B Editor project',CFBundleTypeRole='Editor',
                LSHandlerRank='Owner',LSItemContentTypes=['org.m4bcraft.project'])],
            UTExportedTypeDeclarations=[dict(UTTypeIdentifier='org.m4bcraft.project',
                UTTypeDescription='M4B Editor project',UTTypeConformsTo=['public.json'],
                UTTypeTagSpecification={'public.filename-extension':['m4bproj']})])
        install_app_icon(resources, info)
        (contents/'Info.plist').write_bytes(plistlib.dumps(info))
        (contents/'PkgInfo').write_bytes(b'APPL????')
        copy_source(resources/'source'); copy_licenses(resources)
        shutil.copy2(ROOT/'LICENSE',resources/'LICENSE')
        copy_media_sources(media, resources/'source')
        (resources/'MEDIA-SOURCES.txt').write_text(
            'Corresponding FFmpeg/zlib/LAME sources, recipes and configuration are under source/.\n')
        # Sign the real executables before sealing the links and bundle.
        for binary in (path for path in binaries.rglob("*") if path.is_file()):
            subprocess.run(['codesign','--force','--sign','-',str(binary)],check=True)
        # Seal the hashes of the signed media tools as a bundle resource.
        tools, manifest = runtime_media_layout(app, 'macos-aarch64')
        manifest.write_text(runtime_media_manifest(tools, 'macos-aarch64'))
        install_media_compatibility_links(binaries)
        subprocess.run(['codesign','--force','--sign','-',str(app)],check=True)
        subprocess.run(['codesign','--verify','--deep','--strict',str(app)],check=True)
        if a.legacy:
            license_sidecar(resources,media,output/f'{name}-licenses.zip')
            # 0.4.2 opens M4B Editor.app by name. Keep a real signed app
            # alongside the legacy helper's exact bundle and executable paths.
            legacy_app = stage/'m4b-Craft.app'
            subprocess.run(['ditto',str(app),str(legacy_app)],check=True)
            legacy_binaries = legacy_app/'Contents/MacOS'
            legacy_executable = legacy_binaries/'m4b-Craft'
            shutil.copy2(legacy_binaries/'m4b-editor', legacy_executable)
            info['CFBundleExecutable'] = 'm4b-Craft'
            (legacy_app/'Contents/Info.plist').write_bytes(plistlib.dumps(info))
            subprocess.run(['codesign','--force','--sign','-',str(legacy_executable)],check=True)
            subprocess.run(['codesign','--force','--sign','-',str(legacy_app)],check=True)
            subprocess.run(['codesign','--verify','--deep','--strict',str(legacy_app)],check=True)
        shutil.copy2(ROOT/'packaging/macos/INSTALL.txt',stage/'INSTALL.txt')
        if a.legacy:
            sidecar = Path(temporary)/'media-source'; sidecar.mkdir()
            for source in SOURCES: shutil.copy2(media/source,sidecar/source)
            archive(sidecar,output/f'{name}-media-sources.zip')
        else:
            subprocess.run(['ditto','-c','-k','--sequesterRsrc',str(stage),str(output/f'{name}.zip')],check=True)
        (stage/'Applications').symlink_to('/Applications')
        dmg = output/f'{name}.dmg'
        if dmg.exists(): dmg.unlink()
        subprocess.run(['hdiutil','create','-volname','M4B Editor','-srcfolder',str(stage),'-format','UDZO','-ov',str(dmg)],check=True)
    checksums(output)
    print(output)
if __name__ == '__main__': main()
