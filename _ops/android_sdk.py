import os, sys, zipfile, urllib.request, shutil, subprocess, pathlib
root = pathlib.Path(os.environ['LOCALAPPDATA']) / 'Android' / 'Sdk'
root.mkdir(parents=True, exist_ok=True)
tools = root / 'cmdline-tools' / 'latest'
if not (tools / 'bin' / 'sdkmanager.bat').exists():
    zp = pathlib.Path(os.environ['TEMP']) / 'cmdline-tools.zip'
    url = 'https://dl.google.com/android/repository/commandlinetools-win-13114758_latest.zip'
    print('downloading', url, flush=True)
    urllib.request.urlretrieve(url, zp)
    print('extracting', flush=True)
    tmp = root / 'cmdline-tools' / '_tmp'
    shutil.rmtree(tmp, ignore_errors=True)
    with zipfile.ZipFile(zp) as z:
        z.extractall(tmp)
    shutil.move(str(tmp / 'cmdline-tools'), str(tools))
    shutil.rmtree(tmp, ignore_errors=True)
print('sdkmanager ready', flush=True)
sm = str(tools / 'bin' / 'sdkmanager.bat')
env = dict(os.environ, JAVA_HOME=r'C:\Program Files\Java\jdk-21')
p = subprocess.run([sm, '--sdk_root=' + str(root), '--licenses'], input=('y\n' * 40).encode(), env=env, capture_output=True)
print('licenses rc', p.returncode, flush=True)
for pkg in ['platform-tools', 'platforms;android-36', 'build-tools;36.0.0', 'platforms;android-37', 'build-tools;37.0.0']:
    p = subprocess.run([sm, '--sdk_root=' + str(root), pkg], env=env, capture_output=True, text=True)
    print(pkg, 'rc', p.returncode, (p.stdout or '')[-300:].replace('\n', ' '), flush=True)
