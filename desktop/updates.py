"""Install the newest stable Crane release when it is newer than the bundled CLI."""
import hashlib
import os
from pathlib import Path
import platform
import re
import shutil
import sqlite3
import sys
import tarfile
import tempfile
import zipfile

import requests

from runtime import data_dir


RELEASE = "https://api.github.com/repos/Landscape-Of-Agents/Landscape/releases/latest"


def version(value):
    match = re.fullmatch(r"v?(\d+)\.(\d+)\.(\d+)", value)
    if not match:
        raise ValueError("Invalid stable Crane version.")
    return tuple(map(int, match.groups()))


def current_target():
    name = "crane.exe" if os.name == "nt" else "crane"
    return data_dir() / "bin" / name


def install_version(source, release):
    target = current_target()
    target.parent.mkdir(parents=True, exist_ok=True)
    db = sqlite3.connect(data_dir() / "installation.sqlite3", timeout=30)
    try:
        with db:
            db.execute("CREATE TABLE IF NOT EXISTS installed(id INTEGER PRIMARY KEY, version TEXT)")
            db.execute("BEGIN IMMEDIATE")
            row = db.execute("SELECT version FROM installed WHERE id=1").fetchone()
            if row and target.is_file() and version(row[0]) >= version(release):
                return row[0]
            fd, staging = tempfile.mkstemp(dir=target.parent)
            try:
                with os.fdopen(fd, "wb") as dest, source.open("rb") as src:
                    shutil.copyfileobj(src, dest)
                os.chmod(staging, 0o755)
                os.replace(staging, target)
                db.execute("INSERT OR REPLACE INTO installed VALUES(1,?)", (release,))
            finally:
                Path(staging).unlink(missing_ok=True)
        return release
    finally:
        db.close()


def update(installed):
    response = requests.get(RELEASE, timeout=(4, 10))
    response.raise_for_status()
    latest = response.json()
    tag = latest["tag_name"]
    if latest.get("prerelease") or latest.get("draft") or version(tag) <= version(installed):
        return installed
    system = {"darwin": "macos-apple-silicon" if platform.machine() == "arm64" else "macos-intel",
              "win32": "windows", "linux": "linux"}[sys.platform]
    stem = f"crane-{tag.removeprefix('v')}-{system}"
    archive_name = stem + (".zip" if system == "windows" else ".tar.gz")
    asset = next(a for a in latest["assets"] if a["name"] == archive_name)
    expected = asset.get("digest") or ""
    if not re.fullmatch(r"sha256:[0-9a-f]{64}", expected):
        raise ValueError("The release has no verified archive digest.")
    url = f"https://github.com/Landscape-Of-Agents/Landscape/releases/download/{tag}/{archive_name}"
    with tempfile.TemporaryDirectory() as folder:
        archive = Path(folder, archive_name)
        with requests.get(url, stream=True, timeout=(5, 30)) as download:
            download.raise_for_status()
            digest = hashlib.sha256()
            with archive.open("wb") as dest:
                for chunk in download.iter_content(1024 * 1024):
                    dest.write(chunk)
                    digest.update(chunk)
                    if dest.tell() > 256 * 1024**2:
                        raise ValueError("Unexpected Crane archive size.")
        if "sha256:" + digest.hexdigest() != expected:
            raise ValueError("Crane archive verification failed.")
        binary = Path(folder) / current_target().name
        member = stem + "/" + binary.name
        if system == "windows":
            with zipfile.ZipFile(archive) as package, package.open(member) as src, binary.open("wb") as dest:
                shutil.copyfileobj(src, dest)
        else:
            with tarfile.open(archive, "r:gz") as package:
                info = package.getmember(member)
                if not info.isfile():
                    raise ValueError("Invalid Crane executable.")
                with package.extractfile(info) as src, binary.open("wb") as dest:
                    shutil.copyfileobj(src, dest)
        return install_version(binary, tag)

