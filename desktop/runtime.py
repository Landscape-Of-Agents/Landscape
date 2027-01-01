"""Per-user Crane installation and platform paths."""
import os
from pathlib import Path
import shlex
import sys


def data_dir():
    if sys.platform == "win32":
        return Path(os.environ["LOCALAPPDATA"]) / "Landscape"
    if sys.platform == "darwin":
        return Path.home() / "Library/Application Support/Landscape"
    return Path(os.environ.get("XDG_DATA_HOME", Path.home() / ".local/share")) / "landscape"


def configure_windows(directory, trust):
    import ctypes
    import winreg
    with winreg.CreateKey(winreg.HKEY_CURRENT_USER, "Environment") as handle:
        try:
            path, kind = winreg.QueryValueEx(handle, "Path")
        except FileNotFoundError:
            path, kind = "", winreg.REG_EXPAND_SZ
        if str(directory).casefold() not in [item.casefold() for item in path.split(";")]:
            winreg.SetValueEx(handle, "Path", 0, kind, str(directory) + (";" + path if path else ""))
        try:
            winreg.QueryValueEx(handle, "CRANE_HOME")
        except FileNotFoundError:
            winreg.SetValueEx(handle, "CRANE_HOME", 0, winreg.REG_SZ, trust)
    ctypes.windll.user32.SendMessageTimeoutW(0xffff, 0x1a, 0, "Environment", 2, 2000, None)


def configure_unix(directory, trust):
    shell = Path(os.environ.get("SHELL", "/bin/sh")).name
    block = ('export CRANE_HOME="${CRANE_HOME:-$HOME/.crane-trust}"\n'
             f'case ":$PATH:" in *:{shlex.quote(str(directory))}:*) ;; '
             f'*) export PATH={shlex.quote(str(directory))}:"$PATH" ;; esac\n')
    if trust != str(Path.home() / ".crane-trust"):
        block = "if [ -z \"$CRANE_HOME\" ]; then export CRANE_HOME=" + shlex.quote(trust) + "; fi\n" + block.split("\n", 1)[1]
    if shell == "fish":
        profile = Path.home() / ".config/fish/conf.d/landscape.fish"
        block = f'fish_add_path {shlex.quote(str(directory))}\nset -q CRANE_HOME; or set -gx CRANE_HOME {shlex.quote(trust)}\n'
    elif shell == "zsh":
        profile = Path(os.environ.get("ZDOTDIR", Path.home())) / ".zshrc"
    elif shell == "bash":
        profile = Path.home() / ".bashrc"
        if sys.platform == "darwin":
            profile = Path.home() / ".bash_profile"
    else:
        profile = Path.home() / ".profile"
    profile.parent.mkdir(parents=True, exist_ok=True)
    with profile.open("a+b") as stream:
        stream.seek(0)
        if block.encode() not in stream.read():
            stream.write(("\n# Landscape Desktop\n" + block).encode())


def install():
    directory = data_dir() / "bin"
    directory.mkdir(parents=True, exist_ok=True)
    name = "crane.exe" if os.name == "nt" else "crane"
    packaged = Path(getattr(sys, "_MEIPASS", Path(__file__).parent)) / name
    if not packaged.is_file():
        raise RuntimeError("The bundled Crane executable is missing. Reinstall Landscape Desktop.")
    from updates import install_version
    release = packaged.with_name("crane-version.txt").read_text().strip()
    current = install_version(packaged, release)
    trust = os.environ.setdefault("CRANE_HOME", str(Path.home() / ".crane-trust"))
    if os.name == "nt":
        configure_windows(directory, trust)
    else:
        configure_unix(directory, trust)
    os.environ["PATH"] = os.pathsep.join([str(directory), os.environ.get("PATH", "")])
    return current
