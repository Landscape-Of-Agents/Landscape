"""Build a native desktop download around the matching Crane release binary."""
import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tomllib
import tempfile
import zipfile


def build(crane, output):
    here = Path(__file__).resolve().parent
    crane = crane.resolve(strict=True)
    output.mkdir(parents=True, exist_ok=True)
    system = platform.system()
    name = "Landscape"
    with tempfile.TemporaryDirectory(dir=output) as temp:
        work = Path(temp).resolve()
        version_file = work / "crane-version.txt"
        with (here.parent / "Cargo.toml").open("rb") as manifest:
            version_file.write_text(tomllib.load(manifest)["package"]["version"])
        args = [sys.executable, "-m", "PyInstaller", "--noconfirm", "--windowed", "--onedir",
                "--name", name, "--workpath", str(work / "build"), "--specpath", str(work),
                "--distpath", str(work / "dist"), "--add-binary", f"{crane}{os.pathsep}.",
                "--add-data", f"{here / 'logo.png'}{os.pathsep}.", "--collect-all", "keyring",
                "--add-data", f"{version_file}{os.pathsep}.", "--copy-metadata", "keyring", "--copy-metadata", "jaraco.classes"]
        google = os.environ.get("LANDSCAPE_GOOGLE_CLIENT_FILE")
        if google:
            shutil.copyfile(Path(google).resolve(), work / "google-client.json")
            args += ["--add-data", f"{work / 'google-client.json'}{os.pathsep}."]
        subprocess.run(args + [str(here / "landscape.py")], check=True)
        folder = work / "dist" / name
        if system == "Darwin":
            launcher = folder.with_suffix(".app") / "Contents/MacOS" / name
        else:
            launcher = folder / ("Landscape.exe" if system == "Windows" else name)
        smoke = [str(launcher), "--smoke-test"]
        if system == "Linux" and not os.environ.get("DISPLAY"):
            smoke = ["xvfb-run", "-a", *smoke]
        subprocess.run(smoke, check=True, timeout=45)
        if system == "Darwin":
            folder = folder.with_suffix(".app")
            arch = "apple-silicon" if platform.machine() == "arm64" else "intel"
            subprocess.run(["ditto", "-c", "-k", "--keepParent", str(folder),
                            str(output / f"Landscape-macOS-{arch}.zip")], check=True)
        elif system == "Windows":
            with zipfile.ZipFile(output / "Landscape-Windows.zip", "w", zipfile.ZIP_DEFLATED) as archive:
                for file in folder.rglob("*"):
                    if file.is_file():
                        archive.write(file, file.relative_to(folder.parent))
        else:
            with tarfile.open(output / "Landscape-Linux.tar.gz", "w:gz") as archive:
                archive.add(folder, arcname=name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("crane", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.crane, args.output.resolve())

