"""Build a native desktop download around the matching Crane release binary."""
import json
import argparse
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tomllib
import tempfile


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
        for mark in here.glob("mark-*.png"):
            args += ["--add-data", f"{mark}{os.pathsep}."]
        if system in ("Darwin", "Windows"):
            args += ["--icon", str(here / ("landscape.icns" if system == "Darwin" else "landscape.ico"))]
        google = os.environ.get("LANDSCAPE_GOOGLE_CLIENT_FILE")
        if google:
            client = json.loads(Path(google).read_text(encoding="utf-8-sig")).get("installed", {})
            if not all(client.get(k) for k in ("client_id", "client_secret")):
                raise ValueError("Expected a Google Desktop app OAuth client JSON.")
            (work / "google-client.json").write_text(json.dumps({"installed": client}))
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
        version = version_file.read_text()
        if system == "Darwin":
            folder = folder.with_suffix(".app")
            arch = "apple-silicon" if platform.machine() == "arm64" else "intel"
            subprocess.run(["pkgbuild", "--component", str(folder), "--install-location", "/Applications",
                            "--identifier", "cloud.agentslandscape.desktop", "--version", version,
                            str(output / f"Landscape-macOS-{arch}.pkg")], check=True)
        elif system == "Windows":
            compiler = os.environ.get("ISCC") or shutil.which("iscc") or str(
                Path(os.environ["ProgramFiles(x86)"]) / "Inno Setup 6/ISCC.exe")
            subprocess.run([compiler, f"/DAppVersion={version}", f"/DSourceDir={folder}",
                            f"/O{output}", str(here / "windows.iss")], check=True)
        else:
            package = work / "deb"
            shutil.copytree(folder, package / "opt/landscape", symlinks=True)
            applications = package / "usr/share/applications"
            applications.mkdir(parents=True)
            (applications / "landscape.desktop").write_text(
                "[Desktop Entry]\nType=Application\nName=Landscape Desktop\n"
                "Exec=/opt/landscape/Landscape\nIcon=/opt/landscape/_internal/logo.png\nCategories=Development;\n")
            control = package / "DEBIAN/control"
            control.parent.mkdir()
            control.write_text(f"Package: landscape-desktop\nVersion: {version}\nArchitecture: amd64\n"
                               "Maintainer: Landscape of Agents\nDescription: Landscape desktop task workspace\n")
            subprocess.run(["dpkg-deb", "--root-owner-group", "--build", str(package),
                            str(output / "Landscape-Linux.deb")], check=True)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("crane", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    build(args.crane, args.output.resolve())

