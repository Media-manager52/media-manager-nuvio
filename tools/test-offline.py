"""Linux smoke test. Run after cargo build with
unshare -Urn sh -ec 'ip link set lo up; python3 tools/test-offline.py'

Uses only loopback, a temporary installation and a synthetic video. Requires
Python 3 and ffmpeg. Add --release to check a release build. An optional
--browser chromium (or firefox or webkit) requires Node with Playwright and
its matching browser already available. No owner settings or media are needed.
"""

import argparse
import concurrent.futures
import hashlib
import json
import os
from pathlib import Path
import socket
import subprocess
import tempfile
import time
import urllib.error
import urllib.request
from contextlib import contextmanager


ORIGIN = "http://127.0.0.1:7000"
TARGET = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve()
BIN = TARGET / "debug/mm"
HTTP = urllib.request.build_opener(urllib.request.ProxyHandler({}))


def request(path, status=200, **options):
    try:
        response = HTTP.open(urllib.request.Request(ORIGIN + path, **options), timeout=15)
    except urllib.error.HTTPError as error:
        response = error
    with response:
        assert response.status == status, (path, response.status, status)
        return response.read(), response.headers


def run(*args, success=True):
    result = subprocess.run([BIN, *args], capture_output=True, timeout=30)
    assert (result.returncode == 0) == success, (args, result.stderr)
    return result.stdout


@contextmanager
def server():
    with subprocess.Popen([BIN, "serve"], stdout=subprocess.DEVNULL) as process:
        try:
            for _ in range(100):
                assert process.poll() is None, "server exited during startup"
                try:
                    request("/healthz")
                    break
                except urllib.error.URLError:
                    time.sleep(0.03)
            run("healthcheck")
            yield
        finally:
            process.terminate()
            try:
                process.wait(timeout=12)
            except subprocess.TimeoutExpired:
                process.kill()
                raise
            assert process.returncode == 0, "server did not stop cleanly"


def install(root):
    config = root / "config.toml"
    os.environ["MM_CONFIG"] = str(config)
    config.write_text(f'''listen = "127.0.0.1:7000"
public_url = "{ORIGIN}"
data_dir = {json.dumps(str(root / "data"))}
admin_password = "offline-test-only-no-real-password"
backup_time = ""
catalog_time = ""
measure_time = ""
[altmount]
url = "http://127.0.0.1:9"
mount = {json.dumps(str(root / "mount"))}
api_key = ""
category = "nuvio"
[keys]
tmdb = ""
[[indexers]]
name = "fixture"
kind = "newznab"
url = "http://127.0.0.1:9"
disabled = true
''')
    config.chmod(0o600)
    return config


def fixture(root):
    video = root / "mount/test.mkv"
    video.parent.mkdir()
    subprocess.run([
        "ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
        "testsrc2=size=960x540:rate=24", "-t", "6", "-threads", "2", "-q:v", "3",
        "-c:v", "mpeg4", video,
    ], check=True, timeout=30)
    export = root / "export"
    files = export / "files"
    files.mkdir(parents=True)
    for name in ["viewers", "measured", "history", "avoid", "watchlist"]:
        (export / f"{name}.jsonl").touch()
    people = [dict(id=p, name=p, token=p + "-test-only", profile=p)
              for p in ("main", "teen", "kids")]
    # Exercise the Go export formats with distinct viewer ids, previous
    # playback and watchlist records, without opening a running installation.
    records = [dict(id="old-" + p["id"], name=p["name"], profile=p["profile"],
                    token_sha256=hashlib.sha256(p["token"].encode()).hexdigest()) for p in people]
    (export / "viewers.jsonl").write_text("".join(json.dumps(r) + "\n" for r in records))
    stamp = int(time.time()) - 3600
    watched = dict(id="old-view", viewer_id="old-main", viewer="main", kind="movie",
                   imdb_id="tt451", season=0, episode=0, title="Tidligere afspilning", year=2020,
                   poster=None, release_title="Fixture", indexer_name="fixture", quality="1080p",
                   size_bytes=100, position_bytes=55, bytes_sent=55, duration_seconds=1800,
                   ttfb_ms=12, address="", device="", failure_code="", started_at=stamp-900, last_at=stamp)
    saved = dict(viewer_id="old-main", viewer="main", imdb_id="tt452", kind="movie",
                 title="Gemt fra Go", poster=None, year=2021, added_at=stamp)
    for name, row in [("history", watched), ("watchlist", saved)]:
        (export / (name + ".jsonl")).write_text(json.dumps(row) + "\n")
    for suffix in ["", "-kids"]:
        rows = [dict(id="test", name="Film")]
        library = dict(id="movies", name="Film", type="movie", rows=rows)
        title = dict(type="movie", name="Test Film", id="tt1234568" if suffix else "tt1234567")
        (files / f"catalogs{suffix}.json").write_text(json.dumps({"libraries": [library]}))
        (files / f"catalog-snapshot{suffix}.json").write_text(json.dumps({"catalogs": {"test": [title]}}))
    record = dict(id="1", kind="movie", title="Test Film", title_id="tt1234567",
                  year=2020, variant="default", published="Test Film (2020).mkv",
                  path="test.mkv", upload="Test.Film.2020.DANiSH.1080p.WEB-DL",
                  size=video.stat().st_size)
    library_file = export / "library.jsonl"
    library_file.write_text(json.dumps(record) + "\n")
    # Same name, different id and personal address. Reject the whole import.
    unrelated = [dict(people[0], token="unrelated-test-only"), *people[1:]]
    (export / "people.json").write_text(json.dumps(unrelated))
    run("import", export, success=False)
    (export / "people.json").write_text(json.dumps(people))
    for _ in range(2):
        assert b"biblioteket: 1" in run("import", export)
    # A failed import must leave the playable title intact.
    library_file.write_text("invalid json\n")
    run("import", export, success=False)
    return video.read_bytes()


def playback(raw):
    for person in ("kids", "teen", "main"):
        base = f"/{person}-test-only"
        request(base + "/manifest.json")
        page = request(base + "/min-side")[0]
        for label in [b"Tidligere afspilning", b"Gemt fra Go"]:
            assert (label in page) == (person == "main"), (person, label)
        if person == "main":
            assert page.count(b"<b>Gemt fra Go</b>") == 1
            for heading in ["Fortsæt hvor du slap", "Det har du set"]:
                section = page.split(f"<h2>{heading}</h2>".encode(), 1)[1].split(b"</section>", 1)[0]
                assert section.count(b"<b>Tidligere afspilning</b>") == 1
                assert b"55 % set" in section
        streams = json.loads(request(base + "/stream/movie/tt1234567.json")[0])["streams"]
        if person != "main":
            assert not streams
    address = streams[0]["url"]
    assert address.startswith(ORIGIN + "/main-test-only/usenet/")
    path = address.removeprefix(ORIGIN)
    request(path.replace("main-test-only", "kids-test-only"), 404)
    body, headers = request(path, method="HEAD")
    assert not body and int(headers["Content-Length"]) == len(raw)
    for start, end in [(0, 0), (0, 65535), (123, 456), (len(raw) - 20, len(raw) - 1)]:
        data, headers = request(path, 206, headers={"Range": f"bytes={start}-{end}"})
        assert data == raw[start:end + 1]
        assert headers["Content-Range"] == f"bytes {start}-{end}/{len(raw)}"
    request(path, 416, headers={"Range": "bytes=999999999-"})
    assert len(raw) > 1024 * 1024, "fixture should span multiple streaming chunks"
    assert request(path)[0] == raw

    # Seek past the first chunk and near EOF, including concurrent reads.
    def seek(offset):
        end = offset + 131071
        body, _ = request(path, 206, headers={"Range": f"bytes={offset}-{end}"})
        assert body == raw[offset:end + 1]

    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        list(pool.map(seek, [65535, 65536, 1048575, 1048576, len(raw) - 1]))
    # A player may close the stream before requesting another part.
    with HTTP.open(ORIGIN + path, timeout=15) as stream:
        assert stream.read(1024) == raw[:1024]
    tail, _ = request(path, 206, headers={"Range": "bytes=-4096"})
    assert tail == raw[-4096:]


def restart(root, raw):
    # Larger than the loopback buffers. Leave the client open and stop the
    # upstream with most bytes still unread. Keep the same relay throughout.
    video = root / "mount/test.mkv"
    expected = raw * (1 + (32 << 20) // len(raw))
    video.write_bytes(expected)
    with subprocess.Popen([BIN, "relay", "7001", "7000"], stdout=subprocess.DEVNULL) as relay:
        try:
            with server():
                cards = json.loads(request("/main-test-only/stream/movie/tt1234567.json")[0])
                path = cards["streams"][0]["url"].removeprefix(ORIGIN)
                url = "http://127.0.0.1:7001" + path
                req = urllib.request.Request(url, headers={"Range": "bytes=123-"})
                stream = HTTP.open(req, timeout=20)
                assert stream.status == 206 and "x-mm-source" not in stream.headers
                first = stream.read(1024)
            assert relay.poll() is None
            with stream, server():
                assert first + stream.read() == expected[123:]
        finally:
            relay.terminate()
            relay.wait(timeout=5)
            video.write_bytes(raw)


def check_page(i):
    pages = ["/healthz", "/main-test-only/manifest.json", "/kids-test-only/min-side",
             "/main-test-only/stream/movie/tt1234567.json"]
    assert request(pages[i % len(pages)])[0]


def remote_export(root, protocol):
    work = root / protocol
    remote = work / "remote"
    (remote / "copies").mkdir(parents=True)
    addr = "127.0.0.1:7018"
    provider = "provider = Other\nendpoint" if protocol == "s3" else "vendor = other\nurl"
    (work / "rclone.conf").write_text(f"[teststore]\ntype = {protocol}\n{provider} = http://{addr}\n")
    # Only loopback exists in this namespace. Never read a host rclone profile.
    command = ["rclone", "--config", "/dev/null", "serve", protocol, str(remote), "--addr", addr]
    with subprocess.Popen(command, env={"PATH": os.environ["PATH"]}, stderr=subprocess.DEVNULL) as process:
        try:
            for _ in range(100):
                assert process.poll() is None, protocol
                try:
                    with socket.create_connection(("127.0.0.1", 7018), timeout=1):
                        break
                except OSError:
                    time.sleep(0.05)
            else:
                raise TimeoutError(protocol)
            encrypted_export(work)
            print(protocol, "passed")
        finally:
            process.terminate()
            try:
                process.wait(timeout=5)
            except subprocess.TimeoutExpired:
                process.kill()


def encrypted_export(root):
    # The disposable key stays in the test directory.
    key = root / "identity"
    subprocess.run(["age-keygen", "-o", key], check=True, stderr=subprocess.DEVNULL)
    public = subprocess.check_output(["age-keygen", "-y", key]).decode().strip()
    folder = root / "encrypted"
    folder.mkdir()
    os.environ.update(MM_BACKUP_EXPORT_DIR=str(folder), MM_BACKUP_AGE_RECIPIENT=public)
    if args.rclone:
        remote = root / "remote"
        settings = root / "rclone.conf"
        os.environ.update(MM_BACKUP_RCLONE_CONFIG=str(settings), MM_BACKUP_REMOTE="teststore:copies")
    try:
        local = Path(run("backup").decode().splitlines()[-1])
        encrypted = folder / (local.name + ".age")
        assert list(folder.iterdir()) == [encrypted]
        assert encrypted.stat().st_mode & 0o777 == 0o600
        decrypted = subprocess.check_output(["age", "-d", "-i", key, encrypted])
        assert decrypted == local.read_bytes()
        restored = root / "recovered.backup"
        restored.write_bytes(decrypted)
        assert b"Backup kontrolleret" in run("verify-backup", restored)
        run("verify-backup", encrypted, success=False)
        if args.rclone:
            assert (remote / "copies" / encrypted.name).read_bytes() == encrypted.read_bytes()
        os.environ["MM_BACKUP_AGE_RECIPIENT"] = "age1bad"
        run("backup", success=False)
        assert list(folder.iterdir()) == [encrypted]
        if args.rclone:
            # A missing destination leaves a complete encrypted local copy.
            retained = root / "retained"
            retained.mkdir()
            os.environ.update(MM_BACKUP_AGE_RECIPIENT=public, MM_BACKUP_REMOTE="missing:copies",
                              MM_BACKUP_EXPORT_DIR=str(retained))
            run("backup", success=False)
            [copy] = list(retained.glob("*.backup.age"))
            assert encrypted.is_file() and local.is_file()
            recovered = root / "retained.backup"
            subprocess.run(["age", "-d", "-i", key, "-o", recovered, copy], check=True)
            assert b"Backup kontrolleret" in run("verify-backup", recovered)
    finally:
        if args.rclone:
            del os.environ["MM_BACKUP_RCLONE_CONFIG"], os.environ["MM_BACKUP_REMOTE"]
        del os.environ["MM_BACKUP_EXPORT_DIR"], os.environ["MM_BACKUP_AGE_RECIPIENT"]


def verify(root, browser):
    config = install(root)
    original = config.read_bytes()
    video = fixture(root)
    with server():
        backup = Path(run("backup").decode().splitlines()[-1])
        assert backup.parent == root / "data/backups"
        assert backup.stat().st_mode & 0o777 == 0o600
        run("restore", backup, success=False)
        playback(video)
        with concurrent.futures.ThreadPoolExecutor(12) as pool:
            list(pool.map(check_page, range(400)))
        if browser:
            subprocess.run(["node", Path(__file__).with_name("test-browser.cjs"), browser],
                           check=True, timeout=90)
            changed = Path(run("backup").decode().splitlines()[-1])
            assert changed != backup and b"4 personer" in run("verify-backup", changed)
    broken = root / "truncated"
    broken.write_bytes(backup.read_bytes()[:512])
    run("restore", broken, success=False)
    run("verify-backup", broken, success=False)
    config.write_text("broken")
    summary = run("verify-backup", backup)
    assert b"3 personer" in summary and b"1 biblioteksfiler" in summary
    assert b"offline-test" not in summary and str(root).encode() not in summary
    assert config.read_text() == "broken"
    run("restore", backup)
    assert config.read_bytes() == original
    with server():
        playback(video)
    restart(root, video)
    if browser:
        # The original backup predates the reply and picture. Restoring the
        # newer copy must bring both back, with the original profile checks.
        with server():
            assert b"Offline test" not in request("/main-test-only/min-side")[0]
        run("restore", changed)
        with server():
            assert b"Offline test" in request("/main-test-only/min-side")[0]
            assert b"Offline test" not in request("/kids-test-only/min-side")[0]
            groups = json.loads(request("/main-test-only/collections.json")[0])
            tile = groups[0]["folders"][0]
            assert tile["heroBackdropUrl"] == "https://pictures.test/film.jpg"
            picture = tile["titleLogoUrl"].removeprefix(ORIGIN)
            assert picture.startswith("/main-test-only/tile/")
            assert request(picture)[0].startswith(b"\x89PNG")
            request(picture.replace("main-test-only", "kids-test-only"), 404)
    if args.rclone:
        for protocol in ["webdav", "s3"]:
            remote_export(root, protocol)
    elif args.age:
        encrypted_export(root)
    print("Import, playback, profiles, load, backup, recovery and relay restart passed.")


if __name__ == "__main__":
    if not __debug__ or socket.if_nameindex() != [(1, "lo")]:
        raise SystemExit("Use unshare with loopback only and enable Python assertions.")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--rclone", action="store_true")
    parser.add_argument("--age", action="store_true")
    parser.add_argument("--release", action="store_true")
    parser.add_argument("--browser", choices=["chromium", "firefox", "webkit"])
    args = parser.parse_args()
    if args.release:
        BIN = TARGET / "release/mm"
    for setting in ["MM_BACKUP_EXPORT_DIR", "MM_BACKUP_AGE_RECIPIENT", "MM_BACKUP_RCLONE_CONFIG", "MM_BACKUP_REMOTE"]:
        os.environ.pop(setting, None)
    with tempfile.TemporaryDirectory() as folder:
        verify(Path(folder).resolve(), args.browser)
